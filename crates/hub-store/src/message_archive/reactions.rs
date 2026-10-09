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
pub(super) struct PreparedReaction {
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
    }
    table
        .insert(row_key.as_slice(), encode(row)?.as_slice())
        .map_err(StoreError::from)?;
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

pub(super) const REACTION_GROUP_BYTES: usize = GROUP_BYTES;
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
