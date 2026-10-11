//! This device's decrypt worker (ADR 0055 plan slice S46f; the S46 design's
//! sections 3.3 and 3.7): what the device derives from the content it
//! decrypts -- which reactions count, and which attachments each message's
//! current revision references -- kept in per-device tables beside the
//! content index, so a page reads a message's chips, a toggle its deciding
//! reaction and an attachment permit its references by prefix, never by
//! decrypting the channel.
//!
//! # The queue
//!
//! Content whose derived rows need its plaintext is queued in
//! `room_scoped_decrypt_queue` when it comes to count on its message: a
//! reaction once it takes effect on a message this device shows undeleted,
//! and a message's current revision -- its create, or its winning edit --
//! once the message shows undeleted. The content index queues it
//! (`super::index`) in the transaction that makes it count: an admission's,
//! an authored commit's or a fallout's that flips its standing. A reader
//! whose history of the channel starts at an anchor (`FROM_GRANT`) never
//! queues content created before it, and a revision whose ciphertext is too
//! short to name an attachment is never queued at all
//! ([`may_reference_attachments`], PERF1): it derives no references, which
//! its message holds already, so a plain text message costs its admission
//! no queue row and the worker no transaction.
//!
//! # Edits
//!
//! An edit changes a message's text only: the attachments and the reply a
//! message shows are its create's, whatever an edit's own body carries --
//! nothing, in an edit authored before edits carried them on. So the worker
//! deriving an edit opens the create's object too and files the create's
//! references ([`projection::shown_revision`]); while the create does not
//! open, the edit's own stand in. For the PERF1 test an edit counts the
//! create's length, and a create whose object comes only after its message
//! was edited is derived again through the edit.
//!
//! # Mentions
//!
//! P2.1 (ADR 0057 D10): a message revision of another account is queued
//! whatever its length, and the worker that opens it notes once whether it
//! mentions the local account -- names it as `@` and its display name, or
//! answers one of its messages -- in `room_scoped_mentions`, under the
//! create's timeline position ([`set_mention`]); the row leaves with the
//! revision's other derived rows. Unread mention counts read those rows
//! (`super::ScopedRoomUseCases::unread_mentions`), never decrypting.
//!
//! Content that stops counting -- its standing flipped by fallout, its
//! message deleted or no longer shown, an edit no longer the winning one --
//! leaves every derived table in that same transaction ([`forget_reaction`],
//! [`forget_message`], [`forget_references`]); what it left queued is
//! dropped when the worker reaches it, since the worker judges every item
//! again against the index before deriving it.
//!
//! # Keys
//!
//! An item whose epoch key this device cannot open waits under (room,
//! epoch): the worker moves it from the queued rows to the waiting ones and
//! nothing reads it again until a key grant of that epoch comes to count
//! (ADR 0055 plan slice S46a): a writer-lane `KEYS_SEALED` stored with
//! effect or coming to have it, or the arrival of the incarnation a stored
//! seal's grant goes to (`super::index`'s "Sealed keys"). That event releases
//! the epoch with one marker row ([`release`]), whatever waits under it; the
//! worker then opens the key once and derives what waited. Nothing polls.
//! Which grant opens the key is
//! `super::ScopedRoomUseCases::resolve_channel_epoch_key`'s: of the grants
//! sealed to this device that count, in operation-id order, the first whose
//! key matches the epoch announcement's commitment.
//!
//! # Where the worker runs
//!
//! The worker needs this device's key material, which an admission -- run
//! from a sync session, gossip or the mailbox intake -- does not hold. The
//! session runtime, which holds the device, runs one worker task per room
//! ([`ScopedDecryptWorkers`]): it drains the room's queue at its start and
//! again after every commit that may have queued something -- a live
//! admission or authored commit, or a channel invalidation such as the one
//! late objects publish -- one transaction of at most [`DERIVE_CHUNK_ITEMS`]
//! items at a time ([`ScopedRoomUseCases::run_decrypt_chunk`]), each under
//! the room lock after the index's own fallout and on a blocking thread,
//! and publishes an invalidation of each channel a chunk derived something
//! in. A chunk's commit does not wait for the disk, as a relayed admission's
//! does not (PERF1, [`hub_store::Store::commit_room_scoped_index_deferred`]):
//! a crash that loses it brings back the queue rows it removed, and a flush
//! never holds the room lock against the next push. A backlog -- a cold pull
//! of a busy channel -- never makes one commit
//! unbounded, and an admission waits for one chunk at most. A read or a
//! toggle of reactions, and an attachment liveness check made with a
//! device, runs at most one chunk itself before it reads, so it returns
//! promptly however large the backlog is, and shows what the worker has
//! derived so far.
//!
//! # Reactions (owner decisions 73 to 75)
//!
//! The semantics stay those of plan slice S42c (`super::reactions`): each
//! (reacting account, emoji) pair's reaction with the greatest
//! `(created_at_ms, operation_id)` among those this device decrypted decides
//! whether that account's reaction with that emoji counts. The cache keeps
//! every decrypted reaction, the winners each pair's deciding one, and the
//! chips each emoji's count and its first counted reaction, maintained as
//! winners change: a chip's first reaction is looked for again among the
//! winners only when its own reaction stops counting.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::{Arc, Mutex, PoisonError, TryLockError, Weak},
    time::Duration,
};

use hub_core::{
    channel_epoch_key_grant::{
        ChannelEpochKeyGrant, CompactKeyGrantDevice, CompactKeyGrantGroup, KeyGrantor,
    },
    channel_message_payload::ChannelMessageBody,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::{ChannelObjectPublication, decode_scoped_channel_publication},
    channel_reaction::{ChannelReactionPayload, validate_reaction_emoji},
    codec::{decode_canonical_body, encode_canonical_body},
    content::{CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES},
    ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, derive_channel_epoch_key_commitment};
use hub_room::{GovernanceState, ScopedChannelKeyEpoch};
use hub_store::{
    ATTACHMENT_REFS_KEY_BYTES, DECRYPT_QUEUE_KEY_BYTES, EMOJI_HASH_BYTES, REACTION_CACHE_KEY_BYTES,
    REACTION_CHIPS_KEY_BYTES, REACTION_WINNERS_KEY_BYTES, RoomScopedIndexTable as Table, Store,
    attachment_refs_key, decrypt_queue_key, mentions_key, message_payload_refs_key,
    reaction_cache_key, reaction_chips_key, reaction_winners_key,
};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use tokio::{
    sync::broadcast::error::{RecvError, TryRecvError},
    task::{AbortHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

use super::{
    ScopedReactionSummary, ScopedRoomError, ScopedRoomUseCases,
    index::{self, IndexBatch, Rows},
    member_profiles, projection,
};
use crate::{HubApp, MAX_STATE_INVALIDATION_SCOPES, StateInvalidation, StateInvalidationScope};

#[cfg(test)]
type DerivedRowSnapshot = BTreeMap<(Table, Vec<u8>), Vec<u8>>;

/// The most queued items one worker transaction derives: each writes a
/// handful of rows, a reaction's chip at most one scan of its emoji's
/// winners on the message.
const DERIVE_CHUNK_ITEMS: usize = 256;

/// How long a room's worker lets admissions settle before it derives: it
/// runs once none came for this long, so a burst of live traffic costs one
/// chunk, not one per admission. A chunk per admission doubled every
/// device's write transactions and held the room lock against the next
/// push, which slowed live delivery until anti-entropy overtook gossip.
const DERIVE_QUIET: Duration = Duration::from_millis(250);

/// The longest a room's worker defers deriving after the first wake it
/// waits on, so a room that never falls quiet is still derived about once a
/// second.
const DERIVE_MAX_DELAY: Duration = Duration::from_secs(1);

/// How long a room's worker that found the room lock taken -- an admission
/// or a read running -- waits before it tries again.
const DERIVE_BUSY_RETRY: Duration = Duration::from_millis(50);

/// A queue row's state, the byte after its room in its key.
const QUEUED: u8 = 0;
const AWAITING_KEY: u8 = 1;
/// An epoch a counting key grant released: the marker row, keyed by the
/// all-zero operation.
const RELEASED: u8 = 2;

const ZERO_ID: [u8; 32] = [0; 32];
const MAX_ID: [u8; 32] = [u8::MAX; 32];

/// The fewest bytes a message payload naming an attachment encodes to
/// (`hub_core::channel_message_payload`, in Postcard): its version, its
/// absent text and its list's length, a byte each, and one reference -- its
/// version (1), three 32-byte ids (96), and two sizes, a file name and a
/// media type of at least one byte each (4). 3 + 1 + 96 + 4 = 104.
pub(super) const MIN_REFERENCING_PAYLOAD_BYTES: u64 = 104;

fn corrupt() -> ScopedRoomError {
    hub_store::StoreError::Corrupt("room scoped derived row").into()
}

/// Whether the message revision `operation` -- a create or an edit -- may
/// reference an attachment, read off its clear publication alone (PERF1): a
/// payload shorter than [`MIN_REFERENCING_PAYLOAD_BYTES`] names none, so
/// deriving it would file no references, which is what its message holds
/// already, and the worker is not handed it. The committed ciphertext's
/// length bounds the payload's: the container's prefix, at least one AEAD
/// tag and the identity prefix come off it, and a ciphertext of any other
/// length never opens. A publication that does not decode may.
pub(super) fn may_reference_attachments(operation: &SignedRoomScopedOperation) -> bool {
    let body = operation.unsigned.id_body.operation_body.as_slice();
    let Ok(publication) = decode_canonical_body::<ChannelObjectPublication>(body) else {
        return true;
    };
    let commitment = &publication.commitment;
    let Ok(identity) = encode_canonical_body(&commitment.identity) else {
        return true;
    };
    let overhead = CONTENT_CONTAINER_PREFIX_BYTES + CONTENT_AEAD_TAG_BYTES + identity.len();
    let payload = commitment
        .binding
        .ciphertext_bytes
        .saturating_sub(u64::try_from(overhead).unwrap_or(u64::MAX));
    payload >= MIN_REFERENCING_PAYLOAD_BYTES
}

/// What one queued item derives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DerivedKind {
    /// A reaction: the cache, its pair's winner and its emoji's chip.
    Reaction,
    /// A message's current revision: its attachment references.
    Revision,
}

/// One queued item as the content index judges it now (`super::index`'s
/// `IndexBatch::derivable`): still counting on its message, with what the
/// worker needs to open and file it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DeriveItem {
    pub(super) kind: DerivedKind,
    pub(super) channel_id: RoomChannelId,
    pub(super) topic: RoomScopeId,
    /// The writer lane holding the operation.
    pub(super) lane_scope: RoomScopeId,
    pub(super) epoch: ChannelKeyEpochId,
    /// The create reacted to, or whose revision the operation is.
    pub(super) target: RoomOperationId,
    /// The writer lane holding `target`, and the epoch its object binds: a
    /// revision that is an edit takes its attachments and reply from it.
    pub(super) target_lane_scope: RoomScopeId,
    pub(super) target_epoch: Option<ChannelKeyEpochId>,
    pub(super) account_id: AccountId,
    pub(super) created_at_ms: u64,
}

