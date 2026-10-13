//! Inactive DM-reaction storage primitive for already archived targets only.
//! App recognition, shared pending-change admission, MD5 log/read projection and
//! audit/repair integration must land before enabling production reaction ingress.
//! Existing winners are authenticated outside the writer; a bounded exact-group
//! ciphertext CAS rejects a stale prepared plan. Presence stays only in ciphertext.
use super::{
    changes::{record_in_write, tombstone_in_write},
    codec::{CHECKSUM_BYTES, SliceReader, checksum, decode_direction, direction_code},
    model::MessageArchiveStoreError,
};
use crate::{Store, StoreError, schema};
use hub_core::{
    channel_reaction::ChannelReactionEmoji,
    codec::{CanonicalBody, decode_canonical_body},
    direct_message::DirectMessageReaction,
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    limits::ALLOWED_CLOCK_SKEW_MS,
};
use hub_crypto::local_message::{
    LocalReactionEmojiIndex, LocalReactionSealBinding, LocalReactionSealId, LocalReactionSealScope,
    local_reaction_emoji_index, open_local_reaction, seal_local_reaction,
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, LocalMessageBinding, LocalMessageDirection,
    MAX_LOCAL_MESSAGE_BYTES, MAX_SEALED_LOCAL_MESSAGE_BYTES, SealedLocalMessage,
    open_local_message_body,
};
use redb::{ReadableDatabase, ReadableTable};

const MAX_EMOJI: usize = 20;
const GROUP_BYTES: usize = 32 + 32 + 16 + 32;
const TARGET_BYTES: usize = 32 + 32 + 16;
const KEY_BYTES: usize = GROUP_BYTES + 32;
const MAX_TARGET_ROWS: usize = MAX_EMOJI * 2;
const MAX_REACTION_SEALED_BYTES: usize = <DirectMessageReaction as CanonicalBody>::MAX_BODY_BYTES
    + (MAX_SEALED_LOCAL_MESSAGE_BYTES - MAX_LOCAL_MESSAGE_BYTES);
const BINDING_SEQ: u64 = u64::MAX - 1;
const CHECKSUM_CONTEXT: &str = "hub.message-archive-reaction.v1";
pub(super) const MAX_REACTION_VALUE_BYTES: usize =
    2 + 32 + 4 + 1 + 16 + 32 + 8 + 8 + 4 + MAX_REACTION_SEALED_BYTES + CHECKSUM_BYTES;

pub(super) struct ReactionChange<'a> {
    pub account: AccountId,
    pub peer: AccountId,
    pub reactor: AccountId,
    pub delivery: DeliveryId,
    pub reacted_at_ms: u64,
    pub body: &'a DirectMessageReaction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StoredReactionBinding {
    LegacyPacket(PacketId),
    Local(LocalReactionSealId),
}

