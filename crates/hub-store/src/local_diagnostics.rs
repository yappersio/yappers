//! Bounded, redacted device-local transport diagnostics.

use std::collections::BTreeMap;

use hub_core::ids::AccountId;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const ALLOCATOR_BYTES: usize = 2 + 8;
const RECORD_BYTES: usize = 2 + 8 + 1 + 1 + 1 + 8;
const KEY_BYTES: usize = AccountId::BYTE_LEN + 8;
pub const MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT: usize = 1_000;
pub const MAX_RECENT_LOCAL_DIAGNOSTICS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDiagnosticDirection {
    Inbound,
    Outbound,
    Internal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDiagnosticProtocol {
    FriendRequest,
    FriendPacket,
    DeviceSync,
    Pairing,
    DeviceCatalog,
    ManifestRefresh,
    PeerGovernance,
    Mailbox,
    Resolver,
    RoomLive,
    RoomSync,
    RoomBootstrap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDiagnosticOutcome {
    Connected,
    Accepted,
    Rejected,
    Malformed,
    InvalidSignature,
    TimedOut,
    RateLimited,
    RetryScheduled,
    TransportError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDiagnosticObservation {
    pub direction: LocalDiagnosticDirection,
    pub protocol: LocalDiagnosticProtocol,
    pub outcome: LocalDiagnosticOutcome,
    pub byte_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDiagnosticRecord {
    pub sequence: u64,
    pub occurred_at_ms: u64,
    pub observation: LocalDiagnosticObservation,
}

pub struct LocalDiagnosticRepository<'store> {
    store: &'store Store,
}

impl<'store> LocalDiagnosticRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn append(
        &self,
        account_id: AccountId,
        occurred_at_ms: u64,
        observation: LocalDiagnosticObservation,
    ) -> Result<LocalDiagnosticRecord, LocalDiagnosticStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);

        let previous_sequence;
        let sequence;
        {
            let mut allocators = write
                .open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)
                .map_err(StoreError::from)?;
            previous_sequence = allocators
                .get(account_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_allocator(value.value()))
                .transpose()?
                .unwrap_or(0);
            sequence = previous_sequence
                .checked_add(1)
                .ok_or(LocalDiagnosticStoreError::SequenceExhausted)?;
            let encoded = encode_allocator(sequence);
            allocators
                .insert(account_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        {
            let mut diagnostics = write
                .open_table(schema::LOCAL_DIAGNOSTICS)
                .map_err(StoreError::from)?;
            if previous_sequence > 0 {
                let latest_key = diagnostic_key(account_id, previous_sequence);
                let latest = diagnostics
                    .get(latest_key.as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| value.value().to_vec())
                    .ok_or(LocalDiagnosticStoreError::Corrupt(
                        "diagnostic allocator has no latest record",
                    ))?;
                decode_record(account_id, latest_key.as_slice(), &latest)?;
            }
            if previous_sequence >= MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT as u64 {
                let oldest_sequence =
                    previous_sequence - MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT as u64 + 1;
                let oldest_key = diagnostic_key(account_id, oldest_sequence);
                if diagnostics
                    .remove(oldest_key.as_slice())
                    .map_err(StoreError::from)?
                    .is_none()
                {
                    return Err(LocalDiagnosticStoreError::Corrupt(
                        "diagnostic retained suffix is incomplete",
                    ));
                }
            }
            let key = diagnostic_key(account_id, sequence);
            if diagnostics
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic allocator reused a sequence",
                ));
            }
            let encoded = encode_record(occurred_at_ms, observation);
            diagnostics
                .insert(key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(LocalDiagnosticRecord {
            sequence,
            occurred_at_ms,
            observation,
        })
    }

    pub fn recent(
        &self,
        account_id: AccountId,
        limit: usize,
    ) -> Result<Vec<LocalDiagnosticRecord>, LocalDiagnosticStoreError> {
        if limit > MAX_RECENT_LOCAL_DIAGNOSTICS {
            return Err(LocalDiagnosticStoreError::InvalidLimit);
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let diagnostics = read
            .open_table(schema::LOCAL_DIAGNOSTICS)
            .map_err(StoreError::from)?;
        let (start, end) = account_range(account_id);
        let mut records = Vec::new();
        for entry in diagnostics
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            records.push(decode_record(account_id, key.value(), value.value())?);
            if records.len() > MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count exceeds retention limit",
                ));
            }
        }
        records.reverse();
        records.truncate(limit);
        Ok(records)
    }

    pub fn retained_count(
        &self,
        account_id: AccountId,
    ) -> Result<usize, LocalDiagnosticStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let diagnostics = read
            .open_table(schema::LOCAL_DIAGNOSTICS)
            .map_err(StoreError::from)?;
        let (start, end) = account_range(account_id);
        let mut count = 0_usize;
        for entry in diagnostics
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            decode_record(account_id, key.value(), value.value())?;
            count = count
                .checked_add(1)
                .ok_or(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count overflow",
                ))?;
            if count > MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count exceeds retention limit",
                ));
            }
        }
        Ok(count)
    }
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), LocalDiagnosticStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let allocators = read
        .open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)
        .map_err(StoreError::from)?;
    let mut allocated = BTreeMap::new();
    for entry in allocators.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic allocator key is invalid",
            ));
        }
        let account_id = AccountId::from_bytes(key.value().try_into().expect("account id"));
        allocated.insert(account_id, decode_allocator(value.value())?);
    }

    let diagnostics = read
        .open_table(schema::LOCAL_DIAGNOSTICS)
        .map_err(StoreError::from)?;
    #[derive(Clone, Copy, Default)]
    struct Suffix {
        first: u64,
        last: u64,
        count: usize,
    }

    let mut suffixes = BTreeMap::<AccountId, Suffix>::new();
    for entry in diagnostics.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (account_id, sequence) = decode_key(key.value())?;
        let record = decode_record(account_id, key.value(), value.value())?;
        if record.sequence != sequence
            || allocated
                .get(&account_id)
                .is_none_or(|latest| sequence > *latest)
        {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic allocator binding is invalid",
            ));
        }
        let suffix = suffixes.entry(account_id).or_default();
        if suffix.count == 0 {
            suffix.first = sequence;
        } else if suffix.last.checked_add(1) != Some(sequence) {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic retained suffix has a gap",
            ));
        }
        suffix.last = sequence;
        suffix.count = suffix
            .count
            .checked_add(1)
            .ok_or(LocalDiagnosticStoreError::Corrupt(
                "diagnostic count overflow",
            ))?;
        if suffix.count > MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic count exceeds retention limit",
            ));
        }
    }
    if suffixes.len() != allocated.len() {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic allocator has no retained suffix",
        ));
    }
    for (account_id, latest) in allocated {
        let suffix = suffixes
            .get(&account_id)
            .ok_or(LocalDiagnosticStoreError::Corrupt(
                "diagnostic allocator has no retained suffix",
            ))?;
        let expected_count =
            usize::try_from(latest.min(MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT as u64))
                .expect("bounded diagnostic count");
        let expected_first = latest - expected_count as u64 + 1;
        if suffix.first != expected_first || suffix.last != latest || suffix.count != expected_count
        {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic retained suffix does not match allocator",
            ));
        }
    }
    Ok(())
}

