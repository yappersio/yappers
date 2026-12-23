//! DM polls: one sealed definition, one latest-state vote per participant,
//! one incrementally maintained tally and the author's early end.
//!
//! Ordering is a signed clock here, unlike Space poll states: a definition
//! never changes once held (REL-7: a different poll for the same message is
//! refused; copies of the same poll keep the least `(created_at_ms, delivery)`),
//! a vote wins by `(voted_at_ms, delivery)`
//! and the earliest end wins. A vote uses its signed time as-is: an offline
//! vote delivered late must still be judged against the poll's deadline. The
//! newest vote is kept by order alone; the tally is recounted from the target's
//! at most two vote rows, counting a vote only if it fits the definition and was
//! cast before the effective end, so every arrival order gives one tally.
//!
//! This device's own poll message keeps the definition it still owes in an
//! owed row, sealed to the device and written in the same commit as the
//! message, until a definition of the message is held: a crash or a failed
//! definition send between the two packets is finished on retry or restart.

use super::{
    changes::{record_in_write, tombstone_in_write},
    codec::{
        CHECKSUM_BYTES, SliceReader, checksum, decode_direction, decode_record, direction_code,
    },
    history::{LogSubject, append_log_in_write, remove_log_subject_in_write},
    keys::{decode_sequence, delivery_index_key, log_subject_key, record_key},
    model::{
        ArchivedMessage, ArchivedMessageBody, MessageArchiveRepository, MessageArchiveStoreError,
    },
};
use crate::{Store, schema};
use hub_core::{
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    direct_message::{
        DirectMessagePoll, DirectMessagePollEnd, DirectMessagePollVote, POLL_CHOICE_BITS,
        POLL_OPTIONS, PollChoices, poll_question_from_fallback,
    },
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, LocalMessageBinding, LocalMessageDirection,
    MAX_SEALED_LOCAL_MESSAGE_BYTES, SealedLocalMessage, open_local_message_body,
    seal_local_message_body,
};
use redb::{ReadableDatabase, ReadableTable};

/// The most vote rows one (account, peer, target) holds: one per participant.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_DM_POLL_VOTES: usize = 2;

const TARGET_KEY_BYTES: usize = 32 + 32 + 16;
const VOTE_KEY_BYTES: usize = TARGET_KEY_BYTES + 32;
const POLL_ROW_VERSION: u16 = 1;
/// The local seal slot of a poll body: distinct from a record, edit and reaction.
const POLL_SEAL_SLOT: u64 = u64::MAX - 2;
/// The archive slot an owed definition's seal binds; no archived record uses it.
const POLL_OWED_SEAL_SLOT: u64 = u64::MAX - 3;
const OWED_ROW_VERSION: u8 = 1;
const DEFINITION_CHECKSUM_CONTEXT: &str = "hub.message-archive-poll-definition.v1";
const VOTE_CHECKSUM_CONTEXT: &str = "hub.message-archive-poll-vote.v1";
const END_CHECKSUM_CONTEXT: &str = "hub.message-archive-poll-end.v1";
const TALLY_CHECKSUM_CONTEXT: &str = "hub.message-archive-poll-tally.v1";
const POLL_TALLY_BYTES: usize = 2 + 1 + POLL_OPTIONS * 4 + 4 + 8 + CHECKSUM_BYTES;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_DEFINITION_BYTES: usize = 2
    + 32
    + 4
    + 1
    + 16
    + 32
    + 32
    + 8
    + 8
    + 4
    + <DirectMessagePoll as CanonicalBody>::MAX_BODY_BYTES
    + 4
    + MAX_SEALED_LOCAL_MESSAGE_BYTES
    + CHECKSUM_BYTES;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_VOTE_BYTES: usize =
    2 + 32 + 4 + 1 + 16 + 32 + 8 + 8 + 2 + 4 + MAX_SEALED_LOCAL_MESSAGE_BYTES + CHECKSUM_BYTES;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_END_BYTES: usize =
    2 + 32 + 4 + 1 + 16 + 32 + 32 + 8 + 8 + 4 + MAX_SEALED_LOCAL_MESSAGE_BYTES + CHECKSUM_BYTES;

/// The largest pending poll row's stored encoding.
///
/// bound: object -- the size of one item; nothing accumulates.
pub(super) const MAX_PENDING_POLL_BYTES: usize = if MAX_DEFINITION_BYTES > MAX_VOTE_BYTES {
    if MAX_DEFINITION_BYTES > MAX_END_BYTES {
        MAX_DEFINITION_BYTES
    } else {
        MAX_END_BYTES
    }
} else if MAX_VOTE_BYTES > MAX_END_BYTES {
    MAX_VOTE_BYTES
} else {
    MAX_END_BYTES
};

/// What one poll packet did to the archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PollOutcome {
    Applied,
    Older,
    MissingTarget,
    MissingDefinition,
    WrongConversation,
    Tombstoned,
    Invalid,
    RetryPrepared,
}

/// A stored poll definition, decoded structurally. Its sealed body is the
/// admission evidence only this device's key opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedPollDefinition {
    pub(super) account_id: AccountId,
    pub(super) peer_account_id: AccountId,
    pub(super) target: DeliveryId,
    pub(super) delivery: DeliveryId,
    pub(super) actor: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) direction: LocalMessageDirection,
    pub(super) created_at_ms: u64,
    pub(super) admitted_at_ms: u64,
    pub(super) binding: [u8; 32],
    pub(super) poll: DirectMessagePoll,
    pub(super) sealed: SealedLocalMessage,
}

impl ArchivedPollDefinition {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }
    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }
    #[must_use]
    pub const fn target(&self) -> DeliveryId {
        self.target
    }
    #[must_use]
    pub const fn delivery_id(&self) -> DeliveryId {
        self.delivery
    }
    #[must_use]
    pub const fn author(&self) -> AccountId {
        self.actor
    }
    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.created_at_ms
    }
    #[must_use]
    pub fn poll(&self) -> &DirectMessagePoll {
        &self.poll
    }
    #[must_use]
    pub fn question(&self) -> &str {
        self.poll.question.as_str()
    }
    #[must_use]
    pub fn official_question(&self) -> &str {
        self.poll.question.as_str()
    }
    #[must_use]
    pub fn options(&self) -> &hub_core::direct_message::PollOptions {
        &self.poll.options
    }
    #[must_use]
    pub const fn multiple(&self) -> bool {
        self.poll.multiple
    }
    #[must_use]
    pub const fn show_voters(&self) -> bool {
        self.poll.show_voters
    }
    #[must_use]
    pub fn ends_at_ms(&self) -> Option<u64> {
        self.poll.ends_at_ms
    }
    /// Opens the sealed definition and checks it still says the decoded poll.
    pub fn open(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<DirectMessagePoll, MessageArchiveStoreError> {
        let body = open_poll_body(
            device,
            self.device_id,
            self.device_generation,
            PollSealScope {
                account: self.account_id,
                peer: self.peer_account_id,
                actor: self.actor,
                target: self.target,
                delivery: self.delivery,
                created_at_ms: self.created_at_ms,
                admitted_at_ms: self.admitted_at_ms,
            },
            self.binding,
            &self.sealed,
        )?;
        let poll = decode_canonical_body::<DirectMessagePoll>(&body)
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        if poll != self.poll {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(poll)
    }
}

/// A stored latest-state vote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedPollVote {
    pub(super) account_id: AccountId,
    pub(super) peer_account_id: AccountId,
    pub(super) target: DeliveryId,
    pub(super) voter: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) direction: LocalMessageDirection,
    pub(super) delivery: DeliveryId,
    pub(super) binding: [u8; 32],
    pub(super) voted_at_ms: u64,
    pub(super) admitted_at_ms: u64,
    pub(super) choices: PollChoices,
    pub(super) sealed: SealedLocalMessage,
}

impl ArchivedPollVote {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }
    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }
    #[must_use]
    pub const fn target(&self) -> DeliveryId {
        self.target
    }
    #[must_use]
    pub const fn voter(&self) -> AccountId {
        self.voter
    }
    #[must_use]
    pub const fn delivery_id(&self) -> DeliveryId {
        self.delivery
    }
    #[must_use]
    pub const fn voted_at_ms(&self) -> u64 {
        self.voted_at_ms
    }
    #[must_use]
    pub const fn choices(&self) -> PollChoices {
        self.choices
    }
    /// Opens the sealed vote and checks it still says the cleared choices.
    pub fn open(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<DirectMessagePollVote, MessageArchiveStoreError> {
        let body = open_poll_body(
            device,
            self.device_id,
            self.device_generation,
            PollSealScope {
                account: self.account_id,
                peer: self.peer_account_id,
                actor: self.voter,
                target: self.target,
                delivery: self.delivery,
                created_at_ms: self.voted_at_ms,
                admitted_at_ms: self.admitted_at_ms,
            },
            self.binding,
            &self.sealed,
        )?;
        let vote = decode_canonical_body::<DirectMessagePollVote>(&body)
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        if vote.target != self.target || vote.choices != self.choices {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(vote)
    }
}

/// A stored early end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedPollEnd {
    pub(super) account_id: AccountId,
    pub(super) peer_account_id: AccountId,
    pub(super) target: DeliveryId,
    pub(super) delivery: DeliveryId,
    pub(super) actor: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) direction: LocalMessageDirection,
    pub(super) binding: [u8; 32],
    pub(super) ended_at_ms: u64,
    pub(super) admitted_at_ms: u64,
    pub(super) sealed: SealedLocalMessage,
}

