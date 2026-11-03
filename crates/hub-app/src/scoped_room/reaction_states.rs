//! #51: a Space or group reaction as one signed latest-state record per
//! (channel, target message, reacting account)
//! (`hub_core::room_scoped_reaction`), out of the writer lanes.
//!
//! # Rows
//!
//! Each state is one `room_scoped_reaction_states` row keyed
//! `topic ++ target ++ reactor`, with a `room_scoped_reaction_reactors` row
//! keyed `topic ++ reactor ++ target` beside it, so a reactor's loss reads
//! its own states only. The row holds the signed record and what this device
//! derived from it: the decrypted emoji set the chips count from and which
//! of them they count ([`StoredState`]). A record newer than the set it
//! holds is *pending* until this device's decrypt worker opens it. The
//! chips (`room_scoped_reaction_chips`) keep, per (target, emoji), how many
//! states count the emoji and the earliest of them, moved by the difference
//! between a state's old and new counted sets. Ordered counted-entry keys
//! beside the chips bound the read for their next earliest reactor.
//!
//! # Which states count
//!
//! A state is taken (`receive`) only when it verifies against its device in
//! its reactor's current manifest, names a message create of its own
//! channel this device holds, its reactor is a member who reads the channel
//! and holds `add_reactions`, and it is newer by `(revision, device)` than
//! the one held. The worker counts its emoji while the message shows
//! undeleted and the reactor still may react ([`reacts`]), every emoji; a
//! read shows [`super::MAX_SCOPED_REACTION_CHIPS`] of them, chosen from the counts
//! alone so every device holding the same states shows the same. A loss of a
//! reactor (a ban, a kick, a revoked role) recounts that reactor's states; a
//! permission change of a channel recounts the channel's -- in worker
//! chunks behind a cursor, never in the admission that records the loss.
//!
//! # Retention
//!
//! An empty set withdraws and stays while the message does, so a stale peer
//! cannot bring an older set back. A tombstone only stops a message's states
//! counting: a later-learned denial cutoff can take its effect away again, so
//! keeping the signed states is what lets every arrival order end alike
//! (C3-06). They go with a purge or a prune, and a departed reactor's with
//! its incarnation.

use std::collections::BTreeMap;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_permissions::RoomPermissions,
    room_scoped_reaction::{
        ReactedEmoji, ReactionSetPayload, RoomScopedReactionState, RoomScopedReactionStateUnsigned,
    },
};
use hub_room::GovernanceState;
use hub_store::{
    EMOJI_HASH_BYTES, REACTION_CHIPS_KEY_BYTES, REACTION_STATES_KEY_BYTES,
    RoomScopedIndexTable as Table, Store, decrypt_queue_key, reaction_chips_key,
    reaction_reactors_key, reaction_states_key,
};

use super::{
    ScopedReactionSummary, ScopedRoomError, ScopedRoomUseCases, governance,
    index::{IndexBatch, Rows},
};
use crate::StateInvalidationScope;

/// The decrypt queue state of a reaction state for the worker to derive:
/// `room ++ 3 ++ target ++ reactor`.
pub(super) const STATE_QUEUED: u8 = 3;
/// A channel whose every reaction state the worker judges again, from the
/// cursor its value holds: `room ++ 4 ++ topic ++ zero`.
pub(super) const CHANNEL_RECOUNT: u8 = 4;
/// One reactor whose states in a channel the worker judges again:
/// `room ++ 5 ++ topic ++ reactor`.
pub(super) const REACTOR_RECOUNT: u8 = 5;

/// A loss naming more subjects than this recounts the channel instead.
const RECOUNT_SUBJECTS: usize = 16;

const ZERO_ID: [u8; 32] = [0; 32];

fn corrupt() -> ScopedRoomError {
    hub_store::StoreError::Corrupt("room scoped reaction state row").into()
}

/// The key an emoji is filed under in the chips.
pub(super) fn emoji_hash(emoji: &str) -> [u8; EMOJI_HASH_BYTES] {
    let derived = blake3::derive_key("hub.room-scoped-reaction-emoji.v1", emoji.as_bytes());
    let mut hash = [0_u8; EMOJI_HASH_BYTES];
    hash.copy_from_slice(&derived[..EMOJI_HASH_BYTES]);
    hash
}

/// One emoji of a set as this device keeps it.
pub(super) type Entry = (String, u64);

/// A state row's value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StoredState {
    /// The record is newer than `set`.
    pub(super) pending: bool,
    /// Which of `set` the chips count, bit `i` for `set[i]`.
    pub(super) counted: u32,
    /// The decrypted set the chips count from.
    pub(super) set: Vec<Entry>,
    pub(super) record: RoomScopedReactionState,
}

impl StoredState {
    fn encode(&self) -> Result<Vec<u8>, ScopedRoomError> {
        let mut out = vec![u8::from(self.pending)];
        out.extend_from_slice(&self.counted.to_be_bytes());
        out.push(u8::try_from(self.set.len()).map_err(|_| corrupt())?);
        for (emoji, at) in &self.set {
            out.push(u8::try_from(emoji.len()).map_err(|_| corrupt())?);
            out.extend_from_slice(emoji.as_bytes());
            out.extend_from_slice(&at.to_be_bytes());
        }
        out.extend(encode_canonical_body(&self.record)?);
        Ok(out)
    }