fn diagnostic_key(account_id: AccountId, sequence: u64) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(account_id.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(&sequence.to_be_bytes());
    key
}

fn account_range(account_id: AccountId) -> ([u8; KEY_BYTES], [u8; KEY_BYTES]) {
    (
        diagnostic_key(account_id, 0),
        diagnostic_key(account_id, u64::MAX),
    )
}

fn decode_key(key: &[u8]) -> Result<(AccountId, u64), LocalDiagnosticStoreError> {
    if key.len() != KEY_BYTES {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic key length is invalid",
        ));
    }
    let account_id = AccountId::from_bytes(
        key[..AccountId::BYTE_LEN]
            .try_into()
            .expect("diagnostic account id"),
    );
    let sequence = u64::from_be_bytes(
        key[AccountId::BYTE_LEN..]
            .try_into()
            .expect("diagnostic sequence"),
    );
    if sequence == 0 {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic sequence is zero",
        ));
    }
    Ok((account_id, sequence))
}

fn encode_allocator(sequence: u64) -> [u8; ALLOCATOR_BYTES] {
    let mut encoded = [0_u8; ALLOCATOR_BYTES];
    encoded[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..].copy_from_slice(&sequence.to_be_bytes());
    encoded
}

fn decode_allocator(encoded: &[u8]) -> Result<u64, LocalDiagnosticStoreError> {
    if encoded.len() != ALLOCATOR_BYTES {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic allocator length is invalid",
        ));
    }
    let version = u16::from_be_bytes(encoded[..2].try_into().expect("allocator version"));
    let sequence = u64::from_be_bytes(encoded[2..].try_into().expect("allocator sequence"));
    if version != VALUE_VERSION || sequence == 0 {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic allocator value is invalid",
        ));
    }
    Ok(sequence)
}