impl ArchivedPollEnd {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }
    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }
    #[must_use]
    pub const fn target(&self) -> DeliveryId {
        self.target
    }
    #[must_use]
    pub const fn delivery_id(&self) -> DeliveryId {
        self.delivery
    }
    #[must_use]
    pub const fn author(&self) -> AccountId {
        self.actor
    }
    #[must_use]
    pub const fn ended_at_ms(&self) -> u64 {
        self.ended_at_ms
    }
    /// Opens the sealed end and checks it still names the target.
    pub fn open(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<DirectMessagePollEnd, MessageArchiveStoreError> {
        let body = open_poll_body(
            device,
            self.device_id,
            self.device_generation,
            PollSealScope {
                account: self.account_id,
                peer: self.peer_account_id,
                actor: self.actor,
                target: self.target,
                delivery: self.delivery,
                created_at_ms: self.ended_at_ms,
                admitted_at_ms: self.admitted_at_ms,
            },
            self.binding,
            &self.sealed,
        )?;
        let end = decode_canonical_body::<DirectMessagePollEnd>(&body)
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        if end.target != self.target {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(end)
    }
}

/// One poll's counts, voters and author end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchivedPollTally {
    pub(super) account_id: AccountId,
    pub(super) peer_account_id: AccountId,
    pub(super) target: DeliveryId,
    pub(super) option_count: u8,
    pub(super) counts: [u32; POLL_OPTIONS],
    pub(super) voters: u32,
    pub(super) ended_at_ms: u64,
}

impl ArchivedPollTally {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }
    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }
    #[must_use]
    pub const fn target(&self) -> DeliveryId {
        self.target
    }
    #[must_use]
    pub const fn option_count(&self) -> usize {
        self.option_count as usize
    }
    #[must_use]
    pub const fn counts(&self) -> &[u32; POLL_OPTIONS] {
        &self.counts
    }
    #[must_use]
    pub const fn count(&self, option: usize) -> Option<u32> {
        if option < POLL_OPTIONS {
            Some(self.counts[option])
        } else {
            None
        }
    }
    #[must_use]
    pub const fn voters(&self) -> u32 {
        self.voters
    }
    #[must_use]
    pub const fn total_votes(&self) -> u32 {
        self.voters
    }
    #[must_use]
    pub const fn ended_at_ms(&self) -> u64 {
        self.ended_at_ms
    }
}

/// A definition prepared outside the writer.
pub(crate) struct PreparedPollDefinition {
    definition: ArchivedPollDefinition,
    observed: Option<Vec<u8>>,
    target: DefinitionTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DefinitionTarget {
    Match,
    Missing,
    WrongConversation,
    TextMismatch,
    AuthorMismatch,
}

impl PreparedPollDefinition {
    pub(super) fn definition(&self) -> &ArchivedPollDefinition {
        &self.definition
    }
    pub(super) fn log_subject(&self) -> LogSubject {
        LogSubject::PollDefinition {
            account_id: self.definition.account_id,
            peer_account_id: self.definition.peer_account_id,
            target: self.definition.target,
        }
    }
}

/// A vote prepared outside the writer.
pub(crate) struct PreparedPollVote {
    vote: ArchivedPollVote,
    observed: Option<Vec<u8>>,
}

impl PreparedPollVote {
    pub(super) fn vote(&self) -> &ArchivedPollVote {
        &self.vote
    }
    pub(super) fn log_subject(&self) -> LogSubject {
        LogSubject::PollVote {
            account_id: self.vote.account_id,
            peer_account_id: self.vote.peer_account_id,
            target: self.vote.target,
            voter: self.vote.voter,
        }
    }
}

/// An early end prepared outside the writer.
pub(crate) struct PreparedPollEnd {
    end: ArchivedPollEnd,
    observed: Option<Vec<u8>>,
}

impl PreparedPollEnd {
    pub(super) fn end(&self) -> &ArchivedPollEnd {
        &self.end
    }
    pub(super) fn log_subject(&self) -> LogSubject {
        LogSubject::PollEnd {
            account_id: self.end.account_id,
            peer_account_id: self.end.peer_account_id,
            target: self.end.target,
        }
    }
}

/// One friend-packet poll definition.
pub(super) struct PollDefinitionChange<'a> {
    pub account: AccountId,
    pub peer: AccountId,
    pub actor: AccountId,
    pub delivery: DeliveryId,
    pub created_at_ms: u64,
    pub body: &'a DirectMessagePoll,
}

pub(super) fn prepare_poll_definition(
    store: &Store,
    device: &DeviceKeyBundle,
    change: PollDefinitionChange<'_>,
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedPollDefinition, MessageArchiveStoreError> {
    change
        .body
        .validate_shape()
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let direction = direction_for(change.account, change.peer, change.actor)?;
    if change.account == change.peer
        || change.account.as_bytes() == &[0; 32]
        || change.peer.as_bytes() == &[0; 32]
        || change.delivery.as_bytes() == &[0; 16]
        || change.body.target.as_bytes() == &[0; 16]
        || change.delivery == change.body.target
        || change.created_at_ms == 0
        || admitted_at_ms == 0
    {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    }
    let scope = PollSealScope {
        account: change.account,
        peer: change.peer,
        actor: change.actor,
        target: change.body.target,
        delivery: change.delivery,
        created_at_ms: change.created_at_ms,
        admitted_at_ms,
    };
    let canonical = encode_canonical_body(change.body)
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let (binding, sealed) = seal_poll_body(device, scope, &canonical, entropy)?;
    let definition = ArchivedPollDefinition {
        account_id: change.account,
        peer_account_id: change.peer,
        target: change.body.target,
        delivery: change.delivery,
        actor: change.actor,
        device_id: device.device_id(),
        device_generation: device.generation(),
        direction,
        created_at_ms: change.created_at_ms,
        admitted_at_ms,
        binding,
        poll: change.body.clone(),
        sealed,
    };
    let read = store.database().begin_read()?;
    let observed = definition_row(
        &read.open_table(schema::MESSAGE_ARCHIVE_POLLS)?,
        change.account,
        change.peer,
        change.body.target,
    )?
    .map(|value| value.to_vec());
    let target = definition_target(
        device,
        &read.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?,
        &read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?,
        &read.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?,
        change.account,
        change.peer,
        &definition,
    )?;
    Ok(PreparedPollDefinition {
        definition,
        observed,
        target,
    })
}

pub(super) fn apply_pending_poll_definition_in_write(
    write: &redb::WriteTransaction,
    definition: &ArchivedPollDefinition,
    target_matches: bool,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    apply_stored_poll_definition_in_write(
        write,
        definition,
        if target_matches {
            DefinitionTarget::Match
        } else {
            DefinitionTarget::TextMismatch
        },
    )
}

/// A definition whose target could not be checked before its message arrived.
pub(super) fn apply_stored_poll_definition_in_write(
    write: &redb::WriteTransaction,
    definition: &ArchivedPollDefinition,
    target: DefinitionTarget,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    let Some((message, _)) = record_in_write(write, definition.account_id, definition.target)?
    else {
        return Ok(PollOutcome::MissingTarget);
    };
    if message.peer_account_id != definition.peer_account_id {
        return Ok(PollOutcome::WrongConversation);
    }
    if tombstone_in_write(write, definition.account_id, definition.target)?.is_some() {
        return Ok(PollOutcome::Tombstoned);
    }
    if target != DefinitionTarget::Match {
        return Ok(match target {
            DefinitionTarget::Missing => PollOutcome::MissingTarget,
            DefinitionTarget::WrongConversation => PollOutcome::WrongConversation,
            DefinitionTarget::TextMismatch | DefinitionTarget::AuthorMismatch => {
                PollOutcome::Invalid
            }
            DefinitionTarget::Match => PollOutcome::Applied,
        });
    }
    // A held definition settles what the author's own message owed.
    remove_owed_poll_in_write(
        write,
        definition.account_id,
        definition.peer_account_id,
        definition.target,
    )?;
    let current = definition_row(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLLS)?,
        definition.account_id,
        definition.peer_account_id,
        definition.target,
    )?;
    if let Some(value) = &current {
        let old = ArchivedPollDefinition::decode(
            definition.account_id,
            definition.peer_account_id,
            definition.target,
            value,
        )?;
        // REL-7, MEDIA-L4: a poll's definition never changes once held. Another copy of the
        // same poll (a resend, a sibling's copy) only settles which delivery is kept, by rank,
        // so every device keeps the same row; a different poll for the same message is refused,
        // so no vote is ever read against options it was not cast on.
        if old.poll != definition.poll {
            return Ok(PollOutcome::Invalid);
        }
        if definition_rank(&old) <= definition_rank(definition) {
            return Ok(PollOutcome::Older);
        }
    }
    write.open_table(schema::MESSAGE_ARCHIVE_POLLS)?.insert(
        target_key(
            definition.account_id,
            definition.peer_account_id,
            definition.target,
        )
        .as_slice(),
        definition.encode()?.as_slice(),
    )?;
    if current.is_none() {
        write_tally(
            write,
            &ArchivedPollTally {
                account_id: definition.account_id,
                peer_account_id: definition.peer_account_id,
                target: definition.target,
                option_count: definition.poll.options.len() as u8,
                counts: [0; POLL_OPTIONS],
                voters: 0,
                ended_at_ms: 0,
            },
        )?;
    }
    append_log_in_write(write, prepared_definition_subject(definition))?;
    apply_waiting_poll_votes_and_ends_in_write(
        write,
        definition.account_id,
        definition.peer_account_id,
        definition.target,
    )?;
    Ok(PollOutcome::Applied)
}

pub(super) fn apply_poll_definition_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedPollDefinition,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    if definition_row(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLLS)?,
        prepared.definition.account_id,
        prepared.definition.peer_account_id,
        prepared.definition.target,
    )?
    .map(|value| value.to_vec())
        != prepared.observed
    {
        return Ok(PollOutcome::RetryPrepared);
    }
    apply_stored_poll_definition_in_write(write, &prepared.definition, prepared.target)
}

/// One friend-packet vote.
pub(super) struct PollVoteChange<'a> {
    pub account: AccountId,
    pub peer: AccountId,
    pub voter: AccountId,
    pub delivery: DeliveryId,
    pub voted_at_ms: u64,
    pub body: &'a DirectMessagePollVote,
}