/// The key range of every fixed-width key of `len` bytes starting with
/// `prefix`.
fn prefix_range(prefix: &[u8], len: usize) -> (Vec<u8>, Vec<u8>) {
    let mut start = prefix.to_vec();
    start.resize(len, 0);
    let mut end = prefix.to_vec();
    end.resize(len, u8::MAX);
    (start, end)
}

fn id_at(bytes: &[u8], at: usize) -> Result<[u8; 32], ScopedRoomError> {
    bytes
        .get(at..at + 32)
        .and_then(|id| id.try_into().ok())
        .ok_or_else(corrupt)
}

/// The key an emoji is filed under in the reaction tables.
fn emoji_hash(emoji: &str) -> [u8; EMOJI_HASH_BYTES] {
    let derived = blake3::derive_key("hub.room-scoped-reaction-emoji.v1", emoji.as_bytes());
    let mut hash = [0_u8; EMOJI_HASH_BYTES];
    hash.copy_from_slice(&derived[..EMOJI_HASH_BYTES]);
    hash
}

fn emoji_of(bytes: &[u8]) -> Result<String, ScopedRoomError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| corrupt())
}

// ---------------------------------------------------------------------------
// Row encodings. Integers big-endian; an emoji's UTF-8 bytes end its value.
// ---------------------------------------------------------------------------

/// Where a reaction sorts among its account's reactions with its emoji to
/// its message (ADR 0055 owner decision 74).
type Position = (u64, RoomOperationId);

/// One (account, emoji) pair's deciding reaction to one message
/// (`room_scoped_reaction_winners`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Winner {
    pub(super) created_at_ms: u64,
    pub(super) operation_id: RoomOperationId,
    pub(super) present: bool,
}

impl Winner {
    const fn position(&self) -> Position {
        (self.created_at_ms, self.operation_id)
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(41);
        out.extend_from_slice(&self.created_at_ms.to_be_bytes());
        out.extend_from_slice(self.operation_id.as_bytes());
        out.push(u8::from(self.present));
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        if bytes.len() != 41 {
            return Err(corrupt());
        }
        let created_at_ms = u64::from_be_bytes(bytes[..8].try_into().map_err(|_| corrupt())?);
        Ok(Self {
            created_at_ms,
            operation_id: RoomOperationId::from_bytes(id_at(bytes, 8)?),
            present: match bytes[40] {
                0 => false,
                1 => true,
                _ => return Err(corrupt()),
            },
        })
    }
}

/// One emoji's chip on one message (`room_scoped_reaction_chips`): how many
/// accounts' deciding reactions present it and the earliest of them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Chip {
    count: u32,
    first: Position,
    emoji: String,
}

impl Chip {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(44 + self.emoji.len());
        out.extend_from_slice(&self.count.to_be_bytes());
        out.extend_from_slice(&self.first.0.to_be_bytes());
        out.extend_from_slice(self.first.1.as_bytes());
        out.extend_from_slice(self.emoji.as_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        if bytes.len() <= 44 {
            return Err(corrupt());
        }
        let count = u32::from_be_bytes(bytes[..4].try_into().map_err(|_| corrupt())?);
        let first_at = u64::from_be_bytes(bytes[4..12].try_into().map_err(|_| corrupt())?);
        Ok(Self {
            count,
            first: (first_at, RoomOperationId::from_bytes(id_at(bytes, 12)?)),
            emoji: emoji_of(&bytes[44..])?,
        })
    }
}

/// A cached reaction's value (`room_scoped_reaction_cache`): its present
/// flag and emoji.
fn encode_cached(present: bool, emoji: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + emoji.len());
    out.push(u8::from(present));
    out.extend_from_slice(emoji.as_bytes());
    out
}

fn decode_cached(bytes: &[u8]) -> Result<(bool, String), ScopedRoomError> {
    let (flag, emoji) = bytes.split_first().ok_or_else(corrupt)?;
    let present = match flag {
        0 => false,
        1 => true,
        _ => return Err(corrupt()),
    };
    Ok((present, emoji_of(emoji)?))
}

/// The winner a cached reaction's key and value make.
fn cached_winner(key: &[u8], value: &[u8]) -> Result<Winner, ScopedRoomError> {
    let created_at_ms = key
        .get(112..120)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_be_bytes)
        .ok_or_else(corrupt)?;
    Ok(Winner {
        created_at_ms,
        operation_id: RoomOperationId::from_bytes(id_at(key, 120)?),
        present: decode_cached(value)?.0,
    })
}

fn encode_origins(origins: &BTreeSet<RoomOperationId>) -> Vec<u8> {
    origins
        .iter()
        .flat_map(|origin| *origin.as_bytes())
        .collect()
}

fn decode_origins(bytes: &[u8]) -> Result<BTreeSet<RoomOperationId>, ScopedRoomError> {
    if !bytes.len().is_multiple_of(32) {
        return Err(corrupt());
    }
    bytes
        .chunks_exact(32)
        .map(|origin| id_at(origin, 0).map(RoomOperationId::from_bytes))
        .collect()
}

/// The epoch and operation a queue row's key names.
fn queue_entry(key: &[u8]) -> Result<(ChannelKeyEpochId, RoomOperationId), ScopedRoomError> {
    if key.len() != DECRYPT_QUEUE_KEY_BYTES {
        return Err(corrupt());
    }
    Ok((
        ChannelKeyEpochId::from_bytes(id_at(key, 33)?),
        RoomOperationId::from_bytes(id_at(key, 65)?),
    ))
}

/// Every queue row of `room_id` in `state` under `epoch`, or under any
/// epoch for `None`.
fn queue_range(
    room_id: RoomId,
    state: u8,
    epoch: Option<ChannelKeyEpochId>,
) -> ([u8; DECRYPT_QUEUE_KEY_BYTES], [u8; DECRYPT_QUEUE_KEY_BYTES]) {
    let (low, high) = epoch.map_or(
        (
            ChannelKeyEpochId::from_bytes(ZERO_ID),
            ChannelKeyEpochId::from_bytes(MAX_ID),
        ),
        |epoch| (epoch, epoch),
    );
    (
        decrypt_queue_key(room_id, state, low, RoomOperationId::from_bytes(ZERO_ID)),
        decrypt_queue_key(room_id, state, high, RoomOperationId::from_bytes(MAX_ID)),
    )
}

// ---------------------------------------------------------------------------
// What the content index writes, in the transaction that changes it.
// ---------------------------------------------------------------------------

