//! Polls in a Space or group channel: the stored definition, the latest vote
//! of each account, the tally and the author's early end, out of the writer
//! lanes.
//!
//! # Rows
//!
//! [`Table::PollDefinitions`] holds one signed definition per (channel,
//! target message) together with the payload this device opened from it, so
//! a read never needs the epoch key again. [`Table::PollVotes`] holds one
//! signed latest-state vote per (channel, target, voter): the derived prefix
//! is the choice set this device counted, and [`Table::PollVoters`] is the
//! same vote keyed by voter so a member loss touches only the polls that
//! member voted in. [`Table::PollTallies`] keeps one small row per (channel,
//! target), moved by the difference between a voter's old and new counted
//! choices -- a read is a point read, never a scan of the voters.
//! [`Table::PollEnds`] keeps the author's earliest early end.
//!
//! # Which votes count
//!
//! The newest vote of each voter is kept by order alone. It counts while its
//! voter is a member whose current membership is the state's, who reads the
//! channel and holds `add_reactions` (the vote is *eligible*), and whose
//! signed `voted_at_ms` is not after the poll's effective end plus the
//! existing clock-skew allowance; a vote cast after the end is kept and
//! counts nothing, so every arrival order gives one tally. A target that is
//! hidden or deleted shows no card: the mask is read-time, the counts stay
//! for a restore. An empty choice set withdraws the vote and stays while the
//! message does, so a stale peer cannot bring an older vote back. The want
//! summary covers eligible votes only, the set a peer would admit now.
//!
//! A definition or an end is judged at the time it was signed: its author's
//! incarnation, current or ended after it, so a record keeps its effect when
//! its author leaves.
//!
//! # Cleanup
//!
//! A member loss removes that member's votes and their tally contribution
//! from the polls it voted in, through the reverse index, in bounded pages.
//! A target deletion removes the definition, every vote, the tally and the
//! end. A permission change recounts the affected voter or channel; a
//! definition or end change recounts one target. Every job is a cursor in
//! the decrypt queue, so each transaction commits a page.

use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "scale-lab")]
use std::sync::atomic::{AtomicUsize, Ordering};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    direct_message::POLL_OPTIONS,
    ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    room_scoped_poll::{
        PollDefinitionPayload, PollVotePayload, RoomScopedPollDefinitionState,
        RoomScopedPollEndState, RoomScopedPollVoteState, RoomScopedPollVoteStateUnsigned,
    },
    room_scoped_session::{RoomScopedPollStatePage, RoomScopedPollVotes},
};
use hub_room::GovernanceState;
use hub_store::{
    RoomScopedIndexTable as Table, Store, decrypt_queue_key, poll_definitions_key,
    poll_tallies_key, poll_voters_key, poll_votes_key,
};

use super::{
    ScopedRoomError, ScopedRoomUseCases,
    index::{IndexBatch, Rows},
    reaction_states,
};

/// One voter's votes leave in bounded pages: `room ++ 12 ++ topic ++ voter`.
/// The poll jobs take states 12 to 16 of the decrypt queue; state 11 is an
/// attachment release row (`super::derived`'s `RELEASE`).
pub(super) const VOTER_DROP: u8 = 12;
/// One target's poll rows leave in bounded pages:
/// `room ++ 13 ++ topic ++ target`.
pub(super) const TARGET_DROP: u8 = 13;
/// One target's votes are judged again, from the cursor its value holds:
/// `room ++ 14 ++ topic ++ target`.
pub(super) const TARGET_RECOUNT: u8 = 14;
/// One voter's votes are judged again through the reverse index:
/// `room ++ 15 ++ topic ++ voter`.
pub(super) const VOTER_RECOUNT: u8 = 15;
/// Every vote of a channel is judged again:
/// `room ++ 16 ++ topic ++ zero`.
pub(super) const CHANNEL_RECOUNT: u8 = 16;

const HIDDEN: &[u8] = b"hub.poll-hidden.v1";
const SUMMARY: &[u8] = b"hub.poll-vote-summary.v1";
const ZERO_ID: [u8; 32] = [0; 32];

/// The store point reads a rendered poll card made since the last reset.
#[cfg(feature = "scale-lab")]
static POLL_VIEW_READS: AtomicUsize = AtomicUsize::new(0);

/// Resets the rendered-card read counter.
#[cfg(feature = "scale-lab")]
pub fn lab_poll_view_reads_reset() {
    POLL_VIEW_READS.store(0, Ordering::Relaxed);
}

/// How many store point reads the rendered-card path made since the reset.
#[cfg(feature = "scale-lab")]
pub fn lab_poll_view_reads() -> usize {
    POLL_VIEW_READS.load(Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    static FAIL_DEFINITIONS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes every poll definition this thread builds fail, as a seal or
/// signing error would.
#[cfg(test)]
pub(super) fn fail_definitions(fail: bool) {
    FAIL_DEFINITIONS.with(|cell| cell.set(fail));
}

/// Whether [`fail_definitions`] is on for this thread.
#[cfg(test)]
pub(super) fn definitions_fail() -> bool {
    FAIL_DEFINITIONS.with(std::cell::Cell::get)
}

fn corrupt() -> ScopedRoomError {
    hub_store::StoreError::Corrupt("room scoped poll row").into()
}

fn pair(topic: RoomScopeId, target: RoomOperationId) -> Vec<u8> {
    let mut pair = topic.as_bytes().to_vec();
    pair.extend_from_slice(target.as_bytes());
    pair
}

fn after(key: &[u8]) -> Vec<u8> {
    let mut next = key.to_vec();
    next.push(0);
    next
}

pub(super) fn pair_range(topic: RoomScopeId, target: RoomOperationId) -> (Vec<u8>, Vec<u8>) {
    (
        pair(topic, target),
        [pair(topic, target), vec![255; 64]].concat(),
    )
}

fn id_at(bytes: &[u8], at: usize) -> Result<[u8; 32], ScopedRoomError> {
    bytes
        .get(at..at + 32)
        .and_then(|id| id.try_into().ok())
        .ok_or_else(corrupt)
}

// ---------------------------------------------------------------------------
// Rows.
// ---------------------------------------------------------------------------

/// A stored definition: the payload this device opened, and the signed
/// record it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StoredDefinition {
    pub(super) payload: PollDefinitionPayload,
    pub(super) record: RoomScopedPollDefinitionState,
}

impl StoredDefinition {
    fn encode(&self) -> Result<Vec<u8>, ScopedRoomError> {
        let payload = encode_canonical_body(&self.payload)?;
        let mut out = u16::try_from(payload.len())
            .map_err(|_| corrupt())?
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(&payload);
        out.extend_from_slice(&encode_canonical_body(&self.record)?);
        Ok(out)
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        let len = bytes
            .get(..2)
            .map(|len| usize::from(u16::from_be_bytes([len[0], len[1]])))
            .ok_or_else(corrupt)?;
        let payload = bytes.get(2..2 + len).ok_or_else(corrupt)?;
        Ok(Self {
            payload: decode_canonical_body(payload)?,
            record: decode_canonical_body(&bytes[2 + len..])?,
        })
    }

    /// The 16-byte digest a peer compares to learn whether it holds this
    /// definition: the first half of its state id.
    pub(super) fn digest(&self) -> Result<[u8; 16], ScopedRoomError> {
        let mut digest = [0_u8; 16];
        digest.copy_from_slice(&self.record.state_id()?[..16]);
        Ok(digest)
    }
}

/// The definition the local author's poll message commits with, in the same
/// write as the message.
pub(super) struct OwnDefinition {
    pub(super) topic: RoomScopeId,
    pub(super) target: RoomOperationId,
    pub(super) stored: StoredDefinition,
}

/// A stored vote: the counted choices, the voter's whole current choice
/// set, and whether the vote is eligible -- its voter a current member under
/// the vote's membership who reads the channel and holds `add_reactions` --
/// which is what the want summary covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StoredVote {
    pub(super) counted: u16,
    pub(super) choices: u16,
    pub(super) eligible: bool,
    pub(super) record: RoomScopedPollVoteState,
}

