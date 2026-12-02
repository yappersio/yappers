//! This device's decrypt worker (ADR 0055 plan slice S46f; the S46 design's
//! sections 3.3 and 3.7): what the device derives from the content it
//! decrypts -- which reactions count, and which attachments each message's
//! current revision references -- kept in per-device tables beside the
//! content index, so a page reads a message's chips and an attachment
//! permit its references by prefix, never by decrypting the channel.
//!
//! # The queue
//!
//! Content whose derived rows need its plaintext is queued in
//! `room_scoped_decrypt_queue` when it comes to count on its message: a
//! message's current revision -- its create, or its winning edit -- once
//! the message shows undeleted, and a reaction state (#51,
//! `super::reaction_states`) when it arrives, when its message shows again
//! or when its reactor's standing may have changed. The content index queues it
//! (`super::index`) in the transaction that makes it count: an admission's,
//! an authored commit's or a fallout's that flips its standing. A reader
//! whose history of the channel starts at an anchor (`FROM_GRANT`) never
//! queues content created before it.
//!
//! S5, the decrypt fold: an admission whose new create of a message nothing
//! touches yet would queue it derives it in its own transaction instead,
//! while this process holds the epoch's key already
//! (`super::cached_channel_epoch_key`) and the object is in the batch or
//! the store -- judged as the worker judges it and filed by the worker's
//! own code ([`plan_revision`]), its channel published once it commits
//! ([`publish_channels`]). Everything else is queued as before: edits, held
//! positions, reaction states, and keys this process has not opened.
//!
//! # Edits
//!
//! An edit changes a message's text only: the attachments, the reply and the
//! thread a message shows are its create's, whatever an edit's own body
//! carries. So the worker deriving an edit opens the create's object too and
//! files the create's references ([`projection::shown_revision`]); while the
//! create does not open, the edit's own stand in. A create whose object comes
//! only after its message was edited is derived again through the edit.
//!
//! # Mentions
//!
//! P2.1 (ADR 0057 D10): a message revision of another account is queued
//! whatever its length, and the worker that opens it notes once whether it
//! mentions the local account -- names it as `@` and its display name, or
//! answers one of its messages -- in `room_scoped_mentions`, under the
//! create's timeline position ([`plan_mention`]); the row leaves with the
//! revision's other derived rows. Unread mention counts read those rows
//! (`super::ScopedRoomUseCases::unread_mentions`), never decrypting.
//!
//! # Threads
//!
//! docs/design/threads.md: a create whose payload names a thread files its
//! row under the thread ([`plan_thread`]): the thread's timeline row, the
//! create's own row naming the thread, and the thread's count moved by one.
//! Every revision is opened for it, the local account's own short ones too:
//! a thread id is only in the plaintext.
//!
//! Content that stops counting -- its standing flipped by fallout, its
//! message deleted or no longer shown, an edit no longer the winning one --
//! leaves every derived table in that same transaction ([`forget_message`],
//! [`forget_references`]); what it left queued is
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
//! # Reactions (#51)
//!
//! A reaction state's row holds the emoji set this device decrypted and
//! which of them the chips count. The worker opens a pending state under its
//! target's epoch key, judges its reactor against the room's governance and
//! moves the chips by the difference (`super::reaction_states`); a recount
//! row queues a channel's or a reactor's states again, a chunk at a time.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::{Arc, Mutex, PoisonError, TryLockError, Weak},
    time::Duration,
};

