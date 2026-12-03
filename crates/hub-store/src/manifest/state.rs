use hub_core::ids::AccountId;
use redb::ReadableTable;

use super::{ManifestStoreError, StorageClass};

const VALUE_VERSION: u16 = 1;
const VALUE_BYTES: usize = 2 + 8 + 8 + 8;

pub(super) const GLOBAL_KEY: &[u8] = b"global";
/// Bound class: live-state sanity bound on the accounts holding trusted manifests (rows of the
/// state table). Trusted manifests follow the accounts this device holds now: local accounts,
/// relationship peers (live, at most `MAX_RELATIONSHIP_ROWS` each) and cached room peers (at
/// most one per room-budget record); a peer's manifests go with its last closure.
///
/// bound: live -- manifests of accounts held now; a peer's manifests go with its last closure (A7).
pub(super) const MAX_TRUSTED_MANIFESTS_TOTAL: u64 = 1_000_000;
/// Bound class: flood bound on strangers. While the store holds this many trusted manifests in
/// all, a manifest of an account nothing holds (no local account, relationship reservation or
/// governance closure: a stranger) is not stored; the stranger's next handshake brings it again
/// once room-budget eviction released other strangers' manifests. The local account and every
/// held account are never refused by it, so a flood cannot fill the disk or cost the user's own.
///
/// bound: stranger -- manifests of accounts nothing holds; freed when room-budget eviction
/// releases their closure; held accounts never count against it.
pub(super) const MAX_STRANGER_GATE_MANIFESTS_TOTAL: u64 = 200_000;
/// bound: stranger -- manifests of accounts nothing holds; freed when room-budget eviction
/// releases their closure; held accounts never count against it.
pub(super) const MAX_STRANGER_GATE_MANIFEST_BYTES_TOTAL: u64 = 1024 * 1024 * 1024;
/// Bound class: flood bound on strangers, one stranger's share: the most earlier manifests one
/// Space account authority carries, plus its current one, each of the largest size. A member's
/// handshake stores its closure before its manifests, and a member's whole authority always
/// fits this share, so a long-lived member is never cut by it.
///
/// bound: stranger -- one stranger's share; freed with its closure.
pub(super) const MAX_STRANGER_MANIFESTS: u64 =
    hub_viewbase::MAX_ROOM_AUTHORITY_HISTORICAL_MANIFESTS as u64 + 1;
/// bound: stranger -- one stranger's share; freed with its closure.
pub(super) const MAX_STRANGER_MANIFEST_BYTES: u64 =
    MAX_STRANGER_MANIFESTS * MAX_STORED_MANIFEST_BYTES;
/// The largest stored trusted manifest row: its value header and the largest legal manifest
/// encoding (32 active devices and the full extension region).
///
/// bound: object -- the size of one item; nothing accumulates.
pub(super) const MAX_STORED_MANIFEST_BYTES: u64 =
    (super::VALUE_HEADER_BYTES + hub_core::manifest::MANIFEST_MAX_ENCODING_BYTES) as u64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct UsageState {
    pub(super) revision: u64,
    pub(super) records: u64,
    pub(super) stored_bytes: u64,
}

impl UsageState {
    pub(super) fn inserted(
        self,
        revision: u64,
        inserted_bytes: usize,
        global: bool,
        held: bool,
    ) -> Result<Self, ManifestStoreError> {
        #[cfg(test)]
        crate::peer_governance::record_prepared_writer_manifest_quota();
        let (record_limit, byte_limit) = match (global, held) {
            (true, true) => (u64::MAX, u64::MAX),
            (true, false) => (
                MAX_STRANGER_GATE_MANIFESTS_TOTAL,
                MAX_STRANGER_GATE_MANIFEST_BYTES_TOTAL,
            ),
            (false, true) => (
                StorageClass::Trusted.record_limit() as u64,
                StorageClass::Trusted.byte_limit() as u64,
            ),
            (false, false) => (MAX_STRANGER_MANIFESTS, MAX_STRANGER_MANIFEST_BYTES),
        };
        let records = self
            .records
            .checked_add(1)
            .filter(|records| *records <= record_limit)
            .ok_or(ManifestStoreError::ManifestQuotaExceeded)?;
        let stored_bytes = self
            .stored_bytes
            .checked_add(
                u64::try_from(inserted_bytes)
                    .map_err(|_| ManifestStoreError::ManifestByteQuotaExceeded)?,
            )
            .filter(|bytes| *bytes <= byte_limit)
            .ok_or(ManifestStoreError::ManifestByteQuotaExceeded)?;
        Ok(Self {
            revision,
            records,
            stored_bytes,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RawGuard {
    pub(super) key: Vec<u8>,
    pub(super) expected: Option<Vec<u8>>,
    pub(super) proposed: Option<Vec<u8>>,
}

pub(super) fn read_guard<T>(
    table: &T,
    key: &[u8],
) -> Result<(RawGuard, UsageState), ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let expected = table.get(key)?;
    if expected
        .as_ref()
        .is_some_and(|value| value.value().len() != VALUE_BYTES)
    {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state has invalid size",
        ));
    }
    let expected = expected.map(|value| value.value().to_vec());
    let state = expected
        .as_deref()
        .map(decode)
        .transpose()?
        .unwrap_or_default();
    Ok((
        RawGuard {
            key: key.to_vec(),
            expected: expected.clone(),
            proposed: expected,
        },
        state,
    ))
}

pub(super) fn validate_table_shape<T>(table: &T) -> Result<(), ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    if table.len()? > MAX_TRUSTED_MANIFESTS_TOTAL + 1 {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state row quota exceeded",
        ));
    }
    Ok(())
}

pub(super) fn encode(value: UsageState) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(VALUE_BYTES);
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&value.revision.to_be_bytes());
    bytes.extend_from_slice(&value.records.to_be_bytes());
    bytes.extend_from_slice(&value.stored_bytes.to_be_bytes());
    bytes
}

pub(super) fn decode(bytes: &[u8]) -> Result<UsageState, ManifestStoreError> {
    if bytes.len() != VALUE_BYTES
        || u16::from_be_bytes(
            bytes[..2]
                .try_into()
                .map_err(|_| ManifestStoreError::Corrupt("manifest state is truncated"))?,
        ) != VALUE_VERSION
    {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state is invalid",
        ));
    }
    let revision = read_u64(bytes, 2)?;
    let records = read_u64(bytes, 10)?;
    let stored_bytes = read_u64(bytes, 18)?;
    if revision == 0 || records == 0 || stored_bytes == 0 {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state is empty",
        ));
    }
    Ok(UsageState {
        revision,
        records,
        stored_bytes,
    })
}

pub(super) fn account_key(account_id: AccountId) -> Vec<u8> {
    account_id.as_bytes().to_vec()
}

fn read_u64(bytes: &[u8], start: usize) -> Result<u64, ManifestStoreError> {
    Ok(u64::from_be_bytes(
        bytes
            .get(start..start + 8)
            .ok_or(ManifestStoreError::Corrupt("manifest state is truncated"))?
            .try_into()
            .map_err(|_| ManifestStoreError::Corrupt("manifest state is truncated"))?,
    ))
}