/// Queues `operation_id`, content bound to `epoch` that came to count on its
/// message, for this device's worker; left as it is while it already waits
/// for that epoch's key.
pub(super) fn queue(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    epoch: ChannelKeyEpochId,
    operation_id: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    let waiting = decrypt_queue_key(room_id, AWAITING_KEY, epoch, operation_id);
    let queued = decrypt_queue_key(room_id, QUEUED, epoch, operation_id);
    if rows.get(Table::DecryptQueue, &waiting)?.is_none()
        && rows.get(Table::DecryptQueue, &queued)?.is_none()
    {
        rows.put(Table::DecryptQueue, &queued, Vec::new());
    }
    Ok(())
}

/// Releases `epoch`, a key grant of which came to count (ADR 0055 plan
/// slice S46a, `super::index`'s "Sealed keys"), while content waits for its
/// key: one marker row, which the worker reads next.
pub(super) fn release(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    epoch: ChannelKeyEpochId,
) -> Result<(), ScopedRoomError> {
    let (start, end) = queue_range(room_id, AWAITING_KEY, Some(epoch));
    if !rows.range(Table::DecryptQueue, &start, &end, 1)?.is_empty() {
        let marker = decrypt_queue_key(
            room_id,
            RELEASED,
            epoch,
            RoomOperationId::from_bytes(ZERO_ID),
        );
        rows.put(Table::DecryptQueue, &marker, Vec::new());
    }
    Ok(())
}

/// The reaction `operation_id` of `account_id` to `target` no longer
/// counts: it leaves the cache and, were it its pair's winner, the next
/// cached reaction of the pair decides in its place.
pub(super) fn forget_reaction(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    account_id: AccountId,
    operation_id: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(target.as_bytes());
    prefix.extend_from_slice(account_id.as_bytes());
    let (start, end) = prefix_range(&prefix, REACTION_CACHE_KEY_BYTES);
    let cached = rows.range(Table::ReactionCache, &start, &end, usize::MAX)?;
    let Some((key, value)) = cached
        .into_iter()
        .find(|(key, _)| key.get(120..) == Some(operation_id.as_bytes().as_slice()))
    else {
        return Ok(());
    };
    let hash: [u8; EMOJI_HASH_BYTES] = key
        .get(96..112)
        .and_then(|hash| hash.try_into().ok())
        .ok_or_else(corrupt)?;
    let (_, emoji) = decode_cached(&value)?;
    rows.delete(Table::ReactionCache, &key);
    let winner_key = reaction_winners_key(topic, target, hash, account_id);
    let current = rows
        .get(Table::ReactionWinners, &winner_key)?
        .map(|raw| Winner::decode(&raw))
        .transpose()?;
    if current.is_none_or(|winner| winner.operation_id != operation_id) {
        return Ok(());
    }
    prefix.extend_from_slice(&hash);
    let (start, end) = prefix_range(&prefix, REACTION_CACHE_KEY_BYTES);
    let next = match rows
        .range(Table::ReactionCache, &start, &end, usize::MAX)?
        .last()
    {
        Some((key, value)) => Some(cached_winner(key, value)?),
        None => None,
    };
    set_winner(rows, topic, target, hash, account_id, &emoji, next)
}

/// The message `target`, created at `created_at_ms`, no longer shows
/// undeleted: every row derived from it -- its reactions, winners, chips,
/// attachment references and mention -- leaves.
pub(super) fn forget_message(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    created_at_ms: u64,
) -> Result<(), ScopedRoomError> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(target.as_bytes());
    for (table, len) in [
        (Table::ReactionCache, REACTION_CACHE_KEY_BYTES),
        (Table::ReactionWinners, REACTION_WINNERS_KEY_BYTES),
        (Table::ReactionChips, REACTION_CHIPS_KEY_BYTES),
    ] {
        let (start, end) = prefix_range(&prefix, len);
        for (key, _) in rows.range(table, &start, &end, usize::MAX)? {
            rows.delete(table, &key);
        }
    }
    forget_references(rows, topic, target, created_at_ms)
}

/// The revision `target`'s references and mention were derived from is no
/// longer its current one: they leave until its current one is derived.
pub(super) fn forget_references(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    created_at_ms: u64,
) -> Result<(), ScopedRoomError> {
    set_mention(rows, topic, target, created_at_ms, false)?;
    set_references(rows, topic, target, &BTreeSet::new())
}

/// Notes whether `target`, created at `created_at_ms`, mentions the local
/// account (see the module doc's "Mentions").
fn set_mention(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    created_at_ms: u64,
    mentions: bool,
) -> Result<(), ScopedRoomError> {
    let key = mentions_key(topic, created_at_ms, target);
    let held = rows.get(Table::Mentions, &key)?.is_some();
    if mentions && !held {
        rows.put(Table::Mentions, &key, Vec::new());
    } else if !mentions && held {
        rows.delete(Table::Mentions, &key);
    }
    Ok(())
}