pub(super) fn prepare_poll_vote(
    store: &Store,
    device: &DeviceKeyBundle,
    change: PollVoteChange<'_>,
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedPollVote, MessageArchiveStoreError> {
    change
        .body
        .validate_shape()
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let direction = direction_for(change.account, change.peer, change.voter)?;
    if change.account == change.peer
        || change.account.as_bytes() == &[0; 32]
        || change.peer.as_bytes() == &[0; 32]
        || change.delivery.as_bytes() == &[0; 16]
        || change.body.target.as_bytes() == &[0; 16]
        || change.delivery == change.body.target
        || change.voted_at_ms == 0
        || admitted_at_ms == 0
    {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    }
    let scope = PollSealScope {
        account: change.account,
        peer: change.peer,
        actor: change.voter,
        target: change.body.target,
        delivery: change.delivery,
        created_at_ms: change.voted_at_ms,
        admitted_at_ms,
    };
    let canonical = encode_canonical_body(change.body)
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let (binding, sealed) = seal_poll_body(device, scope, &canonical, entropy)?;
    let vote = ArchivedPollVote {
        account_id: change.account,
        peer_account_id: change.peer,
        target: change.body.target,
        voter: change.voter,
        device_id: device.device_id(),
        device_generation: device.generation(),
        direction,
        delivery: change.delivery,
        binding,
        voted_at_ms: change.voted_at_ms,
        admitted_at_ms,
        choices: change.body.choices,
        sealed,
    };
    let read = store.database().begin_read()?;
    let observed = vote_row(
        &read.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?,
        change.account,
        change.peer,
        change.body.target,
        change.voter,
    )?
    .map(|value| value.to_vec());
    Ok(PreparedPollVote { vote, observed })
}

pub(super) fn apply_poll_vote_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedPollVote,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    if vote_row(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?,
        prepared.vote.account_id,
        prepared.vote.peer_account_id,
        prepared.vote.target,
        prepared.vote.voter,
    )?
    .map(|value| value.to_vec())
        != prepared.observed
    {
        return Ok(PollOutcome::RetryPrepared);
    }
    apply_stored_poll_vote_in_write(write, &prepared.vote)
}

fn apply_stored_poll_vote_in_write(
    write: &redb::WriteTransaction,
    vote: &ArchivedPollVote,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    let Some((message, _)) = record_in_write(write, vote.account_id, vote.target)? else {
        return Ok(PollOutcome::MissingTarget);
    };
    if message.peer_account_id != vote.peer_account_id {
        return Ok(PollOutcome::WrongConversation);
    }
    if tombstone_in_write(write, vote.account_id, vote.target)?.is_some() {
        return Ok(PollOutcome::Tombstoned);
    }
    let Some(definition) =
        loaded_definition_in_write(write, vote.account_id, vote.peer_account_id, vote.target)?
    else {
        return Ok(PollOutcome::MissingDefinition);
    };
    if !vote_fits_poll(vote.choices, &definition) {
        return Ok(PollOutcome::Invalid);
    }
    // The newest vote is kept by order alone, whatever end this device holds;
    // the recount below counts it only if it was cast before the end, so
    // every arrival order ends with the same tally.
    let current = vote_row(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?,
        vote.account_id,
        vote.peer_account_id,
        vote.target,
        vote.voter,
    )?
    .map(|value| {
        ArchivedPollVote::decode(
            vote.account_id,
            vote.peer_account_id,
            vote.target,
            vote.voter,
            &value,
        )
    })
    .transpose()?;
    if current
        .as_ref()
        .is_some_and(|old| vote_rank(old) >= vote_rank(vote))
    {
        return Ok(PollOutcome::Older);
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?
        .insert(
            vote_key(
                vote.account_id,
                vote.peer_account_id,
                vote.target,
                vote.voter,
            )
            .as_slice(),
            vote.encode()?.as_slice(),
        )?;
    recount_target_tally_in_write(write, vote.account_id, vote.peer_account_id, vote.target)?;
    append_log_in_write(write, prepared_vote_subject(vote))?;
    Ok(PollOutcome::Applied)
}

/// One friend-packet early end.
pub(super) struct PollEndChange<'a> {
    pub account: AccountId,
    pub peer: AccountId,
    pub actor: AccountId,
    pub delivery: DeliveryId,
    pub ended_at_ms: u64,
    pub body: &'a DirectMessagePollEnd,
}

pub(super) fn prepare_poll_end(
    store: &Store,
    device: &DeviceKeyBundle,
    change: PollEndChange<'_>,
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedPollEnd, MessageArchiveStoreError> {
    change
        .body
        .validate_shape()
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let direction = direction_for(change.account, change.peer, change.actor)?;
    if change.account == change.peer
        || change.account.as_bytes() == &[0; 32]
        || change.peer.as_bytes() == &[0; 32]
        || change.delivery.as_bytes() == &[0; 16]
        || change.body.target.as_bytes() == &[0; 16]
        || change.delivery == change.body.target
        || change.ended_at_ms == 0
        || admitted_at_ms == 0
    {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    }
    let scope = PollSealScope {
        account: change.account,
        peer: change.peer,
        actor: change.actor,
        target: change.body.target,
        delivery: change.delivery,
        created_at_ms: change.ended_at_ms,
        admitted_at_ms,
    };
    let canonical = encode_canonical_body(change.body)
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let (binding, sealed) = seal_poll_body(device, scope, &canonical, entropy)?;
    let end = ArchivedPollEnd {
        account_id: change.account,
        peer_account_id: change.peer,
        target: change.body.target,
        delivery: change.delivery,
        actor: change.actor,
        device_id: device.device_id(),
        device_generation: device.generation(),
        direction,
        binding,
        ended_at_ms: change.ended_at_ms,
        admitted_at_ms,
        sealed,
    };
    let read = store.database().begin_read()?;
    let observed = end_row(
        &read.open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?,
        change.account,
        change.peer,
        change.body.target,
    )?
    .map(|value| value.to_vec());
    Ok(PreparedPollEnd { end, observed })
}

pub(super) fn apply_poll_end_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedPollEnd,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    if end_row(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?,
        prepared.end.account_id,
        prepared.end.peer_account_id,
        prepared.end.target,
    )?
    .map(|value| value.to_vec())
        != prepared.observed
    {
        return Ok(PollOutcome::RetryPrepared);
    }
    apply_stored_poll_end_in_write(write, &prepared.end)
}

fn apply_stored_poll_end_in_write(
    write: &redb::WriteTransaction,
    end: &ArchivedPollEnd,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    let Some((message, _)) = record_in_write(write, end.account_id, end.target)? else {
        return Ok(PollOutcome::MissingTarget);
    };
    if message.peer_account_id != end.peer_account_id {
        return Ok(PollOutcome::WrongConversation);
    }
    if tombstone_in_write(write, end.account_id, end.target)?.is_some() {
        return Ok(PollOutcome::Tombstoned);
    }
    if super::changes::author_of(&message) != end.actor {
        return Ok(PollOutcome::Invalid);
    }
    if loaded_definition_in_write(write, end.account_id, end.peer_account_id, end.target)?.is_none()
    {
        return Ok(PollOutcome::MissingDefinition);
    }
    if let Some(value) = end_row(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?,
        end.account_id,
        end.peer_account_id,
        end.target,
    )? {
        let old = ArchivedPollEnd::decode(end.account_id, end.peer_account_id, end.target, &value)?;
        if old.ended_at_ms <= end.ended_at_ms {
            return Ok(PollOutcome::Older);
        }
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?
        .insert(
            target_key(end.account_id, end.peer_account_id, end.target).as_slice(),
            end.encode()?.as_slice(),
        )?;
    append_log_in_write(write, prepared_end_subject(end))?;
    recount_target_tally_in_write(write, end.account_id, end.peer_account_id, end.target)?;
    Ok(PollOutcome::Applied)
}

/// Applies one friend packet's poll change, queuing a vote or end that arrived
/// before its definition.
pub(super) fn apply_packet_poll_definition_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedPollDefinition,
) -> Result<super::changes::ChangeOutcome, MessageArchiveStoreError> {
    match apply_poll_definition_in_write(write, prepared)? {
        PollOutcome::Applied | PollOutcome::Older => Ok(super::changes::ChangeOutcome::Applied),
        PollOutcome::MissingTarget => {
            super::changes::insert_pending_poll_definition_in_write(
                write,
                super::changes::PendingPollDefinition::from_prepared(prepared)?,
            )?;
            Ok(super::changes::ChangeOutcome::Pending)
        }
        PollOutcome::RetryPrepared => Err(MessageArchiveStoreError::PreparedStateChanged),
        _ => Ok(super::changes::ChangeOutcome::Dropped),
    }
}

pub(super) fn apply_packet_poll_vote_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedPollVote,
) -> Result<super::changes::ChangeOutcome, MessageArchiveStoreError> {
    match apply_poll_vote_in_write(write, prepared)? {
        PollOutcome::Applied | PollOutcome::Older => Ok(super::changes::ChangeOutcome::Applied),
        PollOutcome::MissingTarget | PollOutcome::MissingDefinition => {
            super::changes::insert_pending_poll_vote_in_write(
                write,
                super::changes::PendingPollVote::from_prepared(prepared)?,
            )?;
            Ok(super::changes::ChangeOutcome::Pending)
        }
        PollOutcome::RetryPrepared => Err(MessageArchiveStoreError::PreparedStateChanged),
        _ => Ok(super::changes::ChangeOutcome::Dropped),
    }
}

pub(super) fn apply_packet_poll_end_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedPollEnd,
) -> Result<super::changes::ChangeOutcome, MessageArchiveStoreError> {
    match apply_poll_end_in_write(write, prepared)? {
        PollOutcome::Applied | PollOutcome::Older => Ok(super::changes::ChangeOutcome::Applied),
        PollOutcome::MissingTarget | PollOutcome::MissingDefinition => {
            super::changes::insert_pending_poll_end_in_write(
                write,
                super::changes::PendingPollEnd::from_prepared(prepared)?,
            )?;
            Ok(super::changes::ChangeOutcome::Pending)
        }
        PollOutcome::RetryPrepared => Err(MessageArchiveStoreError::PreparedStateChanged),
        _ => Ok(super::changes::ChangeOutcome::Dropped),
    }
}