#[derive(Clone)]
pub(crate) struct PreparedReaction {
    account: AccountId,
    peer: AccountId,
    reactor: AccountId,
    target: DeliveryId,
    emoji: ChannelReactionEmoji,
    index: LocalReactionEmojiIndex,
    device: DeviceId,
    generation: u32,
    direction: LocalMessageDirection,
    delivery: DeliveryId,
    binding: StoredReactionBinding,
    reacted_at_ms: u64,
    admitted_at_ms: u64,
    present: bool,
    sealed: SealedLocalMessage,
    observed_group: Vec<(Vec<u8>, Vec<u8>)>,
    decision: ReactionOutcome,
    evicted: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReactionOutcome {
    Applied,
    Older,
    Tombstoned,
    MissingTarget,
    WrongConversation,
    AtCapacity,
    RetryPrepared,
}

pub(super) fn prepare_reaction(
    store: &Store,
    device: &DeviceKeyBundle,
    change: ReactionChange<'_>,
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedReaction, MessageArchiveStoreError> {
    change
        .body
        .validate_shape()
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let direction = if change.reactor == change.account {
        LocalMessageDirection::Outgoing
    } else if change.reactor == change.peer {
        LocalMessageDirection::Incoming
    } else {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    };
    if change.account == change.peer
        || change.account.as_bytes() == &[0; 32]
        || change.peer.as_bytes() == &[0; 32]
        || change.delivery.as_bytes() == &[0; 16]
        || change.delivery == change.body.target
        || change.reacted_at_ms == 0
        || admitted_at_ms == 0
    {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    }
    let reacted_at_ms = change
        .reacted_at_ms
        .min(admitted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS));
    let binding = LocalReactionSealBinding::for_body(
        device,
        LocalReactionSealScope {
            account: change.account,
            peer: change.peer,
            reactor: change.reactor,
            target: change.body.target,
            delivery: change.delivery,
            reacted_at_ms,
            admitted_at_ms,
        },
        change.body,
    )?;
    let sealed = seal_local_reaction(device, &binding, change.body, entropy)?;
    let mut row = PreparedReaction {
        account: change.account,
        peer: change.peer,
        reactor: change.reactor,
        target: change.body.target,
        emoji: change.body.emoji.clone(),
        index: local_reaction_emoji_index(device, &change.body.emoji)
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?,
        device: device.device_id(),
        generation: device.generation(),
        direction,
        delivery: change.delivery,
        binding: StoredReactionBinding::Local(binding.identifier()),
        reacted_at_ms,
        admitted_at_ms,
        present: change.body.present,
        sealed,
        observed_group: Vec::new(),
        decision: ReactionOutcome::Applied,
        evicted: None,
    };
    // At most twenty values are authenticated/decrypted outside the writer.
    // Apply rechecks their exact ciphertext snapshot before using this plan.
    let read = store.database().begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .map_err(StoreError::from)?;
    let prefix = group(row.account, row.peer, row.target, row.reactor);
    row.observed_group = group_rows(&table, &prefix)?;
    let own_key = key(&row);
    let mut current = None;
    let mut oldest: Option<((u64, DeliveryId, Vec<u8>), Vec<u8>)> = None;
    for (key, value) in &row.observed_group {
        let old = decode(
            device,
            row.account,
            row.peer,
            row.target,
            row.reactor,
            stored_index(key)?,
            value,
        )?;
        if key == &own_key {
            current = Some((old.reacted_at_ms, old.delivery));
        }
        if !old.present {
            let rank = (old.reacted_at_ms, old.delivery, key.clone());
            if oldest.as_ref().is_none_or(|(old, _)| rank < *old) {
                oldest = Some((rank, key.clone()));
            }
        }
    }
    if current.is_some_and(|old| (row.reacted_at_ms, row.delivery) <= old) {
        row.decision = ReactionOutcome::Older;
    } else if current.is_none() && row.observed_group.len() == MAX_EMOJI {
        if let Some((_, key)) = oldest {
            row.evicted = Some(key);
        } else {
            row.decision = ReactionOutcome::AtCapacity;
        }
    }
    Ok(row)
}

fn group(account: AccountId, peer: AccountId, target: DeliveryId, reactor: AccountId) -> Vec<u8> {
    [
        account.as_bytes().as_slice(),
        peer.as_bytes().as_slice(),
        target.as_bytes().as_slice(),
        reactor.as_bytes().as_slice(),
    ]
    .concat()
}

impl PreparedReaction {
    /// The history log subject the reaction's row is appended under.
    pub(super) fn log_subject(
        &self,
    ) -> Result<super::history::LogSubject, MessageArchiveStoreError> {
        log_subject(&key(self))
    }
}

fn key(row: &PreparedReaction) -> Vec<u8> {
    let mut key = group(row.account, row.peer, row.target, row.reactor);
    key.extend_from_slice(row.index.as_bytes());
    key
}

pub(super) fn apply_reaction_in_write(
    write: &redb::WriteTransaction,
    row: &PreparedReaction,
) -> Result<ReactionOutcome, MessageArchiveStoreError> {
    // Deletion wins before target lookup, any group scan or mutation.
    // No decrypt/encrypt operation runs under the write transaction.
    if tombstone_in_write(write, row.account, row.target)?.is_some() {
        return Ok(ReactionOutcome::Tombstoned);
    }
    if let Some(marker) =
        super::sibling_changes::copied_tombstone_in_write(write, row.account, row.target)?
    {
        return Ok(if marker.peer_account_id == row.peer {
            ReactionOutcome::Tombstoned
        } else {
            ReactionOutcome::WrongConversation
        });
    }
    let Some((message, _)) = record_in_write(write, row.account, row.target)? else {
        // No isolated pending table: edits/deletes/reactions must share 1,024 later.
        return Ok(ReactionOutcome::MissingTarget);
    };
    if message.peer_account_id != row.peer {
        return Ok(ReactionOutcome::WrongConversation);
    }
    let prefix = group(row.account, row.peer, row.target, row.reactor);
    let row_key = key(row);
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .map_err(StoreError::from)?;
    if group_rows(&table, &prefix)? != row.observed_group {
        return Ok(ReactionOutcome::RetryPrepared);
    }
    if row.decision != ReactionOutcome::Applied {
        return Ok(row.decision);
    }
    if let Some(evicted) = &row.evicted {
        table.remove(evicted.as_slice()).map_err(StoreError::from)?;
        remove_log_if_present(write, evicted)?;
    }
    table
        .insert(row_key.as_slice(), encode(row)?.as_slice())
        .map_err(StoreError::from)?;
    drop(table);
    super::history::append_log_in_write(write, log_subject(&row_key)?)?;
    Ok(ReactionOutcome::Applied)
}

fn group_rows(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    prefix: &[u8],
) -> Result<Vec<(Vec<u8>, Vec<u8>)>, MessageArchiveStoreError> {
    let mut rows = Vec::new();
    for item in table.range(prefix..).map_err(StoreError::from)? {
        let (key, value) = item.map_err(StoreError::from)?;
        if !key.value().starts_with(prefix) {
            break;
        }
        if rows.len() == MAX_EMOJI {
            return Err(MessageArchiveStoreError::Corrupt(
                "reaction group exceeds its bound",
            ));
        }
        if key.value().len() != KEY_BYTES
            || value.value().len() < 2 + CHECKSUM_BYTES
            || value.value().len() > MAX_REACTION_VALUE_BYTES
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        rows.push((key.value().to_vec(), value.value().to_vec()));
    }
    Ok(rows)
}

pub(super) fn remove_target_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let prefix = [
        account.as_bytes().as_slice(),
        peer.as_bytes().as_slice(),
        target.as_bytes().as_slice(),
    ]
    .concat();
    debug_assert_eq!(prefix.len(), TARGET_BYTES);
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .map_err(StoreError::from)?;
    let mut keys = Vec::new();
    for item in table.range(prefix.as_slice()..).map_err(StoreError::from)? {
        let (key, value) = item.map_err(StoreError::from)?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        if keys.len() == MAX_TARGET_ROWS {
            return Err(MessageArchiveStoreError::Corrupt(
                "reaction target exceeds two bounded groups",
            ));
        }
        if key.value().len() != KEY_BYTES
            || value.value().len() < 2 + CHECKSUM_BYTES
            || value.value().len() > MAX_REACTION_VALUE_BYTES
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        keys.push(key.value().to_vec());
    }
    for key in keys {
        table.remove(key.as_slice()).map_err(StoreError::from)?;
        remove_log_if_present(write, &key)?;
    }
    Ok(())
}