/// Whether any content of `room_id` waits for the worker -- queued, or for
/// its epoch's key: what it finds is not all found yet.
pub(super) fn waits(store: &Store, room_id: RoomId) -> Result<bool, ScopedRoomError> {
    for state in [QUEUED, AWAITING_KEY] {
        let (start, end) = queue_range(room_id, state, None);
        if !store
            .room_scoped_index_range(Table::DecryptQueue, &start, &end, 1)?
            .is_empty()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Folds `value` for a mention match: without accents, lowercase, the
/// dotless i as i, single spaces.
fn fold_mention(value: &str) -> String {
    let letters: String = value
        .nfd()
        .filter(|point| !is_combining_mark(*point))
        .flat_map(|point| if point == '\u{131}' { 'i' } else { point }.to_lowercase())
        .collect();
    letters.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether `text` names `name` as a mention: `@` and the whole name, not
/// inside a word or an address.
fn mentions_name(text: &str, name: &str) -> bool {
    let target = fold_mention(name);
    if target.encode_utf16().count() < 2 {
        return false;
    }
    let haystack = fold_mention(text);
    let needle = format!("@{target}");
    haystack.match_indices(&needle).any(|(at, _)| {
        let word = |point: char| point.is_alphanumeric() || point == '_';
        let before = haystack[..at].chars().next_back();
        let after = haystack[at + needle.len()..].chars().next();
        !before.is_some_and(|point| word(point) || point == '.') && !after.is_some_and(word)
    })
}

/// Makes `origins` the attachments `target`'s current revision references.
fn set_references(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    origins: &BTreeSet<RoomOperationId>,
) -> Result<(), ScopedRoomError> {
    let key = message_payload_refs_key(target);
    let old = match rows.get(Table::MessagePayloadRefs, &key)? {
        Some(raw) => decode_origins(&raw)?,
        None => BTreeSet::new(),
    };
    if &old == origins {
        return Ok(());
    }
    for origin in old.difference(origins) {
        rows.delete(
            Table::AttachmentRefs,
            &attachment_refs_key(topic, *origin, target),
        );
    }
    for origin in origins.difference(&old) {
        rows.put(
            Table::AttachmentRefs,
            &attachment_refs_key(topic, *origin, target),
            Vec::new(),
        );
    }
    if origins.is_empty() {
        rows.delete(Table::MessagePayloadRefs, &key);
    } else {
        rows.put(Table::MessagePayloadRefs, &key, encode_origins(origins));
    }
    Ok(())
}

/// Files one decrypted reaction: cached, and deciding for its pair when it
/// sorts after the pair's winner.
#[allow(clippy::too_many_arguments)]
fn record_reaction(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    account_id: AccountId,
    emoji: &str,
    present: bool,
    created_at_ms: u64,
    operation_id: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    let hash = emoji_hash(emoji);
    rows.put(
        Table::ReactionCache,
        &reaction_cache_key(topic, target, account_id, hash, created_at_ms, operation_id),
        encode_cached(present, emoji),
    );
    let reaction = Winner {
        created_at_ms,
        operation_id,
        present,
    };
    let current = rows
        .get(
            Table::ReactionWinners,
            &reaction_winners_key(topic, target, hash, account_id),
        )?
        .map(|raw| Winner::decode(&raw))
        .transpose()?;
    if current.is_none_or(|winner| reaction.position() > winner.position()) {
        set_winner(rows, topic, target, hash, account_id, emoji, Some(reaction))?;
    }
    Ok(())
}

/// Makes `winner` the deciding reaction of `account_id` with `emoji` (its
/// `hash`) to `target`, and moves the emoji's chip with it: its count by
/// whether the old and new winners present it, and its first reaction by
/// the new one, or -- when the old one was the first -- the earliest
/// presenting winner left.
fn set_winner(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    hash: [u8; EMOJI_HASH_BYTES],
    account_id: AccountId,
    emoji: &str,
    winner: Option<Winner>,
) -> Result<(), ScopedRoomError> {
    let key = reaction_winners_key(topic, target, hash, account_id);
    let old = rows
        .get(Table::ReactionWinners, &key)?
        .map(|raw| Winner::decode(&raw))
        .transpose()?;
    if old == winner {
        return Ok(());
    }
    match winner {
        Some(winner) => rows.put(Table::ReactionWinners, &key, winner.encode()),
        None => rows.delete(Table::ReactionWinners, &key),
    }
    let before = old.filter(|old| old.present).map(|old| old.position());
    let after = winner
        .filter(|winner| winner.present)
        .map(|winner| winner.position());
    if before == after {
        return Ok(());
    }
    let chip_key = reaction_chips_key(topic, target, hash);
    let chip = rows
        .get(Table::ReactionChips, &chip_key)?
        .map(|raw| Chip::decode(&raw))
        .transpose()?;
    let count = chip
        .as_ref()
        .map_or(0, |chip| chip.count)
        .saturating_sub(u32::from(before.is_some()))
        .saturating_add(u32::from(after.is_some()));
    if count == 0 {
        if chip.is_some() {
            rows.delete(Table::ReactionChips, &chip_key);
        }
        return Ok(());
    }
    let first = match (&chip, before, after) {
        (Some(chip), Some(before), _) if chip.first == before => {
            earliest_presenting(rows, topic, target, hash)?.ok_or_else(corrupt)?
        }
        (Some(chip), _, Some(after)) => chip.first.min(after),
        (Some(chip), _, None) => chip.first,
        (None, _, Some(after)) => after,
        (None, _, None) => return Err(corrupt()),
    };
    let emoji = chip.map_or_else(|| emoji.to_owned(), |chip| chip.emoji);
    rows.put(
        Table::ReactionChips,
        &chip_key,
        Chip {
            count,
            first,
            emoji,
        }
        .encode(),
    );
    Ok(())
}

/// The earliest position among the winners presenting the emoji `hash` on
/// `target`.
fn earliest_presenting(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    hash: [u8; EMOJI_HASH_BYTES],
) -> Result<Option<Position>, ScopedRoomError> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(target.as_bytes());
    prefix.extend_from_slice(&hash);
    let (start, end) = prefix_range(&prefix, REACTION_WINNERS_KEY_BYTES);
    let mut earliest: Option<Position> = None;
    for (_, value) in rows.range(Table::ReactionWinners, &start, &end, usize::MAX)? {
        let winner = Winner::decode(&value)?;
        if winner.present {
            earliest = Some(earliest.map_or(winner.position(), |e| e.min(winner.position())));
        }
    }
    Ok(earliest)
}

// ---------------------------------------------------------------------------
// Reads.
// ---------------------------------------------------------------------------

/// The chips `target` shows `account_id` (ADR 0055 owner decision 74): each
/// emoji some account's deciding reaction presents, with how many do and
/// whether `account_id`'s does, in the order each emoji was first presented,
/// at most `limit`.
pub(super) fn chips(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    account_id: AccountId,
    limit: usize,
) -> Result<Vec<ScopedReactionSummary>, ScopedRoomError> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(target.as_bytes());
    let (start, end) = prefix_range(&prefix, REACTION_CHIPS_KEY_BYTES);
    let mut chips = Vec::new();
    for (key, value) in
        store.room_scoped_index_range(Table::ReactionChips, &start, &end, usize::MAX)?
    {
        let hash: [u8; EMOJI_HASH_BYTES] = key
            .get(64..80)
            .and_then(|hash| hash.try_into().ok())
            .ok_or_else(corrupt)?;
        chips.push((hash, Chip::decode(&value)?));
    }
    chips.sort_by_key(|(_, chip)| chip.first);
    chips.truncate(limit);
    let mut summaries = Vec::with_capacity(chips.len());
    for (hash, chip) in chips {
        let own = store
            .room_scoped_index_get(
                Table::ReactionWinners,
                &reaction_winners_key(topic, target, hash, account_id),
            )?
            .map(|raw| Winner::decode(&raw))
            .transpose()?;
        summaries.push(ScopedReactionSummary {
            emoji: chip.emoji,
            count: chip.count,
            reacted_by_me: own.is_some_and(|own| own.present),
        });
    }
    Ok(summaries)
}

/// Every account whose deciding reaction with `emoji` to `target` presents
/// it, in the order they reacted, at most `limit`.
pub(super) fn reactors(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    emoji: &str,
    limit: usize,
) -> Result<Vec<AccountId>, ScopedRoomError> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(target.as_bytes());
    prefix.extend_from_slice(&emoji_hash(emoji));
    let (start, end) = prefix_range(&prefix, REACTION_WINNERS_KEY_BYTES);
    let mut reactors = Vec::new();
    for (key, value) in
        store.room_scoped_index_range(Table::ReactionWinners, &start, &end, usize::MAX)?
    {
        let winner = Winner::decode(&value)?;
        if winner.present {
            reactors.push((winner.position(), AccountId::from_bytes(id_at(&key, 80)?)));
        }
    }
    reactors.sort_unstable();
    Ok(reactors
        .into_iter()
        .take(limit)
        .map(|(_, account_id)| account_id)
        .collect())
}

/// The deciding reaction of `account_id` with `emoji` to `target`, if this
/// device decrypted any.
pub(super) fn winner(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    account_id: AccountId,
    emoji: &str,
) -> Result<Option<Winner>, ScopedRoomError> {
    store
        .room_scoped_index_get(
            Table::ReactionWinners,
            &reaction_winners_key(topic, target, emoji_hash(emoji), account_id),
        )?
        .map(|raw| Winner::decode(&raw))
        .transpose()
}

/// Leaves `create`'s derived rows as a build before an edit derived its
/// create's references left them for a message whose winning edit carried
/// no attachment: no references at all (SW-1b's starting point).
#[cfg(test)]
pub(super) fn forget_references_as_an_older_build_did(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    let mut batch = IndexBatch::new(app, room_id);
    let topic = index::channel_topic(room_id, channel_id)?;
    set_references(batch.rows(), topic, create, &BTreeSet::new())?;
    batch.forget_edit_references_repair();
    let delta = batch.into_delta()?;
    app.store().commit_room_scoped_index_deferred(&delta)?;
    Ok(())
}

/// Every create whose current revision, as this device decrypted it,
/// references the attachment `origin`.
pub(super) fn referencing_creates(
    store: &Store,
    topic: RoomScopeId,
    origin: RoomOperationId,
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(origin.as_bytes());
    let (start, end) = prefix_range(&prefix, ATTACHMENT_REFS_KEY_BYTES);
    store
        .room_scoped_index_range(Table::AttachmentRefs, &start, &end, usize::MAX)?
        .into_iter()
        .map(|(key, _)| id_at(&key, 64).map(RoomOperationId::from_bytes))
        .collect()
}

// ---------------------------------------------------------------------------
// The worker.
// ---------------------------------------------------------------------------

/// The items one worker transaction derives, which a test lowers (see
/// `super::index::IndexTestKnobs`).
fn derive_chunk_items(app: &HubApp) -> usize {
    #[cfg(test)]
    if let Some(items) = app.scoped_room_runtime.index_knobs().derive_chunk_items() {
        return items;
    }
    let _ = app;
    DERIVE_CHUNK_ITEMS
}

/// What deriving one queued item came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Derived, or dropped as not counting or not derivable: it left the
    /// queue.
    Done,
    /// Its epoch key does not open on this device: it waits under its epoch.
    NoKey,
}

/// One worker transaction: its index batch, the epoch keys it opened, how
/// many items it took and the channels it derived something in.
struct Worker<'a> {
    uses: &'a ScopedRoomUseCases,
    device: &'a DeviceKeyBundle,
    room_id: RoomId,
    batch: IndexBatch<'a>,
    keys: BTreeMap<ChannelKeyEpochId, Option<Arc<ChannelEpochKey>>>,
    items: usize,
    channels: BTreeSet<RoomChannelId>,
}