/// Applies the votes and ends that waited for this target's definition. The
/// sealed rows are already complete, so this runs no crypto under the writer.
pub(super) fn apply_waiting_poll_votes_and_ends_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let pending = super::changes::pending_polls_for_target(write, account, peer, target)?;
    for row in pending {
        let consumed = match &row.poll {
            super::changes::PendingPoll::Definition(_) => continue,
            super::changes::PendingPoll::Vote(vote) => matches!(
                apply_stored_poll_vote_in_write(write, &vote.vote)?,
                PollOutcome::Applied
                    | PollOutcome::Older
                    | PollOutcome::Invalid
                    | PollOutcome::Tombstoned
                    | PollOutcome::WrongConversation
            ),
            super::changes::PendingPoll::End(end) => matches!(
                apply_stored_poll_end_in_write(write, &end.end)?,
                PollOutcome::Applied
                    | PollOutcome::Older
                    | PollOutcome::Invalid
                    | PollOutcome::Tombstoned
                    | PollOutcome::WrongConversation
            ),
        };
        if consumed {
            super::changes::consume_pending_poll_snapshot(write, &row)?;
        }
    }
    Ok(())
}

/// Deletes every poll row of one target and its history log subjects.
pub(super) fn remove_target_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let key = target_key(account, peer, target);
    if let Some(value) = write
        .open_table(schema::MESSAGE_ARCHIVE_POLLS)?
        .remove(key.as_slice())?
    {
        let definition = ArchivedPollDefinition::decode(account, peer, target, value.value())?;
        remove_log_if_present(write, prepared_definition_subject(&definition))?;
    }
    let prefix = key.as_slice();
    let mut keys = Vec::new();
    {
        let table = write.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?;
        for row in table.range(prefix..)? {
            let (key, value) = row?;
            if !key.value().starts_with(prefix) {
                break;
            }
            if keys.len() == MAX_DM_POLL_VOTES {
                return Err(MessageArchiveStoreError::Corrupt(
                    "poll target exceeds its vote bound",
                ));
            }
            let voter = AccountId::from_bytes(
                key.value()[TARGET_KEY_BYTES..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let vote = ArchivedPollVote::decode(account, peer, target, voter, value.value())?;
            keys.push((key.value().to_vec(), vote));
        }
    }
    for (key, vote) in keys {
        write
            .open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?
            .remove(key.as_slice())?;
        remove_log_if_present(write, prepared_vote_subject(&vote))?;
    }
    if let Some(value) = write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?
        .remove(key.as_slice())?
    {
        let end = ArchivedPollEnd::decode(account, peer, target, value.value())?;
        remove_log_if_present(write, prepared_end_subject(&end))?;
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_TALLIES)?
        .remove(key.as_slice())?;
    remove_owed_poll_in_write(write, account, peer, target)?;
    Ok(())
}

/// Recomputes one target's tally from its vote rows, at most two of them.
pub(super) fn recount_target_tally_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<ArchivedPollTally, MessageArchiveStoreError> {
    let definition = loaded_definition_in_write(write, account, peer, target)?.ok_or(
        MessageArchiveStoreError::Corrupt("poll definition is missing for a tally"),
    )?;
    let end = end_row(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?,
        account,
        peer,
        target,
    )?
    .map(|value| ArchivedPollEnd::decode(account, peer, target, &value))
    .transpose()?;
    let mut tally = ArchivedPollTally {
        account_id: account,
        peer_account_id: peer,
        target,
        option_count: definition.poll.options.len() as u8,
        counts: [0; POLL_OPTIONS],
        voters: 0,
        ended_at_ms: end.as_ref().map_or(0, |end| end.ended_at_ms),
    };
    let prefix = target_key(account, peer, target);
    let table = write.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?;
    for (rows, row) in table.range(prefix.as_slice()..)?.enumerate() {
        let (key, value) = row?;
        if !key.value().starts_with(prefix.as_slice()) {
            break;
        }
        if rows == MAX_DM_POLL_VOTES {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll target exceeds its vote bound",
            ));
        }
        let voter = AccountId::from_bytes(
            key.value()[TARGET_KEY_BYTES..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        let vote = ArchivedPollVote::decode(account, peer, target, voter, value.value())?;
        if vote_fits_poll(vote.choices, &definition)
            && vote_before_end(vote.voted_at_ms, &definition, end.as_ref())
        {
            add_choices(&mut tally, vote.choices)?;
        }
    }
    write_tally(write, &tally)?;
    Ok(tally)
}

pub(super) fn audit_polls(read: &redb::ReadTransaction) -> Result<u64, MessageArchiveStoreError> {
    let definitions = read.open_table(schema::MESSAGE_ARCHIVE_POLLS)?;
    let votes = read.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?;
    let ends = read.open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?;
    let tallies = read.open_table(schema::MESSAGE_ARCHIVE_POLL_TALLIES)?;
    let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let deliveries = read.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
    let tombstones = read.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
    let mut log_subjects = 0_u64;
    let mut targets = Vec::new();
    for row in definitions.iter()? {
        let (key, value) = row?;
        let (account, peer, target) = decode_target_key(key.value())?;
        let definition = ArchivedPollDefinition::decode(account, peer, target, value.value())?;
        let Some(message) = message_in_read(&records, &deliveries, account, target)? else {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll definition names no live message",
            ));
        };
        if message.peer_account_id != peer || message.body != ArchivedMessageBody::Text {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll definition names the wrong message",
            ));
        }
        if super::changes::author_of(&message) != definition.actor {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll definition author is not the message author",
            ));
        }
        audit_poll_subject(
            read,
            prepared_definition_subject(&definition),
            &mut log_subjects,
        )?;
        targets.push((account, peer, target, definition));
    }
    for row in votes.iter()? {
        let (key, value) = row?;
        let (account, peer, target) = decode_target_key(
            key.value()
                .get(..TARGET_KEY_BYTES)
                .ok_or(MessageArchiveStoreError::InvalidRecord)?,
        )?;
        let voter = AccountId::from_bytes(
            key.value()[TARGET_KEY_BYTES..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        let vote = ArchivedPollVote::decode(account, peer, target, voter, value.value())?;
        message_in_read(&records, &deliveries, account, target)?.ok_or(
            MessageArchiveStoreError::Corrupt("poll vote names no live message"),
        )?;
        let definition_key = target_key(account, peer, target);
        let definition_value = definitions.get(definition_key.as_slice())?.ok_or(
            MessageArchiveStoreError::Corrupt("poll vote names no definition"),
        )?;
        let definition =
            ArchivedPollDefinition::decode(account, peer, target, definition_value.value())?;
        if !vote_fits_poll(vote.choices, &definition) {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll vote does not fit its definition",
            ));
        }
        if tombstones
            .get(delivery_index_key(account, target).as_slice())?
            .is_some()
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll vote names a deleted message",
            ));
        }
        audit_poll_subject(read, prepared_vote_subject(&vote), &mut log_subjects)?;
    }
    for row in ends.iter()? {
        let (key, value) = row?;
        let (account, peer, target) = decode_target_key(key.value())?;
        let end = ArchivedPollEnd::decode(account, peer, target, value.value())?;
        let Some(message) = message_in_read(&records, &deliveries, account, target)? else {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll end names no live message",
            ));
        };
        if message.peer_account_id != peer || super::changes::author_of(&message) != end.actor {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll end author is not the message author",
            ));
        }
        if definitions
            .get(target_key(account, peer, target).as_slice())?
            .is_none()
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll end names no definition",
            ));
        }
        audit_poll_subject(read, prepared_end_subject(&end), &mut log_subjects)?;
    }
    for row in tallies.iter()? {
        let (key, value) = row?;
        let (account, peer, target) = decode_target_key(key.value())?;
        let tally = ArchivedPollTally::decode(account, peer, target, value.value())?;
        let Some((_, _, _, definition)) = targets
            .iter()
            .find(|(a, p, t, _)| *a == account && *p == peer && *t == target)
        else {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll tally names no definition",
            ));
        };
        let expected = recount_in_read(&votes, account, peer, target, definition, &ends)?;
        if tally != expected {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll tally does not match its votes",
            ));
        }
    }
    for (account, peer, target, definition) in &targets {
        let expected = recount_in_read(&votes, *account, *peer, *target, definition, &ends)?;
        let stored = poll_tally_row(
            &read.open_table(schema::MESSAGE_ARCHIVE_POLL_TALLIES)?,
            *account,
            *peer,
            *target,
        )?
        .map(|value| ArchivedPollTally::decode(*account, *peer, *target, &value))
        .transpose()?;
        if stored != Some(expected) {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll definition has no matching tally",
            ));
        }
    }
    Ok(log_subjects)
}

fn audit_poll_subject(
    read: &redb::ReadTransaction,
    subject: LogSubject,
    count: &mut u64,
) -> Result<(), MessageArchiveStoreError> {
    super::audit::audit_subject(
        &read.open_table(schema::MESSAGE_ARCHIVE_LOG)?,
        subject,
        super::history::load_log_meta(&read.open_table(schema::MESSAGE_ARCHIVE_LOG_META)?)?
            .next_seq,
    )?;
    *count += 1;
    Ok(())
}