fn encode_record(
    occurred_at_ms: u64,
    observation: LocalDiagnosticObservation,
) -> [u8; RECORD_BYTES] {
    let mut encoded = [0_u8; RECORD_BYTES];
    encoded[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&occurred_at_ms.to_be_bytes());
    encoded[10] = direction_tag(observation.direction);
    encoded[11] = protocol_tag(observation.protocol);
    encoded[12] = outcome_tag(observation.outcome);
    encoded[13..].copy_from_slice(&observation.byte_count.to_be_bytes());
    encoded
}

fn decode_record(
    expected_account: AccountId,
    key: &[u8],
    encoded: &[u8],
) -> Result<LocalDiagnosticRecord, LocalDiagnosticStoreError> {
    let (account_id, sequence) = decode_key(key)?;
    if account_id != expected_account || encoded.len() != RECORD_BYTES {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic record binding is invalid",
        ));
    }
    let version = u16::from_be_bytes(encoded[..2].try_into().expect("diagnostic version"));
    if version != VALUE_VERSION {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic value version is unsupported",
        ));
    }
    Ok(LocalDiagnosticRecord {
        sequence,
        occurred_at_ms: u64::from_be_bytes(
            encoded[2..10].try_into().expect("diagnostic timestamp"),
        ),
        observation: LocalDiagnosticObservation {
            direction: decode_direction(encoded[10])?,
            protocol: decode_protocol(encoded[11])?,
            outcome: decode_outcome(encoded[12])?,
            byte_count: u64::from_be_bytes(
                encoded[13..].try_into().expect("diagnostic byte count"),
            ),
        },
    })
}

const fn direction_tag(value: LocalDiagnosticDirection) -> u8 {
    match value {
        LocalDiagnosticDirection::Inbound => 1,
        LocalDiagnosticDirection::Outbound => 2,
        LocalDiagnosticDirection::Internal => 3,
    }
}

fn decode_direction(tag: u8) -> Result<LocalDiagnosticDirection, LocalDiagnosticStoreError> {
    match tag {
        1 => Ok(LocalDiagnosticDirection::Inbound),
        2 => Ok(LocalDiagnosticDirection::Outbound),
        3 => Ok(LocalDiagnosticDirection::Internal),
        _ => Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic direction is invalid",
        )),
    }
}

const fn protocol_tag(value: LocalDiagnosticProtocol) -> u8 {
    match value {
        LocalDiagnosticProtocol::FriendRequest => 1,
        LocalDiagnosticProtocol::FriendPacket => 2,
        LocalDiagnosticProtocol::DeviceSync => 3,
        LocalDiagnosticProtocol::Pairing => 4,
        LocalDiagnosticProtocol::DeviceCatalog => 5,
        LocalDiagnosticProtocol::ManifestRefresh => 6,
        LocalDiagnosticProtocol::PeerGovernance => 7,
        LocalDiagnosticProtocol::Mailbox => 8,
        LocalDiagnosticProtocol::Resolver => 9,
        LocalDiagnosticProtocol::RoomLive => 10,
        LocalDiagnosticProtocol::RoomSync => 11,
        LocalDiagnosticProtocol::RoomBootstrap => 12,
    }
}