impl Worker<'_> {
    /// `epoch`'s key, opened once per transaction; `None` while no grant
    /// sealed to this device opens it.
    fn epoch_key(
        &mut self,
        channel_id: RoomChannelId,
        epoch: ChannelKeyEpochId,
    ) -> Result<Option<Arc<ChannelEpochKey>>, ScopedRoomError> {
        if let Some(key) = self.keys.get(&epoch) {
            return Ok(key.clone());
        }
        let key =
            self.uses
                .resolve_channel_epoch_key(self.room_id, channel_id, self.device, epoch)?;
        self.keys.insert(epoch, key.clone());
        Ok(key)
    }

    /// Derives items until `budget` are taken or nothing is left to derive
    /// now; returns whether nothing is: first the epochs a sealed key
    /// released, then the queued items.
    fn run(&mut self, budget: usize) -> Result<bool, ScopedRoomError> {
        let (start, end) = queue_range(self.room_id, RELEASED, None);
        let markers = self
            .batch
            .rows()
            .range(Table::DecryptQueue, &start, &end, usize::MAX)?;
        for (marker, _) in markers {
            if !self.release(&marker, budget)? {
                return Ok(false);
            }
        }
        let (start, end) = queue_range(self.room_id, QUEUED, None);
        loop {
            if self.items >= budget {
                return Ok(false);
            }
            let queued =
                self.batch
                    .rows()
                    .range(Table::DecryptQueue, &start, &end, budget - self.items)?;
            if queued.is_empty() {
                return Ok(true);
            }
            for (key, _) in queued {
                self.derive(&key, QUEUED)?;
                self.items += 1;
            }
        }
    }

    /// Derives what waits under the epoch the marker `marker` released,
    /// until `budget` items are taken -- then the marker stays for the next
    /// transaction -- or none waits, or the key still does not open: then
    /// the marker leaves. Returns whether the budget is left.
    fn release(&mut self, marker: &[u8], budget: usize) -> Result<bool, ScopedRoomError> {
        let (epoch, _) = queue_entry(marker)?;
        let (start, end) = queue_range(self.room_id, AWAITING_KEY, Some(epoch));
        loop {
            if self.items >= budget {
                return Ok(false);
            }
            let waiting =
                self.batch
                    .rows()
                    .range(Table::DecryptQueue, &start, &end, budget - self.items)?;
            if waiting.is_empty() {
                self.batch.rows().delete(Table::DecryptQueue, marker);
                return Ok(true);
            }
            for (key, _) in waiting {
                if self.derive(&key, AWAITING_KEY)? == Outcome::NoKey {
                    self.batch.rows().delete(Table::DecryptQueue, marker);
                    return Ok(true);
                }
                self.items += 1;
            }
        }
    }

    /// Derives the item the queue row `key`, in `state`, names: judged again
    /// by the index, opened with its epoch's key and filed -- or dropped
    /// when it no longer counts, or when its operation, object or plaintext
    /// is not one this device can count, as a reaction that does not decrypt
    /// to a reaction of its own target never counted.
    fn derive(&mut self, key: &[u8], state: u8) -> Result<Outcome, ScopedRoomError> {
        let (queued_epoch, operation_id) = queue_entry(key)?;
        let Some(item) = self.batch.derivable(operation_id)? else {
            self.batch.rows().delete(Table::DecryptQueue, key);
            return Ok(Outcome::Done);
        };
        let Some(epoch_key) = self.epoch_key(item.channel_id, item.epoch)? else {
            if state == QUEUED {
                self.batch.rows().delete(Table::DecryptQueue, key);
                self.batch.rows().put(
                    Table::DecryptQueue,
                    &decrypt_queue_key(self.room_id, AWAITING_KEY, queued_epoch, operation_id),
                    Vec::new(),
                );
            }
            return Ok(Outcome::NoKey);
        };
        self.batch.rows().delete(Table::DecryptQueue, key);
        let Some(plaintext) = self.open(&item, operation_id, &epoch_key)? else {
            return Ok(Outcome::Done);
        };
        match item.kind {
            DerivedKind::Reaction => {
                let Ok(payload) = decode_canonical_body::<ChannelReactionPayload>(&plaintext)
                else {
                    return Ok(Outcome::Done);
                };
                if payload.target_create_operation_id != item.target
                    || validate_reaction_emoji(payload.emoji.as_str()).is_err()
                {
                    return Ok(Outcome::Done);
                }
                record_reaction(
                    self.batch.rows(),
                    item.topic,
                    item.target,
                    item.account_id,
                    payload.emoji.as_str(),
                    payload.present,
                    item.created_at_ms,
                    operation_id,
                )?;
                self.channels.insert(item.channel_id);
            }
            DerivedKind::Revision => {
                // A revision that does not decode references and mentions
                // nothing. An edit's attachments and reply are its
                // create's (`super::projection::shown_revision`).
                let mut body = ChannelMessageBody::decode(&plaintext).ok();
                if operation_id != item.target
                    && let Some(edit) = body.take()
                {
                    body = Some(match self.open_create(&item)? {
                        Some(create) => projection::shown_revision(create, edit),
                        None => edit,
                    });
                }
                let origins: BTreeSet<RoomOperationId> = body
                    .as_ref()
                    .map(|body| {
                        body.payload
                            .attachments
                            .as_slice()
                            .iter()
                            .map(|reference| reference.origin_operation_id)
                            .collect()
                    })
                    .unwrap_or_default();
                set_references(self.batch.rows(), item.topic, item.target, &origins)?;
                if let Some((created_at_ms, _)) = self.batch.create_of(item.target)? {
                    let mentions = match &body {
                        Some(body) => self.mentions_local(&item, body)?,
                        None => false,
                    };
                    set_mention(
                        self.batch.rows(),
                        item.topic,
                        item.target,
                        created_at_ms,
                        mentions,
                    )?;
                }
                self.channels.insert(item.channel_id);
            }
        }
        Ok(Outcome::Done)
    }

    /// Whether `body`, the current revision `item` of another account's
    /// message, mentions the local account (see the module doc's
    /// "Mentions"): names its display name in the room, or answers one of
    /// its messages.
    fn mentions_local(
        &self,
        item: &DeriveItem,
        body: &ChannelMessageBody,
    ) -> Result<bool, ScopedRoomError> {
        let app = &self.uses.app;
        let local_account_id = app.scoped_room_runtime.local_account_id(app.store())?;
        if item.account_id == local_account_id {
            return Ok(false);
        }
        if let Some(reply) = &body.reply_to
            && self
                .batch
                .create_of(reply.target_operation_id)?
                .is_some_and(|(_, author)| author == local_account_id)
        {
            return Ok(true);
        }
        let Some(text) = body.payload.text.as_ref() else {
            return Ok(false);
        };
        Ok(
            member_profiles::member_name(app, self.room_id, local_account_id, local_account_id)
                .is_some_and(|(name, _)| mentions_name(text.as_str(), &name)),
        )
    }

    /// The body of the create `item` is an edit of: `None` while its object
    /// is not here, its epoch's key does not open on this device, or it does
    /// not decode -- the edit's own attachments and reply then stand in,
    /// which an edit authored now carries on from the create.
    fn open_create(
        &mut self,
        item: &DeriveItem,
    ) -> Result<Option<ChannelMessageBody>, ScopedRoomError> {
        let Some(epoch) = item.target_epoch else {
            return Ok(None);
        };
        let Some(epoch_key) = self.epoch_key(item.channel_id, epoch)? else {
            return Ok(None);
        };
        Ok(self
            .open_operation(item.target_lane_scope, item.target, &epoch_key)?
            .and_then(|plaintext| ChannelMessageBody::decode(&plaintext).ok()))
    }

    /// `operation_id`'s plaintext under `epoch_key`: `None` when this store
    /// holds no such operation or object, or it does not open.
    fn open(
        &self,
        item: &DeriveItem,
        operation_id: RoomOperationId,
        epoch_key: &ChannelEpochKey,
    ) -> Result<Option<Vec<u8>>, ScopedRoomError> {
        self.open_operation(item.lane_scope, operation_id, epoch_key)
    }

    /// The plaintext of `operation_id`, in the writer lane `lane_scope`,
    /// under `epoch_key`: `None` when this store holds no such operation or
    /// object, or it does not open.
    fn open_operation(
        &self,
        lane_scope: RoomScopeId,
        operation_id: RoomOperationId,
        epoch_key: &ChannelEpochKey,
    ) -> Result<Option<Vec<u8>>, ScopedRoomError> {
        let store = self.uses.app.store();
        let Some(operation) = store.room_scoped_durable_operation(lane_scope, operation_id)? else {
            return Ok(None);
        };
        let Ok(publication) = decode_scoped_channel_publication(&operation) else {
            return Ok(None);
        };
        let Ok(object_id) = derive_channel_object_commitment_digest(&publication.commitment) else {
            return Ok(None);
        };
        let Some(object) = store.room_scoped_object(object_id)? else {
            return Ok(None);
        };
        Ok(hub_crypto::open_channel_object_with_epoch(
            epoch_key,
            &publication.commitment,
            &object.ciphertext,
        )
        .ok())
    }
}

/// The epochs none of whose counting grants to this device gave the
/// announced key (ADR 0055 plan slices S46f and S46a), each with the room's
/// governance and the key-grant rows it tried: while
/// [`ScopedRoomUseCases::open_sealed_epoch_key`] reads the same governance
/// -- `super::governance::state` hands back the same state while the room's
/// governance did not change -- and the same grants count, it does not open
/// them again. Held by `super::registry::ScopedRoomRuntime`, in memory only.
#[derive(Default)]
pub(super) struct EpochKeyFailures {
    failed: Mutex<BTreeMap<ChannelKeyEpochId, FailedGrants>>,
}

/// What [`EpochKeyFailures`] keeps of one epoch: the governance its grants
/// were read under and their key-grant rows' keys.
struct FailedGrants {
    state: Weak<GovernanceState>,
    grants: Vec<Vec<u8>>,
}

impl EpochKeyFailures {
    /// Whether `grants`, the key-grant rows of `epoch` that count under
    /// `state`, all failed already.
    fn failed(
        &self,
        epoch: ChannelKeyEpochId,
        state: &Arc<GovernanceState>,
        grants: &[Vec<u8>],
    ) -> bool {
        let failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        failed.get(&epoch).is_some_and(|recorded| {
            recorded.grants == grants
                && recorded
                    .state
                    .upgrade()
                    .is_some_and(|recorded| Arc::ptr_eq(&recorded, state))
        })
    }