pub(super) fn open_reaction(
    device: &DeviceKeyBundle,
    row: &PreparedReaction,
) -> Result<DirectMessageReaction, MessageArchiveStoreError> {
    if device.device_id() != row.device || device.generation() != row.generation {
        return Err(MessageArchiveStoreError::WrongDevice);
    }
    let body = open_stored_reaction(device, row)?;
    if body.target != row.target || body.emoji != row.emoji || body.present != row.present {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(body)
}

fn open_stored_reaction(
    device: &DeviceKeyBundle,
    row: &PreparedReaction,
) -> Result<DirectMessageReaction, MessageArchiveStoreError> {
    open_wrapper(
        device,
        row.account,
        row.peer,
        row.target,
        row.reactor,
        &ReactionWrapper {
            device: row.device,
            generation: row.generation,
            direction: row.direction,
            delivery: row.delivery,
            binding: row.binding,
            reacted_at_ms: row.reacted_at_ms,
            admitted_at_ms: row.admitted_at_ms,
            sealed: row.sealed.clone(),
        },
    )
}

fn open_wrapper(
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    reactor: AccountId,
    row: &ReactionWrapper,
) -> Result<DirectMessageReaction, MessageArchiveStoreError> {
    if device.device_id() != row.device || device.generation() != row.generation {
        return Err(MessageArchiveStoreError::WrongDevice);
    }
    match row.binding {
        StoredReactionBinding::LegacyPacket(packet) => {
            let binding = LocalMessageBinding::new(
                device,
                account,
                peer,
                row.direction,
                row.delivery,
                packet,
                row.reacted_at_ms,
                row.admitted_at_ms,
                BINDING_SEQ,
            );
            let bytes = open_local_message_body(device, &binding, &row.sealed)?;
            decode_canonical_body(&bytes).map_err(|_| MessageArchiveStoreError::InvalidRecord)
        }
        StoredReactionBinding::Local(id) => {
            let binding = LocalReactionSealBinding::from_stored(
                device,
                LocalReactionSealScope {
                    account,
                    peer,
                    reactor,
                    target,
                    delivery: row.delivery,
                    reacted_at_ms: row.reacted_at_ms,
                    admitted_at_ms: row.admitted_at_ms,
                },
                id,
            )?;
            open_local_reaction(device, &binding, &row.sealed).map_err(Into::into)
        }
    }
}

fn stored_index(key: &[u8]) -> Result<&[u8; 32], MessageArchiveStoreError> {
    if key.len() != KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    key[GROUP_BYTES..]
        .try_into()
        .map_err(|_| MessageArchiveStoreError::InvalidRecord)
}

fn encode(row: &PreparedReaction) -> Result<Vec<u8>, MessageArchiveStoreError> {
    let sealed = row.sealed.encode()?;
    if sealed.len() > MAX_REACTION_SEALED_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut bytes = Vec::new();
    let (version, binding) = match row.binding {
        StoredReactionBinding::LegacyPacket(packet) => (1_u16, *packet.as_bytes()),
        StoredReactionBinding::Local(id) => (2_u16, *id.as_bytes()),
    };
    bytes.extend_from_slice(&version.to_be_bytes());
    bytes.extend_from_slice(row.device.as_bytes());
    bytes.extend_from_slice(&row.generation.to_be_bytes());
    bytes.push(direction_code(row.direction));
    bytes.extend_from_slice(row.delivery.as_bytes());
    bytes.extend_from_slice(&binding);
    bytes.extend_from_slice(&row.reacted_at_ms.to_be_bytes());
    bytes.extend_from_slice(&row.admitted_at_ms.to_be_bytes());
    bytes.extend_from_slice(&(sealed.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&sealed);
    let hash = checksum(CHECKSUM_CONTEXT, &bytes);
    bytes.extend_from_slice(hash.as_bytes());
    Ok(bytes)
}

struct ReactionWrapper {
    device: DeviceId,
    generation: u32,
    direction: LocalMessageDirection,
    delivery: DeliveryId,
    binding: StoredReactionBinding,
    reacted_at_ms: u64,
    admitted_at_ms: u64,
    sealed: SealedLocalMessage,
}

fn decode_wrapper(
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    reactor: AccountId,
    encoded: &[u8],
) -> Result<ReactionWrapper, MessageArchiveStoreError> {
    if encoded.len() < 2 + CHECKSUM_BYTES || encoded.len() > MAX_REACTION_VALUE_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    let version = reader.u16()?;
    if version != 1 && version != 2 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let device = DeviceId::from_bytes(reader.array()?);
    let generation = reader.u32()?;
    let direction = decode_direction(reader.u8()?)?;
    let delivery = DeliveryId::from_bytes(reader.array()?);
    let stored_binding: [u8; 32] = reader.array()?;
    let binding = if version == 1 {
        StoredReactionBinding::LegacyPacket(PacketId::from_bytes(stored_binding))
    } else {
        StoredReactionBinding::Local(LocalReactionSealId::from_stored_bytes(stored_binding)?)
    };
    let reacted_at_ms = reader.u64()?;
    let admitted_at_ms = reader.u64()?;
    let length = reader.u32()? as usize;
    if length > MAX_REACTION_SEALED_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let sealed = SealedLocalMessage::decode(reader.take(length)?)?;
    if reader.remaining() != 0
        || generation == 0
        || reacted_at_ms == 0
        || admitted_at_ms == 0
        || delivery == target
        || delivery.as_bytes() == &[0; 16]
        || stored_binding == [0; 32]
        || (reactor == account) != (direction == LocalMessageDirection::Outgoing)
        || (reactor != account && reactor != peer)
        || reacted_at_ms > admitted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    if device.as_bytes() == &[0; 32] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(ReactionWrapper {
        device,
        generation,
        direction,
        delivery,
        binding,
        reacted_at_ms,
        admitted_at_ms,
        sealed,
    })
}

fn decode(
    device_key: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    reactor: AccountId,
    index: &[u8; 32],
    encoded: &[u8],
) -> Result<PreparedReaction, MessageArchiveStoreError> {
    let wrapper = decode_wrapper(account, peer, target, reactor, encoded)?;
    let body = open_wrapper(device_key, account, peer, target, reactor, &wrapper)?;
    let actual_index = local_reaction_emoji_index(device_key, &body.emoji)
        .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
    if body.target != target || actual_index.as_bytes() != index {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(PreparedReaction {
        account,
        peer,
        reactor,
        target,
        emoji: body.emoji,
        index: actual_index,
        device: wrapper.device,
        generation: wrapper.generation,
        direction: wrapper.direction,
        delivery: wrapper.delivery,
        binding: wrapper.binding,
        reacted_at_ms: wrapper.reacted_at_ms,
        admitted_at_ms: wrapper.admitted_at_ms,
        present: body.present,
        sealed: wrapper.sealed,
        observed_group: Vec::new(),
        decision: ReactionOutcome::Applied,
        evicted: None,
    })
}

#[cfg(test)]
pub(super) fn read_reaction(
    device: &DeviceKeyBundle,
    read: &redb::ReadTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    reactor: AccountId,
    emoji: ChannelReactionEmoji,
) -> Result<Option<PreparedReaction>, MessageArchiveStoreError> {
    let mut key = group(account, peer, target, reactor);
    let index = local_reaction_emoji_index(device, &emoji)
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    key.extend_from_slice(index.as_bytes());
    read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .map_err(StoreError::from)?
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            decode(
                device,
                account,
                peer,
                target,
                reactor,
                index.as_bytes(),
                value.value(),
            )
        })
        .transpose()
}

#[cfg(test)]
impl PreparedReaction {
    pub(super) fn rank(&self) -> (u64, DeliveryId) {
        (self.reacted_at_ms, self.delivery)
    }
}

#[cfg(test)]
pub(super) fn max_value_bytes() -> usize {
    MAX_REACTION_VALUE_BYTES
}

pub(super) const REACTION_KEY_BYTES: usize = KEY_BYTES;
pub(super) const MAX_REACTION_GROUP: usize = MAX_EMOJI;

#[derive(Clone, Copy)]
pub(super) struct ReactionSubject {
    pub account: AccountId,
    pub peer: AccountId,
    pub target: DeliveryId,
    pub reactor: AccountId,
    pub group: [u8; GROUP_BYTES],
}

/// Structural metadata only. A locked audit cannot authenticate ciphertext or
/// the keyed emoji index; unlocked reads retain their full crypto corroboration.
pub(super) fn structural_subject(
    key: &[u8],
    value: &[u8],
) -> Result<ReactionSubject, MessageArchiveStoreError> {
    if key.len() != KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let account = AccountId::from_bytes(key[..32].try_into().unwrap());
    let peer = AccountId::from_bytes(key[32..64].try_into().unwrap());
    let target = DeliveryId::from_bytes(key[64..80].try_into().unwrap());
    let reactor = AccountId::from_bytes(key[80..112].try_into().unwrap());
    if account == peer
        || account.as_bytes() == &[0; 32]
        || peer.as_bytes() == &[0; 32]
        || target.as_bytes() == &[0; 16]
        || (reactor != account && reactor != peer)
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    decode_wrapper(account, peer, target, reactor, value)?;
    Ok(ReactionSubject {
        account,
        peer,
        target,
        reactor,
        group: key[..GROUP_BYTES].try_into().unwrap(),
    })
}

pub(super) fn subject_matches_target<R, D, T>(
    subject: ReactionSubject,
    records: &R,
    deliveries: &D,
    tombstones: &T,
) -> Result<bool, MessageArchiveStoreError>
where
    R: ReadableTable<&'static [u8], &'static [u8]>,
    D: ReadableTable<&'static [u8], &'static [u8]>,
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    use super::{
        codec::decode_record,
        keys::{decode_sequence, delivery_index_key, record_key},
    };
    let key = delivery_index_key(subject.account, subject.target);
    if tombstones
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Ok(false);
    }
    let Some(sequence) = deliveries
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|row| decode_sequence(row.value()))
        .transpose()?
    else {
        return Ok(false);
    };
    let Some(record) = records
        .get(record_key(subject.account, sequence).as_slice())
        .map_err(StoreError::from)?
    else {
        return Ok(false);
    };
    let message = decode_record(subject.account, sequence, record.value())?;
    Ok(message.delivery_id == subject.target && message.peer_account_id == subject.peer)
}