    /// The derived prefix alone, and where the record starts.
    fn decode_prefix(bytes: &[u8]) -> Result<(bool, u32, Vec<Entry>, usize), ScopedRoomError> {
        let pending = match bytes.first() {
            Some(0) => false,
            Some(1) => true,
            _ => return Err(corrupt()),
        };
        let counted = u32::from_be_bytes(
            bytes
                .get(1..5)
                .ok_or_else(corrupt)?
                .try_into()
                .map_err(|_| corrupt())?,
        );
        let count = *bytes.get(5).ok_or_else(corrupt)?;
        let mut at = 6;
        let mut set = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let len = usize::from(*bytes.get(at).ok_or_else(corrupt)?);
            let emoji = bytes.get(at + 1..at + 1 + len).ok_or_else(corrupt)?;
            let time = bytes.get(at + 1 + len..at + 9 + len).ok_or_else(corrupt)?;
            set.push((
                String::from_utf8(emoji.to_vec()).map_err(|_| corrupt())?,
                u64::from_be_bytes(time.try_into().map_err(|_| corrupt())?),
            ));
            at += 9 + len;
        }
        Ok((pending, counted, set, at))
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        let (pending, counted, set, at) = Self::decode_prefix(bytes)?;
        Ok(Self {
            pending,
            counted,
            set,
            record: decode_canonical_body(&bytes[at..])?,
        })
    }

    /// The entries the chips count.
    pub(super) fn counted_entries(&self) -> Vec<Entry> {
        counted_of(self.counted, &self.set)
    }
}

fn counted_of(mask: u32, set: &[Entry]) -> Vec<Entry> {
    set.iter()
        .enumerate()
        .filter(|(index, _)| mask & (1 << index) != 0)
        .map(|(_, entry)| entry.clone())
        .collect()
}

/// A decrypted set as entries.
pub(super) fn entries_of(payload: &ReactionSetPayload, target_time_ms: u64) -> Vec<Entry> {
    payload
        .reactions
        .as_slice()
        .iter()
        .map(|reaction: &ReactedEmoji| {
            (
                reaction.emoji.as_str().to_owned(),
                reaction.reacted_at_ms.max(target_time_ms),
            )
        })
        .collect()
}

/// One emoji's chip on one message: how many states count it, the earliest
/// of them as `(reacted_at_ms, reactor)`, and the emoji.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Chip {
    count: u32,
    first: (u64, [u8; 32]),
    emoji: String,
}

impl Chip {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(44 + self.emoji.len());
        out.extend_from_slice(&self.count.to_be_bytes());
        out.extend_from_slice(&self.first.0.to_be_bytes());
        out.extend_from_slice(&self.first.1);
        out.extend_from_slice(self.emoji.as_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        if bytes.len() <= 44 {
            return Err(corrupt());
        }
        Ok(Self {
            count: u32::from_be_bytes(bytes[..4].try_into().map_err(|_| corrupt())?),
            first: (
                u64::from_be_bytes(bytes[4..12].try_into().map_err(|_| corrupt())?),
                bytes[12..44].try_into().map_err(|_| corrupt())?,
            ),
            emoji: String::from_utf8(bytes[44..].to_vec()).map_err(|_| corrupt())?,
        })
    }
}

fn prefix_range(prefix: &[u8], len: usize) -> (Vec<u8>, Vec<u8>) {
    let mut start = prefix.to_vec();
    start.resize(len, 0);
    let mut end = prefix.to_vec();
    end.resize(len, u8::MAX);
    (start, end)
}

fn pair(topic: RoomScopeId, target: RoomOperationId) -> Vec<u8> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(target.as_bytes());
    prefix
}

/// R5-A-01: each chip of a target once more, keyed in the order a read
/// chooses the shown ones -- the most counted, then the earliest reacted,
/// then the emoji's bytes -- so a read takes the first
/// [`super::MAX_SCOPED_REACTION_CHIPS`] and no more. The key is the target's
/// pair, a hash of all `0xff` (past every chip's), then `!count`, `first`
/// and the emoji; the value is the chip. Kept beside the chip in the same
/// table by [`write_chip`].
fn chip_rank_key(topic: RoomScopeId, target: RoomOperationId, chip: &Chip) -> Vec<u8> {
    let mut key = pair(topic, target);
    key.extend_from_slice(&[u8::MAX; EMOJI_HASH_BYTES]);
    key.extend_from_slice(&(!chip.count).to_be_bytes());
    key.extend_from_slice(&chip.first.0.to_be_bytes());
    key.extend_from_slice(&chip.first.1);
    key.extend_from_slice(chip.emoji.as_bytes());
    key
}

/// The range of `target`'s rank rows ([`chip_rank_key`]): a counted chip's
/// `!count` is never all `0xff`.
fn chip_rank_range(topic: RoomScopeId, target: RoomOperationId) -> (Vec<u8>, Vec<u8>) {
    let mut start = pair(topic, target);
    start.extend_from_slice(&[u8::MAX; EMOJI_HASH_BYTES]);
    let mut end = start.clone();
    end.extend_from_slice(&[u8::MAX; 4]);
    (start, end)
}

/// Replaces the chip `key` of `target`, `held` before, with `chip`, or
/// drops it, keeping its rank row ([`chip_rank_key`]) alongside.
fn write_chip(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    key: &[u8],
    held: Option<&Chip>,
    chip: Option<&Chip>,
) {
    if let Some(held) = held {
        rows.delete(Table::ReactionChips, &chip_rank_key(topic, target, held));
    }
    match chip {
        Some(chip) => {
            let value = chip.encode();
            rows.put(
                Table::ReactionChips,
                &chip_rank_key(topic, target, chip),
                value.clone(),
            );
            rows.put(Table::ReactionChips, key, value);
        }
        None => rows.delete(Table::ReactionChips, key),
    }
}