    /// Records that `grants`, the key-grant rows of `epoch` that count under
    /// `state`, all failed.
    fn record(&self, epoch: ChannelKeyEpochId, state: &Arc<GovernanceState>, grants: Vec<Vec<u8>>) {
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        failed.retain(|_, recorded| recorded.state.strong_count() > 0);
        failed.insert(
            epoch,
            FailedGrants {
                state: Arc::downgrade(state),
                grants,
            },
        );
    }
}

/// P-KEY-BUNDLE: opens a compact grant sealed to `local_device`, its AAD
/// rebuilt from its group, epoch and grantor. No signature to check: the seal
/// carrying it was judged with effect, or the bundle it came from was checked
/// against its announcement.
fn open_compact_epoch_key(
    local_device: &DeviceKeyBundle,
    epoch_id: ChannelKeyEpochId,
    grantor: &KeyGrantor,
    group: &CompactKeyGrantGroup,
    device: &CompactKeyGrantDevice,
) -> GrantOpening {
    let aad = group.aad(
        epoch_id,
        grantor,
        device,
        local_device.encryption_key().key_id(),
    );
    match hub_crypto::open_compact_key_grant(local_device, &aad, device) {
        Ok((epoch_key, _history_key)) => GrantOpening::Opened(epoch_key),
        Err(_) => GrantOpening::Failed,
    }
}

/// What opening one sealed epoch key grant came to.
enum GrantOpening {
    Opened(ChannelEpochKey),
    /// Its grantor's authority or device is not known here yet: it may open
    /// later.
    Unverifiable,
    /// It does not open: the next grant is tried.
    Failed,
}

impl ScopedRoomUseCases {
    /// The key of `epoch`, an admitted epoch of the room whose governance is
    /// `state`, from the grants sealed to `local_device` that count (ADR 0055
    /// plan slice S46a, `index::counted_key_grants`), in operation-id order:
    /// each opened in turn, and the first whose key matches the announcement's
    /// commitment ([`derive_channel_epoch_key_commitment`]) kept. A grant that
    /// does not open, or opens to another key -- a garbage key a member sealed
    /// -- is skipped and never used. `None` when none gives the key. When every
    /// grant failed and none waits on a grantor this device does not know
    /// yet, that is remembered while the room's governance stays `state` and
    /// the same grants count ([`EpochKeyFailures`]), so a read of every
    /// message of the epoch does not open them again.
    pub(super) fn open_sealed_epoch_key(
        &self,
        room_id: RoomId,
        local_device: &DeviceKeyBundle,
        state: &Arc<GovernanceState>,
        epoch: &ScopedChannelKeyEpoch,
    ) -> Result<Option<ChannelEpochKey>, ScopedRoomError> {
        if let Some(key) =
            super::key_bundle::open_saved_part(&self.app, local_device, state, epoch)?
        {
            return Ok(Some(key));
        }
        let grants = index::counted_key_grants(
            self.app.store(),
            state,
            epoch.epoch_id,
            Some(local_device.device_id()),
        )?;
        if grants.is_empty() {
            return Ok(None);
        }
        let keys: Vec<Vec<u8>> = grants.iter().map(|counted| counted.key.clone()).collect();
        let failures = self.app.scoped_room_runtime.epoch_key_failures();
        if failures.failed(epoch.epoch_id, state, &keys) {
            return Ok(None);
        }
        let mut unverifiable = false;
        for counted in &grants {
            let opening = match &counted.grant {
                index::SealedKeyGrant::V1(grant) => {
                    self.open_epoch_key_grant(room_id, local_device, grant)?
                }
                index::SealedKeyGrant::V2 {
                    epoch_id,
                    grantor,
                    group,
                    device,
                } => open_compact_epoch_key(local_device, *epoch_id, grantor, group, device),
            };
            match opening {
                GrantOpening::Opened(epoch_key)
                    if derive_channel_epoch_key_commitment(epoch.epoch_id, &epoch_key)
                        == epoch.key_commitment =>
                {
                    return Ok(Some(epoch_key));
                }
                GrantOpening::Opened(_) | GrantOpening::Failed => {}
                GrantOpening::Unverifiable => unverifiable = true,
            }
        }
        // A grant whose grantor is not known yet may open once it is: only
        // grants that all failed are remembered.
        if !unverifiable {
            failures.record(epoch.epoch_id, state, keys);
        }
        Ok(None)
    }

    /// Exact bounded prepared slice, using only previously captured durable
    /// authorities. No grant-index/history scan or registry fallback here.
    pub(super) fn open_mirror_prepared_grants(
        &self,
        local_device: &DeviceKeyBundle,
        _state: &Arc<GovernanceState>,
        epoch: &ScopedChannelKeyEpoch,
        grants: &[index::CountedKeyGrant],
        authorities: &BTreeMap<AccountId, Arc<hub_room::AcceptedRoomAccountAuthority>>,
    ) -> Result<Option<ChannelEpochKey>, ScopedRoomError> {
        for counted in grants {
            let opening = match &counted.grant {
                index::SealedKeyGrant::V1(grant) => {
                    let Some(authority) = authorities.get(&grant.unsigned.aad.grantor_account_id)
                    else {
                        return Ok(None);
                    };
                    self.open_epoch_key_grant_with_authority(local_device, grant, authority)?
                }
                index::SealedKeyGrant::V2 {
                    epoch_id,
                    grantor,
                    group,
                    device,
                } => open_compact_epoch_key(local_device, *epoch_id, grantor, group, device),
            };
            if let GrantOpening::Opened(key) = opening
                && derive_channel_epoch_key_commitment(epoch.epoch_id, &key) == epoch.key_commitment
            {
                return Ok(Some(key));
            }
        }
        Ok(None)
    }

    /// Opens `grant`, sealed to `local_device`, with its grantor device's
    /// signing key.
    fn open_epoch_key_grant(
        &self,
        room_id: RoomId,
        local_device: &DeviceKeyBundle,
        grant: &ChannelEpochKeyGrant,
    ) -> Result<GrantOpening, ScopedRoomError> {
        let aad = grant.unsigned.aad;
        let grantor_authority = match self.resolve_authority(room_id, aad.grantor_account_id) {
            Ok(authority) => authority,
            Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
                return Ok(GrantOpening::Unverifiable);
            }
            Err(other) => return Err(other),
        };
        self.open_epoch_key_grant_with_authority(local_device, grant, &grantor_authority)
    }

    fn open_epoch_key_grant_with_authority(
        &self,
        local_device: &DeviceKeyBundle,
        grant: &ChannelEpochKeyGrant,
        grantor_authority: &hub_room::AcceptedRoomAccountAuthority,
    ) -> Result<GrantOpening, ScopedRoomError> {
        let aad = grant.unsigned.aad;
        // ADR 0055 plan slice S37d: the grantor device is looked up in the
        // manifest the grant names first, from the grantor account's history,
        // so a key sealed by a device revoked since, or by one of a manifest
        // before a later pairing, still opens; else in the current manifest.
        let grantor_device = grantor_authority
            .manifests()
            .active_device(
                aad.grantor_account_id,
                aad.grantor_manifest_id,
                aad.grantor_device_id,
                aad.grantor_device_generation,
            )
            .or_else(|| {
                grantor_authority
                    .current_manifest()
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .find(|entry| {
                        entry.device_id == aad.grantor_device_id
                            && entry.device_generation == aad.grantor_device_generation
                    })
            });
        let Some(grantor_device) = grantor_device else {
            return Ok(GrantOpening::Unverifiable);
        };
        Ok(
            match hub_crypto::open_channel_epoch_key_grant(
                local_device,
                grantor_device.signing_public_key,
                grant,
            ) {
                Ok(epoch_key) => GrantOpening::Opened(epoch_key),
                Err(_) => GrantOpening::Failed,
            },
        )
    }

    /// Runs one transaction of this device's decrypt worker over `room_id`
    /// (see the module doc): under the room lock, after the content index's
    /// own fallout, deriving at most [`DERIVE_CHUNK_ITEMS`] items. Returns
    /// whether it left nothing to derive now, and the channels it derived
    /// something in. The caller must not hold the room lock.
    pub(super) fn run_decrypt_chunk(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
    ) -> Result<DecryptChunk, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.decrypt_chunk_locked(device, room_id)
    }

    /// [`Self::run_decrypt_chunk`] for the room's background worker, which
    /// yields to admissions and reads: `None`, deriving nothing, while
    /// anything else holds the room lock.
    fn try_run_decrypt_chunk(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
    ) -> Result<Option<DecryptChunk>, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = match owner.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return Ok(None),
        };
        self.decrypt_chunk_locked(device, room_id).map(Some)
    }

    /// One worker transaction over `room_id`; the caller holds the room
    /// lock.
    fn decrypt_chunk_locked(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
    ) -> Result<DecryptChunk, ScopedRoomError> {
        #[cfg(test)]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::DecryptChunk);
        if !index::reconcile_index_upgrade_chunk(&self.app, room_id)? {
            return Ok(DecryptChunk {
                emptied: false,
                channels: BTreeSet::new(),
            });
        }
        let permissions = index::reconcile_permission_chunk(&self.app, room_id)?;
        if permissions.pending {
            return Ok(DecryptChunk {
                emptied: false,
                channels: permissions.channels,
            });
        }
        index::drain(&self.app, room_id)?;
        let mut batch = IndexBatch::new(&self.app, room_id);
        // SW-1b: edits an older build derived without their create's
        // references are queued again first, a bounded walk per chunk.
        let repaired = batch.repair_edit_references(index::EDIT_REFERENCES_REPAIR_ROWS)?;
        let mut worker = Worker {
            uses: self,
            device,
            room_id,
            batch,
            keys: BTreeMap::new(),
            items: 0,
            channels: BTreeSet::new(),
        };
        let emptied = worker.run(derive_chunk_items(&self.app))? && repaired;
        #[cfg(test)]
        self.app
            .scoped_room_runtime
            .index_knobs()
            .note_derive(worker.items);
        let mut channels = std::mem::take(&mut worker.channels);
        channels.extend(permissions.channels);
        // PERF1: derived rows do not wait for the disk, as a relayed
        // admission does not: a crash that loses this commit brings back
        // the queue rows it removed, which the next chunk derives again.
        let delta = worker.batch.into_delta()?;
        self.app.store().commit_room_scoped_index_deferred(&delta)?;
        Ok(DecryptChunk { emptied, channels })
    }
}