fn recount_in_read(
    votes: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    definition: &ArchivedPollDefinition,
    ends: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<ArchivedPollTally, MessageArchiveStoreError> {
    let end = ends
        .get(target_key(account, peer, target).as_slice())?
        .map(|value| ArchivedPollEnd::decode(account, peer, target, value.value()))
        .transpose()?;
    let mut tally = ArchivedPollTally {
        account_id: account,
        peer_account_id: peer,
        target,
        option_count: definition.poll.options.len() as u8,
        counts: [0; POLL_OPTIONS],
        voters: 0,
        ended_at_ms: end.as_ref().map_or(0, |end| end.ended_at_ms),
    };
    let prefix = target_key(account, peer, target);
    for (rows, row) in votes.range(prefix.as_slice()..)?.enumerate() {
        let (key, value) = row?;
        if !key.value().starts_with(prefix.as_slice()) {
            break;
        }
        if rows == MAX_DM_POLL_VOTES {
            return Err(MessageArchiveStoreError::Corrupt(
                "poll target exceeds its vote bound",
            ));
        }
        let voter = AccountId::from_bytes(
            key.value()[TARGET_KEY_BYTES..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        let vote = ArchivedPollVote::decode(account, peer, target, voter, value.value())?;
        if vote_fits_poll(vote.choices, definition)
            && vote_before_end(vote.voted_at_ms, definition, end.as_ref())
        {
            add_choices(&mut tally, vote.choices)?;
        }
    }
    Ok(tally)
}

fn message_in_read(
    records: &impl ReadableTable<&'static [u8], &'static [u8]>,
    deliveries: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    target: DeliveryId,
) -> Result<Option<ArchivedMessage>, MessageArchiveStoreError> {
    let sequence = deliveries
        .get(delivery_index_key(account, target).as_slice())?
        .map(|value| decode_sequence(value.value()))
        .transpose()?;
    let Some(sequence) = sequence else {
        return Ok(None);
    };
    records
        .get(record_key(account, sequence).as_slice())?
        .map(|value| decode_record(account, sequence, value.value()))
        .transpose()
}

fn definition_target(
    device: &DeviceKeyBundle,
    deliveries: &impl ReadableTable<&'static [u8], &'static [u8]>,
    records: &impl ReadableTable<&'static [u8], &'static [u8]>,
    tombstones: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    definition: &ArchivedPollDefinition,
) -> Result<DefinitionTarget, MessageArchiveStoreError> {
    if tombstones
        .get(delivery_index_key(account, definition.target).as_slice())?
        .is_some()
    {
        return Ok(DefinitionTarget::Missing);
    }
    let Some(message) = message_in_read(records, deliveries, account, definition.target)? else {
        return Ok(DefinitionTarget::Missing);
    };
    if message.peer_account_id != peer {
        return Ok(DefinitionTarget::WrongConversation);
    }
    if super::changes::author_of(&message) != definition.actor {
        return Ok(DefinitionTarget::AuthorMismatch);
    }
    if message.body != ArchivedMessageBody::Text {
        return Ok(DefinitionTarget::TextMismatch);
    }
    let binding = message.binding(device)?;
    let body = open_local_message_body(device, &binding, message.sealed())?;
    let text = decode_canonical_body::<hub_core::direct_message::DirectMessage>(&body)
        .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
    let same_question = poll_question_from_fallback(text.text.as_str())
        .is_some_and(|question| question == definition.poll.question.as_str());
    Ok(if same_question {
        DefinitionTarget::Match
    } else {
        DefinitionTarget::TextMismatch
    })
}

/// What one pending poll row is about.
pub(super) fn pending_definition_target(
    device: &DeviceKeyBundle,
    message: &ArchivedMessage,
    definition: &ArchivedPollDefinition,
) -> Result<DefinitionTarget, MessageArchiveStoreError> {
    if message.peer_account_id != definition.peer_account_id {
        return Ok(DefinitionTarget::WrongConversation);
    }
    if super::changes::author_of(message) != definition.actor {
        return Ok(DefinitionTarget::AuthorMismatch);
    }
    if message.body != ArchivedMessageBody::Text {
        return Ok(DefinitionTarget::TextMismatch);
    }
    let binding = message.binding(device)?;
    let body = open_local_message_body(device, &binding, message.sealed())?;
    let text = decode_canonical_body::<hub_core::direct_message::DirectMessage>(&body)
        .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
    Ok(
        if poll_question_from_fallback(text.text.as_str())
            .is_some_and(|question| question == definition.poll.question.as_str())
        {
            DefinitionTarget::Match
        } else {
            DefinitionTarget::TextMismatch
        },
    )
}

pub(super) fn pending_definition_target_for_prepared(
    device: &DeviceKeyBundle,
    message: &ArchivedMessage,
    definition: &ArchivedPollDefinition,
) -> Result<bool, MessageArchiveStoreError> {
    Ok(pending_definition_target(device, message, definition)? == DefinitionTarget::Match)
}

fn loaded_definition_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<ArchivedPollDefinition>, MessageArchiveStoreError> {
    definition_row(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLLS)?,
        account,
        peer,
        target,
    )?
    .map(|value| ArchivedPollDefinition::decode(account, peer, target, &value))
    .transpose()
}

pub(super) fn vote_fits_poll(choices: PollChoices, definition: &ArchivedPollDefinition) -> bool {
    let options = definition.poll.options.len();
    let allowed = if options >= POLL_OPTIONS {
        POLL_CHOICE_BITS
    } else {
        (1 << options) - 1
    };
    choices & !allowed == 0 && (definition.poll.multiple || choices.count_ones() <= 1)
}

/// A vote counts when it is signed no later than the effective end plus the skew. Accepted limit
/// (CLK-A9, decision 2026-11-30): a DM poll's tally is advisory against a vote signed after the
/// poll closed but dated before its end, which no device can tell from a late honest one.
fn vote_before_end(
    voted_at_ms: u64,
    definition: &ArchivedPollDefinition,
    end: Option<&ArchivedPollEnd>,
) -> bool {
    effective_end(definition, end).is_none_or(|end| {
        voted_at_ms <= end.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
    })
}

fn effective_end(
    definition: &ArchivedPollDefinition,
    end: Option<&ArchivedPollEnd>,
) -> Option<u64> {
    match (definition.poll.ends_at_ms, end.map(|end| end.ended_at_ms)) {
        (Some(scheduled), Some(early)) => Some(scheduled.min(early)),
        (Some(scheduled), None) => Some(scheduled),
        (None, Some(early)) => Some(early),
        (None, None) => None,
    }
}

fn vote_rank(vote: &ArchivedPollVote) -> (u64, DeliveryId) {
    (vote.voted_at_ms, vote.delivery)
}

fn definition_rank(definition: &ArchivedPollDefinition) -> (u64, DeliveryId) {
    (definition.created_at_ms, definition.delivery)
}

fn add_choices(
    tally: &mut ArchivedPollTally,
    choices: PollChoices,
) -> Result<(), MessageArchiveStoreError> {
    for option in 0..POLL_OPTIONS {
        if choices & (1 << option) != 0 {
            tally.counts[option] = tally.counts[option]
                .checked_add(1)
                .ok_or(MessageArchiveStoreError::Corrupt("poll tally overflow"))?;
        }
    }
    if choices != 0 {
        tally.voters = tally
            .voters
            .checked_add(1)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "poll voter count overflow",
            ))?;
    }
    Ok(())
}

fn direction_for(
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
) -> Result<LocalMessageDirection, MessageArchiveStoreError> {
    if actor == account {
        Ok(LocalMessageDirection::Outgoing)
    } else if actor == peer {
        Ok(LocalMessageDirection::Incoming)
    } else {
        Err(MessageArchiveStoreError::InvalidEnvelope)
    }
}

#[derive(Clone, Copy)]
struct PollSealScope {
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
    target: DeliveryId,
    delivery: DeliveryId,
    created_at_ms: u64,
    admitted_at_ms: u64,
}

fn seal_poll_body(
    device: &DeviceKeyBundle,
    scope: PollSealScope,
    canonical: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<([u8; 32], SealedLocalMessage), MessageArchiveStoreError> {
    let id = poll_seal_id(device, scope, canonical);
    let binding = poll_binding(device, scope, id)?;
    let sealed = seal_local_message_body(device, &binding, canonical, entropy)?;
    Ok((id, sealed))
}

fn open_poll_body(
    device: &DeviceKeyBundle,
    device_id: DeviceId,
    device_generation: u32,
    scope: PollSealScope,
    binding: [u8; 32],
    sealed: &SealedLocalMessage,
) -> Result<Vec<u8>, MessageArchiveStoreError> {
    if device.device_id() != device_id || device.generation() != device_generation {
        return Err(MessageArchiveStoreError::WrongDevice);
    }
    let binding = poll_binding(device, scope, binding)?;
    Ok(open_local_message_body(device, &binding, sealed)?)
}

fn poll_seal_id(device: &DeviceKeyBundle, scope: PollSealScope, canonical: &[u8]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("hub.local-poll-seal-id.v1");
    hash.update(device.encryption_key().public_key().as_bytes());
    for bytes in [
        scope.account.as_bytes().as_slice(),
        scope.peer.as_bytes().as_slice(),
        scope.actor.as_bytes().as_slice(),
        scope.target.as_bytes().as_slice(),
        scope.delivery.as_bytes().as_slice(),
    ] {
        hash.update(bytes);
    }
    hash.update(&scope.created_at_ms.to_be_bytes());
    hash.update(&(canonical.len() as u64).to_be_bytes());
    hash.update(canonical);
    *hash.finalize().as_bytes()
}

fn poll_binding(
    device: &DeviceKeyBundle,
    scope: PollSealScope,
    id: [u8; 32],
) -> Result<LocalMessageBinding, MessageArchiveStoreError> {
    let direction = direction_for(scope.account, scope.peer, scope.actor)?;
    if id == [0; 32]
        || scope.account == scope.peer
        || scope.target.as_bytes() == &[0; 16]
        || scope.delivery.as_bytes() == &[0; 16]
        || scope.delivery == scope.target
        || scope.created_at_ms == 0
        || scope.admitted_at_ms == 0
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(LocalMessageBinding::new(
        device,
        scope.account,
        scope.peer,
        direction,
        scope.delivery,
        PacketId::from_bytes(id),
        scope.created_at_ms,
        scope.admitted_at_ms,
        POLL_SEAL_SLOT,
    ))
}

/// A definition this device's own poll message still owes its peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwedPollDefinition {
    pub peer_account_id: AccountId,
    pub poll: DirectMessagePoll,
}

fn owed_binding(
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    created_at_ms: u64,
) -> LocalMessageBinding {
    let mut hash = blake3::Hasher::new_derive_key("hub.local-poll-owed-seal-id.v1");
    hash.update(account.as_bytes());
    hash.update(peer.as_bytes());
    hash.update(target.as_bytes());
    LocalMessageBinding::new(
        device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        target,
        PacketId::from_bytes(*hash.finalize().as_bytes()),
        created_at_ms,
        created_at_ms,
        POLL_OWED_SEAL_SLOT,
    )
}