fn decode_protocol(tag: u8) -> Result<LocalDiagnosticProtocol, LocalDiagnosticStoreError> {
    match tag {
        1 => Ok(LocalDiagnosticProtocol::FriendRequest),
        2 => Ok(LocalDiagnosticProtocol::FriendPacket),
        3 => Ok(LocalDiagnosticProtocol::DeviceSync),
        4 => Ok(LocalDiagnosticProtocol::Pairing),
        5 => Ok(LocalDiagnosticProtocol::DeviceCatalog),
        6 => Ok(LocalDiagnosticProtocol::ManifestRefresh),
        7 => Ok(LocalDiagnosticProtocol::PeerGovernance),
        8 => Ok(LocalDiagnosticProtocol::Mailbox),
        9 => Ok(LocalDiagnosticProtocol::Resolver),
        10 => Ok(LocalDiagnosticProtocol::RoomLive),
        11 => Ok(LocalDiagnosticProtocol::RoomSync),
        12 => Ok(LocalDiagnosticProtocol::RoomBootstrap),
        _ => Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic protocol is invalid",
        )),
    }
}

const fn outcome_tag(value: LocalDiagnosticOutcome) -> u8 {
    match value {
        LocalDiagnosticOutcome::Connected => 1,
        LocalDiagnosticOutcome::Accepted => 2,
        LocalDiagnosticOutcome::Rejected => 3,
        LocalDiagnosticOutcome::Malformed => 4,
        LocalDiagnosticOutcome::InvalidSignature => 5,
        LocalDiagnosticOutcome::TimedOut => 6,
        LocalDiagnosticOutcome::RateLimited => 7,
        LocalDiagnosticOutcome::RetryScheduled => 8,
        LocalDiagnosticOutcome::TransportError => 9,
    }
}

fn decode_outcome(tag: u8) -> Result<LocalDiagnosticOutcome, LocalDiagnosticStoreError> {
    match tag {
        1 => Ok(LocalDiagnosticOutcome::Connected),
        2 => Ok(LocalDiagnosticOutcome::Accepted),
        3 => Ok(LocalDiagnosticOutcome::Rejected),
        4 => Ok(LocalDiagnosticOutcome::Malformed),
        5 => Ok(LocalDiagnosticOutcome::InvalidSignature),
        6 => Ok(LocalDiagnosticOutcome::TimedOut),
        7 => Ok(LocalDiagnosticOutcome::RateLimited),
        8 => Ok(LocalDiagnosticOutcome::RetryScheduled),
        9 => Ok(LocalDiagnosticOutcome::TransportError),
        _ => Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic outcome is invalid",
        )),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDiagnosticStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("local diagnostic sequence is exhausted")]
    SequenceExhausted,
    #[error("recent local diagnostic limit must be at most 50")]
    InvalidLimit,
    #[error("local diagnostic repository is corrupt: {0}")]
    Corrupt(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_record_codec_matches_golden_bytes() {
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Outbound,
            protocol: LocalDiagnosticProtocol::DeviceSync,
            outcome: LocalDiagnosticOutcome::TimedOut,
            byte_count: 0x0102_0304_0506_0708,
        };
        let encoded = encode_record(0x1112_1314_1516_1718, observation);
        assert_eq!(
            encoded,
            [
                0, 1, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 2, 3, 6, 1, 2, 3, 4, 5, 6, 7,
                8,
            ]
        );
        let account_id = AccountId::from_bytes([7; 32]);
        assert_eq!(
            decode_record(account_id, &diagnostic_key(account_id, 9), &encoded).unwrap(),
            LocalDiagnosticRecord {
                sequence: 9,
                occurred_at_ms: 0x1112_1314_1516_1718,
                observation,
            }
        );
    }

    #[test]
    fn room_protocol_tags_are_stable() {
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::RoomLive), 10);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::RoomSync), 11);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::RoomBootstrap), 12);
        assert_eq!(
            decode_protocol(10).unwrap(),
            LocalDiagnosticProtocol::RoomLive
        );
        assert_eq!(
            decode_protocol(11).unwrap(),
            LocalDiagnosticProtocol::RoomSync
        );
        assert_eq!(
            decode_protocol(12).unwrap(),
            LocalDiagnosticProtocol::RoomBootstrap
        );
    }
}