/// What one worker transaction ([`ScopedRoomUseCases::run_decrypt_chunk`])
/// came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DecryptChunk {
    /// Nothing is left to derive now: the queue is empty, or all of it waits
    /// for keys.
    pub(super) emptied: bool,
    /// The channels it derived a reaction or a message's references in.
    pub(super) channels: BTreeSet<RoomChannelId>,
}

/// Publishes an invalidation of each of `channels` of `room_id` (ADR 0055
/// plan slice S18's scopes): what this device derived, or the objects it
/// stored, changed what those channels show -- content only, so the Space
/// scope is never named (MC3 F1-d). Best-effort, as every publish is:
/// nothing listening is no error.
pub(super) fn publish_channels(app: &HubApp, room_id: RoomId, channels: &BTreeSet<RoomChannelId>) {
    if channels.is_empty() {
        return;
    }
    app.scoped_room_runtime
        .bundle_sources()
        .permission_ready(room_id, channels);
    app.scoped_room_runtime
        .history_backfill()
        .index_ready_event(room_id, channels);
    let Ok(local_account_id) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let channels: Vec<RoomChannelId> = channels.iter().copied().collect();
    for chunk in channels.chunks(MAX_STATE_INVALIDATION_SCOPES) {
        let scopes = chunk
            .iter()
            .map(|channel_id| StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: *channel_id,
            });
        let _ = app.publish_state_invalidation(local_account_id, scopes);
    }
}

/// Whether `invalidation` names `room_id`'s Space or one of its channels:
/// what may have queued something for the room's worker.
fn names_room(invalidation: &StateInvalidation, room_id: RoomId) -> bool {
    invalidation.scopes.as_slice().iter().any(|scope| {
        matches!(
            scope,
            StateInvalidationScope::Space { room_id: named }
                | StateInvalidationScope::SpaceChannel { room_id: named, .. }
                if *named == room_id
        )
    })
}

/// The session runtime's decrypt workers, one per room it holds or dials a
/// session in (see the module doc's "Where the worker runs"), ended with the
/// runtime's own cancellation.
pub(super) struct ScopedDecryptWorkers {
    cancel: CancellationToken,
    watched: BTreeMap<RoomId, AbortHandle>,
    workers: JoinSet<()>,
}

impl ScopedDecryptWorkers {
    /// No worker yet; every one started later ends once `cancel` fires.
    pub(super) fn new(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            watched: BTreeMap::new(),
            workers: JoinSet::new(),
        }
    }

    /// Starts a worker deriving as `device` for each of `room_ids` that has
    /// none yet. A room keeps its worker for the runtime's life, unless the
    /// account's directory hides it ([`Self::unwatch`]).
    pub(super) fn watch(
        &mut self,
        app: &Arc<HubApp>,
        device: &Arc<DeviceKeyBundle>,
        room_ids: impl IntoIterator<Item = RoomId>,
    ) {
        // Workers `unwatch` ended are reaped here.
        while self.workers.try_join_next().is_some() {}
        for room_id in room_ids {
            if let btree_map::Entry::Vacant(entry) = self.watched.entry(room_id) {
                entry.insert(self.workers.spawn(work_room(
                    Arc::clone(app),
                    Arc::clone(device),
                    room_id,
                    self.cancel.clone(),
                )));
            }
        }
    }

    /// Ends the worker of each of `room_ids`, a Space the account's
    /// directory hides. What it left queued waits for the next worker or
    /// read of the room.
    pub(super) fn unwatch(&mut self, room_ids: impl IntoIterator<Item = RoomId>) {
        for room_id in room_ids {
            if let Some(worker) = self.watched.remove(&room_id) {
                worker.abort();
            }
        }
    }

    /// Waits for every worker to end, once the runtime's cancellation has
    /// fired.
    pub(super) async fn shutdown(mut self) {
        self.workers.shutdown().await;
    }
}

/// One room's worker: drains the queue at its start and after every wake,
/// one chunk at a time on a blocking thread, until nothing is left to
/// derive now; then waits for the room's live admissions and invalidations,
/// never polling. It yields to live delivery: a wake is served once the
/// room fell quiet for [`DERIVE_QUIET`], or [`DERIVE_MAX_DELAY`] after the
/// first wake it waits on, and a chunk that finds the room lock taken waits
/// [`DERIVE_BUSY_RETRY`] and tries again, never queueing behind an
/// admission. Wakes pending before a chunk are taken with it, since the
/// chunk sees what they queued.
async fn work_room(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    room_id: RoomId,
    cancel: CancellationToken,
) {
    let mut admissions = app.scoped_room_runtime.subscribe_live(room_id);
    let mut invalidations = app.subscribe_state_invalidations();
    let mut invalidations_closed = false;
    // When the next chunk runs, and when the first wake it serves came.
    let mut due = Some(tokio::time::Instant::now());
    let mut first_wake: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            () = derive_due(due) => {
                loop {
                    match admissions.try_recv() {
                        Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                        Err(TryRecvError::Empty) => break,
                        // The registry keeps every room's sender for the
                        // app's life, so this is the app going away.
                        Err(TryRecvError::Closed) => return,
                    }
                }
                while !invalidations_closed {
                    match invalidations.try_recv() {
                        Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Closed) => invalidations_closed = true,
                    }
                }
                let (chunk_app, chunk_device) = (Arc::clone(&app), Arc::clone(&device));
                let chunk = tokio::task::spawn_blocking(move || {
                    chunk_app
                        .scoped_rooms()
                        .try_run_decrypt_chunk(&chunk_device, room_id)
                })
                .await;
                let now = tokio::time::Instant::now();
                (due, first_wake) = match chunk {
                    // More to derive: the next chunk runs at once, unless a
                    // wake defers it.
                    Ok(Ok(Some(chunk))) => {
                        publish_channels(&app, room_id, &chunk.channels);
                        if chunk.emptied {
                            (None, None)
                        } else {
                            (Some(now), Some(now))
                        }
                    }
                    Ok(Ok(None)) => (Some(now + DERIVE_BUSY_RETRY), first_wake),
                    // Retried on the next wake, never in a loop.
                    Ok(Err(error)) => {
                        tracing::warn!(room = ?room_id, ?error, "decrypt worker: a chunk failed");
                        (None, None)
                    }
                    Err(error) => {
                        tracing::warn!(room = ?room_id, ?error, "decrypt worker: a chunk panicked");
                        (None, None)
                    }
                };
            }
            received = admissions.recv() => match received {
                Ok(_) | Err(RecvError::Lagged(_)) => wake(&mut due, &mut first_wake),
                Err(RecvError::Closed) => return,
            },
            received = invalidations.recv(), if !invalidations_closed => match received {
                Ok(invalidation) => {
                    if names_room(&invalidation, room_id) {
                        wake(&mut due, &mut first_wake);
                    }
                }
                Err(RecvError::Lagged(_)) => wake(&mut due, &mut first_wake),
                // The app keeps its sender for its life; a closed one only
                // disables this arm, which would otherwise be ready on every
                // pass.
                Err(RecvError::Closed) => invalidations_closed = true,
            },
        }
    }
}

/// Resolves when a worker's next chunk is `due`, never without one.
async fn derive_due(due: Option<tokio::time::Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}