use hub_core::{
    channel_epoch_key_grant::{CompactKeyGrantDevice, CompactKeyGrantGroup, KeyGrantor},
    channel_message_payload::ChannelMessageBody,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::decode_canonical_body,
    ids::{
        AccountId, ChannelKeyEpochId, ChannelObjectCommitmentDigest, RoomChannelId, RoomId,
        RoomOperationId, RoomScopeId,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_reaction::ReactionSetPayload,
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, derive_channel_epoch_key_commitment};
use hub_room::{GovernanceState, ScopedChannelKeyEpoch};
use hub_store::{
    ATTACHMENT_REFS_KEY_BYTES, DECRYPT_QUEUE_KEY_BYTES, RoomScopedIndexTable as Table, Store,
    attachment_refs_key, automod_fingerprints_key, decrypt_queue_key, mentions_key,
    message_payload_refs_key, thread_counts_key, thread_messages_key, thread_of_key,
};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use tokio::{
    sync::broadcast::error::{RecvError, TryRecvError},
    task::{AbortHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

use super::{
    ScopedRoomError, ScopedRoomUseCases,
    index::{self, IndexBatch, Rows},
    member_profiles, poll_states, projection, reaction_states,
};
use crate::{HubApp, MAX_STATE_INVALIDATION_SCOPES, StateInvalidation, StateInvalidationScope};
pub(super) use reaction_states::requeue_states;

#[cfg(test)]
type DerivedRowSnapshot = BTreeMap<(Table, Vec<u8>), Vec<u8>>;

/// The most queued items one worker transaction derives: each writes a
/// handful of rows, a reaction state's chip at most one scan of its
/// message's states.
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
/// P6-S4: an attachment a message stopped referencing, which this device
/// releases once nothing shown references it (`super::attachment_release`):
/// keyed by the message's topic in the epoch's place and the origin in the
/// operation's. States 3 to 10 belong to the reaction states and the channel
/// activity, 12 to 16 to the poll jobs ([`queue_states`]).
const RELEASE: u8 = 11;
/// #51: the value of a waiting row whose message's reaction states wait for
/// the epoch's key with it.
const REACTION_WAIT: &[u8] = b"r";

const ZERO_ID: [u8; 32] = [0; 32];
const MAX_ID: [u8; 32] = [u8::MAX; 32];

fn corrupt() -> ScopedRoomError {
    hub_store::StoreError::Corrupt("room scoped derived row").into()
}

/// What one queued item derives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DerivedKind {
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
    /// The create whose revision the operation is.
    pub(super) target: RoomOperationId,
    /// The writer lane holding `target`, and the epoch its object binds: a
    /// revision that is an edit takes its attachments and reply from it.
    pub(super) target_lane_scope: RoomScopeId,
    pub(super) target_epoch: Option<ChannelKeyEpochId>,
    pub(super) account_id: hub_core::ids::AccountId,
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

// ---------------------------------------------------------------------------
// Row encodings. Integers big-endian.
// ---------------------------------------------------------------------------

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
) -> Result<bool, ScopedRoomError> {
    let (start, end) = queue_range(room_id, AWAITING_KEY, Some(epoch));
    if rows.range(Table::DecryptQueue, &start, &end, 1)?.is_empty() {
        return Ok(false);
    }
    let marker = decrypt_queue_key(
        room_id,
        RELEASED,
        epoch,
        RoomOperationId::from_bytes(ZERO_ID),
    );
    rows.put(Table::DecryptQueue, &marker, Vec::new());
    Ok(true)
}

/// The message `target`, created at `created_at_ms`, no longer shows
/// undeleted: every row derived from it -- its chips, attachment references
/// and mention -- leaves, and its reaction states count nothing. The signed
/// states stay even for a tombstone: a denial learned later can take
/// its effect away, and the states must then count again whichever order
/// the two arrived in (C3-06). Only a purge drops them.
pub(super) fn forget_message(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    created_at_ms: u64,
) -> Result<(), ScopedRoomError> {
    reaction_states::forget_target(rows, topic, target, false)?;
    poll_states::hide_target(rows, topic, target);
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
    let mut planned = PlannedRows::default();
    plan_mention(rows, &mut planned, topic, target, created_at_ms, false)?;
    plan_references(rows, &mut planned, topic, target, &BTreeSet::new())?;
    plan_thread(
        rows,
        &mut planned,
        topic,
        target,
        created_at_ms,
        None,
        false,
    )?;
    plan_fingerprint(rows, &mut planned, topic, target, created_at_ms, None)?;
    planned.apply(rows);
    Ok(())
}

/// Plans filing the create `target`, created at `created_at_ms`, as
/// docs/design/threads.md section 4 says. `thread` is what an opened revision
/// says (`Some(Some(thread))`, or `Some(None)` for no thread); `None` forgets
/// the message, which no longer counts. The create's own row naming its
/// thread is a fact of the create and stays once known, so a deleted thread
/// message never falls back into the main timeline; the thread's timeline row
/// and its count follow whether the message counts. A create newly filed
/// also drops its channel's unread counters, which then count again without
/// it.
fn plan_thread(
    rows: &Rows<'_>,
    planned: &mut PlannedRows,
    topic: RoomScopeId,
    target: RoomOperationId,
    created_at_ms: u64,
    thread: Option<Option<RoomOperationId>>,
    mentions_reader: bool,
) -> Result<Option<RoomOperationId>, ScopedRoomError> {
    let of_key = thread_of_key(target);
    let known = match rows.get(Table::ThreadOf, &of_key)? {
        Some(raw) if raw.len() == 72 => Some(RoomOperationId::from_bytes(id_at(&raw, 32)?)),
        Some(_) => return Err(corrupt()),
        None => None,
    };
    let counts = thread.is_some();
    let thread = match (thread, known) {
        // Forgotten: the row stays filed under the thread it is known in.
        (None, Some(known)) => known,
        (None, None) | (Some(None), None) => return Ok(None),
        // The create decides once: a later revision never moves it.
        (Some(_), Some(known)) => known,
        (Some(Some(thread)), None) => {
            let mut value = Vec::with_capacity(72);
            value.extend_from_slice(topic.as_bytes());
            value.extend_from_slice(thread.as_bytes());
            value.extend_from_slice(&created_at_ms.to_be_bytes());
            planned.put(Table::ThreadOf, &of_key, value);
            thread
        }
    };
    let filed_key = thread_messages_key(topic, thread, created_at_ms, target);
    let filed = rows.get(Table::ThreadMessages, &filed_key)?.is_some();
    let count_key = thread_counts_key(topic, thread);
    let (count, mentioned) = match rows.get(Table::ThreadCounts, &count_key)? {
        Some(raw) => thread_count_value(&raw)?,
        None => (0, false),
    };
    let mention_news = counts && mentions_reader && !mentioned;
    if filed == counts && !mention_news {
        return Ok(None);
    }
    if filed == counts {
        planned.put(
            Table::ThreadCounts,
            &count_key,
            encode_thread_count(count, true),
        );
        return Ok(None);
    }
    if counts {
        planned.put(Table::ThreadMessages, &filed_key, Vec::new());
        planned.put(
            Table::ThreadCounts,
            &count_key,
            encode_thread_count(count.saturating_add(1), mentioned || mentions_reader),
        );
        if known.is_none() {
            let (start, end) = prefix_range(topic.as_bytes(), 64);
            for (key, _) in rows.range(Table::UnreadCounters, &start, &end, usize::MAX)? {
                planned.delete(Table::UnreadCounters, &key);
            }
        }
    } else {
        planned.delete(Table::ThreadMessages, &filed_key);
        match count.saturating_sub(1) {
            0 if !mentioned => planned.delete(Table::ThreadCounts, &count_key),
            left => planned.put(
                Table::ThreadCounts,
                &count_key,
                encode_thread_count(left, mentioned),
            ),
        }
    }
    // A message first filed here is news; a re-filing after an edit or a
    // restored standing is not.
    Ok((counts && known.is_none()).then_some(thread))
}

/// A [`thread_counts_key`] row's value: the thread's message count, and
/// whether a message of it ever mentioned the local account by name (which
/// makes the account follow the thread).
pub(super) fn thread_count_value(raw: &[u8]) -> Result<(u32, bool), ScopedRoomError> {
    let [a, b, c, d, flags] = raw else {
        return Err(corrupt());
    };
    Ok((u32::from_be_bytes([*a, *b, *c, *d]), *flags & 1 != 0))
}

fn encode_thread_count(count: u32, mentioned: bool) -> Vec<u8> {
    let mut value = count.to_be_bytes().to_vec();
    value.push(u8::from(mentioned));
    value
}

/// Plans filing `fingerprint`, the short hash of the text of `target`'s
/// current revision, under the create's timeline position for AutoMod's
/// repeat rule (`super::automod`), or removing it with `None`.
fn plan_fingerprint(
    rows: &Rows<'_>,
    planned: &mut PlannedRows,
    topic: RoomScopeId,
    target: RoomOperationId,
    created_at_ms: u64,
    fingerprint: Option<[u8; hub_store::AUTOMOD_FINGERPRINT_BYTES]>,
) -> Result<(), ScopedRoomError> {
    let key = automod_fingerprints_key(topic, created_at_ms, target);
    let held = rows.get(Table::AutoModFingerprints, &key)?;
    match fingerprint {
        Some(fingerprint) if held.as_deref() != Some(fingerprint.as_slice()) => {
            planned.put(Table::AutoModFingerprints, &key, fingerprint.to_vec());
        }
        None if held.is_some() => planned.delete(Table::AutoModFingerprints, &key),
        _ => {}
    }
    Ok(())
}

/// Derived-row writes planned against a batch's rows and written only once
/// every read they rest on succeeded, so a failure leaves no partial rows.
#[derive(Default)]
pub(super) struct PlannedRows(
    Vec<(Table, Vec<u8>, Option<Vec<u8>>)>,
    bool,
    Vec<ThreadNotice>,
);

/// docs/design/threads.md: a thread message of another account first filed
/// here, in a thread the local account follows or naming it: what the
/// thread's notification watcher reads, once the transaction that filed it
/// commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ThreadNotice {
    pub(super) channel_id: RoomChannelId,
    pub(super) thread: RoomOperationId,
    /// The message mentions the local account, by name or by a role it holds.
    pub(super) mention: bool,
}

impl PlannedRows {
    /// The thread notices this plan raises.
    pub(super) fn thread_notices(&self) -> &[ThreadNotice] {
        &self.2
    }

    /// B5: the plan notes a new mention of the local account, which the channel's invalidation
    /// then says (`StateInvalidationScope::SpaceChannelMention`).
    pub(super) fn mentions_reader(&self) -> bool {
        self.1
    }

    /// Raises the channel's mention flag without filing a `Mentions` row: a
    /// role mention is computed at view time, so the mention list keeps its
    /// meaning (`super::reactions`).
    pub(super) fn flag_mention(&mut self) {
        self.1 = true;
    }

    fn put(&mut self, table: Table, key: &[u8], value: Vec<u8>) {
        self.0.push((table, key.to_vec(), Some(value)));
    }

    fn delete(&mut self, table: Table, key: &[u8]) {
        self.0.push((table, key.to_vec(), None));
    }

    /// Writes every planned row into `rows`.
    pub(super) fn apply(self, rows: &mut Rows<'_>) {
        for (table, key, value) in self.0 {
            match value {
                Some(value) => rows.put(table, &key, value),
                None => rows.delete(table, &key),
            }
        }
    }
}

/// Plans noting whether `target`, created at `created_at_ms`, mentions the
/// local account (see the module doc's "Mentions").
fn plan_mention(
    rows: &Rows<'_>,
    planned: &mut PlannedRows,
    topic: RoomScopeId,
    target: RoomOperationId,
    created_at_ms: u64,
    mentions: bool,
) -> Result<(), ScopedRoomError> {
    let key = mentions_key(topic, created_at_ms, target);
    let held = rows.get(Table::Mentions, &key)?.is_some();
    if mentions && !held {
        planned.put(Table::Mentions, &key, Vec::new());
        planned.1 = true;
    } else if !mentions && held {
        planned.delete(Table::Mentions, &key);
    }
    Ok(())
}

/// At most `limit` operations of `room_id` that wait for the worker --
/// queued, or for their epoch's key.
pub(super) fn waiting_operations(
    store: &Store,
    room_id: RoomId,
    limit: usize,
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    let mut waiting = Vec::new();
    for state in [QUEUED, AWAITING_KEY] {
        let (start, end) = queue_range(room_id, state, None);
        for (key, _) in store.room_scoped_index_range(
            Table::DecryptQueue,
            &start,
            &end,
            limit - waiting.len(),
        )? {
            waiting.push(queue_entry(&key)?.1);
        }
        if waiting.len() >= limit {
            break;
        }
    }
    Ok(waiting)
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

/// Plans making `origins` the attachments `target`'s current revision
/// references.
fn plan_references(
    rows: &Rows<'_>,
    planned: &mut PlannedRows,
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
        planned.delete(
            Table::AttachmentRefs,
            &attachment_refs_key(topic, *origin, target),
        );
        planned.put(
            Table::DecryptQueue,
            &release_key(rows.room_id(), topic, *origin),
            Vec::new(),
        );
    }
    for origin in origins.difference(&old) {
        planned.put(
            Table::AttachmentRefs,
            &attachment_refs_key(topic, *origin, target),
            Vec::new(),
        );
    }
    if origins.is_empty() {
        planned.delete(Table::MessagePayloadRefs, &key);
    } else {
        planned.put(Table::MessagePayloadRefs, &key, encode_origins(origins));
    }
    Ok(())
}

/// The row noting that a message of `topic` stopped referencing the
/// attachment `origin` (see [`RELEASE`]): written in the transaction that
/// drops the reference, so a crash never loses it.
fn release_key(
    room_id: RoomId,
    topic: RoomScopeId,
    origin: RoomOperationId,
) -> [u8; DECRYPT_QUEUE_KEY_BYTES] {
    decrypt_queue_key(
        room_id,
        RELEASE,
        ChannelKeyEpochId::from_bytes(*topic.as_bytes()),
        origin,
    )
}

/// The key range of every release row of `room_id`.
pub(super) fn release_range(
    room_id: RoomId,
) -> ([u8; DECRYPT_QUEUE_KEY_BYTES], [u8; DECRYPT_QUEUE_KEY_BYTES]) {
    queue_range(room_id, RELEASE, None)
}

/// The topic and the origin a release row's key names.
pub(super) fn release_entry(key: &[u8]) -> Result<(RoomScopeId, RoomOperationId), ScopedRoomError> {
    let (topic, origin) = queue_entry(key)?;
    Ok((RoomScopeId::from_bytes(*topic.as_bytes()), origin))
}

/// Whether content of `room_id` is queued for the worker: a reference it
/// derives may come back (an edit drops its message's references until its
/// revision is derived). Content waiting for a key it may never get does not
/// count, so a release is never held up by it.
pub(super) fn deriving(store: &Store, room_id: RoomId) -> Result<bool, ScopedRoomError> {
    let (start, end) = queue_range(room_id, QUEUED, None);
    Ok(!store
        .room_scoped_index_range(Table::DecryptQueue, &start, &end, 1)?
        .is_empty())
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
    /// B5: the channels in which it found a new mention of the local account.
    mentioned: BTreeSet<RoomChannelId>,
    /// docs/design/threads.md: the thread notices it raised.
    thread_notices: Vec<ThreadNotice>,
    governance: Option<Arc<GovernanceState>>,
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
                break;
            }
            for (key, _) in queued {
                self.derive(&key, QUEUED)?;
                self.items += 1;
            }
        }
        if !self.run_reaction_states(budget)? {
            return Ok(false);
        }
        self.run_poll_rows(budget)
    }

    /// Polls: the cleanup and recount jobs, until `budget` items are taken;
    /// returns whether nothing is left.
    fn run_poll_rows(&mut self, budget: usize) -> Result<bool, ScopedRoomError> {
        for state in [
            poll_states::VOTER_DROP,
            poll_states::TARGET_DROP,
            poll_states::TARGET_RECOUNT,
            poll_states::VOTER_RECOUNT,
            poll_states::CHANNEL_RECOUNT,
        ] {
            let (start, end) = queue_range(self.room_id, state, None);
            loop {
                if self.items >= budget {
                    return Ok(false);
                }
                let rows = self.batch.rows().range(
                    Table::DecryptQueue,
                    &start,
                    &end,
                    budget - self.items,
                )?;
                if rows.is_empty() {
                    break;
                }
                for (key, value) in rows {
                    let governance = self.governance()?;
                    let work = poll_states::run_cleanup(
                        self.batch.rows(),
                        &governance,
                        &key,
                        &value,
                        budget - self.items,
                    )?;
                    self.items += work.rows;
                    self.channels.extend(work.channels);
                    if self.items >= budget {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    /// #51: the reaction states queued, then the recounts, until `budget`
    /// items are taken; returns whether nothing is left.
    fn run_reaction_states(&mut self, budget: usize) -> Result<bool, ScopedRoomError> {
        for state in [
            reaction_states::TARGET_DROP,
            reaction_states::TARGET_FORGET,
            reaction_states::REACTOR_DROP,
            reaction_states::TARGET_RESTORE,
            reaction_states::STATE_QUEUED,
            reaction_states::REACTOR_RECOUNT,
            reaction_states::CHANNEL_RECOUNT,
            index::ACTIVITY_QUEUED,
        ] {
            let (start, end) = queue_range(self.room_id, state, None);
            loop {
                if self.items >= budget {
                    return Ok(false);
                }
                let rows = self.batch.rows().range(
                    Table::DecryptQueue,
                    &start,
                    &end,
                    budget - self.items,
                )?;
                if rows.is_empty() {
                    break;
                }
                for (key, value) in rows {
                    if matches!(
                        state,
                        reaction_states::TARGET_DROP
                            | reaction_states::TARGET_FORGET
                            | reaction_states::REACTOR_DROP
                            | reaction_states::TARGET_RESTORE
                    ) {
                        let work = reaction_states::run_cleanup(
                            self.batch.rows(),
                            &key,
                            &value,
                            budget - self.items,
                        )?;
                        self.items += work.rows;
                        self.channels.extend(work.channels);
                    } else if state == index::ACTIVITY_QUEUED {
                        let work = index::run_activity_queued(
                            &mut self.batch,
                            &key,
                            &value,
                            budget - self.items,
                        )?;
                        self.items += work.rows;
                        if work.ready {
                            self.channels.insert(work.channel);
                        }
                    } else if state == reaction_states::STATE_QUEUED {
                        // One bad row never stops the others.
                        if let Err(error) = self.derive_state(&key) {
                            tracing::warn!(room = ?self.room_id, ?error, "decrypt worker: a reaction state failed");
                            self.batch.rows().delete(Table::DecryptQueue, &key);
                        }
                        self.items += 1;
                    } else {
                        let left = budget.saturating_sub(self.items).max(1);
                        let queued = reaction_states::run_recount(
                            self.batch.rows(),
                            self.room_id,
                            &key,
                            &value,
                            left,
                        )?;
                        self.items += queued.max(1);
                    }
                    if self.items >= budget {
                        return Ok(false);
                    }
                }
                // Recounts queue states: derive those first.
                if state != reaction_states::STATE_QUEUED {
                    return self.run_reaction_states(budget);
                }
            }
        }
        Ok(true)
    }

    /// #51: derives the reaction state the queue row `key` names (see
    /// `super::reaction_states`): opened under its target's epoch key while
    /// pending, judged against the room's governance, and counted by the
    /// chips while its message shows undeleted. A state whose key does not
    /// open stays pending.
    fn derive_state(&mut self, key: &[u8]) -> Result<(), ScopedRoomError> {
        self.batch.rows().delete(Table::DecryptQueue, key);
        let (target, reactor) = reaction_states::queued_of(key)?;
        let Some(found) = self.batch.reaction_target(target)? else {
            return Ok(());
        };
        let topic = index::channel_topic(self.room_id, found.channel_id)?;
        if reaction_states::clear_stale_state(self.batch.rows(), topic, target, reactor)? {
            self.channels.insert(found.channel_id);
            return Ok(());
        }
        let Some(mut stored) = reaction_states::get(self.batch.rows(), topic, target, reactor)?
        else {
            return Ok(());
        };
        let old = stored.counted_entries();
        let governance = self.governance()?;
        if governance.membership(reactor) != Some(stored.record.unsigned.membership_operation_id) {
            // Owner decision 2026-10-19: a reactor who left, was kicked or
            // was banned loses its reactions on every device -- the state's
            // incarnation is no longer the reactor's current one, rejoined
            // or not -- and a device that gets the state later refuses it,
            // so all end alike.
            reaction_states::count(
                self.batch.rows(),
                topic,
                target,
                reactor,
                &old,
                &stored.set,
                &[],
            )?;
            reaction_states::delete(self.batch.rows(), topic, target, reactor)?;
            self.channels.insert(found.channel_id);
            return Ok(());
        }
        if stored.pending {
            let Some(epoch_key) = self.epoch_key(found.channel_id, found.epoch)? else {
                // Its message's epoch key does not open here yet: it waits
                // under the epoch with the message's own items.
                self.batch.rows().put(
                    Table::DecryptQueue,
                    &decrypt_queue_key(self.room_id, AWAITING_KEY, found.epoch, target),
                    REACTION_WAIT.to_vec(),
                );
                return Ok(());
            };
            stored.set = hub_crypto::open_reaction_set(&epoch_key, &stored.record.unsigned)
                .ok()
                .and_then(|plaintext| decode_canonical_body::<ReactionSetPayload>(&plaintext).ok())
                .map(|payload| reaction_states::entries_of(&payload, found.created_at_ms))
                .unwrap_or_default();
            stored.pending = false;
        }
        // Counted whether or not the message shows now: a read shows chips
        // only of a message that does (`index::shows_marks`), and a hold
        // released later re-judges no state, so counting by it would leave
        // a state uncounted on a device that held the message for a while.
        let counts = reaction_states::reacts(&governance, found.channel_id, reactor)
            && !reaction_states::hidden(self.batch.rows(), topic, target)?;
        let new = if counts {
            stored.set.clone()
        } else {
            Vec::new()
        };
        stored.counted = reaction_states::count(
            self.batch.rows(),
            topic,
            target,
            reactor,
            &old,
            &stored.set,
            &new,
        )?;
        reaction_states::put(self.batch.rows(), topic, &stored)?;
        // P2: a reaction below an after-cursor changes what that reader already shows.
        self.batch.note_channel_changed(found.channel_id)?;
        self.channels.insert(found.channel_id);
        Ok(())
    }

    /// The room's governance, read once per transaction.
    fn governance(&mut self) -> Result<Arc<GovernanceState>, ScopedRoomError> {
        if let Some(state) = &self.governance {
            return Ok(Arc::clone(state));
        }
        let state = super::governance::state(&self.uses.app, self.room_id)?;
        self.governance = Some(Arc::clone(&state));
        Ok(state)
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
            for (key, value) in waiting {
                // #51: reaction states of this message wait for the key too.
                if value == REACTION_WAIT {
                    let (_, target) = queue_entry(&key)?;
                    if let Some(found) = self.batch.reaction_target(target)? {
                        let topic = index::channel_topic(self.room_id, found.channel_id)?;
                        reaction_states::queue_restore(self.batch.rows(), topic, target)?;
                    }
                }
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
    /// is not one this device can count.
    fn derive(&mut self, key: &[u8], state: u8) -> Result<Outcome, ScopedRoomError> {
        let (queued_epoch, operation_id) = queue_entry(key)?;
        let Some(item) = self.batch.derivable(operation_id)? else {
            self.batch.rows().delete(Table::DecryptQueue, key);
            return Ok(Outcome::Done);
        };
        let Some(epoch_key) = self.epoch_key(item.channel_id, item.epoch)? else {
            if state == QUEUED {
                self.batch.rows().delete(Table::DecryptQueue, key);
                let waiting =
                    decrypt_queue_key(self.room_id, AWAITING_KEY, queued_epoch, operation_id);
                // A message's reaction states may wait under this row already.
                if self
                    .batch
                    .rows()
                    .get(Table::DecryptQueue, &waiting)?
                    .is_none()
                {
                    self.batch
                        .rows()
                        .put(Table::DecryptQueue, &waiting, Vec::new());
                }
            }
            return Ok(Outcome::NoKey);
        };
        self.batch.rows().delete(Table::DecryptQueue, key);
        // Space flood #1 (`super::index::flood`): an object this store holds
        // that does not open, or whose plaintext is no message body, is
        // reclaimed in this same commit.
        let Some(plaintext) = self.open(&item, operation_id, &epoch_key)? else {
            if let Some((digest, _)) = self
                .batch
                .publication_object(item.lane_scope, operation_id)?
                && self.uses.app.store().room_scoped_object_exists(digest)?
            {
                self.batch
                    .reclaim_object(operation_id, index::flood::Reclaim::Invalid)?;
                self.channels.insert(item.channel_id);
            }
            return Ok(Outcome::Done);
        };
        match item.kind {
            DerivedKind::Revision => {
                // Red team finding 8: a text past the character limit is
                // no message an honest client of this build writes. A newer
                // build may read it: the verdict holds for this build only.
                let Some(decoded) = ChannelMessageBody::decode(&plaintext)
                    .ok()
                    .filter(within_character_limit)
                else {
                    self.batch
                        .reclaim_object(operation_id, index::flood::Reclaim::Unreadable)?;
                    self.channels.insert(item.channel_id);
                    return Ok(Outcome::Done);
                };
                // An edit's attachments and reply are its create's
                // (`super::projection::shown_revision`).
                let mut body = Some(decoded);
                if operation_id != item.target
                    && let Some(edit) = body.take()
                {
                    body = Some(match self.open_create(&item)? {
                        Some(create) => projection::shown_revision(create, edit),
                        None => edit,
                    });
                }
                let planned = plan_revision(&mut self.batch, &item, body.as_ref())?;
                if planned.mentions_reader() {
                    self.mentioned.insert(item.channel_id);
                }
                self.thread_notices
                    .extend(planned.thread_notices().iter().copied());
                planned.apply(self.batch.rows());
                self.channels.insert(item.channel_id);
            }
        }
        Ok(Outcome::Done)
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
        open_publication(&operation, epoch_key, |object_id| {
            Ok(store
                .room_scoped_object(object_id)?
                .map(|object| Cow::Owned(object.ciphertext)))
        })
    }
}

/// Whether `body`'s text keeps the message character limit
/// ([`hub_core::limits::MESSAGE_TEXT_CHARS`]) an honest sender keeps (red
/// team finding 8): checked once, when the worker derives it.
pub(super) fn within_character_limit(body: &ChannelMessageBody) -> bool {
    body.payload.text.as_ref().is_none_or(|text| {
        hub_core::bounded::check_characters(text.as_str(), hub_core::limits::MESSAGE_TEXT_CHARS)
            .is_ok()
    })
}

/// The plaintext of the publication `operation` makes, under `epoch_key`,
/// its object's ciphertext read by `ciphertext`: `None` when the
/// publication does not decode, its object is not held, or it does not
/// open.
pub(super) fn open_publication<'o>(
    operation: &SignedRoomScopedOperation,
    epoch_key: &ChannelEpochKey,
    ciphertext: impl FnOnce(
        ChannelObjectCommitmentDigest,
    ) -> Result<Option<Cow<'o, [u8]>>, ScopedRoomError>,
) -> Result<Option<Vec<u8>>, ScopedRoomError> {
    let Ok(publication) = decode_scoped_channel_publication(operation) else {
        return Ok(None);
    };
    let Ok(object_id) = derive_channel_object_commitment_digest(&publication.commitment) else {
        return Ok(None);
    };
    let Some(ciphertext) = ciphertext(object_id)? else {
        return Ok(None);
    };
    Ok(
        hub_crypto::open_channel_object_with_epoch(epoch_key, &publication.commitment, &ciphertext)
            .ok(),
    )
}

/// Plans filing what the current revision `item` derives, `body` its
/// plaintext as it shows (`None` for one that does not decode, which
/// references and mentions nothing): the attachments it references and
/// whether it mentions the local account. Every read comes first, so a
/// failure writes nothing. What this device's worker files, and an
/// admission that derives a new create in its own transaction
/// (`super::index::IndexBatch::derive_folded`) alike.
pub(super) fn plan_revision(
    batch: &mut IndexBatch<'_>,
    item: &DeriveItem,
    body: Option<&ChannelMessageBody>,
) -> Result<PlannedRows, ScopedRoomError> {
    let origins: BTreeSet<RoomOperationId> = body
        .map(|body| {
            body.payload
                .attachments
                .as_slice()
                .iter()
                .map(|reference| reference.origin_operation_id)
                .collect()
        })
        .unwrap_or_default();
    let mut planned = PlannedRows::default();
    plan_references(
        batch.rows(),
        &mut planned,
        item.topic,
        item.target,
        &origins,
    )?;
    if let Some((created_at_ms, _)) = batch.create_of(item.target)? {
        let names = batch.mention_names()?;
        let mention = match body {
            Some(body) => mentions_local(batch, item, body, &names)?,
            None => Mention::None,
        };
        plan_mention(
            batch.rows(),
            &mut planned,
            item.topic,
            item.target,
            created_at_ms,
            mention == Mention::Named,
        )?;
        if mention == Mention::Role {
            planned.flag_mention();
        }
        // AutoMod's repeat rule reads the text of an author's previous
        // messages by this hash, never by decrypting them.
        let fingerprint = body.map(|body| {
            super::automod::text_fingerprint(
                body.payload.text.as_ref().map_or("", |text| text.as_str()),
            )
        });
        plan_fingerprint(
            batch.rows(),
            &mut planned,
            item.topic,
            item.target,
            created_at_ms,
            fingerprint,
        )?;
        // The message counts; a body that does not open names no thread.
        let thread = Some(body.and_then(|body| body.payload.thread_of(item.target)));
        let arrived = plan_thread(
            batch.rows(),
            &mut planned,
            item.topic,
            item.target,
            created_at_ms,
            thread,
            mention == Mention::Named,
        )?;
        if let Some(thread) = arrived
            && item.account_id != names.local_account_id
        {
            let mention = mention != Mention::None;
            if mention || batch.follows_thread(names.local_account_id, item.channel_id, thread)? {
                planned.2.push(ThreadNotice {
                    channel_id: item.channel_id,
                    thread,
                    mention,
                });
            }
        }
    }
    Ok(planned)
}

/// Whether a message's text mentions the local account, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mention {
    None,
    /// Names the local account's profile name: a `Mentions` row is filed.
    Named,
    /// Names a role the local account holds: only the channel's
    /// invalidation flag is raised, so the mention list keeps its meaning.
    Role,
}

/// The local account's name and current role names, read once per batch:
/// what the worker's mention flag and the fold's look for in a message.
pub(super) struct MentionNames {
    local_account_id: AccountId,
    /// The profile name, the one name a mention of the local account uses in
    /// a Space: its own member card there is never stored (`member_profiles`).
    name: Option<String>,
    roles: Vec<String>,
}

impl MentionNames {
    /// Reads the name the watcher matches (`apps/desktop`'s `ownNames`) and
    /// the names of the roles the local account holds now.
    pub(super) fn read(app: &HubApp, state: &GovernanceState, local_account_id: AccountId) -> Self {
        let name = member_profiles::local_member_name(app, local_account_id);
        let roles = state
            .member_roles(local_account_id)
            .into_iter()
            .filter_map(|role_id| {
                state
                    .role(role_id)
                    .map(|role| role.name.as_str().to_owned())
            })
            .collect();
        Self {
            local_account_id,
            name,
            roles,
        }
    }

    /// How `text` mentions the local account: its profile name first, which
    /// files a row, then one of its roles, which only raises the flag.
    fn mention(&self, text: &str) -> Mention {
        if self
            .name
            .as_deref()
            .is_some_and(|name| mentions_name(text, name))
        {
            Mention::Named
        } else if self
            .roles
            .iter()
            .any(|name| mentions_name(text, name.as_str()))
        {
            Mention::Role
        } else {
            Mention::None
        }
    }
}

/// Whether `body`, the current revision `item` of another account's
/// message, mentions the local account (see the module doc's "Mentions"):
/// names its profile name, names a role it holds, or answers one of its
/// messages.
fn mentions_local(
    batch: &IndexBatch<'_>,
    item: &DeriveItem,
    body: &ChannelMessageBody,
    names: &MentionNames,
) -> Result<Mention, ScopedRoomError> {
    if item.account_id == names.local_account_id {
        return Ok(Mention::None);
    }
    if let Some(reply) = &body.reply_to
        && batch
            .create_of(reply.target_operation_id)?
            .is_some_and(|(_, author)| author == names.local_account_id)
    {
        return Ok(Mention::Named);
    }
    let Some(text) = body.payload.text.as_ref() else {
        return Ok(Mention::None);
    };
    Ok(names.mention(text.as_str()))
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

    /// SW-16: the store opened its database again in place, from the disk;
    /// every epoch is tried again against what the store holds now.
    pub(super) fn forget_what_the_store_lost(&self) {
        self.failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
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
/// rebuilt from its group, epoch and grantor: `None` when it does not open,
/// and the next grant is tried. No signature to check: the seal carrying it
/// was judged with effect, or the bundle it came from was checked against
/// its announcement.
fn open_compact_epoch_key(
    local_device: &DeviceKeyBundle,
    epoch_id: ChannelKeyEpochId,
    grantor: &KeyGrantor,
    group: &CompactKeyGrantGroup,
    device: &CompactKeyGrantDevice,
) -> Option<ChannelEpochKey> {
    let aad = group.aad(
        epoch_id,
        grantor,
        device,
        local_device.encryption_key().key_id(),
    );
    hub_crypto::open_compact_key_grant(local_device, &aad, device)
        .ok()
        .map(|(epoch_key, _history_key)| epoch_key)
}

/// The key `grant`, sealed to `local_device`, opens to.
fn open_sealed_grant(
    local_device: &DeviceKeyBundle,
    grant: &index::SealedKeyGrant,
    epoch: &ScopedChannelKeyEpoch,
) -> Option<ChannelEpochKey> {
    if let Some(root_id) = grant.audience_root {
        let binding = epoch.audience?;
        let root = epoch.audience_root.as_ref()?;
        if binding.root_id != root_id || binding.epoch != grant.epoch_id {
            return None;
        }
        let aad = grant.group.aad(
            grant.epoch_id,
            &grant.grantor,
            &grant.device,
            local_device.encryption_key().key_id(),
        );
        let (key, _) = hub_crypto::audience_key::open_audience_root_grant(
            local_device,
            &aad,
            root,
            &grant.device,
        )
        .ok()?;
        return key.channel_key(root, &epoch.epoch_id_body).ok();
    }
    open_compact_epoch_key(
        local_device,
        grant.epoch_id,
        &grant.grantor,
        &grant.group,
        &grant.device,
    )
}

impl ScopedRoomUseCases {
    /// The key of `epoch`, an admitted epoch of the room whose governance is
    /// `state`, from the grants sealed to `local_device` that count (ADR 0055
    /// plan slice S46a, `index::counted_key_grants`), in operation-id order:
    /// each opened in turn, and the first whose key matches the announcement's
    /// commitment ([`derive_channel_epoch_key_commitment`]) kept. A grant that
    /// does not open, or opens to another key -- a garbage key a member sealed
    /// -- is skipped and never used. `None` when none gives the key. When every
    /// grant failed, that is remembered while the room's governance stays
    /// `state` and the same grants count ([`EpochKeyFailures`]), so a read of
    /// every message of the epoch does not open them again.
    pub(super) fn open_sealed_epoch_key(
        &self,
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
            if epoch.audience.is_some() {
                super::key_wanted::want(&self.app, state, epoch, local_device);
            }
            return Ok(None);
        }
        let keys: Vec<Vec<u8>> = grants.iter().map(|counted| counted.key.clone()).collect();
        let failures = self.app.scoped_room_runtime.epoch_key_failures();
        if failures.failed(epoch.epoch_id, state, &keys) {
            return Ok(None);
        }
        for counted in &grants {
            if let Some(epoch_key) = open_sealed_grant(local_device, &counted.grant, epoch)
                && derive_channel_epoch_key_commitment(&epoch_key) == epoch.key_commitment
            {
                return Ok(Some(epoch_key));
            }
        }
        failures.record(epoch.epoch_id, state, keys);
        // Review finding 2: every counted key failed to open here.
        super::key_wanted::want(&self.app, state, epoch, local_device);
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
    ) -> Result<Option<ChannelEpochKey>, ScopedRoomError> {
        for counted in grants {
            if let Some(key) = open_sealed_grant(local_device, &counted.grant, epoch)
                && derive_channel_epoch_key_commitment(&key) == epoch.key_commitment
            {
                return Ok(Some(key));
            }
        }
        Ok(None)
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
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::DecryptChunk);
        if !index::reconcile_index_upgrade_chunk(&self.app, room_id)? {
            return Ok(DecryptChunk {
                emptied: false,
                channels: BTreeSet::new(),
                mentioned: BTreeSet::new(),
                thread_notices: Vec::new(),
                permissions_settled: false,
            });
        }
        let permissions = index::reconcile_permission_chunk(&self.app, room_id)?;
        if permissions.pending {
            return Ok(DecryptChunk {
                emptied: false,
                channels: permissions.channels,
                mentioned: BTreeSet::new(),
                thread_notices: Vec::new(),
                permissions_settled: false,
            });
        }
        let permissions_settled = permissions.settled;
        index::drain(&self.app, room_id)?;
        let batch = IndexBatch::new(&self.app, room_id);
        let mut worker = Worker {
            uses: self,
            device,
            room_id,
            batch,
            keys: BTreeMap::new(),
            items: 0,
            channels: BTreeSet::new(),
            mentioned: BTreeSet::new(),
            thread_notices: Vec::new(),
            governance: None,
        };
        let emptied = worker.run(derive_chunk_items(&self.app))?;
        #[cfg(test)]
        self.app
            .scoped_room_runtime
            .index_knobs()
            .note_derive(worker.items);
        let mut channels = std::mem::take(&mut worker.channels);
        let mentioned = std::mem::take(&mut worker.mentioned);
        let thread_notices = std::mem::take(&mut worker.thread_notices);
        channels.extend(permissions.channels);
        // PERF1: derived rows do not wait for the disk, as a relayed
        // admission does not: a crash that loses this commit brings back
        // the queue rows it removed, which the next chunk derives again.
        let delta = worker.batch.into_delta()?;
        self.app.store().commit_room_scoped_index_deferred(&delta)?;
        Ok(DecryptChunk {
            emptied,
            channels,
            mentioned,
            thread_notices,
            permissions_settled,
        })
    }
}

/// What one worker transaction ([`ScopedRoomUseCases::run_decrypt_chunk`])
/// came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DecryptChunk {
    /// Nothing is left to derive now: the queue is empty, or all of it waits
    /// for keys.
    pub(super) emptied: bool,
    /// The channels it derived a reaction state or a message's references in.
    pub(super) channels: BTreeSet<RoomChannelId>,
    /// B5: those of them in which it found a new mention of the local account.
    pub(super) mentioned: BTreeSet<RoomChannelId>,
    /// docs/design/threads.md: the thread notices it raised.
    pub(super) thread_notices: Vec<ThreadNotice>,
    /// It cleared the room's last permission marker: the pending buffer is
    /// judged again at once.
    pub(super) permissions_settled: bool,
}

/// Publishes an invalidation of each of `channels` of `room_id` (ADR 0055
/// plan slice S18's scopes): what this device derived, or the objects it
/// stored, changed what those channels show -- content only, so the Space
/// scope is never named (MC3 F1-d). Each of `mentioned` (B5) also names its
/// channel as mentioning the local account, in the same invalidation, so a
/// notification watcher reads only those. Best-effort, as every publish is:
/// nothing listening is no error.
pub(super) fn publish_channels(
    app: &HubApp,
    room_id: RoomId,
    channels: &BTreeSet<RoomChannelId>,
    mentioned: &BTreeSet<RoomChannelId>,
) {
    if channels.is_empty() {
        return;
    }
    #[cfg(test)]
    app.scoped_room_runtime
        .index_knobs()
        .note_published_channels(channels);
    app.scoped_room_runtime
        .bundle_sources()
        .permission_ready(room_id, channels);
    app.scoped_room_runtime
        .history_backfill()
        .index_ready_event(room_id, channels);
    let Ok(local_account_id) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let scopes: Vec<StateInvalidationScope> = channels
        .iter()
        .flat_map(|channel_id| {
            let channel = StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: *channel_id,
            };
            let mention = mentioned.contains(channel_id).then_some(
                StateInvalidationScope::SpaceChannelMention {
                    room_id,
                    channel_id: *channel_id,
                },
            );
            std::iter::once(channel).chain(mention)
        })
        .collect();
    for chunk in scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
        let _ = app.publish_state_invalidation(local_account_id, chunk.iter().copied());
    }
}

/// Publishes one `SpaceThreadActivity` per thread among `notices`, mention
/// winning (docs/design/threads.md): what the followed-thread notification
/// watcher reads, without scanning any list.
pub(super) fn publish_thread_notices(app: &HubApp, room_id: RoomId, notices: &[ThreadNotice]) {
    if notices.is_empty() {
        return;
    }
    let Ok(local_account_id) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let mut threads: BTreeMap<(RoomChannelId, RoomOperationId), bool> = BTreeMap::new();
    for notice in notices {
        *threads
            .entry((notice.channel_id, notice.thread))
            .or_default() |= notice.mention;
    }
    let scopes: Vec<StateInvalidationScope> = threads
        .into_iter()
        .map(
            |((channel_id, thread), mention)| StateInvalidationScope::SpaceThreadActivity {
                room_id,
                channel_id,
                thread,
                mention,
            },
        )
        .collect();
    for chunk in scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
        let _ = app.publish_state_invalidation(local_account_id, chunk.iter().copied());
    }
}