pub(super) fn audit_reactions(
    read: &redb::ReadTransaction,
) -> Result<(), MessageArchiveStoreError> {
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .map_err(StoreError::from)?;
    let records = read
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let deliveries = read
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?;
    let tombstones = read
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
        .map_err(StoreError::from)?;
    let mut current = None;
    let mut count = 0_usize;
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let subject = structural_subject(key.value(), value.value())?;
        if current != Some(subject.group) {
            current = Some(subject.group);
            count = 0;
        }
        count += 1;
        if count > MAX_EMOJI
            || !subject_matches_target(subject, &records, &deliveries, &tombstones)?
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "reaction row is not live bounded target evidence",
            ));
        }
    }
    Ok(())
}

/// Opaque pending payload. Only bounded wrapper metadata is read under the writer;
/// plaintext authentication and winner selection belong to later prepared settlement.
pub(super) struct PendingReaction {
    pub(super) account: AccountId,
    pub(super) peer: AccountId,
    pub(super) target: DeliveryId,
    pub(super) reactor: AccountId,
    pub(super) delivery: DeliveryId,
    pub(super) admitted_at_ms: u64,
    encoded: Vec<u8>,
}

impl PendingReaction {
    pub(super) fn from_prepared(row: &PreparedReaction) -> Result<Self, MessageArchiveStoreError> {
        Self::decode(
            row.account,
            row.peer,
            row.target,
            row.reactor,
            &encode(row)?,
        )
    }
    pub(super) fn decode(
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        reactor: AccountId,
        encoded: &[u8],
    ) -> Result<Self, MessageArchiveStoreError> {
        if account == peer
            || account.as_bytes() == &[0; 32]
            || peer.as_bytes() == &[0; 32]
            || target.as_bytes() == &[0; 16]
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let row = decode_wrapper(account, peer, target, reactor, encoded)?;
        Ok(Self {
            account,
            peer,
            target,
            reactor,
            delivery: row.delivery,
            admitted_at_ms: row.admitted_at_ms,
            encoded: encoded.to_vec(),
        })
    }
    pub(super) fn encoded(&self) -> &[u8] {
        &self.encoded
    }
}

/// Inactive foundation: a missing target shares the existing pending budget.
/// Production admission remains disabled until prepared settlement and MD5 log hooks land.
pub(super) fn queue_reaction_in_write(
    write: &redb::WriteTransaction,
    row: &PreparedReaction,
) -> Result<ReactionOutcome, MessageArchiveStoreError> {
    if tombstone_in_write(write, row.account, row.target)?.is_some() {
        return Ok(ReactionOutcome::Tombstoned);
    }
    if let Some(marker) =
        super::sibling_changes::copied_tombstone_in_write(write, row.account, row.target)?
    {
        return Ok(if marker.peer_account_id == row.peer {
            ReactionOutcome::Tombstoned
        } else {
            ReactionOutcome::WrongConversation
        });
    }
    if let Some((target, _)) = record_in_write(write, row.account, row.target)? {
        return Ok(if target.peer_account_id == row.peer {
            ReactionOutcome::RetryPrepared
        } else {
            ReactionOutcome::WrongConversation
        });
    }
    super::changes::insert_pending_reaction_in_write(write, PendingReaction::from_prepared(row)?)?;
    Ok(ReactionOutcome::MissingTarget)
}