/// Defers a worker's next chunk after a wake: until the room fell quiet for
/// [`DERIVE_QUIET`], and no later than [`DERIVE_MAX_DELAY`] after the first
/// wake it serves.
fn wake(due: &mut Option<tokio::time::Instant>, first_wake: &mut Option<tokio::time::Instant>) {
    let now = tokio::time::Instant::now();
    let first = *first_wake.get_or_insert(now);
    *due = Some((now + DERIVE_QUIET).min(first + DERIVE_MAX_DELAY));
}

// Every row of `room_id`'s decrypt queue, as `(state, epoch, operation)`:
/// state 0 queued, 1 waiting for its key, 2 an epoch's release marker.
#[cfg(test)]
pub(super) fn queue_rows(
    store: &Store,
    room_id: RoomId,
) -> Result<Vec<(u8, ChannelKeyEpochId, RoomOperationId)>, ScopedRoomError> {
    let (start, _) = queue_range(room_id, QUEUED, None);
    let (_, end) = queue_range(room_id, RELEASED, None);
    store
        .room_scoped_index_range(Table::DecryptQueue, &start, &end, usize::MAX)?
        .into_iter()
        .map(|(key, _)| {
            let (epoch, operation_id) = queue_entry(&key)?;
            Ok((key[32], epoch, operation_id))
        })
        .collect()
}

/// The tables this device's worker derives into: what two devices holding
/// the same content and keys derive alike.
#[cfg(test)]
pub(super) const DERIVED_TABLES: [Table; 5] = [
    Table::ReactionCache,
    Table::ReactionWinners,
    Table::ReactionChips,
    Table::AttachmentRefs,
    Table::MessagePayloadRefs,
];

/// Every row `store` holds of [`DERIVED_TABLES`].
#[cfg(test)]
pub(super) fn derived_rows(store: &Store) -> Result<DerivedRowSnapshot, ScopedRoomError> {
    let mut rows = BTreeMap::new();
    for table in DERIVED_TABLES {
        for (key, value) in
            store.room_scoped_index_range(table, &[], &[u8::MAX; 256], usize::MAX)?
        {
            rows.insert((table, key), value);
        }
    }
    Ok(rows)
}

/// How many rows `store` derived from the message `target` of `topic`:
/// its cached reactions, winners and chips, and its references' row.
#[cfg(test)]
pub(super) fn message_rows(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<usize, ScopedRoomError> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(target.as_bytes());
    let mut count = 0;
    for (table, len) in [
        (Table::ReactionCache, REACTION_CACHE_KEY_BYTES),
        (Table::ReactionWinners, REACTION_WINNERS_KEY_BYTES),
        (Table::ReactionChips, REACTION_CHIPS_KEY_BYTES),
    ] {
        let (start, end) = prefix_range(&prefix, len);
        count += store
            .room_scoped_index_range(table, &start, &end, usize::MAX)?
            .len();
    }
    if store
        .room_scoped_index_get(Table::MessagePayloadRefs, &message_payload_refs_key(target))?
        .is_some()
    {
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod mention_tests {
    use super::mentions_name;

    #[test]
    fn mentions_match_bilingual_whole_names_and_address_boundaries() {
        for text in [
            "Hi @\u{c7}A\u{11e}RI",
            "@cagri'ya",
            "@Cagri  hello",
            "(@Cagri)",
        ] {
            assert!(mentions_name(text, "\u{c7}a\u{11f}r\u{131}"), "{text}");
        }
        for text in [
            "mail@cagri.test",
            "@Cagrilar",
            "prefix.@Cagri",
            "@Cagri_2",
            "@a",
        ] {
            assert!(!mentions_name(text, "\u{c7}a\u{11f}r\u{131}"), "{text}");
        }
        assert!(mentions_name("hello @Deniz Kaya!", "Deniz   Kaya"));
        assert!(!mentions_name("@a", "a"));
    }
}

/// State of owned permission cleanup. It is local derived data under index v3,
/// never a wire grant or a substitute for a SignedOriginal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PermissionDerivedTask {
    pub target: RoomOperationId,
    pub operation: Option<RoomOperationId>,
    pub phase: u8,
    pub hash: [u8; EMOJI_HASH_BYTES],
    pub emoji: String,
    pub count: u32,
    pub first: Option<Position>,
    pub cursor: Option<Vec<u8>>,
}
impl PermissionDerivedTask {
    pub(super) fn new(target: RoomOperationId, operation: Option<RoomOperationId>) -> Self {
        Self {
            target,
            operation,
            phase: if operation.is_some() { 4 } else { 0 },
            hash: [0; EMOJI_HASH_BYTES],
            emoji: String::new(),
            count: 0,
            first: None,
            cursor: None,
        }
    }
}
fn permission_after(key: &[u8]) -> Vec<u8> {
    let mut next = key.to_vec();
    next.push(0);
    next
}
/// One chunk of at most8cached rows. Returns true only after derived state is
/// complete; scope markers remain until these jobs and the parent fallout end.
pub(super) fn run_permission_derived(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    task: &mut PermissionDerivedTask,
) -> Result<bool, ScopedRoomError> {
    const CHUNK: usize = 8;
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend(task.target.as_bytes());
    if task.phase < 3 {
        let (table, length) = match task.phase {
            0 => (Table::ReactionCache, REACTION_CACHE_KEY_BYTES),
            1 => (Table::ReactionWinners, REACTION_WINNERS_KEY_BYTES),
            _ => (Table::ReactionChips, REACTION_CHIPS_KEY_BYTES),
        };
        let (start, end) = prefix_range(&prefix, length);
        let from = task.cursor.as_deref().map_or(start, permission_after);
        let values = rows.range(table, &from, &end, CHUNK)?;
        for (key, _) in &values {
            rows.delete(table, key);
            task.cursor = Some(key.clone());
        }
        if values.is_empty() {
            task.phase += 1;
            task.cursor = None;
        }
        return Ok(task.phase == 3);
    }
    if task.phase == 4 {
        // Locate only8cached reactions of the original account per chunk.
        let operation = task.operation.ok_or_else(corrupt)?;
        let content = rows
            .get(Table::Content, &hub_store::content_key(operation))?
            .ok_or_else(corrupt)?;
        let account = index::content_account(&content)?;
        prefix.extend(account.as_bytes());
        let (start, end) = prefix_range(&prefix, REACTION_CACHE_KEY_BYTES);
        let from = task.cursor.as_deref().map_or(start, permission_after);
        let values = rows.range(Table::ReactionCache, &from, &end, CHUNK)?;
        if values.is_empty() {
            return Ok(true);
        }
        for (key, value) in values {
            task.cursor = Some(key.clone());
            if key.get(120..) != Some(operation.as_bytes().as_slice()) {
                continue;
            }
            task.hash
                .copy_from_slice(key.get(96..112).ok_or_else(corrupt)?);
            task.emoji = decode_cached(&value)?.1;
            rows.delete(Table::ReactionCache, &key);
            let winner_key = reaction_winners_key(topic, task.target, task.hash, account);
            let winner = rows
                .get(Table::ReactionWinners, &winner_key)?
                .map(|raw| Winner::decode(&raw))
                .transpose()?;
            if winner.is_none_or(|winner| winner.operation_id != operation) {
                return Ok(true);
            }
            prefix.extend(task.hash);
            let (start, end) = prefix_range(&prefix, REACTION_CACHE_KEY_BYTES);
            let next = rows
                .last(Table::ReactionCache, &start, &end)?
                .map(|(key, value)| cached_winner(&key, &value))
                .transpose()?;
            if let Some(next) = next {
                rows.put(Table::ReactionWinners, &winner_key, next.encode());
            } else {
                rows.delete(Table::ReactionWinners, &winner_key);
            }
            task.phase = 5;
            task.cursor = None;
            task.count = 0;
            task.first = None;
            return Ok(false);
        }
        return Ok(false);
    }
    if task.phase == 5 {
        prefix.extend(task.hash);
        let (start, end) = prefix_range(&prefix, REACTION_WINNERS_KEY_BYTES);
        let from = task.cursor.as_deref().map_or(start, permission_after);
        let values = rows.range(Table::ReactionWinners, &from, &end, CHUNK)?;
        for (key, value) in &values {
            let winner = Winner::decode(value)?;
            if winner.present {
                task.count = task.count.saturating_add(1);
                task.first = Some(
                    task.first
                        .map_or(winner.position(), |first| first.min(winner.position())),
                );
            }
            task.cursor = Some(key.clone());
        }
        if !values.is_empty() {
            return Ok(false);
        }
        let key = reaction_chips_key(topic, task.target, task.hash);
        if task.count == 0 {
            rows.delete(Table::ReactionChips, &key);
        } else {
            rows.put(
                Table::ReactionChips,
                &key,
                Chip {
                    count: task.count,
                    first: task.first.ok_or_else(corrupt)?,
                    emoji: task.emoji.clone(),
                }
                .encode(),
            );
        }
        return Ok(true);
    }
    Err(corrupt())
}