impl StoredVote {
    fn encode(&self) -> Result<Vec<u8>, ScopedRoomError> {
        let mut out = self.counted.to_be_bytes().to_vec();
        out.extend_from_slice(&self.choices.to_be_bytes());
        out.push(u8::from(self.eligible));
        out.extend_from_slice(&encode_canonical_body(&self.record)?);
        Ok(out)
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        if bytes.len() < 5 || bytes[4] > 1 {
            return Err(corrupt());
        }
        Ok(Self {
            counted: u16::from_be_bytes([bytes[0], bytes[1]]),
            choices: u16::from_be_bytes([bytes[2], bytes[3]]),
            eligible: bytes[4] == 1,
            record: decode_canonical_body(&bytes[5..])?,
        })
    }
}

/// One poll's counts: how many counted voters chose each option, how many
/// voters count, and the earliest end this device holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Tally {
    pub(super) option_count: u8,
    pub(super) counts: [u32; POLL_OPTIONS],
    pub(super) voters: u32,
    pub(super) ended_at_ms: u64,
}

impl Tally {
    fn zero(option_count: u8) -> Self {
        Self {
            option_count,
            counts: [0; POLL_OPTIONS],
            voters: 0,
            ended_at_ms: 0,
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.option_count];
        for count in self.counts {
            out.extend_from_slice(&count.to_be_bytes());
        }
        out.extend_from_slice(&self.voters.to_be_bytes());
        out.extend_from_slice(&self.ended_at_ms.to_be_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        if bytes.len() != 1 + 4 * POLL_OPTIONS + 4 + 8 {
            return Err(corrupt());
        }
        let mut counts = [0_u32; POLL_OPTIONS];
        for (index, count) in counts.iter_mut().enumerate() {
            let at = 1 + index * 4;
            *count = u32::from_be_bytes(bytes[at..at + 4].try_into().map_err(|_| corrupt())?);
        }
        let at = 1 + 4 * POLL_OPTIONS;
        Ok(Self {
            option_count: bytes[0],
            counts,
            voters: u32::from_be_bytes(bytes[at..at + 4].try_into().map_err(|_| corrupt())?),
            ended_at_ms: u64::from_be_bytes(
                bytes[at + 4..at + 12].try_into().map_err(|_| corrupt())?,
            ),
        })
    }

    /// Moves the counts from holding `old` to holding `new`, over every
    /// option bit, so a definition that changes the option count leaves no
    /// stale count behind.
    fn apply_diff(&mut self, old: u16, new: u16) {
        for option in 0..POLL_OPTIONS {
            let bit = 1 << option;
            match (old & bit != 0, new & bit != 0) {
                (true, false) => self.counts[option] = self.counts[option].saturating_sub(1),
                (false, true) => self.counts[option] = self.counts[option].saturating_add(1),
                _ => {}
            }
        }
        match (old == 0, new == 0) {
            (true, false) => self.voters = self.voters.saturating_add(1),
            (false, true) => self.voters = self.voters.saturating_sub(1),
            _ => {}
        }
    }
}

pub(super) fn definition(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<Option<StoredDefinition>, ScopedRoomError> {
    rows.get(Table::PollDefinitions, &poll_definitions_key(topic, target))?
        .map(|raw| StoredDefinition::decode(&raw))
        .transpose()
}

pub(super) fn definition_store(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<Option<StoredDefinition>, ScopedRoomError> {
    store
        .room_scoped_index_get(Table::PollDefinitions, &poll_definitions_key(topic, target))?
        .map(|raw| StoredDefinition::decode(&raw))
        .transpose()
}

pub(super) fn put_definition(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    stored: &StoredDefinition,
) -> Result<(), ScopedRoomError> {
    rows.put(
        Table::PollDefinitions,
        &poll_definitions_key(topic, target),
        stored.encode()?,
    );
    let option_count = u8::try_from(stored.payload.options.len()).map_err(|_| corrupt())?;
    // A replacing definition sets its own option count; its caller queues
    // the target's recount, which judges every vote against it.
    let mut held = tally(rows, topic, target)?.unwrap_or_else(|| Tally::zero(option_count));
    held.option_count = option_count;
    put_tally(rows, topic, target, &held);
    Ok(())
}

pub(super) fn tally(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<Option<Tally>, ScopedRoomError> {
    rows.get(Table::PollTallies, &poll_tallies_key(topic, target))?
        .map(|raw| Tally::decode(&raw))
        .transpose()
}

pub(super) fn tally_store(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<Option<Tally>, ScopedRoomError> {
    store
        .room_scoped_index_get(Table::PollTallies, &poll_tallies_key(topic, target))?
        .map(|raw| Tally::decode(&raw))
        .transpose()
}

fn put_tally(rows: &mut Rows<'_>, topic: RoomScopeId, target: RoomOperationId, tally: &Tally) {
    rows.put(
        Table::PollTallies,
        &poll_tallies_key(topic, target),
        tally.encode(),
    );
}

pub(super) fn vote(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    voter: AccountId,
) -> Result<Option<StoredVote>, ScopedRoomError> {
    rows.get(Table::PollVotes, &poll_votes_key(topic, target, voter))?
        .map(|raw| StoredVote::decode(&raw))
        .transpose()
}

/// The vote a target holds for `voter`, counted or not.
pub(super) fn stored_vote(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    voter: AccountId,
) -> Result<Option<StoredVote>, ScopedRoomError> {
    store
        .room_scoped_index_get(Table::PollVotes, &poll_votes_key(topic, target, voter))?
        .map(|raw| StoredVote::decode(&raw))
        .transpose()
}

/// The effective end of a poll: the earlier of its scheduled and its
/// author's early end, `None` when neither exists.
pub(super) fn effective_end(definition: &PollDefinitionPayload, tally: &Tally) -> Option<u64> {
    match (
        definition.ends_at_ms,
        (tally.ended_at_ms != 0).then_some(tally.ended_at_ms),
    ) {
        (Some(scheduled), Some(author)) => Some(scheduled.min(author)),
        (Some(scheduled), None) => Some(scheduled),
        (None, Some(author)) => Some(author),
        (None, None) => None,
    }
}

/// Whether a vote cast at `voted_at_ms` still counts against `end`.
pub(super) fn before_end(end: Option<u64>, voted_at_ms: u64) -> bool {
    end.is_none_or(|end| voted_at_ms <= end.saturating_add(ALLOWED_CLOCK_SKEW_MS))
}

/// Whether `choices` fit a poll of `option_count` options: no bit past the
/// options and, for a single-choice poll, at most one set bit.
pub(super) fn choices_fit(choices: u16, option_count: u8, multiple: bool) -> bool {
    let options = u16::from(option_count).min(POLL_OPTIONS as u16);
    let allowed = if options >= 16 {
        u16::MAX
    } else {
        (1 << options) - 1
    };
    choices & !allowed == 0 && (multiple || choices.count_ones() <= 1)
}

/// Masks `target`'s poll card while the message does not show undeleted;
/// the signed rows stay so a later restore shows the same counts.
pub(super) fn hide_target(rows: &mut Rows<'_>, topic: RoomScopeId, target: RoomOperationId) {
    rows.put(
        Table::IndexMeta,
        &[HIDDEN, pair(topic, target).as_slice()].concat(),
        vec![1],
    );
}

/// Shows `target`'s poll card again.
pub(super) fn unhide_target(rows: &mut Rows<'_>, topic: RoomScopeId, target: RoomOperationId) {
    rows.delete(
        Table::IndexMeta,
        &[HIDDEN, pair(topic, target).as_slice()].concat(),
    );
}

fn summary_key(topic: RoomScopeId, target: RoomOperationId) -> Vec<u8> {
    [SUMMARY, pair(topic, target).as_slice()].concat()
}

fn vote_digest(unsigned: &RoomScopedPollVoteStateUnsigned) -> [u8; 16] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.room-scoped-poll-summary.v1");
    hasher.update(unsigned.voter_account_id.as_bytes());
    hasher.update(&unsigned.revision.to_be_bytes());
    hasher.update(unsigned.device_id.as_bytes());
    let mut digest = [0_u8; 16];
    digest.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
    digest
}

fn decode_summary(raw: Option<Vec<u8>>) -> (u32, [u8; 16]) {
    raw.filter(|raw| raw.len() == 20)
        .map_or((0, [0; 16]), |raw| {
            let mut digest = [0_u8; 16];
            digest.copy_from_slice(&raw[4..]);
            (u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]), digest)
        })
}

pub(super) fn summary(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<(u32, [u8; 16]), ScopedRoomError> {
    Ok(decode_summary(store.room_scoped_index_get(
        Table::IndexMeta,
        &summary_key(topic, target),
    )?))
}

fn move_summary(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    old: Option<&RoomScopedPollVoteStateUnsigned>,
    new: Option<&RoomScopedPollVoteStateUnsigned>,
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
            for (byte, part) in digest.iter_mut().zip(vote_digest(state)) {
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

/// Stores `stored` in place of the vote this device held, moving the tally
/// from its old counted choices to its new ones.
pub(super) fn put_vote(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    stored: &StoredVote,
) -> Result<(), ScopedRoomError> {
    let voter = stored.record.unsigned.voter_account_id;
    let old = vote(rows, topic, target, voter)?;
    let Some(mut tally) = tally(rows, topic, target)? else {
        return Err(corrupt());
    };
    tally.apply_diff(old.as_ref().map_or(0, |old| old.counted), stored.counted);
    put_tally(rows, topic, target, &tally);
    move_summary(
        rows,
        topic,
        target,
        old.as_ref()
            .filter(|old| old.eligible)
            .map(|old| &old.record.unsigned),
        stored.eligible.then_some(&stored.record.unsigned),
    )?;
    rows.put(
        Table::PollVotes,
        &poll_votes_key(topic, target, voter),
        stored.encode()?,
    );
    rows.put(
        Table::PollVoters,
        &poll_voters_key(topic, voter, target),
        Vec::new(),
    );
    Ok(())
}

pub(super) fn delete_vote(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    voter: AccountId,
) -> Result<(), ScopedRoomError> {
    if let Some(old) = vote(rows, topic, target, voter)? {
        if let Some(mut tally) = tally(rows, topic, target)? {
            tally.apply_diff(old.counted, 0);
            put_tally(rows, topic, target, &tally);
        }
        if old.eligible {
            move_summary(rows, topic, target, Some(&old.record.unsigned), None)?;
        }
    }
    rows.delete(Table::PollVotes, &poll_votes_key(topic, target, voter));
    rows.delete(Table::PollVoters, &poll_voters_key(topic, voter, target));
    Ok(())
}

/// Stores `record` when it is earlier than the end this device holds and
/// returns whether it was.
pub(super) fn put_end(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    record: &RoomScopedPollEndState,
) -> Result<bool, ScopedRoomError> {
    let ended = record.unsigned.ended_at_ms;
    let mut tally = tally(rows, topic, target)?.ok_or_else(corrupt)?;
    if tally.ended_at_ms != 0 && tally.ended_at_ms <= ended {
        return Ok(false);
    }
    tally.ended_at_ms = ended;
    put_tally(rows, topic, target, &tally);
    rows.put(
        Table::PollEnds,
        &poll_tallies_key(topic, target),
        encode_canonical_body(record)?,
    );
    Ok(true)
}

// ---------------------------------------------------------------------------
// Counting.
// ---------------------------------------------------------------------------

/// Whether a vote of `voter` under `membership` is eligible under `state`
/// for `channel`: the voter is a member under that membership, reads the
/// channel and still holds `add_reactions`. Whether the target shows is a
/// read-time mask, never part of the count.
pub(super) fn counts(
    state: &GovernanceState,
    channel: RoomChannelId,
    voter: AccountId,
    membership: RoomOperationId,
) -> bool {
    state.membership(voter) == Some(membership) && reaction_states::reacts(state, channel, voter)
}

/// Whether `author` signed a definition or an end under `membership` while
/// that membership was live: it is the author's current one, or an
/// incarnation of the author that no denial ended before `at_ms`. A
/// definition has no time of its own (`None`) and is judged by its
/// incarnation alone. Judged at the record's time, like other latest-state
/// records, so a record keeps its effect when its author leaves.
pub(super) fn signed_while_member(
    state: &GovernanceState,
    author: AccountId,
    membership: RoomOperationId,
    at_ms: Option<u64>,
) -> bool {
    if state.membership(author) == Some(membership) {
        return true;
    }
    if !state.founds_incarnation(membership, author) {
        return false;
    }
    let ended_at = state
        .denials_of(author)
        .filter(|(_, denial)| denial.ended.contains(&membership))
        .filter_map(|(denial_id, _)| state.created_at(denial_id))
        .min();
    match (ended_at, at_ms) {
        (Some(ended), Some(at)) => at <= ended,
        _ => true,
    }
}

/// Recomputes one vote's counted choices against the definition, end and
/// standings the caller supplies.
#[allow(clippy::too_many_arguments)]
pub(super) fn recount_vote(
    rows: &mut Rows<'_>,
    state: &GovernanceState,
    topic: RoomScopeId,
    target: RoomOperationId,
    voter: AccountId,
) -> Result<Option<RoomChannelId>, ScopedRoomError> {
    let Some(mut stored) = vote(rows, topic, target, voter)? else {
        return Ok(None);
    };
    let channel = stored.record.unsigned.channel_id;
    let Some(definition) = definition(rows, topic, target)? else {
        return Ok(Some(channel));
    };
    let Some(held) = tally(rows, topic, target)? else {
        return Ok(Some(channel));
    };
    let end = effective_end(&definition.payload, &held);
    let eligible = counts(
        state,
        channel,
        voter,
        stored.record.unsigned.membership_operation_id,
    );
    let counted = if eligible
        && choices_fit(
            stored.choices,
            held.option_count,
            definition.payload.multiple,
        )
        && before_end(end, stored.record.unsigned.voted_at_ms)
    {
        stored.choices
    } else {
        0
    };
    if counted == stored.counted && eligible == stored.eligible {
        return Ok(Some(channel));
    }
    if counted != stored.counted {
        let mut tally = held;
        tally.apply_diff(stored.counted, counted);
        put_tally(rows, topic, target, &tally);
    }
    if eligible != stored.eligible {
        let unsigned = &stored.record.unsigned;
        move_summary(
            rows,
            topic,
            target,
            stored.eligible.then_some(unsigned),
            eligible.then_some(unsigned),
        )?;
    }
    stored.counted = counted;
    stored.eligible = eligible;
    rows.put(
        Table::PollVotes,
        &poll_votes_key(topic, target, voter),
        stored.encode()?,
    );
    Ok(Some(channel))
}

// ---------------------------------------------------------------------------
// Reads.
// ---------------------------------------------------------------------------

/// One option of a poll card, as this reader sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPollOption {
    pub text: String,
    pub count: u32,
    pub chosen: bool,
}

/// A poll card's read model: the definition, the tally and the reader's own
/// vote, from three point reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPollView {
    pub question: String,
    pub options: Vec<ScopedPollOption>,
    pub multiple: bool,
    pub show_voters: bool,
    pub ends_at_ms: Option<u64>,
    pub ended_at_ms: Option<u64>,
    pub total_votes: u32,
    pub my_choices: u16,
    pub can_vote: bool,
    pub can_end: bool,
}

impl ScopedPollView {
    /// The placeholder a message read sets where the marker sits; the read
    /// pass replaces it with the card or clears it.
    pub(super) fn unresolved() -> Self {
        Self {
            question: String::new(),
            options: Vec::new(),
            multiple: false,
            show_voters: false,
            ends_at_ms: None,
            ended_at_ms: None,
            total_votes: 0,
            my_choices: 0,
            can_vote: false,
            can_end: false,
        }
    }
}

/// The card `reader` sees on `target`, or `None` for a message without a
/// stored definition, a hidden target, or a definition this device cannot
/// show.
#[allow(clippy::too_many_arguments)]
pub(super) fn view(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    reader: AccountId,
    author: AccountId,
    state: &GovernanceState,
    channel: RoomChannelId,
) -> Result<Option<ScopedPollView>, ScopedRoomError> {
    #[cfg(feature = "scale-lab")]
    POLL_VIEW_READS.fetch_add(1, Ordering::Relaxed);
    if store
        .room_scoped_index_get(
            Table::IndexMeta,
            &[HIDDEN, pair(topic, target).as_slice()].concat(),
        )?
        .is_some()
    {
        return Ok(None);
    }
    #[cfg(feature = "scale-lab")]
    POLL_VIEW_READS.fetch_add(1, Ordering::Relaxed);
    let Some(definition) = store
        .room_scoped_index_get(Table::PollDefinitions, &poll_definitions_key(topic, target))?
        .map(|raw| StoredDefinition::decode(&raw))
        .transpose()?
    else {
        return Ok(None);
    };
    #[cfg(feature = "scale-lab")]
    POLL_VIEW_READS.fetch_add(1, Ordering::Relaxed);
    let tally = store
        .room_scoped_index_get(Table::PollTallies, &poll_tallies_key(topic, target))?
        .map(|raw| Tally::decode(&raw))
        .transpose()?
        .unwrap_or_else(|| {
            Tally::zero(u8::try_from(definition.payload.options.len()).unwrap_or(0))
        });
    #[cfg(feature = "scale-lab")]
    POLL_VIEW_READS.fetch_add(1, Ordering::Relaxed);
    let own = store
        .room_scoped_index_get(Table::PollVotes, &poll_votes_key(topic, target, reader))?
        .map(|raw| StoredVote::decode(&raw))
        .transpose()?;
    let now = hub_core::time::unix_now_ms().unwrap_or_default();
    let live = !poll_is_closed(
        definition.payload.ends_at_ms,
        (tally.ended_at_ms != 0).then_some(tally.ended_at_ms),
        now,
    );
    let may_vote = live
        && reaction_states::reacts(state, channel, reader)
        && !hidden_rows(store, topic, target)?;
    let my_choices = own.map(|own| own.counted).unwrap_or_default();
    let options = definition
        .payload
        .options
        .as_slice()
        .iter()
        .enumerate()
        .map(|(index, text)| ScopedPollOption {
            text: text.as_str().to_owned(),
            count: tally.counts.get(index).copied().unwrap_or_default(),
            chosen: my_choices & (1 << index) != 0,
        })
        .collect();
    Ok(Some(ScopedPollView {
        question: definition.payload.question.as_str().to_owned(),
        options,
        multiple: definition.payload.multiple,
        show_voters: definition.payload.show_voters,
        ends_at_ms: definition.payload.ends_at_ms,
        ended_at_ms: (tally.ended_at_ms != 0).then_some(tally.ended_at_ms),
        total_votes: tally.voters,
        my_choices,
        can_vote: may_vote,
        can_end: live && reader == author,
    }))
}

/// Whether a poll with these ends is closed at `now`: either the author's
/// early end or the scheduled one has passed.
pub(super) fn poll_is_closed(scheduled: Option<u64>, author_end: Option<u64>, now: u64) -> bool {
    let end = match (scheduled, author_end) {
        (Some(scheduled), Some(author)) => Some(scheduled.min(author)),
        (Some(scheduled), None) => Some(scheduled),
        (None, Some(author)) => Some(author),
        (None, None) => None,
    };
    end.is_some_and(|end| now > end)
}

fn hidden_rows(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    Ok(store
        .room_scoped_index_get(
            Table::IndexMeta,
            &[HIDDEN, pair(topic, target).as_slice()].concat(),
        )?
        .is_some())
}

/// A page of `target`'s voters whose latest choices include `option`, at
/// most `limit`, from `cursor` (a voter id, exclusive), scanning at most
/// `scan` rows: the deliberate click that pages a 5,000-voter poll.
pub(super) fn voters_page(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    option: usize,
    cursor: Option<AccountId>,
    limit: usize,
    scan: usize,
) -> Result<(Vec<AccountId>, Option<AccountId>), ScopedRoomError> {
    let (start, end) = pair_range(topic, target);
    let from = cursor.map_or(start.clone(), |cursor| {
        let mut from = pair(topic, target);
        from.extend_from_slice(cursor.as_bytes());
        after(&from)
    });
    let rows = store.room_scoped_index_range(Table::PollVotes, &from, &end, scan)?;
    let mut voters = Vec::new();
    let mut next = None;
    for (key, value) in &rows {
        let stored = StoredVote::decode(value)?;
        let voter = AccountId::from_bytes(id_at(key, 64)?);
        if stored.counted & (1 << option) != 0 {
            voters.push(voter);
            if voters.len() == limit {
                next = Some(voter);
                return Ok((voters, next));
            }
        }
        next = Some(voter);
    }
    if rows.len() == scan {
        Ok((voters, next))
    } else {
        Ok((voters, None))
    }
}

/// Every vote `store` holds of `topic`, for tests.
#[cfg(test)]
pub(super) fn channel_votes(
    store: &Store,
    topic: RoomScopeId,
) -> Result<Vec<StoredVote>, ScopedRoomError> {
    let (start, end) = (
        topic.as_bytes().to_vec(),
        [topic.as_bytes().as_slice(), &[255; 128]].concat(),
    );
    store
        .room_scoped_index_range(Table::PollVotes, &start, &end, usize::MAX)?
        .into_iter()
        .map(|(_, value)| StoredVote::decode(&value))
        .collect()
}

// ---------------------------------------------------------------------------
// Admission.
// ---------------------------------------------------------------------------

/// One poll's page of records as a session carries it: at most one
/// definition, a bounded page of votes and at most one end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PollPage {
    pub(super) target: RoomOperationId,
    pub(super) definition: Option<RoomScopedPollDefinitionState>,
    pub(super) votes: Vec<RoomScopedPollVoteState>,
    pub(super) end: Option<RoomScopedPollEndState>,
}

impl ScopedRoomUseCases {
    /// Takes the poll states a peer sent for `room_id`: the definition (the
    /// smallest state id wins of several), the author's earliest end, and
    /// each vote newer than the one held. Every record is verified against
    /// its author's or voter's current manifest, its membership (a vote's
    /// current, a definition's or end's at its signing) and the target's
    /// visibility before it is stored; a vote cast after the end is kept and
    /// counts nothing. A record that does not verify or fit is dropped,
    /// never an error.
    pub fn receive_poll_states(
        &self,
        device: &hub_crypto::DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        page: RoomScopedPollStatePage,
    ) -> Result<Option<RoomScopedPollStatePage>, ScopedRoomError> {
        let target = page.target;
        let state = super::governance::state(&self.app, room_id)?;
        let local = self.local_account_id()?;
        let Some(history) = state.channel_history(local, channel_id) else {
            return Ok(None);
        };
        let topic = super::index::channel_topic(room_id, channel_id)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut batch = IndexBatch::new(&self.app, room_id);
        let Some(found) = batch.reaction_target(target)? else {
            return Ok(None);
        };
        if found.channel_id != channel_id || !found.marks || !history.shows(found.created_at_ms) {
            return Ok(None);
        }
        let Some(author) = super::index::message_author(&self.app, room_id, target)? else {
            return Ok(None);
        };
        let Some(epoch_key) =
            self.resolve_channel_epoch_key(room_id, channel_id, device, found.epoch)?
        else {
            return Ok(None);
        };
        let mut taken_definition = None;
        let mut taken_end = None;
        let mut taken_votes = Vec::new();
        let mut manifests = BTreeMap::new();
        if let Some(record) = page.definition
            && record.unsigned.author_account_id == author
            && record.unsigned.room_id == room_id
            && record.unsigned.channel_id == channel_id
            && record.unsigned.target_create_operation_id == target
            && record.validate_shape().is_ok()
            && signed_while_member(
                &state,
                author,
                record.unsigned.membership_operation_id,
                None,
            )
        {
            let manifest = manifests.entry(author).or_insert_with(|| {
                self.resolve_authority(room_id, author)
                    .ok()
                    .map(|authority| authority.current_manifest().clone())
            });
            let verified = manifest.as_ref().is_some_and(|manifest| {
                hub_crypto::verify_room_scoped_poll_definition_state(&record, manifest).is_ok()
            });
            let payload = verified
                .then(|| {
                    hub_crypto::open_poll_definition(&epoch_key, &record.unsigned)
                        .ok()
                        .and_then(|plaintext| {
                            decode_canonical_body::<PollDefinitionPayload>(&plaintext).ok()
                        })
                })
                .flatten();
            if let Some(payload) = payload
                && payload.validate_shape().is_ok()
                && fallback_matches(self, device, room_id, channel_id, target, &payload)?
            {
                let smaller = match definition(batch.rows(), topic, target)? {
                    Some(held) => held.record.state_id()? > record.state_id()?,
                    None => true,
                };
                if smaller {
                    put_definition(
                        batch.rows(),
                        topic,
                        target,
                        &StoredDefinition {
                            payload,
                            record: record.clone(),
                        },
                    )?;
                    queue_recount(batch.rows(), room_id, topic, target);
                    taken_definition = Some(record);
                }
            }
        }
        if let Some(record) = page.end {
            let unsigned = &record.unsigned;
            if unsigned.author_account_id == author
                && unsigned.room_id == room_id
                && unsigned.channel_id == channel_id
                && unsigned.target_create_operation_id == target
                && record.validate_shape().is_ok()
                && signed_while_member(
                    &state,
                    author,
                    unsigned.membership_operation_id,
                    Some(unsigned.ended_at_ms),
                )
                && definition(batch.rows(), topic, target)?.is_some()
            {
                let manifest = manifests.entry(author).or_insert_with(|| {
                    self.resolve_authority(room_id, author)
                        .ok()
                        .map(|authority| authority.current_manifest().clone())
                });
                if let Some(manifest) = manifest.as_ref()
                    && hub_crypto::verify_room_scoped_poll_end_state(&record, manifest).is_ok()
                    && put_end(batch.rows(), topic, target, &record)?
                {
                    queue_recount(batch.rows(), room_id, topic, target);
                    taken_end = Some(record);
                }
            }
        }
        for record in page.votes.into_inner() {
            let unsigned = &record.unsigned;
            if unsigned.room_id != room_id
                || unsigned.channel_id != channel_id
                || unsigned.target_create_operation_id != target
                || record.validate_shape().is_err()
                || !super::reaction_states::reacts(&state, channel_id, unsigned.voter_account_id)
                // Moderation pack: a vote of a member in timeout is not
                // taken while it lasts, by this device's clock.
                || super::member_moderation::timed_out_until(
                    &state,
                    unsigned.voter_account_id,
                    hub_core::time::unix_now_ms().unwrap_or_default(),
                )
                .is_some()
                || state.membership(unsigned.voter_account_id)
                    != Some(unsigned.membership_operation_id)
            {
                continue;
            }
            let Some(definition) = definition(batch.rows(), topic, target)? else {
                // A vote whose definition is not held yet is dropped; the
                // want path asks again once it arrives.
                continue;
            };
            let manifest = manifests
                .entry(unsigned.voter_account_id)
                .or_insert_with(|| {
                    self.resolve_authority(room_id, unsigned.voter_account_id)
                        .ok()
                        .map(|authority| authority.current_manifest().clone())
                });
            let Some(manifest) = manifest.as_ref() else {
                continue;
            };
            if hub_crypto::verify_room_scoped_poll_vote_state(&record, manifest).is_err() {
                continue;
            }
            let Some(payload) = hub_crypto::open_poll_vote(&epoch_key, unsigned)
                .ok()
                .and_then(|plaintext| decode_canonical_body::<PollVotePayload>(&plaintext).ok())
            else {
                continue;
            };
            let Some(tally) = tally(batch.rows(), topic, target)? else {
                continue;
            };
            if !choices_fit(
                payload.choices,
                tally.option_count,
                definition.payload.multiple,
            ) {
                continue;
            }
            let held = vote(batch.rows(), topic, target, unsigned.voter_account_id)?;
            if held.as_ref().is_some_and(|held| {
                held.record.unsigned.membership_operation_id == unsigned.membership_operation_id
                    && held.record.unsigned.order() >= unsigned.order()
            }) {
                continue;
            }
            // Kept by order alone; a vote cast after the end counts nothing.
            let eligible = counts(
                &state,
                channel_id,
                unsigned.voter_account_id,
                unsigned.membership_operation_id,
            );
            let counted = if eligible
                && before_end(
                    effective_end(&definition.payload, &tally),
                    unsigned.voted_at_ms,
                ) {
                payload.choices
            } else {
                0
            };
            put_vote(
                batch.rows(),
                topic,
                target,
                &StoredVote {
                    counted,
                    choices: payload.choices,
                    eligible,
                    record: record.clone(),
                },
            )?;
            taken_votes.push(record);
        }
        if taken_definition.is_none() && taken_end.is_none() && taken_votes.is_empty() {
            return Ok(None);
        }
        let accepted = RoomScopedPollStatePage {
            target,
            definition: taken_definition,
            votes: RoomScopedPollVotes::new(taken_votes).map_err(|_| corrupt())?,
            end: taken_end,
            next: None,
        };
        let delta = batch.into_delta()?;
        self.app.store().commit_room_scoped_index_deferred(&delta)?;
        drop(_guard);
        if let Ok(account) = self.local_account_id() {
            let _ = self.app.publish_state_invalidation(
                account,
                [crate::StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                }],
            );
        }
        Ok(Some(accepted))
    }

    /// The poll states this device holds of `targets` in `channel_id`, at
    /// most one frame plus one lookahead, from the inclusive cursor.
    pub(super) fn poll_states_for(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        reader: AccountId,
        targets: &[RoomOperationId],
        page: (
            Option<hub_core::room_scoped_session::RoomScopedPollCursor>,
            usize,
        ),
    ) -> Result<Vec<PollPage>, ScopedRoomError> {
        let topic = super::index::channel_topic(room_id, channel_id)?;
        let state = super::governance::state(&self.app, room_id)?;
        let Some(history) = state.channel_history(reader, channel_id) else {
            return Ok(Vec::new());
        };
        let store = self.app.store();
        let mut outgoing = Vec::new();
        for target in targets {
            if page.0.is_some_and(|cursor| *target < cursor.target) {
                continue;
            }
            // As the reaction serve path: only a target this device lists in
            // the channel, shows undeleted and not held back, within the
            // reader's history.
            let Some(found) = index_target(&self.app, room_id, *target)? else {
                continue;
            };
            if found.channel_id != channel_id || !found.marks || !history.shows(found.created_at_ms)
            {
                continue;
            }
            let definition = store
                .room_scoped_index_get(
                    Table::PollDefinitions,
                    &poll_definitions_key(topic, *target),
                )?
                .map(|raw| StoredDefinition::decode(&raw))
                .transpose()?;
            let end = end_store(store, topic, *target)?;
            let votes = vote_records(
                store,
                topic,
                *target,
                page.0.filter(|cursor| cursor.target == *target),
                page.1,
            )?;
            if definition.is_none() && end.is_none() && votes.is_empty() {
                continue;
            }
            outgoing.push(PollPage {
                target: *target,
                definition: definition.map(|definition| definition.record),
                votes,
                end,
            });
        }
        Ok(outgoing)
    }
}

/// Whether `target`'s shown text is the poll fallback of `payload` and its
/// body carries the marker: the rule that keeps the card and an older
/// client's text showing one question.
fn fallback_matches(
    uses: &ScopedRoomUseCases,
    device: &hub_crypto::DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    target: RoomOperationId,
    payload: &PollDefinitionPayload,
) -> Result<bool, ScopedRoomError> {
    use super::projection::MessageBodyRead;
    let Some(resolved) = uses.resolve_message(room_id, channel_id, target)? else {
        return Ok(false);
    };
    let Some(current) = resolved.current.as_ref() else {
        return Ok(false);
    };
    let MessageBodyRead::Opened(body) =
        uses.open_shown_message_body(device, room_id, channel_id, &resolved.create, current)?
    else {
        return Ok(false);
    };
    Ok(body.payload.ext.poll.is_some()
        && body.payload.text.as_ref().is_some_and(|text| {
            text.as_str() == hub_core::direct_message::poll_fallback_text(payload.question.as_str())
        }))
}

fn index_target(
    app: &crate::HubApp,
    room_id: RoomId,
    target: RoomOperationId,
) -> Result<Option<super::index::ReactionTarget>, ScopedRoomError> {
    let mut batch = IndexBatch::new(app, room_id);
    batch.reaction_target(target)
}

pub(super) fn end_store(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<Option<RoomScopedPollEndState>, ScopedRoomError> {
    store
        .room_scoped_index_get(Table::PollEnds, &poll_tallies_key(topic, target))?
        .map(|raw| decode_canonical_body(&raw).map_err(Into::into))
        .transpose()
}

fn vote_records(
    store: &Store,
    topic: RoomScopeId,
    target: RoomOperationId,
    cursor: Option<hub_core::room_scoped_session::RoomScopedPollCursor>,
    limit: usize,
) -> Result<Vec<RoomScopedPollVoteState>, ScopedRoomError> {
    let (start, end) = pair_range(topic, target);
    // The cursor names the first vote the last page did not send.
    let from = cursor.map_or(start, |cursor| {
        let mut from = pair(topic, target);
        from.extend_from_slice(cursor.voter.as_bytes());
        from
    });
    store
        .room_scoped_index_range(Table::PollVotes, &from, &end, limit)?
        .into_iter()
        .map(|(_, value)| Ok(StoredVote::decode(&value)?.record))
        .collect()
}

/// The decrypt-queue key of a poll job: `room ++ kind ++ topic ++ subject`.
fn job_key(room_id: RoomId, kind: u8, topic: RoomScopeId, subject: [u8; 32]) -> Vec<u8> {
    decrypt_queue_key(
        room_id,
        kind,
        ChannelKeyEpochId::from_bytes(*topic.as_bytes()),
        RoomOperationId::from_bytes(subject),
    )
    .to_vec()
}

/// Queues one target's recount from its first vote.
pub(super) fn queue_recount(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    topic: RoomScopeId,
    target: RoomOperationId,
) {
    rows.put(
        Table::DecryptQueue,
        &job_key(room_id, TARGET_RECOUNT, topic, *target.as_bytes()),
        Vec::new(),
    );
}

/// Queues one target's deletion.
pub(super) fn forget_target(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    rows.put(
        Table::DecryptQueue,
        &job_key(room_id, TARGET_DROP, topic, *target.as_bytes()),
        Vec::new(),
    );
    Ok(())
}

/// Queues the loss of every vote `voter` holds in `topic`.
pub(super) fn forget_voter(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    topic: RoomScopeId,
    voter: AccountId,
) -> Result<(), ScopedRoomError> {
    rows.put(
        Table::DecryptQueue,
        &job_key(room_id, VOTER_DROP, topic, *voter.as_bytes()),
        Vec::new(),
    );
    Ok(())
}

/// Queues the recount of every vote `voter` holds in `topic`.
pub(super) fn recount_voter(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    topic: RoomScopeId,
    voter: AccountId,
) -> Result<(), ScopedRoomError> {
    rows.put(
        Table::DecryptQueue,
        &job_key(room_id, VOTER_RECOUNT, topic, *voter.as_bytes()),
        Vec::new(),
    );
    Ok(())
}

/// Queues the recount of every vote of `topic`.
pub(super) fn recount_channel(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    topic: RoomScopeId,
) -> Result<(), ScopedRoomError> {
    rows.put(
        Table::DecryptQueue,
        &job_key(room_id, CHANNEL_RECOUNT, topic, ZERO_ID),
        Vec::new(),
    );
    Ok(())
}

/// Whether the channel or a voter holds any poll vote, so a permission
/// pass only queues a job when there is one.
pub(super) fn has_votes(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    voter: Option<AccountId>,
) -> Result<bool, ScopedRoomError> {
    let (table, start) = match voter {
        Some(voter) => (
            Table::PollVoters,
            [topic.as_bytes().as_slice(), voter.as_bytes().as_slice()].concat(),
        ),
        None => (Table::PollVotes, topic.as_bytes().to_vec()),
    };
    let mut end = start.clone();
    end.extend_from_slice(&[255; 128]);
    Ok(!rows.range(table, &start, &end, 1)?.is_empty())
}

// ---------------------------------------------------------------------------
// Cleanup.
// ---------------------------------------------------------------------------

pub(super) struct PollCleanupWork {
    /// Rows written or deleted by this page.
    pub(super) rows: usize,
    pub(super) channels: BTreeSet<RoomChannelId>,
}

/// Runs one page of the poll cleanup job `marker`, with the cursor its value
/// holds. Every kind resumes from its value, commits with the next page.
pub(super) fn run_cleanup(
    rows: &mut Rows<'_>,
    state: &GovernanceState,
    marker: &[u8],
    value: &[u8],
    budget: usize,
) -> Result<PollCleanupWork, ScopedRoomError> {
    let kind = *marker.get(32).ok_or_else(corrupt)?;
    let topic = RoomScopeId::from_bytes(id_at(marker, 33)?);
    let subject = id_at(marker, 65)?;
    let mut work = PollCleanupWork {
        rows: 1,
        channels: BTreeSet::new(),
    };
    match kind {
        VOTER_DROP | VOTER_RECOUNT => {
            let voter = AccountId::from_bytes(subject);
            let mut start = [topic.as_bytes().as_slice(), voter.as_bytes().as_slice()].concat();
            if !value.is_empty() {
                start = after(value);
            }
            let mut end = [topic.as_bytes().as_slice(), voter.as_bytes().as_slice()].concat();
            end.extend_from_slice(&[255; 32]);
            let found = rows.range(
                Table::PollVoters,
                &start,
                &end,
                budget.saturating_sub(1).max(1),
            )?;
            let mut processed = 0;
            for (key, _) in &found {
                let target = RoomOperationId::from_bytes(id_at(key, 64)?);
                if kind == VOTER_DROP {
                    if let Some(stored) = vote(rows, topic, target, voter)? {
                        work.channels.insert(stored.record.unsigned.channel_id);
                    }
                    delete_vote(rows, topic, target, voter)?;
                } else if let Some(channel) = recount_vote(rows, state, topic, target, voter)? {
                    work.channels.insert(channel);
                }
                processed += 1;
            }
            work.rows = (processed + 1).max(1);
            if processed == found.len() && found.len() == budget.saturating_sub(1).max(1) {
                rows.put(Table::DecryptQueue, marker, found.last().unwrap().0.clone());
            } else {
                rows.delete(Table::DecryptQueue, marker);
            }
        }
        TARGET_DROP => {
            let target = RoomOperationId::from_bytes(subject);
            let (start, end) = pair_range(topic, target);
            let from = if value.is_empty() {
                start
            } else {
                after(value)
            };
            let found = rows.range(
                Table::PollVotes,
                &from,
                &end,
                budget.saturating_sub(1).max(1),
            )?;
            let mut processed = 0;
            for (key, _) in &found {
                let voter = AccountId::from_bytes(id_at(key, 64)?);
                if let Some(stored) = vote(rows, topic, target, voter)? {
                    work.channels.insert(stored.record.unsigned.channel_id);
                }
                delete_vote(rows, topic, target, voter)?;
                processed += 1;
            }
            work.rows = (processed + 1).max(1);
            if processed == found.len() && found.len() == budget.saturating_sub(1).max(1) {
                rows.put(Table::DecryptQueue, marker, found.last().unwrap().0.clone());
            } else {
                rows.delete(Table::PollDefinitions, &poll_definitions_key(topic, target));
                rows.delete(Table::PollTallies, &poll_tallies_key(topic, target));
                rows.delete(Table::PollEnds, &poll_tallies_key(topic, target));
                rows.delete(
                    Table::IndexMeta,
                    &[HIDDEN, pair(topic, target).as_slice()].concat(),
                );
                rows.delete(Table::DecryptQueue, marker);
            }
        }
        TARGET_RECOUNT => {
            let target = RoomOperationId::from_bytes(subject);
            let (start, end) = pair_range(topic, target);
            let from = if value.is_empty() {
                start
            } else {
                after(value)
            };
            let found = rows.range(
                Table::PollVotes,
                &from,
                &end,
                budget.saturating_sub(1).max(1),
            )?;
            let mut processed = 0;
            for (key, _) in &found {
                let voter = AccountId::from_bytes(id_at(key, 64)?);
                if let Some(channel) = recount_vote(rows, state, topic, target, voter)? {
                    work.channels.insert(channel);
                }
                processed += 1;
            }
            work.rows = (processed + 1).max(1);
            if processed == found.len() && found.len() == budget.saturating_sub(1).max(1) {
                rows.put(Table::DecryptQueue, marker, found.last().unwrap().0.clone());
            } else {
                rows.delete(Table::DecryptQueue, marker);
            }
        }
        CHANNEL_RECOUNT => {
            let mut start = topic.as_bytes().to_vec();
            if !value.is_empty() {
                start = after(value);
            }
            let mut end = topic.as_bytes().to_vec();
            end.extend_from_slice(&[255; 128]);
            let found = rows.range(
                Table::PollVotes,
                &start,
                &end,
                budget.saturating_sub(1).max(1),
            )?;
            let mut processed = 0;
            for (key, _) in &found {
                let target = RoomOperationId::from_bytes(id_at(key, 32)?);
                let voter = AccountId::from_bytes(id_at(key, 64)?);
                if let Some(channel) = recount_vote(rows, state, topic, target, voter)? {
                    work.channels.insert(channel);
                }
                processed += 1;
            }
            work.rows = (processed + 1).max(1);
            if processed == found.len() && found.len() == budget.saturating_sub(1).max(1) {
                rows.put(Table::DecryptQueue, marker, found.last().unwrap().0.clone());
            } else {
                rows.delete(Table::DecryptQueue, marker);
            }
        }
        _ => {
            rows.delete(Table::DecryptQueue, marker);
        }
    }
    Ok(work)
}