#[cfg(test)]
pub(super) fn legacy_v1_test_row(
    device: &DeviceKeyBundle,
    row: &PreparedReaction,
    entropy: &mut impl EntropySource,
) -> Vec<u8> {
    let body = open_reaction(device, row).unwrap();
    let mut legacy = row.clone();
    let packet = PacketId::from_bytes([91; 32]);
    legacy.binding = StoredReactionBinding::LegacyPacket(packet);
    let binding = LocalMessageBinding::new(
        device,
        row.account,
        row.peer,
        row.direction,
        row.delivery,
        packet,
        row.reacted_at_ms,
        row.admitted_at_ms,
        BINDING_SEQ,
    );
    legacy.sealed = hub_crypto::seal_local_message_body(
        device,
        &binding,
        &hub_core::codec::encode_canonical_body(&body).unwrap(),
        entropy,
    )
    .unwrap();
    encode(&legacy).unwrap()
}

struct PreparedReactionGroup {
    prefix: Vec<u8>,
    observed: Vec<(Vec<u8>, Vec<u8>)>,
    winners: Vec<PreparedReaction>,
}

/// Opaque outside-writer plan. The exact matching pending originals and both
/// participant groups are corroborated under the writer before any settlement.
pub(super) struct PreparedPendingReactions {
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    pending: Vec<super::changes::PendingReactionSnapshot>,
    groups: Vec<PreparedReactionGroup>,
    suppression: Option<PreparedReactionSuppression>,
    author: AccountId,
    created_at_ms: u64,
    admitted_at_ms: u64,
}