/// Whether `invalidation` names `room_id`'s Space or one of its channels:
/// what may have queued something for the room's worker.
fn names_room(invalidation: &StateInvalidation, room_id: RoomId) -> bool {
    invalidation.scopes.as_slice().iter().any(|scope| {
        matches!(
            scope,
            StateInvalidationScope::Space { room_id: named }
                | StateInvalidationScope::SpaceMember { room_id: named, .. }
                | StateInvalidationScope::SpaceRoles { room_id: named }
                | StateInvalidationScope::SpaceChannels { room_id: named }
                | StateInvalidationScope::SpaceModeration { room_id: named }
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
                        publish_channels(&app, room_id, &chunk.channels, &chunk.mentioned);
                        publish_thread_notices(&app, room_id, &chunk.thread_notices);
                        if chunk.permissions_settled {
                            super::admission::arm_trailing_sweep(&app, room_id);
                        }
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
    let (_, end) = queue_range(room_id, reaction_states::TARGET_RESTORE, None);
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
    Table::ReactionStates,
    Table::ReactionReactors,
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

/// How many rows `store` holds of the message `target` of `topic`: its
/// reaction states and chips, and its references' row.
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
        (Table::ReactionStates, hub_store::REACTION_STATES_KEY_BYTES),
        (Table::ReactionChips, hub_store::REACTION_CHIPS_KEY_BYTES),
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

/// Every state byte a decrypt queue row of a room may carry, with its owner. The derived
/// worker reads each state's rows as that owner's jobs, so two owners sharing a byte would
/// run each other's rows: a poll job once took the attachment release rows as voter drops.
#[cfg(test)]
fn queue_states() -> [(u8, &'static str); 17] {
    [
        (QUEUED, "derive queued"),
        (AWAITING_KEY, "derive awaiting key"),
        (RELEASED, "epoch released"),
        (reaction_states::STATE_QUEUED, "reaction state queued"),
        (reaction_states::CHANNEL_RECOUNT, "reaction channel recount"),
        (reaction_states::REACTOR_RECOUNT, "reaction reactor recount"),
        (reaction_states::TARGET_FORGET, "reaction target forget"),
        (reaction_states::TARGET_DROP, "reaction target drop"),
        (reaction_states::REACTOR_DROP, "reaction reactor drop"),
        (reaction_states::TARGET_RESTORE, "reaction target restore"),
        (index::ACTIVITY_QUEUED, "activity queued"),
        (RELEASE, "attachment release"),
        (poll_states::VOTER_DROP, "poll voter drop"),
        (poll_states::TARGET_DROP, "poll target drop"),
        (poll_states::TARGET_RECOUNT, "poll target recount"),
        (poll_states::VOTER_RECOUNT, "poll voter recount"),
        (poll_states::CHANNEL_RECOUNT, "poll channel recount"),
    ]
}

#[cfg(test)]
mod queue_state_tests {
    use std::collections::BTreeMap;

    /// No two owners of decrypt queue rows share a state byte.
    #[test]
    fn every_decrypt_queue_state_has_one_owner() {
        let mut owners = BTreeMap::new();
        for (state, owner) in super::queue_states() {
            if let Some(other) = owners.insert(state, owner) {
                panic!("decrypt queue state {state} belongs to both {other} and {owner}");
            }
        }
    }
}

#[cfg(test)]
mod room_name_tests {
    use super::names_room;
    use crate::{BoundedInvalidationScopes, StateInvalidation, StateInvalidationScope};
    use hub_core::ids::{AccountId, RoomChannelId, RoomId};

    /// S1: every part scope of a Space wakes its decrypt worker, as the whole
    /// Space and its channels do, and another Space's parts never do.
    #[test]
    fn every_space_part_names_its_room() {
        let room_id = RoomId::from_bytes([0x71; 32]);
        let other = RoomId::from_bytes([0x72; 32]);
        let account_id = AccountId::from_bytes([0x73; 32]);
        let scopes = [
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::SpaceMember {
                room_id,
                account_id,
            },
            StateInvalidationScope::SpaceRoles { room_id },
            StateInvalidationScope::SpaceChannels { room_id },
            StateInvalidationScope::SpaceModeration { room_id },
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: RoomChannelId::from_bytes([0x74; 32]),
            },
        ];
        for scope in scopes {
            let invalidation = StateInvalidation {
                sequence: 1,
                account_id,
                scopes: BoundedInvalidationScopes::try_from_scopes([scope]).unwrap(),
            };
            assert!(names_room(&invalidation, room_id), "{scope:?}");
            assert!(!names_room(&invalidation, other), "{scope:?}");
        }
    }
}

/// State of owned permission cleanup. It is local derived data under index v3,
/// never a wire grant or a substitute for a SignedOriginal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PermissionDerivedTask {
    pub target: RoomOperationId,
    pub phase: u8,
    pub cursor: Option<Vec<u8>>,
}
impl PermissionDerivedTask {
    pub(super) fn new(target: RoomOperationId) -> Self {
        Self {
            target,
            phase: 0,
            cursor: None,
        }
    }
}
/// A permission fallout's derived job for a message that no longer shows:
/// its chips leave and its reaction states count nothing (#51). Returns
/// true once done.
pub(super) fn run_permission_derived(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    task: &mut PermissionDerivedTask,
) -> Result<bool, ScopedRoomError> {
    reaction_states::forget_target(rows, topic, task.target, false)?;
    task.phase = 3;
    task.cursor = None;
    Ok(true)
}