/// The owed row of the poll message `target` this device is sending: `poll`
/// naming `target`, sealed to `device`.
pub(crate) fn prepare_owed_poll(
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    poll: &DirectMessagePoll,
    created_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<Vec<u8>, MessageArchiveStoreError> {
    let mut body = poll.clone();
    body.target = target;
    body.validate_shape()
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    if account == peer || created_at_ms == 0 {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    }
    let canonical =
        encode_canonical_body(&body).map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let binding = owed_binding(device, account, peer, target, created_at_ms);
    let sealed = seal_local_message_body(device, &binding, &canonical, entropy)?.encode()?;
    let mut row = vec![OWED_ROW_VERSION];
    row.extend_from_slice(&created_at_ms.to_be_bytes());
    row.extend_from_slice(&sealed);
    Ok(row)
}

/// Keeps the owed row `prepare_owed_poll` made, in the message's own commit.
pub(crate) fn put_owed_poll_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    row: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_OWED)?
        .insert(target_key(account, peer, target).as_slice(), row)?;
    Ok(())
}

fn remove_owed_poll_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_OWED)?
        .remove(target_key(account, peer, target).as_slice())?;
    Ok(())
}

fn open_owed_poll(
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    row: &[u8],
) -> Result<DirectMessagePoll, MessageArchiveStoreError> {
    if row.first() != Some(&OWED_ROW_VERSION) || row.len() < 9 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let created_at_ms = u64::from_be_bytes(
        row[1..9]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    let sealed = SealedLocalMessage::decode(&row[9..])?;
    let binding = owed_binding(device, account, peer, target, created_at_ms);
    let canonical = open_local_message_body(device, &binding, &sealed)?;
    let poll = decode_canonical_body::<DirectMessagePoll>(&canonical)
        .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
    if poll.target != target {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(poll)
}

pub(super) fn target_key(
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> [u8; TARGET_KEY_BYTES] {
    let mut key = [0; TARGET_KEY_BYTES];
    key[..32].copy_from_slice(account.as_bytes());
    key[32..64].copy_from_slice(peer.as_bytes());
    key[64..].copy_from_slice(target.as_bytes());
    key
}

pub(super) fn vote_key(
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    voter: AccountId,
) -> [u8; VOTE_KEY_BYTES] {
    let mut key = [0; VOTE_KEY_BYTES];
    key[..TARGET_KEY_BYTES].copy_from_slice(&target_key(account, peer, target));
    key[TARGET_KEY_BYTES..].copy_from_slice(voter.as_bytes());
    key
}

pub(super) fn decode_target_key(
    key: &[u8],
) -> Result<(AccountId, AccountId, DeliveryId), MessageArchiveStoreError> {
    if key.len() != TARGET_KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok((
        AccountId::from_bytes(
            key[..32]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
        AccountId::from_bytes(
            key[32..64]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
        DeliveryId::from_bytes(
            key[64..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
    ))
}

fn definition_row(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    Ok(table
        .get(target_key(account, peer, target).as_slice())?
        .map(|value| value.value().to_vec()))
}

fn vote_row(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    voter: AccountId,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    Ok(table
        .get(vote_key(account, peer, target, voter).as_slice())?
        .map(|value| value.value().to_vec()))
}

fn end_row(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    Ok(table
        .get(target_key(account, peer, target).as_slice())?
        .map(|value| value.value().to_vec()))
}

fn poll_tally_row(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    Ok(table
        .get(target_key(account, peer, target).as_slice())?
        .map(|value| value.value().to_vec()))
}

fn write_tally(
    write: &redb::WriteTransaction,
    tally: &ArchivedPollTally,
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_TALLIES)?
        .insert(
            target_key(tally.account_id, tally.peer_account_id, tally.target).as_slice(),
            tally.encode().as_slice(),
        )?;
    Ok(())
}

pub(super) fn remove_log_if_present(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<(), MessageArchiveStoreError> {
    let exists = write
        .open_table(schema::MESSAGE_ARCHIVE_LOG)?
        .get(log_subject_key(&subject.encode()).as_slice())?
        .is_some();
    if exists {
        remove_log_subject_in_write(write, subject)?;
    }
    Ok(())
}

fn prepared_definition_subject(definition: &ArchivedPollDefinition) -> LogSubject {
    LogSubject::PollDefinition {
        account_id: definition.account_id,
        peer_account_id: definition.peer_account_id,
        target: definition.target,
    }
}

fn prepared_vote_subject(vote: &ArchivedPollVote) -> LogSubject {
    LogSubject::PollVote {
        account_id: vote.account_id,
        peer_account_id: vote.peer_account_id,
        target: vote.target,
        voter: vote.voter,
    }
}

fn prepared_end_subject(end: &ArchivedPollEnd) -> LogSubject {
    LogSubject::PollEnd {
        account_id: end.account_id,
        peer_account_id: end.peer_account_id,
        target: end.target,
    }
}

impl ArchivedPollDefinition {
    pub(super) fn encode(&self) -> Result<Vec<u8>, MessageArchiveStoreError> {
        let sealed = self.sealed.encode()?;
        if sealed.len() > MAX_SEALED_LOCAL_MESSAGE_BYTES {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let poll = encode_canonical_body(&self.poll)
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        let poll_len =
            u32::try_from(poll.len()).map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        let sealed_len =
            u32::try_from(sealed.len()).map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        let mut bytes = Vec::with_capacity(MAX_DEFINITION_BYTES);
        bytes.extend_from_slice(&POLL_ROW_VERSION.to_be_bytes());
        bytes.extend_from_slice(self.device_id.as_bytes());
        bytes.extend_from_slice(&self.device_generation.to_be_bytes());
        bytes.push(direction_code(self.direction));
        bytes.extend_from_slice(self.delivery.as_bytes());
        bytes.extend_from_slice(self.actor.as_bytes());
        bytes.extend_from_slice(&self.binding);
        bytes.extend_from_slice(&self.created_at_ms.to_be_bytes());
        bytes.extend_from_slice(&self.admitted_at_ms.to_be_bytes());
        bytes.extend_from_slice(&poll_len.to_be_bytes());
        bytes.extend_from_slice(&poll);
        bytes.extend_from_slice(&sealed_len.to_be_bytes());
        bytes.extend_from_slice(&sealed);
        bytes.extend_from_slice(checksum(DEFINITION_CHECKSUM_CONTEXT, &bytes).as_bytes());
        Ok(bytes)
    }

    pub(super) fn decode(
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        encoded: &[u8],
    ) -> Result<Self, MessageArchiveStoreError> {
        if encoded.len() < 2 + CHECKSUM_BYTES || encoded.len() > MAX_DEFINITION_BYTES {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let body_len = encoded.len() - CHECKSUM_BYTES;
        if checksum(DEFINITION_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes()
            != &encoded[body_len..]
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let mut reader = SliceReader::new(&encoded[..body_len]);
        if reader.u16()? != POLL_ROW_VERSION {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let device_id = DeviceId::from_bytes(reader.array()?);
        let device_generation = reader.u32()?;
        let direction = decode_direction(reader.u8()?)?;
        let delivery = DeliveryId::from_bytes(reader.array()?);
        let actor = AccountId::from_bytes(reader.array()?);
        let binding: [u8; 32] = reader.array()?;
        let created_at_ms = reader.u64()?;
        let admitted_at_ms = reader.u64()?;
        let poll_len = reader.u32()? as usize;
        let poll = decode_canonical_body::<DirectMessagePoll>(reader.take(poll_len)?)
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        let sealed_len = reader.u32()? as usize;
        if sealed_len > MAX_SEALED_LOCAL_MESSAGE_BYTES || reader.remaining() != sealed_len {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let sealed = SealedLocalMessage::decode(reader.take(sealed_len)?)?;
        let definition = Self {
            account_id: account,
            peer_account_id: peer,
            target,
            delivery,
            actor,
            device_id,
            device_generation,
            direction,
            created_at_ms,
            admitted_at_ms,
            binding,
            poll,
            sealed,
        };
        definition.validate()?;
        Ok(definition)
    }

    fn validate(&self) -> Result<(), MessageArchiveStoreError> {
        if self.account_id == self.peer_account_id
            || self.account_id.as_bytes() == &[0; 32]
            || self.peer_account_id.as_bytes() == &[0; 32]
            || self.target.as_bytes() == &[0; 16]
            || self.delivery.as_bytes() == &[0; 16]
            || self.delivery == self.target
            || self.device_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.created_at_ms == 0
            || self.admitted_at_ms == 0
            || self.binding == [0; 32]
            || self.poll.target != self.target
            || direction_for(self.account_id, self.peer_account_id, self.actor).ok()
                != Some(self.direction)
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        self.poll
            .validate_shape()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        Ok(())
    }
}

impl ArchivedPollVote {
    pub(super) fn encode(&self) -> Result<Vec<u8>, MessageArchiveStoreError> {
        let sealed = self.sealed.encode()?;
        if sealed.len() > MAX_SEALED_LOCAL_MESSAGE_BYTES {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let sealed_len =
            u32::try_from(sealed.len()).map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        let mut bytes = Vec::with_capacity(MAX_VOTE_BYTES);
        bytes.extend_from_slice(&POLL_ROW_VERSION.to_be_bytes());
        bytes.extend_from_slice(self.device_id.as_bytes());
        bytes.extend_from_slice(&self.device_generation.to_be_bytes());
        bytes.push(direction_code(self.direction));
        bytes.extend_from_slice(self.delivery.as_bytes());
        bytes.extend_from_slice(&self.binding);
        bytes.extend_from_slice(&self.voted_at_ms.to_be_bytes());
        bytes.extend_from_slice(&self.admitted_at_ms.to_be_bytes());
        bytes.extend_from_slice(&self.choices.to_be_bytes());
        bytes.extend_from_slice(&sealed_len.to_be_bytes());
        bytes.extend_from_slice(&sealed);
        bytes.extend_from_slice(checksum(VOTE_CHECKSUM_CONTEXT, &bytes).as_bytes());
        Ok(bytes)
    }

    pub(super) fn decode(
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        voter: AccountId,
        encoded: &[u8],
    ) -> Result<Self, MessageArchiveStoreError> {
        if encoded.len() < 2 + CHECKSUM_BYTES || encoded.len() > MAX_VOTE_BYTES {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let body_len = encoded.len() - CHECKSUM_BYTES;
        if checksum(VOTE_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..]
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let mut reader = SliceReader::new(&encoded[..body_len]);
        if reader.u16()? != POLL_ROW_VERSION {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let device_id = DeviceId::from_bytes(reader.array()?);
        let device_generation = reader.u32()?;
        let direction = decode_direction(reader.u8()?)?;
        let delivery = DeliveryId::from_bytes(reader.array()?);
        let binding: [u8; 32] = reader.array()?;
        let voted_at_ms = reader.u64()?;
        let admitted_at_ms = reader.u64()?;
        let choices = reader.u16()?;
        let sealed_len = reader.u32()? as usize;
        if sealed_len > MAX_SEALED_LOCAL_MESSAGE_BYTES || reader.remaining() != sealed_len {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let sealed = SealedLocalMessage::decode(reader.take(sealed_len)?)?;
        let vote = Self {
            account_id: account,
            peer_account_id: peer,
            target,
            voter,
            device_id,
            device_generation,
            direction,
            delivery,
            binding,
            voted_at_ms,
            admitted_at_ms,
            choices,
            sealed,
        };
        vote.validate()?;
        Ok(vote)
    }

    fn validate(&self) -> Result<(), MessageArchiveStoreError> {
        if self.account_id == self.peer_account_id
            || self.account_id.as_bytes() == &[0; 32]
            || self.peer_account_id.as_bytes() == &[0; 32]
            || self.target.as_bytes() == &[0; 16]
            || self.delivery.as_bytes() == &[0; 16]
            || self.delivery == self.target
            || self.device_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.voted_at_ms == 0
            || self.admitted_at_ms == 0
            || self.binding == [0; 32]
            || self.choices & !POLL_CHOICE_BITS != 0
            || direction_for(self.account_id, self.peer_account_id, self.voter).ok()
                != Some(self.direction)
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(())
    }
}

impl ArchivedPollEnd {
    pub(super) fn encode(&self) -> Result<Vec<u8>, MessageArchiveStoreError> {
        let sealed = self.sealed.encode()?;
        if sealed.len() > MAX_SEALED_LOCAL_MESSAGE_BYTES {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let sealed_len =
            u32::try_from(sealed.len()).map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        let mut bytes = Vec::with_capacity(MAX_END_BYTES);
        bytes.extend_from_slice(&POLL_ROW_VERSION.to_be_bytes());
        bytes.extend_from_slice(self.device_id.as_bytes());
        bytes.extend_from_slice(&self.device_generation.to_be_bytes());
        bytes.push(direction_code(self.direction));
        bytes.extend_from_slice(self.delivery.as_bytes());
        bytes.extend_from_slice(self.actor.as_bytes());
        bytes.extend_from_slice(&self.binding);
        bytes.extend_from_slice(&self.ended_at_ms.to_be_bytes());
        bytes.extend_from_slice(&self.admitted_at_ms.to_be_bytes());
        bytes.extend_from_slice(&sealed_len.to_be_bytes());
        bytes.extend_from_slice(&sealed);
        bytes.extend_from_slice(checksum(END_CHECKSUM_CONTEXT, &bytes).as_bytes());
        Ok(bytes)
    }

    pub(super) fn decode(
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        encoded: &[u8],
    ) -> Result<Self, MessageArchiveStoreError> {
        if encoded.len() < 2 + CHECKSUM_BYTES || encoded.len() > MAX_END_BYTES {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let body_len = encoded.len() - CHECKSUM_BYTES;
        if checksum(END_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..] {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let mut reader = SliceReader::new(&encoded[..body_len]);
        if reader.u16()? != POLL_ROW_VERSION {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let device_id = DeviceId::from_bytes(reader.array()?);
        let device_generation = reader.u32()?;
        let direction = decode_direction(reader.u8()?)?;
        let delivery = DeliveryId::from_bytes(reader.array()?);
        let actor = AccountId::from_bytes(reader.array()?);
        let binding: [u8; 32] = reader.array()?;
        let ended_at_ms = reader.u64()?;
        let admitted_at_ms = reader.u64()?;
        let sealed_len = reader.u32()? as usize;
        if sealed_len > MAX_SEALED_LOCAL_MESSAGE_BYTES || reader.remaining() != sealed_len {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let sealed = SealedLocalMessage::decode(reader.take(sealed_len)?)?;
        let end = Self {
            account_id: account,
            peer_account_id: peer,
            target,
            delivery,
            actor,
            device_id,
            device_generation,
            direction,
            binding,
            ended_at_ms,
            admitted_at_ms,
            sealed,
        };
        end.validate()?;
        Ok(end)
    }

    fn validate(&self) -> Result<(), MessageArchiveStoreError> {
        if self.account_id == self.peer_account_id
            || self.account_id.as_bytes() == &[0; 32]
            || self.peer_account_id.as_bytes() == &[0; 32]
            || self.target.as_bytes() == &[0; 16]
            || self.delivery.as_bytes() == &[0; 16]
            || self.delivery == self.target
            || self.device_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.ended_at_ms == 0
            || self.admitted_at_ms == 0
            || self.binding == [0; 32]
            || direction_for(self.account_id, self.peer_account_id, self.actor).ok()
                != Some(self.direction)
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(())
    }
}

impl ArchivedPollTally {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(POLL_TALLY_BYTES);
        bytes.extend_from_slice(&POLL_ROW_VERSION.to_be_bytes());
        bytes.push(self.option_count);
        for count in self.counts {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&self.voters.to_be_bytes());
        bytes.extend_from_slice(&self.ended_at_ms.to_be_bytes());
        bytes.extend_from_slice(checksum(TALLY_CHECKSUM_CONTEXT, &bytes).as_bytes());
        bytes
    }

    pub(super) fn decode(
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        encoded: &[u8],
    ) -> Result<Self, MessageArchiveStoreError> {
        if encoded.len() != POLL_TALLY_BYTES {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let body_len = encoded.len() - CHECKSUM_BYTES;
        if checksum(TALLY_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..]
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let mut reader = SliceReader::new(&encoded[..body_len]);
        if reader.u16()? != POLL_ROW_VERSION {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let option_count = reader.u8()?;
        let mut counts = [0_u32; POLL_OPTIONS];
        for count in &mut counts {
            *count = reader.u32()?;
        }
        let voters = reader.u32()?;
        let ended_at_ms = reader.u64()?;
        if option_count as usize > POLL_OPTIONS || reader.remaining() != 0 {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(Self {
            account_id: account,
            peer_account_id: peer,
            target,
            option_count,
            counts,
            voters,
            ended_at_ms,
        })
    }
}

/// A prepared batch of poll changes that waited for a fallback message.
pub(super) struct PreparedPendingPolls {
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    pending: Vec<super::changes::PendingPollSnapshot>,
    definition_matches: Vec<bool>,
}

pub(super) fn prepare_pending_polls(
    store: &Store,
    device: &DeviceKeyBundle,
    message: &ArchivedMessage,
) -> Result<PreparedPendingPolls, MessageArchiveStoreError> {
    let account = message.account_id;
    let peer = message.peer_account_id;
    let target = message.delivery_id;
    let read = store.database().begin_read()?;
    let pending = super::changes::pending_polls_for_target_in_read(&read, account, peer, target)?;
    let mut definition_matches = Vec::with_capacity(pending.len());
    for row in &pending {
        definition_matches.push(match &row.poll {
            super::changes::PendingPoll::Definition(definition) => {
                pending_definition_target_for_prepared(device, message, &definition.definition)?
            }
            _ => false,
        });
    }
    Ok(PreparedPendingPolls {
        account,
        peer,
        target,
        pending,
        definition_matches,
    })
}

impl PreparedPendingPolls {
    pub(super) fn matches_record(&self, message: &ArchivedMessage) -> bool {
        self.account == message.account_id
            && self.peer == message.peer_account_id
            && self.target == message.delivery_id
    }

    pub(super) fn fingerprint(&self) -> Result<[u8; 32], MessageArchiveStoreError> {
        let mut hash = blake3::Hasher::new_derive_key("hub.message-archive-pending-polls.v1");
        hash.update(self.account.as_bytes());
        hash.update(self.peer.as_bytes());
        hash.update(self.target.as_bytes());
        for (row, matches) in self.pending.iter().zip(&self.definition_matches) {
            for bytes in [&row.target_key, &row.target_value, &row.order_key] {
                hash.update(&(bytes.len() as u64).to_be_bytes());
                hash.update(bytes);
            }
            hash.update(&[u8::from(*matches)]);
        }
        Ok(*hash.finalize().as_bytes())
    }

    pub(super) fn validate_in_write(
        &self,
        write: &redb::WriteTransaction,
    ) -> Result<(), MessageArchiveStoreError> {
        let current =
            super::changes::pending_polls_for_target(write, self.account, self.peer, self.target)?;
        if current.len() != self.pending.len()
            || current.iter().zip(&self.pending).any(|(a, b)| {
                a.target_key != b.target_key
                    || a.target_value != b.target_value
                    || a.order_key != b.order_key
            })
        {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        Ok(())
    }

    pub(super) fn apply_in_write(
        &self,
        write: &redb::WriteTransaction,
    ) -> Result<(), MessageArchiveStoreError> {
        self.validate_in_write(write)?;
        for (index, row) in self.pending.iter().enumerate() {
            if !super::changes::pending_poll_snapshot_present(write, row)? {
                continue;
            }
            let consumed = match &row.poll {
                super::changes::PendingPoll::Definition(definition) => matches!(
                    apply_pending_poll_definition_in_write(
                        write,
                        &definition.definition,
                        self.definition_matches.get(index).copied().unwrap_or(false),
                    )?,
                    PollOutcome::Applied
                        | PollOutcome::Older
                        | PollOutcome::Invalid
                        | PollOutcome::Tombstoned
                        | PollOutcome::WrongConversation
                ),
                super::changes::PendingPoll::Vote(vote) => matches!(
                    apply_pending_poll_vote_in_write(write, &vote.vote)?,
                    PollOutcome::Applied
                        | PollOutcome::Older
                        | PollOutcome::Invalid
                        | PollOutcome::Tombstoned
                        | PollOutcome::WrongConversation
                ),
                super::changes::PendingPoll::End(end) => matches!(
                    apply_pending_poll_end_in_write(write, &end.end)?,
                    PollOutcome::Applied
                        | PollOutcome::Older
                        | PollOutcome::Invalid
                        | PollOutcome::Tombstoned
                        | PollOutcome::WrongConversation
                ),
            };
            if consumed {
                super::changes::consume_pending_poll_snapshot(write, row)?;
            }
        }
        Ok(())
    }
}

pub(super) fn apply_pending_poll_vote_in_write(
    write: &redb::WriteTransaction,
    vote: &ArchivedPollVote,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    apply_stored_poll_vote_in_write(write, vote)
}

pub(super) fn apply_pending_poll_end_in_write(
    write: &redb::WriteTransaction,
    end: &ArchivedPollEnd,
) -> Result<PollOutcome, MessageArchiveStoreError> {
    apply_stored_poll_end_in_write(write, end)
}

impl MessageArchiveRepository<'_> {
    /// Every definition this device's own poll messages of `account` still
    /// owe, opened with `device`. A row this device cannot open is skipped:
    /// it was sealed to another device generation and can never be sent.
    pub fn owed_poll_definitions(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
    ) -> Result<Vec<OwedPollDefinition>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MESSAGE_ARCHIVE_POLL_OWED)?;
        let mut owed = Vec::new();
        for row in table.range(account.as_bytes().as_slice()..)? {
            let (key, value) = row?;
            if !key.value().starts_with(account.as_bytes()) {
                break;
            }
            let (_, peer, target) = decode_target_key(key.value())?;
            if let Ok(poll) = open_owed_poll(device, account, peer, target, value.value()) {
                owed.push(OwedPollDefinition {
                    peer_account_id: peer,
                    poll,
                });
            }
        }
        Ok(owed)
    }

    /// The definition this device's own poll message `target` still owes, if
    /// it owes one.
    pub fn owed_poll_definition(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<Option<DirectMessagePoll>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        read.open_table(schema::MESSAGE_ARCHIVE_POLL_OWED)?
            .get(target_key(account, peer, target).as_slice())?
            .map(|value| open_owed_poll(device, account, peer, target, value.value()))
            .transpose()
    }

    pub fn poll_definition(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<Option<ArchivedPollDefinition>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        definition_row(
            &read.open_table(schema::MESSAGE_ARCHIVE_POLLS)?,
            account,
            peer,
            target,
        )?
        .map(|value| ArchivedPollDefinition::decode(account, peer, target, &value))
        .transpose()
    }

    pub fn poll_vote(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        voter: AccountId,
    ) -> Result<Option<ArchivedPollVote>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        vote_row(
            &read.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?,
            account,
            peer,
            target,
            voter,
        )?
        .map(|value| ArchivedPollVote::decode(account, peer, target, voter, &value))
        .transpose()
    }

    pub fn poll_votes(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<Vec<ArchivedPollVote>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let prefix = target_key(account, peer, target);
        let table = read.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?;
        let mut votes = Vec::new();
        for row in table.range(prefix.as_slice()..)? {
            let (key, value) = row?;
            if !key.value().starts_with(prefix.as_slice()) {
                break;
            }
            if votes.len() == MAX_DM_POLL_VOTES {
                return Err(MessageArchiveStoreError::Corrupt(
                    "poll target exceeds its vote bound",
                ));
            }
            let voter = AccountId::from_bytes(
                key.value()[TARGET_KEY_BYTES..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            votes.push(ArchivedPollVote::decode(
                account,
                peer,
                target,
                voter,
                value.value(),
            )?);
        }
        Ok(votes)
    }

    pub fn poll_tally(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<Option<ArchivedPollTally>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        poll_tally_row(
            &read.open_table(schema::MESSAGE_ARCHIVE_POLL_TALLIES)?,
            account,
            peer,
            target,
        )?
        .map(|value| ArchivedPollTally::decode(account, peer, target, &value))
        .transpose()
    }

    pub fn poll_end(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<Option<ArchivedPollEnd>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        end_row(
            &read.open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?,
            account,
            peer,
            target,
        )?
        .map(|value| ArchivedPollEnd::decode(account, peer, target, &value))
        .transpose()
    }

    /// Admits a friend's shared poll definition through the packet reducer.
    pub fn admit_copied_poll_definition(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        copied: &hub_core::dm_history::DmHistoryPoll,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<bool, MessageArchiveStoreError> {
        copied
            .validate_shape()
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        let body = DirectMessagePoll {
            version: hub_core::wire::WireVersion::new(),
            target: copied.target,
            question: copied.question.clone(),
            options: copied.options.clone(),
            multiple: copied.multiple,
            show_voters: copied.show_voters,
            ends_at_ms: copied.ends_at_ms,
            ext: Default::default(),
        };
        for attempt in 0..super::admission::MAX_COPIED_PREPARED_ATTEMPTS {
            let prepared = prepare_poll_definition(
                self.store,
                device,
                PollDefinitionChange {
                    account,
                    peer,
                    actor: copied.author,
                    delivery: copied.definition_delivery_id,
                    created_at_ms: copied.created_at_ms,
                    body: &body,
                },
                admitted_at_ms,
                entropy,
            )?;
            let write = crate::durable_write(&self.store.database())?;
            let changed = match apply_copied_poll_definition_in_write(&write, peer, &prepared) {
                Err(MessageArchiveStoreError::PreparedStateChanged)
                    if attempt + 1 < super::admission::MAX_COPIED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                result => result?,
            };
            write.commit()?;
            return Ok(changed);
        }
        Err(MessageArchiveStoreError::PreparedStateChanged)
    }

    /// Admits a friend's shared poll vote through the packet reducer.
    pub fn admit_copied_poll_vote(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        copied: &hub_core::dm_history::DmHistoryPollVote,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<bool, MessageArchiveStoreError> {
        copied
            .validate_shape()
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        let body = DirectMessagePollVote {
            version: hub_core::wire::WireVersion::new(),
            target: copied.target,
            choices: copied.choices,
            ext: copied.ext.clone(),
        };
        for attempt in 0..super::admission::MAX_COPIED_PREPARED_ATTEMPTS {
            let prepared = prepare_poll_vote(
                self.store,
                device,
                PollVoteChange {
                    account,
                    peer,
                    voter: copied.voter,
                    delivery: copied.vote_delivery_id,
                    voted_at_ms: copied.voted_at_ms,
                    body: &body,
                },
                admitted_at_ms,
                entropy,
            )?;
            let write = crate::durable_write(&self.store.database())?;
            let changed = match apply_copied_poll_vote_in_write(&write, peer, &prepared) {
                Err(MessageArchiveStoreError::PreparedStateChanged)
                    if attempt + 1 < super::admission::MAX_COPIED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                result => result?,
            };
            write.commit()?;
            return Ok(changed);
        }
        Err(MessageArchiveStoreError::PreparedStateChanged)
    }

    /// Admits a friend's shared early end through the packet reducer.
    pub fn admit_copied_poll_end(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        copied: &hub_core::dm_history::DmHistoryPollEnd,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<bool, MessageArchiveStoreError> {
        copied
            .validate_shape()
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        let body = DirectMessagePollEnd {
            version: hub_core::wire::WireVersion::new(),
            target: copied.target,
            ext: copied.ext.clone(),
        };
        for attempt in 0..super::admission::MAX_COPIED_PREPARED_ATTEMPTS {
            let prepared = prepare_poll_end(
                self.store,
                device,
                PollEndChange {
                    account,
                    peer,
                    actor: copied.author,
                    delivery: copied.end_delivery_id,
                    ended_at_ms: copied.ended_at_ms,
                    body: &body,
                },
                admitted_at_ms,
                entropy,
            )?;
            let write = crate::durable_write(&self.store.database())?;
            let changed = match apply_copied_poll_end_in_write(&write, peer, &prepared) {
                Err(MessageArchiveStoreError::PreparedStateChanged)
                    if attempt + 1 < super::admission::MAX_COPIED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                result => result?,
            };
            write.commit()?;
            return Ok(changed);
        }
        Err(MessageArchiveStoreError::PreparedStateChanged)
    }
}

fn apply_copied_poll_definition_in_write(
    write: &redb::WriteTransaction,
    peer: AccountId,
    prepared: &PreparedPollDefinition,
) -> Result<bool, MessageArchiveStoreError> {
    let definition = prepared.definition();
    if definition.actor == peer
        && crate::account_blocks::sent_while_blocked_in_write(
            write,
            definition.account_id,
            peer,
            definition.created_at_ms,
        )?
    {
        return Ok(false);
    }
    match apply_packet_poll_definition_in_write(write, prepared)? {
        super::changes::ChangeOutcome::Applied | super::changes::ChangeOutcome::Pending => Ok(true),
        _ => Ok(false),
    }
}

fn apply_copied_poll_vote_in_write(
    write: &redb::WriteTransaction,
    peer: AccountId,
    prepared: &PreparedPollVote,
) -> Result<bool, MessageArchiveStoreError> {
    let vote = prepared.vote();
    if vote.voter == peer
        && crate::account_blocks::sent_while_blocked_in_write(
            write,
            vote.account_id,
            peer,
            vote.voted_at_ms,
        )?
    {
        return Ok(false);
    }
    match apply_packet_poll_vote_in_write(write, prepared)? {
        super::changes::ChangeOutcome::Applied | super::changes::ChangeOutcome::Pending => Ok(true),
        _ => Ok(false),
    }
}

fn apply_copied_poll_end_in_write(
    write: &redb::WriteTransaction,
    peer: AccountId,
    prepared: &PreparedPollEnd,
) -> Result<bool, MessageArchiveStoreError> {
    let end = prepared.end();
    if end.actor == peer
        && crate::account_blocks::sent_while_blocked_in_write(
            write,
            end.account_id,
            peer,
            end.ended_at_ms,
        )?
    {
        return Ok(false);
    }
    match apply_packet_poll_end_in_write(write, prepared)? {
        super::changes::ChangeOutcome::Applied | super::changes::ChangeOutcome::Pending => Ok(true),
        _ => Ok(false),
    }
}