pub(super) fn prepare_pending_reactions(
    store: &Store,
    device: &DeviceKeyBundle,
    message: &super::model::ArchivedMessage,
    apply_clear: bool,
) -> Result<PreparedPendingReactions, MessageArchiveStoreError> {
    let account = message.account_id;
    let peer = message.peer_account_id;
    let target = message.delivery_id;
    let author = super::changes::author_of(message);
    let created_at_ms = message.created_at_ms;
    let admitted_at_ms = message.admitted_at_ms;
    let read = store.database().begin_read().map_err(StoreError::from)?;
    let suppression = read_reaction_suppression(&read, message, apply_clear)?;
    if suppression.is_some() {
        return Ok(PreparedPendingReactions {
            account,
            peer,
            target,
            pending: Vec::new(),
            groups: Vec::new(),
            suppression,
            author,
            created_at_ms,
            admitted_at_ms,
        });
    }
    let pending = super::changes::pending_reactions_for_target(
        &read
            .open_table(schema::MESSAGE_ARCHIVE_PENDING)
            .map_err(StoreError::from)?,
        account,
        peer,
        target,
    )?;
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .map_err(StoreError::from)?;
    let mut groups = Vec::new();
    if !pending.is_empty() {
        for reactor in [account, peer] {
            let prefix = group(account, peer, target, reactor);
            let observed = group_rows(&table, &prefix)?;
            let mut winners = observed
                .iter()
                .map(|(key, value)| {
                    decode(
                        device,
                        account,
                        peer,
                        target,
                        reactor,
                        stored_index(key)?,
                        value,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut changes = Vec::new();
            for source in pending
                .iter()
                .filter(|source| source.reaction.reactor == reactor)
            {
                let wrapper =
                    decode_wrapper(account, peer, target, reactor, source.reaction.encoded())?;
                let body = open_wrapper(device, account, peer, target, reactor, &wrapper)?;
                let index = local_reaction_emoji_index(device, &body.emoji)
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
                if body.target != target {
                    return Err(MessageArchiveStoreError::InvalidRecord);
                }
                changes.push(PreparedReaction {
                    account,
                    peer,
                    reactor,
                    target,
                    emoji: body.emoji,
                    index,
                    device: wrapper.device,
                    generation: wrapper.generation,
                    direction: wrapper.direction,
                    delivery: wrapper.delivery,
                    binding: wrapper.binding,
                    reacted_at_ms: wrapper.reacted_at_ms,
                    admitted_at_ms: wrapper.admitted_at_ms,
                    present: body.present,
                    sealed: wrapper.sealed,
                    observed_group: Vec::new(),
                    decision: ReactionOutcome::Applied,
                    evicted: None,
                });
            }
            changes.sort_by_key(|row| (row.reacted_at_ms, row.delivery));
            for row in changes {
                if let Some(at) = winners.iter().position(|old| old.index == row.index) {
                    if (winners[at].reacted_at_ms, winners[at].delivery)
                        < (row.reacted_at_ms, row.delivery)
                    {
                        winners[at] = row;
                    }
                } else if winners.len() < MAX_EMOJI {
                    winners.push(row);
                } else if let Some(at) = winners
                    .iter()
                    .enumerate()
                    .filter(|(_, old)| !old.present)
                    .min_by_key(|(_, old)| (old.reacted_at_ms, old.delivery, key(old)))
                    .map(|(at, _)| at)
                {
                    winners[at] = row;
                }
            }
            groups.push(PreparedReactionGroup {
                prefix,
                observed,
                winners,
            });
        }
    }
    Ok(PreparedPendingReactions {
        account,
        peer,
        target,
        pending,
        groups,
        suppression: None,
        author,
        created_at_ms,
        admitted_at_ms,
    })
}

impl PreparedPendingReactions {
    pub(super) fn matches_record(&self, message: &super::model::ArchivedMessage) -> bool {
        self.account == message.account_id
            && self.peer == message.peer_account_id
            && self.target == message.delivery_id
            && self.author == super::changes::author_of(message)
            && self.created_at_ms == message.created_at_ms
            && self.admitted_at_ms == message.admitted_at_ms
    }
    pub(super) fn fingerprint(&self) -> Result<[u8; 32], MessageArchiveStoreError> {
        let mut hash =
            blake3::Hasher::new_derive_key("hub.message-archive-pending-reaction-plan.v1");
        for bytes in [
            self.account.as_bytes().as_slice(),
            self.peer.as_bytes().as_slice(),
            self.target.as_bytes().as_slice(),
        ] {
            hash.update(bytes);
        }
        hash.update(self.author.as_bytes());
        hash.update(&self.created_at_ms.to_be_bytes());
        hash.update(&self.admitted_at_ms.to_be_bytes());
        if let Some(proof) = &self.suppression {
            proof.update_fingerprint(&mut hash);
        }
        for row in &self.pending {
            for bytes in [&row.target_key, &row.target_value, &row.order_key] {
                hash.update(&(bytes.len() as u64).to_be_bytes());
                hash.update(bytes);
            }
        }
        for group in &self.groups {
            hash.update(&group.prefix);
            hash.update(&(group.observed.len() as u64).to_be_bytes());
            for (key, value) in &group.observed {
                hash.update(key);
                hash.update(&(value.len() as u64).to_be_bytes());
                hash.update(value);
            }
            hash.update(&(group.winners.len() as u64).to_be_bytes());
            for row in &group.winners {
                let value = encode(row)?;
                hash.update(&key(row));
                hash.update(&(value.len() as u64).to_be_bytes());
                hash.update(&value);
            }
        }
        Ok(*hash.finalize().as_bytes())
    }
    pub(super) fn validate_in_write(
        &self,
        write: &redb::WriteTransaction,
    ) -> Result<(), MessageArchiveStoreError> {
        self.validate_suppression_in_write(write)?;
        if self.suppression.is_some() {
            return Ok(());
        }
        let pending = super::changes::pending_reactions_for_target(
            &write
                .open_table(schema::MESSAGE_ARCHIVE_PENDING)
                .map_err(StoreError::from)?,
            self.account,
            self.peer,
            self.target,
        )?;
        if pending.len() != self.pending.len()
            || pending.iter().zip(&self.pending).any(|(a, b)| {
                a.target_key != b.target_key
                    || a.target_value != b.target_value
                    || a.order_key != b.order_key
            })
        {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        let table = write
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .map_err(StoreError::from)?;
        for group in &self.groups {
            if group_rows(&table, &group.prefix)? != group.observed {
                return Err(MessageArchiveStoreError::PreparedStateChanged);
            }
        }
        Ok(())
    }
    pub(super) fn apply_in_write(
        &self,
        write: &redb::WriteTransaction,
    ) -> Result<(), MessageArchiveStoreError> {
        self.validate_suppression_in_write(write)?;
        if self.suppression.is_some() {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        if tombstone_in_write(write, self.account, self.target)?.is_some() {
            return Ok(());
        }
        let Some((message, _)) = record_in_write(write, self.account, self.target)? else {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        };
        if message.peer_account_id != self.peer {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        self.validate_in_write(write)?;
        let mut table = write
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .map_err(StoreError::from)?;
        for group in &self.groups {
            for (key, _) in &group.observed {
                table.remove(key.as_slice()).map_err(StoreError::from)?;
                if !group.winners.iter().any(|row| self::key(row) == *key) {
                    remove_log_if_present(write, key)?;
                }
            }
            for row in &group.winners {
                let key = key(row);
                let value = encode(row)?;
                table
                    .insert(key.as_slice(), value.as_slice())
                    .map_err(StoreError::from)?;
                if !group
                    .observed
                    .iter()
                    .any(|(old_key, old_value)| old_key == &key && old_value == &value)
                {
                    super::history::append_log_in_write(write, log_subject(&key)?)?;
                }
            }
        }
        drop(table);
        super::changes::consume_pending_reaction_snapshots(write, &self.pending)?;
        super::pending_cleanup::enqueue_in_write(write, self.account, self.target)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedReaction {
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    reactor: AccountId,
    index: [u8; 32],
    delivery: DeliveryId,
    reacted_at_ms: u64,
    encoded: Vec<u8>,
}
impl ArchivedReaction {
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer
    }
    pub const fn target(&self) -> DeliveryId {
        self.target
    }
    pub const fn reactor(&self) -> AccountId {
        self.reactor
    }
    pub const fn delivery_id(&self) -> DeliveryId {
        self.delivery
    }
    pub const fn reacted_at_ms(&self) -> u64 {
        self.reacted_at_ms
    }
    pub fn open(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<DirectMessageReaction, MessageArchiveStoreError> {
        let row = decode(
            device,
            self.account,
            self.peer,
            self.target,
            self.reactor,
            &self.index,
            &self.encoded,
        )?;
        open_reaction(device, &row)
    }
}
pub(super) fn archived_reaction(
    key: &[u8],
    value: &[u8],
) -> Result<ArchivedReaction, MessageArchiveStoreError> {
    let subject = structural_subject(key, value)?;
    let row = decode_wrapper(
        subject.account,
        subject.peer,
        subject.target,
        subject.reactor,
        value,
    )?;
    Ok(ArchivedReaction {
        account: subject.account,
        peer: subject.peer,
        target: subject.target,
        reactor: subject.reactor,
        index: *stored_index(key)?,
        delivery: row.delivery,
        reacted_at_ms: row.reacted_at_ms,
        encoded: value.to_vec(),
    })
}
pub(super) fn log_subject(
    key: &[u8],
) -> Result<super::history::LogSubject, MessageArchiveStoreError> {
    if key.len() != KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(super::history::LogSubject::Reaction {
        account_id: AccountId::from_bytes(
            key[..32]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
        peer_account_id: AccountId::from_bytes(
            key[32..64]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
        target: DeliveryId::from_bytes(
            key[64..80]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
        reactor: AccountId::from_bytes(
            key[80..112]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
        index: *stored_index(key)?,
    })
}
pub(super) fn log_subject_key(
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    reactor: AccountId,
    index: [u8; 32],
) -> Vec<u8> {
    let mut key = group(account, peer, target, reactor);
    key.extend_from_slice(&index);
    key
}
impl super::model::MessageArchiveRepository<'_> {
    /// Same-account history admission; plaintext is re-sealed for this device.
    /// Caller supplies the already-authorized sibling and current device context.
    pub fn admit_copied_reaction(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        copied: &hub_core::dm_history::DmHistoryReaction,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<bool, MessageArchiveStoreError> {
        copied
            .validate_shape()
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        // PM-16: the peer's reaction written while this account blocked it is never applied.
        if copied.reactor == peer
            && self
                .store
                .sent_while_blocked(account, peer, copied.reacted_at_ms)?
        {
            return Ok(false);
        }
        let body = DirectMessageReaction {
            version: hub_core::wire::WireVersion::new(),
            target: copied.target,
            emoji: copied.emoji.clone(),
            present: copied.present,
            ext: copied.ext.clone(),
        };
        for attempt in 0..super::admission::MAX_COPIED_PREPARED_ATTEMPTS {
            let row = prepare_reaction(
                self.store,
                device,
                ReactionChange {
                    account,
                    peer,
                    reactor: copied.reactor,
                    delivery: copied.reaction_delivery_id,
                    reacted_at_ms: copied.reacted_at_ms,
                    body: &body,
                },
                admitted_at_ms,
                entropy,
            )?;
            let mut write = self
                .store
                .database()
                .begin_write()
                .map_err(StoreError::from)?;
            super::usage::durable_write(&mut write)?;
            let outcome = apply_reaction_in_write(&write, &row)?;
            let changed = match outcome {
                ReactionOutcome::Applied => true,
                ReactionOutcome::MissingTarget => {
                    let present = super::changes::pending_source_in_write(
                        &write,
                        account,
                        copied.target,
                        copied.reaction_delivery_id,
                    )?;
                    queue_reaction_in_write(&write, &row)?;
                    !present
                }
                ReactionOutcome::RetryPrepared
                    if attempt + 1 < super::admission::MAX_COPIED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                ReactionOutcome::RetryPrepared => {
                    return Err(MessageArchiveStoreError::PreparedStateChanged);
                }
                _ => false,
            };
            write.commit().map_err(StoreError::from)?;
            return Ok(changed);
        }
        Err(MessageArchiveStoreError::PreparedStateChanged)
    }
}

pub(super) fn remove_log_if_present(
    write: &redb::WriteTransaction,
    key: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    let subject = log_subject(key)?;
    let exists = write
        .open_table(schema::MESSAGE_ARCHIVE_LOG)
        .map_err(StoreError::from)?
        .get(super::keys::log_subject_key(&subject.encode()).as_slice())
        .map_err(StoreError::from)?
        .is_some();
    // Older inactive rows and malformed originals may have no derived log yet.
    if exists {
        super::history::remove_log_subject_in_write(write, subject)?;
    }
    Ok(())
}

enum PreparedReactionSuppression {
    Native(Vec<u8>),
    Copied(Vec<u8>),
    PendingDelete(super::changes::PendingAuthorDeleteSnapshot),
    Clear(u64),
}
impl PreparedReactionSuppression {
    fn update_fingerprint(&self, hash: &mut blake3::Hasher) {
        match self {
            Self::Native(bytes) => {
                hash.update(&[1]);
                hash.update(bytes);
            }
            Self::Copied(bytes) => {
                hash.update(&[2]);
                hash.update(bytes);
            }
            Self::PendingDelete(row) => {
                hash.update(&[3]);
                hash.update(&row.target_key);
                hash.update(&row.target_value);
                hash.update(&row.order_key);
            }
            Self::Clear(floor) => {
                hash.update(&[4]);
                hash.update(&floor.to_be_bytes());
            }
        }
    }
}
fn read_reaction_suppression(
    read: &redb::ReadTransaction,
    message: &super::model::ArchivedMessage,
    apply_clear: bool,
) -> Result<Option<PreparedReactionSuppression>, MessageArchiveStoreError> {
    let key = super::keys::delivery_index_key(message.account_id, message.delivery_id);
    let native = read
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
        .map_err(StoreError::from)?;
    if let Some(value) = native.get(key.as_slice()).map_err(StoreError::from)? {
        let proof = super::changes::decode_tombstone(value.value())?;
        if proof.peer_account_id != message.peer_account_id
            || proof.author_account_id != super::changes::author_of(message)
        {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        return Ok(Some(PreparedReactionSuppression::Native(
            value.value().to_vec(),
        )));
    }
    let copied = read
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
        .map_err(StoreError::from)?;
    if let Some(value) = copied.get(key.as_slice()).map_err(StoreError::from)? {
        let proof = super::sibling_changes::decode_copied_tombstone(value.value())?;
        if proof.peer_account_id != message.peer_account_id {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        // PM-16: a sibling's delete of a DM arriving incoming was the peer's; written while
        // this account blocked the peer, it keeps nothing out, and the write drops it
        // (`drop_blocked_copied_delete_in_write`).
        let blocked = message.direction() == LocalMessageDirection::Incoming
            && crate::account_blocks::sent_while_blocked_in(
                &read
                    .open_table(schema::ACCOUNT_BLOCK_INTERVALS)
                    .map_err(StoreError::from)?,
                message.account_id,
                message.peer_account_id,
                proof.deleted_at_ms,
            )?;
        if !blocked {
            return Ok(Some(PreparedReactionSuppression::Copied(
                value.value().to_vec(),
            )));
        }
    }
    if apply_clear {
        let table = read
            .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
            .map_err(StoreError::from)?;
        if let Some(value) = table
            .get(
                super::keys::conversation_key(message.account_id, message.peer_account_id)
                    .as_slice(),
            )
            .map_err(StoreError::from)?
        {
            let floor = value.value();
            if floor <= message.admitted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
                && message.created_at_ms <= floor
            {
                return Ok(Some(PreparedReactionSuppression::Clear(floor)));
            }
        }
    }
    let pending = read
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    Ok(super::changes::pending_author_delete_snapshot(
        &pending,
        message.account_id,
        message.peer_account_id,
        message.delivery_id,
        super::changes::author_of(message),
    )?
    .map(PreparedReactionSuppression::PendingDelete))
}
impl PreparedPendingReactions {
    pub(super) fn is_suppressed(&self) -> bool {
        self.suppression.is_some()
    }
    pub(super) fn validate_suppression_in_write(
        &self,
        write: &redb::WriteTransaction,
    ) -> Result<(), MessageArchiveStoreError> {
        let Some(proof) = &self.suppression else {
            return Ok(());
        };
        let key = super::keys::delivery_index_key(self.account, self.target);
        let current = match proof {
            PreparedReactionSuppression::Native(expected) => write
                .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
                .map_err(StoreError::from)?
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_some_and(|value| value.value() == expected.as_slice()),
            PreparedReactionSuppression::Copied(expected) => write
                .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
                .map_err(StoreError::from)?
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_some_and(|value| value.value() == expected.as_slice()),
            PreparedReactionSuppression::PendingDelete(expected) => {
                let pending = write
                    .open_table(schema::MESSAGE_ARCHIVE_PENDING)
                    .map_err(StoreError::from)?;
                if pending
                    .get(expected.target_key.as_slice())
                    .map_err(StoreError::from)?
                    .is_none_or(|value| value.value() != expected.target_value.as_slice())
                    || pending
                        .get(expected.order_key.as_slice())
                        .map_err(StoreError::from)?
                        .is_none_or(|value| value.value() != self.target.as_bytes())
                {
                    return Err(MessageArchiveStoreError::PreparedStateChanged);
                }
                super::changes::pending_author_delete_snapshot(
                    &pending,
                    self.account,
                    self.peer,
                    self.target,
                    self.author,
                )?
                .as_ref()
                    == Some(expected)
            }
            PreparedReactionSuppression::Clear(expected) => write
                .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
                .map_err(StoreError::from)?
                .get(super::keys::conversation_key(self.account, self.peer).as_slice())
                .map_err(StoreError::from)?
                .is_some_and(|value| value.value() == *expected),
        };
        if !current {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        Ok(())
    }
    pub(super) fn suppress_in_write(
        &self,
        write: &redb::WriteTransaction,
        message: &super::model::ArchivedMessage,
    ) -> Result<(), MessageArchiveStoreError> {
        self.validate_suppression_in_write(write)?;
        match self.suppression.as_ref() {
            Some(PreparedReactionSuppression::PendingDelete(proof)) => {
                if record_in_write(write, self.account, self.target)?.is_some() {
                    if super::changes::apply_delete_in_write(write, &proof.change)?
                        != super::changes::ChangeOutcome::Applied
                    {
                        return Err(MessageArchiveStoreError::PreparedStateChanged);
                    }
                } else if !super::changes::settle_pending_in_write(write, message)?.deleted {
                    return Err(MessageArchiveStoreError::PreparedStateChanged);
                }
            }
            Some(_) => super::changes::discard_pending_in_write(
                write,
                self.account,
                self.peer,
                self.target,
            )?,
            None => return Err(MessageArchiveStoreError::PreparedStateChanged),
        }
        super::pending_cleanup::enqueue_in_write(write, self.account, self.target)?;
        Ok(())
    }
}

impl super::model::MessageArchiveRepository<'_> {
    /// Sealed winners only, in two bounded participant groups. This read never
    /// decrypts another conversation and admits lengths before copying.
    pub fn reactions(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<Vec<ArchivedReaction>, MessageArchiveStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let records = read
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .map_err(StoreError::from)?;
        let deliveries = read
            .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
            .map_err(StoreError::from)?;
        let tombstones = read
            .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
            .map_err(StoreError::from)?;
        let copied = read
            .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
            .map_err(StoreError::from)?;
        let target_key = super::keys::delivery_index_key(account, target);
        let sequence = deliveries
            .get(target_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| super::keys::decode_sequence(value.value()))
            .transpose()?;
        let message = if let Some(sequence) = sequence {
            records
                .get(super::keys::record_key(account, sequence).as_slice())
                .map_err(StoreError::from)?
                .map(|value| super::codec::decode_record(account, sequence, value.value()))
                .transpose()?
        } else {
            None
        };
        if message
            .as_ref()
            .is_some_and(|message| message.delivery_id != target || message.peer_account_id != peer)
        {
            return Err(MessageArchiveStoreError::ReactionTargetUnavailable);
        }
        if let Some(value) = tombstones
            .get(target_key.as_slice())
            .map_err(StoreError::from)?
        {
            let proof = super::changes::decode_tombstone(value.value())?;
            if proof.peer_account_id != peer
                || (proof.author_account_id != account && proof.author_account_id != peer)
                || message.as_ref().is_some_and(|message| {
                    super::changes::author_of(message) != proof.author_account_id
                })
            {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            return Ok(Vec::new());
        }
        if let Some(value) = copied
            .get(target_key.as_slice())
            .map_err(StoreError::from)?
        {
            let proof = super::sibling_changes::decode_copied_tombstone(value.value())?;
            if proof.peer_account_id != peer {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            return Ok(Vec::new());
        }
        if message.is_none() {
            return Ok(Vec::new());
        }
        let table = read
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .map_err(StoreError::from)?;
        let mut result = Vec::new();
        for reactor in [account, peer] {
            for (key, value) in group_rows(&table, &group(account, peer, target, reactor))? {
                result.push(archived_reaction(&key, &value)?);
            }
        }
        Ok(result)
    }
}
pub(super) fn apply_packet_reaction_in_write(
    write: &redb::WriteTransaction,
    row: &PreparedReaction,
) -> Result<super::changes::ChangeOutcome, MessageArchiveStoreError> {
    let outcome = apply_reaction_in_write(write, row)?;
    if row.direction == LocalMessageDirection::Outgoing {
        return match outcome {
            ReactionOutcome::Applied | ReactionOutcome::Older => {
                Ok(super::changes::ChangeOutcome::Applied)
            }
            ReactionOutcome::RetryPrepared => Err(MessageArchiveStoreError::PreparedStateChanged),
            ReactionOutcome::AtCapacity => Err(MessageArchiveStoreError::ReactionAtCapacity),
            _ => Err(MessageArchiveStoreError::ReactionTargetUnavailable),
        };
    }
    match outcome {
        ReactionOutcome::Applied => Ok(super::changes::ChangeOutcome::Applied),
        ReactionOutcome::MissingTarget => {
            queue_reaction_in_write(write, row)?;
            Ok(super::changes::ChangeOutcome::Pending)
        }
        ReactionOutcome::RetryPrepared => Err(MessageArchiveStoreError::PreparedStateChanged),
        _ => Ok(super::changes::ChangeOutcome::Dropped),
    }
}