fn id_at(bytes: &[u8], at: usize) -> Result<[u8; 32], ScopedRoomError> {
    bytes
        .get(at..at + 32)
        .and_then(|id| id.try_into().ok())
        .ok_or_else(corrupt)
}

/// Whether `account_id` may react in `channel_id` under `state`: a member
/// who reads the channel and holds `add_reactions`.
pub(super) fn reacts(
    state: &GovernanceState,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> bool {
    state.is_member(account_id)
        && state.channel_lane_basis(channel_id, account_id).is_some()
        && state
            .channel_permissions(account_id, channel_id)
            .is_some_and(|held| held.contains(RoomPermissions::ADD_REACTIONS))
}

// ---------------------------------------------------------------------------
// Rows.
// ---------------------------------------------------------------------------

pub(super) fn get(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    reactor: AccountId,
) -> Result<Option<StoredState>, ScopedRoomError> {
    rows.get(
        Table::ReactionStates,
        &reaction_states_key(topic, target, reactor),
    )?
    .map(|raw| StoredState::decode(&raw))
    .transpose()
}

/// The index meta prefix of a message's summary row:
/// `SUMMARY ++ topic ++ target` -> `count(4) ++ digest(16)`.
const SUMMARY: &[u8] = b"hub.reaction-summary.v1";

/// What a peer compares to learn whether it holds the same states of one
/// message: how many, and the XOR of each state's 16-byte BLAKE3 of
/// (reactor, revision, device). XOR keeps it O(1) to move as one state
/// replaces another, and to read: one point read, no state decoded.
pub(super) type Summary = (u32, [u8; 16]);

fn summary_key(topic: RoomScopeId, target: RoomOperationId) -> Vec<u8> {
    let mut key = SUMMARY.to_vec();
    key.extend_from_slice(topic.as_bytes());
    key.extend_from_slice(target.as_bytes());
    key
}

fn state_digest(unsigned: &RoomScopedReactionStateUnsigned) -> [u8; 16] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.room-scoped-reaction-summary.v1");
    hasher.update(unsigned.reactor_account_id.as_bytes());
    hasher.update(&unsigned.revision.to_be_bytes());
    hasher.update(unsigned.device_id.as_bytes());
    let mut digest = [0_u8; 16];
    digest.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
    digest
}

fn decode_summary(raw: Option<Vec<u8>>) -> Summary {
    raw.filter(|raw| raw.len() == 20)
        .map_or((0, [0; 16]), |raw| {
            let mut digest = [0_u8; 16];
            digest.copy_from_slice(&raw[4..]);
            (u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]), digest)
        })
}

/// The summary of the states `store` holds of `target`.
pub(super) fn summary(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<Summary, ScopedRoomError> {
    Ok(decode_summary(store.room_scoped_index_get(
        Table::IndexMeta,
        &summary_key(topic, target),
    )?))
}

/// Moves `target`'s summary from holding `old` to holding `new`.
fn move_summary(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    old: Option<&RoomScopedReactionStateUnsigned>,
    new: Option<&RoomScopedReactionStateUnsigned>,
) -> Result<(), ScopedRoomError> {
    if old.map(|old| old.order()) == new.map(|new| new.order()) {
        return Ok(());
    }
    let key = summary_key(topic, target);
    let (mut count, mut digest) = decode_summary(rows.get(Table::IndexMeta, &key)?);
    for (state, add) in [(old, false), (new, true)] {
        if let Some(state) = state {
            count = if add {
                count.saturating_add(1)
            } else {
                count.saturating_sub(1)
            };
            for (byte, part) in digest.iter_mut().zip(state_digest(state)) {
                *byte ^= part;
            }
        }
    }
    if count == 0 {
        rows.delete(Table::IndexMeta, &key);
    } else {
        let mut value = count.to_be_bytes().to_vec();
        value.extend_from_slice(&digest);
        rows.put(Table::IndexMeta, &key, value);
    }
    Ok(())
}

pub(super) fn put(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    stored: &StoredState,
) -> Result<(), ScopedRoomError> {
    let unsigned = &stored.record.unsigned;
    let (target, reactor) = (
        unsigned.target_create_operation_id,
        unsigned.reactor_account_id,
    );
    let old = get(rows, topic, target, reactor)?;
    move_summary(
        rows,
        topic,
        target,
        old.as_ref().map(|old| &old.record.unsigned),
        Some(unsigned),
    )?;
    rows.put(
        Table::ReactionStates,
        &reaction_states_key(topic, target, reactor),
        stored.encode()?,
    );
    rows.put(
        Table::ReactionReactors,
        &reaction_reactors_key(topic, reactor, target),
        Vec::new(),
    );
    Ok(())
}

pub(super) fn delete(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    reactor: AccountId,
) -> Result<(), ScopedRoomError> {
    if let Some(old) = get(rows, topic, target, reactor)? {
        move_summary(rows, topic, target, Some(&old.record.unsigned), None)?;
    }
    rows.delete(
        Table::ReactionStates,
        &reaction_states_key(topic, target, reactor),
    );
    rows.delete(
        Table::ReactionReactors,
        &reaction_reactors_key(topic, reactor, target),
    );
    Ok(())
}

/// Queues the state of `reactor` on `target` for the worker.
pub(super) fn queue(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    target: RoomOperationId,
    reactor: AccountId,
) {
    rows.put(
        Table::DecryptQueue,
        &decrypt_queue_key(
            room_id,
            STATE_QUEUED,
            hub_core::ids::ChannelKeyEpochId::from_bytes(*target.as_bytes()),
            RoomOperationId::from_bytes(*reactor.as_bytes()),
        ),
        Vec::new(),
    );
}

/// The (target, reactor) a [`STATE_QUEUED`] row names.
pub(super) fn queued_of(key: &[u8]) -> Result<(RoomOperationId, AccountId), ScopedRoomError> {
    Ok((
        RoomOperationId::from_bytes(id_at(key, 33)?),
        AccountId::from_bytes(id_at(key, 65)?),
    ))
}

/// Queues every state of `target` for the worker, from after `cursor`, at
/// most `limit`: the last key queued while any may follow, `None` once none
/// is left.
pub(super) fn requeue_states(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    topic: RoomScopeId,
    target: RoomOperationId,
    cursor: Option<&[u8]>,
    limit: usize,
) -> Result<Option<Vec<u8>>, ScopedRoomError> {
    let (start, end) = prefix_range(&pair(topic, target), REACTION_STATES_KEY_BYTES);
    let from = cursor.map_or(start, after);
    let states = rows.range(Table::ReactionStates, &from, &end, limit)?;
    let mut last = None;
    for (key, _) in &states {
        queue(
            rows,
            room_id,
            target,
            AccountId::from_bytes(id_at(key, 64)?),
        );
        last = Some(key.clone());
    }
    Ok(if states.len() < limit { None } else { last })
}

fn after(key: &[u8]) -> Vec<u8> {
    let mut next = key.to_vec();
    next.push(0);
    next
}

/// Notes that `channels` of the room, or the whole channel for a `None`
/// reactor, are to be judged again by the worker (see the module doc).
pub(super) fn recount(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    topic: RoomScopeId,
    reactor: Option<AccountId>,
) {
    let (state, account) = match reactor {
        Some(reactor) => (REACTOR_RECOUNT, *reactor.as_bytes()),
        None => (CHANNEL_RECOUNT, ZERO_ID),
    };
    rows.put(
        Table::DecryptQueue,
        &decrypt_queue_key(
            room_id,
            state,
            hub_core::ids::ChannelKeyEpochId::from_bytes(*topic.as_bytes()),
            RoomOperationId::from_bytes(account),
        ),
        Vec::new(),
    );
}

/// The recounts a loss of `subjects` in `topic` makes: one per subject, or
/// the channel's for many.
pub(super) fn recount_losses(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    topic: RoomScopeId,
    subjects: &std::collections::BTreeSet<AccountId>,
) {
    if subjects.len() > RECOUNT_SUBJECTS {
        recount(rows, room_id, topic, None);
    } else {
        for subject in subjects {
            recount(rows, room_id, topic, Some(*subject));
        }
    }
}

/// One step of a recount row `marker`: queues at most `limit` states of
/// its channel or reactor after the cursor its value holds. Returns how
/// many it queued; the row leaves once none is left.
pub(super) fn run_recount(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    marker: &[u8],
    value: &[u8],
    limit: usize,
) -> Result<usize, ScopedRoomError> {
    let state = *marker.get(32).ok_or_else(corrupt)?;
    let topic = RoomScopeId::from_bytes(id_at(marker, 33)?);
    let reactor = AccountId::from_bytes(id_at(marker, 65)?);
    let (table, prefix) = if state == REACTOR_RECOUNT {
        let mut prefix = topic.as_bytes().to_vec();
        prefix.extend_from_slice(reactor.as_bytes());
        (Table::ReactionReactors, prefix)
    } else {
        (Table::ReactionStates, topic.as_bytes().to_vec())
    };
    let (start, end) = prefix_range(&prefix, REACTION_STATES_KEY_BYTES);
    let from = if value.is_empty() {
        start
    } else {
        after(value)
    };
    let found = rows.range(table, &from, &end, limit)?;
    for (key, _) in &found {
        let (target, reactor) = if state == REACTOR_RECOUNT {
            (RoomOperationId::from_bytes(id_at(key, 64)?), reactor)
        } else {
            (
                RoomOperationId::from_bytes(id_at(key, 32)?),
                AccountId::from_bytes(id_at(key, 64)?),
            )
        };
        queue(rows, room_id, target, reactor);
    }
    match found.last() {
        Some((key, _)) if found.len() == limit => {
            rows.put(Table::DecryptQueue, marker, key.clone())
        }
        _ => rows.delete(Table::DecryptQueue, marker),
    }
    Ok(found.len())
}

// ---------------------------------------------------------------------------
// Chips.
// ---------------------------------------------------------------------------

/// Makes the chips of `target` count `new` of `reactor`'s set in place of
/// `old`, what they counted. Every emoji of `new` is counted, whatever the
/// message holds: which [`super::MAX_SCOPED_REACTION_CHIPS`] it shows is chosen
/// when read ([`chips`]), so it never hangs on arrival order (R5-A-01).
/// Returns which of `set` -- `new` is a subset of it -- the chips now
/// count.
pub(super) fn count(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    reactor: AccountId,
    old: &[Entry],
    set: &[Entry],
    new: &[Entry],
) -> Result<u32, ScopedRoomError> {
    let first = |at: u64| (at, *reactor.as_bytes());
    for (emoji, at) in old {
        if new.iter().any(|(kept, time)| kept == emoji && time == at) {
            continue;
        }
        rows.delete(
            Table::ReactionChips,
            &counted_key(topic, target, emoji, *at, reactor),
        );
        let key = reaction_chips_key(topic, target, emoji_hash(emoji));
        let Some(chip) = rows
            .get(Table::ReactionChips, &key)?
            .map(|raw| Chip::decode(&raw))
            .transpose()?
        else {
            continue;
        };
        if chip.count <= 1 {
            write_chip(rows, topic, target, &key, Some(&chip), None);
            continue;
        }
        let earliest = if chip.first == first(*at) {
            earliest_counting(rows, topic, target, emoji)?.ok_or_else(corrupt)?
        } else {
            chip.first
        };
        let next = Chip {
            count: chip.count - 1,
            first: earliest,
            emoji: chip.emoji.clone(),
        };
        write_chip(rows, topic, target, &key, Some(&chip), Some(&next));
    }
    let mut mask = 0_u32;
    for (index, (emoji, at)) in set.iter().enumerate() {
        if !new.iter().any(|(wanted, _)| wanted == emoji) {
            continue;
        }
        let key = reaction_chips_key(topic, target, emoji_hash(emoji));
        let held = rows
            .get(Table::ReactionChips, &key)?
            .map(|raw| Chip::decode(&raw))
            .transpose()?;
        if old.iter().any(|(kept, time)| kept == emoji && time == at) && held.is_some() {
            mask |= 1 << index;
            continue;
        }
        rows.put(
            Table::ReactionChips,
            &counted_key(topic, target, emoji, *at, reactor),
            Vec::new(),
        );
        let chip = match &held {
            Some(chip) => Chip {
                count: chip.count.saturating_add(1),
                first: chip.first.min(first(*at)),
                emoji: chip.emoji.clone(),
            },
            None => Chip {
                count: 1,
                first: first(*at),
                emoji: emoji.clone(),
            },
        };
        write_chip(rows, topic, target, &key, held.as_ref(), Some(&chip));
        mask |= 1 << index;
    }
    Ok(mask)
}

// Descending time/reactor lets Rows::last merge pending deletes with a bounded
// reverse read. These keys extend the chip key; rank rows use a separate prefix.
fn counted_key(
    topic: RoomScopeId,
    target: RoomOperationId,
    emoji: &str,
    at: u64,
    reactor: AccountId,
) -> Vec<u8> {
    let mut key = reaction_chips_key(topic, target, emoji_hash(emoji)).to_vec();
    key.extend_from_slice(&(!at).to_be_bytes());
    key.extend(reactor.as_bytes().iter().map(|byte| !byte));
    key
}

fn earliest_counting(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    emoji: &str,
) -> Result<Option<(u64, [u8; 32])>, ScopedRoomError> {
    let prefix = reaction_chips_key(topic, target, emoji_hash(emoji));
    let (start, end) = prefix_range(&prefix, REACTION_CHIPS_KEY_BYTES + 40);
    rows.last(Table::ReactionChips, &start, &end)?
        .map(|(key, _)| {
            let at = !u64::from_be_bytes(
                key[REACTION_CHIPS_KEY_BYTES..REACTION_CHIPS_KEY_BYTES + 8]
                    .try_into()
                    .map_err(|_| corrupt())?,
            );
            let reactor = id_at(&key, REACTION_CHIPS_KEY_BYTES + 8)?.map(|byte| !byte);
            Ok((at, reactor))
        })
        .transpose()
}

/// The message `target` no longer shows undeleted: its chips leave and no
/// state counts anything, the states kept -- or, once `deleted`, gone too.
pub(super) fn forget_target(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    deleted: bool,
) -> Result<(), ScopedRoomError> {
    for (start, end) in [
        prefix_range(&pair(topic, target), REACTION_CHIPS_KEY_BYTES),
        chip_rank_range(topic, target),
    ] {
        for (key, _) in rows.range(Table::ReactionChips, &start, &end, usize::MAX)? {
            rows.delete(Table::ReactionChips, &key);
        }
    }
    let (start, end) = prefix_range(&pair(topic, target), REACTION_STATES_KEY_BYTES);
    for (key, value) in rows.range(Table::ReactionStates, &start, &end, usize::MAX)? {
        let reactor = AccountId::from_bytes(id_at(&key, 64)?);
        if deleted {
            delete(rows, topic, target, reactor)?;
            continue;
        }
        let mut stored = StoredState::decode(&value)?;
        if stored.counted != 0 {
            stored.counted = 0;
            put(rows, topic, &stored)?;
        }
    }
    Ok(())
}

/// Drops every state of `reactor` in `topic`, its counted emoji leaving the
/// chips (a purge).
pub(super) fn forget_reactor(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    reactor: AccountId,
) -> Result<(), ScopedRoomError> {
    let mut prefix = topic.as_bytes().to_vec();
    prefix.extend_from_slice(reactor.as_bytes());
    let (start, end) = prefix_range(&prefix, REACTION_STATES_KEY_BYTES);
    for (key, _) in rows.range(Table::ReactionReactors, &start, &end, usize::MAX)? {
        let target = RoomOperationId::from_bytes(id_at(&key, 64)?);
        if let Some(stored) = get(rows, topic, target, reactor)? {
            count(
                rows,
                topic,
                target,
                reactor,
                &stored.counted_entries(),
                &stored.set,
                &[],
            )?;
        }
        delete(rows, topic, target, reactor)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reads.
// ---------------------------------------------------------------------------

pub(super) fn stored(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    reactor: AccountId,
) -> Result<Option<StoredState>, ScopedRoomError> {
    store
        .room_scoped_index_get(
            Table::ReactionStates,
            &reaction_states_key(topic, target, reactor),
        )?
        .map(|raw| StoredState::decode(&raw))
        .transpose()
}

/// The chips `target` shows `account_id`: at most `limit` counted emoji,
/// chosen by count, then first reaction, then the emoji itself, each with
/// how many count it and whether `account_id`'s state does, in the order
/// each was first reacted with.
pub(super) fn chips(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    account_id: AccountId,
    limit: usize,
) -> Result<Vec<ScopedReactionSummary>, ScopedRoomError> {
    // Which chips show is a function of the counted states alone, never of
    // the order they came in: the rank rows hold them most counted first,
    // then earliest reacted, then by the emoji's bytes ([`chip_rank_key`]),
    // so the first `limit` are read and no more. Those shown keep the order
    // each was first reacted with.
    let (start, end) = chip_rank_range(topic, target);
    let mut chips = store
        .room_scoped_index_range(Table::ReactionChips, &start, &end, limit.saturating_add(1))?
        .into_iter()
        .filter(|(key, _)| key.len() > REACTION_CHIPS_KEY_BYTES)
        .take(limit)
        .map(|(_, value)| Chip::decode(&value))
        .collect::<Result<Vec<_>, _>>()?;
    if chips.is_empty() {
        return Ok(Vec::new());
    }
    chips.sort_by(|a, b| {
        a.first
            .cmp(&b.first)
            .then(a.emoji.as_bytes().cmp(b.emoji.as_bytes()))
    });
    let own = stored(store, topic, target, account_id)?
        .map(|own| own.counted_entries())
        .unwrap_or_default();
    Ok(chips
        .into_iter()
        .map(|chip| ScopedReactionSummary {
            reacted_by_me: own.iter().any(|(emoji, _)| *emoji == chip.emoji),
            emoji: chip.emoji,
            count: chip.count,
        })
        .collect())
}

/// Every account whose state counts `emoji` on `target`, in the order they
/// reacted with it, at most `limit`.
pub(super) fn reactors(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    emoji: &str,
    limit: usize,
) -> Result<Vec<AccountId>, ScopedRoomError> {
    let (start, end) = prefix_range(&pair(topic, target), REACTION_STATES_KEY_BYTES);
    let mut reactors = Vec::new();
    for (key, value) in
        store.room_scoped_index_range(Table::ReactionStates, &start, &end, usize::MAX)?
    {
        let (_, counted, set, _) = StoredState::decode_prefix(&value)?;
        if let Some((_, at)) = counted_of(counted, &set)
            .into_iter()
            .find(|(kept, _)| kept == emoji)
        {
            reactors.push((at, AccountId::from_bytes(id_at(&key, 64)?)));
        }
    }
    reactors.sort_unstable();
    Ok(reactors
        .into_iter()
        .take(limit)
        .map(|(_, account)| account)
        .collect())
}

/// The newest record of each (target, reactor) this device holds for
/// `targets` in `topic`, at most `limit`.
pub(super) fn records_for(
    store: &Store,
    topic: RoomScopeId,
    targets: &[RoomOperationId],
    limit: usize,
    cursor: Option<hub_core::room_scoped_session::RoomScopedReactionCursor>,
) -> Result<Vec<RoomScopedReactionState>, ScopedRoomError> {
    let mut records = Vec::new();
    for target in targets {
        if cursor.is_some_and(|cursor| *target < cursor.target) {
            continue;
        }
        let (mut start, end) = prefix_range(&pair(topic, *target), REACTION_STATES_KEY_BYTES);
        if let Some(cursor) = cursor.filter(|cursor| cursor.target == *target) {
            start = [pair(topic, *target).as_slice(), cursor.reactor.as_bytes()].concat();
        }
        for (_, value) in store.room_scoped_index_range(
            Table::ReactionStates,
            &start,
            &end,
            limit.saturating_sub(records.len()),
        )? {
            records.push(StoredState::decode(&value)?.record);
        }
        if records.len() >= limit {
            break;
        }
    }
    Ok(records)
}

/// Every reaction state `store` holds of `topic`, for tests.
#[cfg(test)]
pub(super) fn channel_records(
    store: &Store,
    topic: RoomScopeId,
) -> Result<Vec<RoomScopedReactionState>, ScopedRoomError> {
    let (start, end) = prefix_range(topic.as_bytes(), REACTION_STATES_KEY_BYTES);
    store
        .room_scoped_index_range(Table::ReactionStates, &start, &end, usize::MAX)?
        .into_iter()
        .map(|(_, value)| Ok(StoredState::decode(&value)?.record))
        .collect()
}

// ---------------------------------------------------------------------------
// Admission.
// ---------------------------------------------------------------------------

impl ScopedRoomUseCases {
    /// #51: takes the reaction states a peer sent for `room_id` (see the
    /// module doc's "Which states count"), each newer than the one held,
    /// and queues them for this device's decrypt worker. Returns the states
    /// taken, which a caller forwards. A state that does not verify or
    /// count is dropped, never an error.
    pub fn receive_reaction_states(
        &self,
        room_id: RoomId,
        states: Vec<RoomScopedReactionState>,
    ) -> Result<Vec<RoomScopedReactionState>, ScopedRoomError> {
        if states.is_empty() {
            return Ok(Vec::new());
        }
        let local = self.local_account_id()?;
        let mut manifests = BTreeMap::new();
        let owner = self.room_owner(room_id)?;
        let _guard = owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = governance::state(&self.app, room_id)?;
        let mut batch = IndexBatch::new(&self.app, room_id);
        let mut taken = Vec::new();
        let mut channels = std::collections::BTreeSet::new();
        for record in states {
            let unsigned = &record.unsigned;
            if unsigned.room_id != room_id
                || record.validate_shape().is_err()
                || !reacts(&state, unsigned.channel_id, unsigned.reactor_account_id)
                || state.membership(unsigned.reactor_account_id)
                    != Some(unsigned.membership_operation_id)
            {
                continue;
            }
            let Ok(topic) = unsigned.topic() else {
                continue;
            };
            let target = unsigned.target_create_operation_id;
            let reactor = unsigned.reactor_account_id;
            let Some(history) = state.channel_history(local, unsigned.channel_id) else {
                continue;
            };
            if !batch
                .reaction_target_in_history(target, unsigned.channel_id, &history)
                .is_ok_and(|shown| shown)
            {
                continue;
            }
            let manifest = manifests.entry(reactor).or_insert_with(|| {
                self.resolve_authority(room_id, reactor)
                    .ok()
                    .map(|authority| authority.current_manifest().clone())
            });
            let Some(manifest) = manifest.as_ref() else {
                continue;
            };
            if hub_crypto::verify_room_scoped_reaction_state(&record, manifest).is_err() {
                continue;
            }
            let held = get(batch.rows(), topic, target, reactor)?;
            // A held state of an earlier incarnation gives way to any of
            // the current one.
            if held.as_ref().is_some_and(|held| {
                held.record.unsigned.membership_operation_id == unsigned.membership_operation_id
                    && held.record.unsigned.order() >= unsigned.order()
            }) {
                continue;
            }
            let (counted, set) = held.map_or((0, Vec::new()), |held| (held.counted, held.set));
            put(
                batch.rows(),
                topic,
                &StoredState {
                    pending: true,
                    counted,
                    set,
                    record: record.clone(),
                },
            )?;
            queue(batch.rows(), room_id, target, reactor);
            channels.insert(unsigned.channel_id);
            taken.push(record);
        }
        if taken.is_empty() {
            return Ok(taken);
        }
        let delta = batch.into_delta()?;
        self.app.store().commit_room_scoped_index_deferred(&delta)?;
        drop(_guard);
        // Wakes the room's worker, which derives the states and publishes
        // the channels once their chips moved.
        if let Ok(account) = self.local_account_id() {
            let _ = self.app.publish_state_invalidation(
                account,
                channels
                    .into_iter()
                    .map(|channel_id| StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id,
                    }),
            );
        }
        Ok(taken)
    }

    /// #51: the reaction states this device holds of `targets` in
    /// `channel_id`, newest per (target, reactor), of the messages
    /// `reader`'s history shows, from the inclusive cursor. Reads at most one
    /// frame plus one lookahead record, regardless of the requested limit.
    pub fn reaction_states_for(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        reader: AccountId,
        targets: &[RoomOperationId],
        page: (
            Option<hub_core::room_scoped_session::RoomScopedReactionCursor>,
            usize,
        ),
    ) -> Result<Vec<RoomScopedReactionState>, ScopedRoomError> {
        let topic = super::index::channel_topic(room_id, channel_id)?;
        let state = governance::state(&self.app, room_id)?;
        let Some(history) = state.channel_history(reader, channel_id) else {
            return Ok(Vec::new());
        };
        let mut batch = IndexBatch::new(&self.app, room_id);
        let mut shown = Vec::with_capacity(targets.len());
        for target in targets {
            if let Some(found) = batch.reaction_target(*target)?
                && found.channel_id == channel_id
                && found.marks
                && history.shows(found.created_at_ms)
            {
                shown.push(*target);
            }
        }
        records_for(
            self.app.store(),
            topic,
            &shown,
            page.1
                .min(hub_core::room_scoped_session::ROOM_SCOPED_SESSION_REACTION_STATES + 1),
            page.0,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::BoundedBytes,
        ids::DeviceId,
        room_scoped_reaction::{
            ReactionStateExt, RoomScopedReactionStateUnsigned, SealedReactionSet,
        },
        wire::{Ed25519Signature, WireVersion},
    };

    fn stored_fixture() -> StoredState {
        StoredState {
            pending: true,
            counted: 0b10,
            set: vec![("👍".to_owned(), 5), ("🎉".to_owned(), 9)],
            record: RoomScopedReactionState {
                version: WireVersion::new(),
                unsigned: RoomScopedReactionStateUnsigned {
                    version: WireVersion::new(),
                    room_id: RoomId::from_bytes([1; 32]),
                    channel_id: RoomChannelId::from_bytes([2; 32]),
                    target_create_operation_id: RoomOperationId::from_bytes([3; 32]),
                    reactor_account_id: AccountId::from_bytes([4; 32]),
                    membership_operation_id: RoomOperationId::from_bytes([9; 32]),
                    device_id: DeviceId::from_bytes([5; 32]),
                    device_generation: 1,
                    revision: 2,
                    sealed: SealedReactionSet {
                        nonce: [6; 24],
                        ciphertext: BoundedBytes::new(vec![7; 40]).unwrap(),
                    },
                    ext: ReactionStateExt::default(),
                },
                device_signature: Ed25519Signature::from_bytes([8; 64]),
            },
        }
    }

    #[test]
    fn a_stored_state_round_trips_its_derived_prefix_and_record() {
        let stored = stored_fixture();
        let bytes = stored.encode().unwrap();
        assert_eq!(StoredState::decode(&bytes).unwrap(), stored);
        assert_eq!(stored.counted_entries(), vec![("🎉".to_owned(), 9)]);
    }
    #[test]
    fn removing_earliest_of_five_thousand_reactors_reads_bounded_rows() {
        let dir = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(dir.path())).unwrap();
        let room = RoomId::from_bytes([1; 32]);
        let topic = RoomScopeId::from_bytes([2; 32]);
        let target = RoomOperationId::from_bytes([3; 32]);
        let reactor = |n: u64| {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            AccountId::from_bytes(id)
        };
        let mut batch = IndexBatch::new(&app, room);
        for n in 1..=5_000 {
            let set = vec![("test".to_owned(), n)];
            count(batch.rows(), topic, target, reactor(n), &[], &set, &set).unwrap();
        }
        app.store()
            .commit_room_scoped_index(&batch.finish().unwrap().rows)
            .unwrap();
        let metrics = app.scoped_room_runtime.index_knobs();
        metrics.take_permission_rows();
        let mut batch = IndexBatch::new(&app, room);
        // Two removals in one batch also cover pending deletes above the stored minimum.
        for n in 1..=2 {
            count(
                batch.rows(),
                topic,
                target,
                reactor(n),
                &[("test".to_owned(), n)],
                &[],
                &[],
            )
            .unwrap();
        }
        assert!(metrics.take_permission_rows() <= 5);
        let key = reaction_chips_key(topic, target, emoji_hash("test"));
        let chip = Chip::decode(
            &batch
                .rows()
                .get(Table::ReactionChips, &key)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(chip.count, 4_998);
        assert_eq!(chip.first, (3, *reactor(3).as_bytes()));
        app.store()
            .commit_room_scoped_index(&batch.finish().unwrap().rows)
            .unwrap();
        let mut batch = IndexBatch::new(&app, room);
        forget_target(batch.rows(), topic, target, true).unwrap();
        app.store()
            .commit_room_scoped_index(&batch.finish().unwrap().rows)
            .unwrap();
        assert!(
            app.store()
                .room_scoped_index_range(Table::ReactionChips, &[], &[255; 256], usize::MAX)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn three_hundred_reactors_converge_through_bounded_wire_pages() {
        use super::super::{reaction_sync, sync::WriterQueue};
        use hub_core::room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind};
        let directory = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("reaction-pages");
        let identity = app
            .create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap()
            .account()
            .identity();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let device = unlocked.signing_device();
        let rooms = app.scoped_rooms();
        let room = rooms.create_space(device, "pages", 1_000).unwrap().room_id;
        let channel = rooms
            .create_channel(device, room, "general", 1_100)
            .unwrap();
        let target = rooms
            .send_text(device, room, channel, "react", 1_200)
            .unwrap()
            .operation_id;
        let mut prototype = stored_fixture();
        prototype.record.unsigned.room_id = room;
        prototype.record.unsigned.channel_id = channel;
        prototype.record.unsigned.target_create_operation_id = target;
        let topic = prototype.record.unsigned.topic().unwrap();
        let mut batch = IndexBatch::new(&app, room);
        let mut expected = BTreeMap::new();
        // Seed retained rows to isolate catch-up from provisioning 300 accounts.
        for n in 1..=300_u32 {
            let mut stored = prototype.clone();
            let mut id = [0x91; 32];
            id[..4].copy_from_slice(&n.to_be_bytes());
            let reactor = AccountId::from_bytes(id);
            stored.record.unsigned.reactor_account_id = reactor;
            put(batch.rows(), topic, &stored).unwrap();
            expected.insert(reactor, stored.record);
        }
        app.store()
            .commit_room_scoped_index(&batch.finish().unwrap().rows)
            .unwrap();
        let reader = identity.account_id();
        assert_eq!(
            rooms
                .reaction_states_for(room, channel, reader, &[target], (None, usize::MAX))
                .unwrap()
                .len(),
            65
        );
        let (queue, mut answers) = WriterQueue::new_for_test();
        let mut budget = reaction_sync::AnswerBudget::default();
        let mut targets = vec![(target, Some((0, [0; 16])))];
        let mut cursor = None;
        let mut received = BTreeMap::new();
        let mut pages = 0;
        loop {
            reaction_sync::serve(
                &app,
                room,
                reader,
                &queue,
                topic,
                &targets,
                &mut budget,
                cursor,
            );
            let answer = answers.try_recv().unwrap().frame;
            assert!(answers.try_recv().is_err(), "one bounded frame per page");
            let decoded: RoomScopedFrame =
                decode_canonical_body(&encode_canonical_body(&answer).unwrap()).unwrap();
            let RoomScopedFrameKind::ReactionStates { states, next, .. } = decoded.kind else {
                unreachable!()
            };
            for record in states.into_inner() {
                assert!(
                    received
                        .insert(record.unsigned.reactor_account_id, record)
                        .is_none()
                );
            }
            pages += 1;
            assert!(pages <= 5, "catch-up makes progress");
            let Some(next) = next else { break };
            let want = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::ReactionStatesWant {
                    topic,
                    targets: next.targets,
                    cursor: Some(next.cursor),
                    ext: Default::default(),
                },
            };
            let decoded: RoomScopedFrame =
                decode_canonical_body(&encode_canonical_body(&want).unwrap()).unwrap();
            let RoomScopedFrameKind::ReactionStatesWant {
                cursor: after,
                targets: wanted,
                ..
            } = decoded.kind
            else {
                unreachable!()
            };
            targets = wanted
                .as_slice()
                .iter()
                .map(|summary| (summary.target, Some((summary.count, summary.digest))))
                .collect();
            cursor = after;
        }
        assert_eq!(pages, 5);
        assert_eq!(received, expected);
    }
}
