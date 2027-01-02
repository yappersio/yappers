//! The content index writer (ADR 0055 plan slice S46d; the S46 design's
//! sections 3.2 to 3.7, 4 and 5.1 to 5.8): every writer-lane operation this
//! device stores is judged once, from its own lane position against final
//! governance, and kept as rows beside the operation, so admitting a message
//! reads a few rows instead of folding its channel's whole content.
//!
//! # Rows
//!
//! A stored writer-lane operation -- a lane `OPENED`, a message create,
//! edit or attachment origin, or a tombstone -- has a content row
//! holding its lane chain, position, kind, bound epoch, target and standing
//! ([`ContentRow`]). The standing is the content judge's verdict for the
//! position (ADR 0066: each loss judged against the chain's time), combined
//! with its epoch's standing and, on a forked chain, the fork verdict
//! ([`ContentStanding`]). The chain's profile ([`hub_room::LaneProfile`])
//! holds those verdicts as segments, so a governance change re-judges a
//! chain by comparing two profiles.
//!
//! Beside it: the chain's position (with its predecessor, what a fork verdict
//! walks), the chain's state (its profile, tip, fork floor and store floor),
//! the lane, a timeline row for each listed create, a message row per create
//! aggregating the edits and tombstones that take effect on it, a touch row
//! per edit or tombstone under the create it names -- joined once
//! both are stored, whatever arrived first -- the content bound to each
//! epoch, and one fingerprint per (channel, account) with lanes
//! ([`hub_room::content_fingerprint`]). Every one of them is a function of
//! the stored operations and governance, so the index equals a rebuild from
//! them once its fallout queue is empty.
//!
//! # Sealed keys
//!
//! A writer-lane `KEYS_SEALED` (P-KEY-BUNDLE D4) is content like
//! any other: judged by its lane position, needing read access, bound to its
//! epoch. Beside its content row, each grant it carries has a key-grant row
//! under (epoch, target device, seal, index) holding its recipient
//! incarnation and whether the seal has effect, and a seal-recipient row
//! under (incarnation, seal) -- two rows per grant, whatever the room holds
//! ([`counted_key_grants`]). A grant counts while its seal has effect and
//! its recipient incarnation does ([`hub_room::GovernanceView::incarnation_effective`]),
//! each grant on its own: a recipient not known yet holds back that grant
//! alone. Who holds an epoch's key is read from its key-grant rows alone
//! ([`counted_key_holders`]); only opening a grant reads its seal. A grant
//! coming to count for this device releases its epoch for the decrypt
//! worker (`super::derived`).
//!
//! # Admission and fallout
//!
//! An admission judges its writer-lane candidates here ([`IndexBatch::judge`])
//! and writes the rows of those it stores ([`IndexBatch::store`]) in the same
//! transaction as the operations. A governance change first re-judges the
//! chains whose inputs changed ([`IndexBatch::plan_governance`]): each
//! (channel, account) pair whose fingerprint changed has its chains'
//! profiles recomputed, and the positions whose `Reach` verdict moved are
//! queued as fallout, as is the content bound to an epoch whose standing
//! moved. The admission's transaction applies the first
//! [`FIRST_CHUNK_ROWS`] rows of fallout; [`drain`] applies the rest in
//! transactions of at most [`DRAIN_CHUNK_ROWS`] rows each, from the queue,
//! which a crash leaves in place for the next admission to finish.
//!
//! # Store bound
//!
//! A lane chain stores at most [`STORE_BOUND`] operations above its store
//! floor -- the lowest of the position below its first one signed after each
//! denial of its incarnation, and 0 for a lane without effect; the rest is
//! refused and a refusal marker stops asking for it until the floor moves. A
//! fork sets no store floor (never-brick SP-6): its forked range, from its
//! fork floor to its fork top, keeps no effect and holds at most
//! `HOSTILE_RETAINED_ROWS` rows, and the chain above its fork top, one
//! operation a position, is stored and judged as any linear chain, so a
//! device whose store was rolled back and re-signed a few positions heals. A kick or a ban recounts its subject's reaction
//! states; every other loss is reconciled by reference, in bounded work.
//!
//! # Unread counters
//!
//! P2.1 (ADR 0057 D10): each local account's unread count of a channel is a
//! row ([`hub_store::unread_counters_key`]) beside the read marker and history
//! floor it counts from ([`UnreadCounter`]), so a channel list reads one row
//! per channel however long its history. A batch that only stores new creates
//! in a channel adds those that count; any other change of what a channel
//! shows -- a standing re-judged, a profile that holds or releases positions --
//! drops the row, and the next stored create counts it again from the
//! timeline, at most the badge's scan. A read whose marker or history no
//! longer matches the row counts from the timeline too.
//!
//! # Derived views
//!
//! What this device derives from content it decrypts -- attachment
//! references (ADR 0055 plan slice S46f, `super::derived`) and the chips of
//! each message's reaction states (#51, `super::reaction_states`) -- follows
//! the same flips: the transaction that makes a message's current revision
//! count, or makes it show again, queues it and its reaction states for the
//! device's decrypt
//! worker -- a revision only when it is long enough to name an attachment
//! (PERF1) -- and the one that makes it stop counting drops what was derived
//! from it.

mod activity;
pub(super) use activity::{
    QUEUED as ACTIVITY_QUEUED, latest_activity, run_queued as run_activity_queued,
};

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::Arc,
};

use hub_core::{
    channel_epoch_key_grant::{CompactKeyGrantDevice, CompactKeyGrantGroup, KeyGrantor},
    channel_message_payload::ChannelMessageBody,
    channel_object::{RoomScopedMessageIdBody, derive_room_scoped_message_id},
    channel_publication::{
        ChannelPublicationError, ChannelPublicationKind, decode_scoped_channel_publication,
        validate_channel_message_edit_context,
    },
    channel_tombstone::{
        ChannelTombstoneError, decode_scoped_channel_tombstone, validate_channel_tombstone_context,
    },
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, ChannelKeyEpochId, ChannelObjectCommitmentDigest, DeviceId, RoomChannelId,
        RoomId, RoomMessageId, RoomOperationId, RoomScopeId,
    },
    limits::ALLOWED_CLOCK_SKEW_MS,
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_operation::RoomScopedAnchor,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_writer::{
        RoomScopedWriterActionKind, RoomScopedWriterShapeError, decode_room_scoped_writer_anchored,
        decode_room_scoped_writer_keys_sealed, decode_room_scoped_writer_opened,
        keys_sealed_grantor, room_scoped_writer_action_kind,
    },
};
use hub_crypto::ChannelEpochKey;
use hub_room::{
    ChainAnchors, ContentNeed, GovernanceState, GovernanceView, LaneChainId, LaneChainOperations,
    LaneForks, LaneProfile, LaneSegment, LaneVerdict, ScopedAuthorization, ScopedChannelHistory,
    ScopedRejectReason, content_fingerprint, lane_losses, lane_profile, lane_time_thresholds,
};
use hub_store::{
    LANE_CHAIN_KEY_BYTES, RoomScopedIndexDelta, RoomScopedIndexTable, RoomScopedReadMarkerPosition,
    Store, anchor_times_key, anchor_times_value, app_pace_key, app_update_queue_key,
    chain_positions_key, chain_times_key, chain_touches_key, content_key, epoch_content_key,
    fallout_key, fingerprints_key, index_meta_key, key_grants_key, lane_chain_key, lanes_key,
    late_unread_key, late_unread_range, mentions_key, message_ids_key, messages_key, refusals_key,
    seal_holders_key, seal_recipients_key, timeline_key, touches_key, unread_counters_key,
};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring,
    derived::{self, DeriveItem, DerivedKind},
    governance, projection,
};
use crate::HubApp;

pub(super) mod flood;
pub(super) mod moderation;
mod own_read;
pub(super) use moderation::{
    CoveredRows, author_creates_before, author_edits_since, author_positions_before,
    content_created_at, count_covered, covered_objects_page, message_position, pacing_exempt,
};
use own_read::bootstrap_own_read;
pub(super) use own_read::own_read_needs_bootstrap;
#[cfg(test)]
pub(super) use own_read::{
    bootstrap_own_read_with_interleaving, reconcile_own_read_for_commit_with_before_write,
};
pub(super) use own_read::{reconcile_own_read_for_commit, reconcile_own_read_through};

type KeyValueRows = Vec<(Vec<u8>, Vec<u8>)>;
pub(super) type TimelinePosition = (u64, RoomOperationId);
type TimelineWindow = (Vec<TimelinePosition>, Option<TimelinePosition>);
#[cfg(test)]
pub(super) type IndexRowSnapshot = BTreeMap<(RoomScopedIndexTable, Vec<u8>), Vec<u8>>;

/// How many operations a lane chain stores above its store floor (design
/// section 3.2, decision 94), beyond any a statement's cutoff keeps.
///
/// bound: stranger -- operations a lane stores above its store floor, which only a denial sets; a
/// fork sets no floor (SP-6), so only a denied lane meets it.
const STORE_BOUND: u64 = 256;
const HOSTILE_RETAINED_ROWS: usize = 256;
/// H2: the most heads one writer lane scope (one account in one channel)
/// holds while forks are admitted into it: a fork adds a head, and the
/// store refuses a whole commit past its own head bound (1,024), which every
/// device chain of the account shares. Honest chains hold one head each.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_LANE_FORK_HEADS: usize = 256;

/// The fallout rows an admission's own transaction writes (design section 5.8).
const FIRST_CHUNK_ROWS: usize = 1_024;

/// The fallout rows one drain transaction writes (design section 5.8).
const DRAIN_CHUNK_ROWS: usize = 4_096;

/// The most rows re-judging one operation writes: its content row, its
/// timeline row, its message row, its touch row, the message row it
/// touches and its due row (OR-3). An anchor flip additionally rewrites
/// one exact anchor, chain/held/refusal rows, up to three profile tasks
/// (two rows each), and one suffix task: at most thirteen writes. Reserve
/// fourteen before another operation, with the usual cursor write after.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_RECOMPUTE_ROWS: usize = 14;

/// OR-3: how many operations held back as not due one release transaction
/// judges again ([`release_due_held`]).
const DUE_RELEASE_ROWS: usize = 64;

/// How many chain positions or epoch rows one fallout step reads at once.
const FALLOUT_READ_ROWS: usize = 64;

/// How many touch rows below an edit that stops taking effect while it wins its message are
/// walked for the next winner before a recount is queued instead (BE-09).
pub(super) const EDIT_WINNER_WALK_ROWS: usize = 32;

/// The content index's own version (design section 3.3, "index version
/// stamp", ADR 0055 plan slice S46e): raised whenever a change to the lane
/// profile, the content fingerprint or the content judge would make an index
/// built under another version read differently. A room whose meta row names
/// any other version, or none, rebuilds before this device serves another
/// read of it ([`ensure_index_ready`]).
const INDEX_VERSION: u32 = 1;

/// How many of one (account, room, channel)'s late unread arrivals this
/// device keeps (design section 3.7, M8), the oldest dropped past it.
///
/// bound: live -- a ring per channel: the oldest late arrival goes.
const MAX_LATE_UNREAD_PER_CHANNEL: usize = 100;

const ZERO_ID: [u8; 32] = [0; 32];
const MAX_ID: [u8; 32] = [u8::MAX; 32];

type Table = RoomScopedIndexTable;

fn corrupt() -> ScopedRoomError {
    hub_store::StoreError::Corrupt("room scoped content index row").into()
}

/// The topic of `channel_id`: its authority scope's id.
pub(super) fn channel_topic(
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<RoomScopeId, ScopedRoomError> {
    Ok(derive_room_scope_id(&authoring::channel_scope(
        room_id, channel_id,
    ))?)
}

/// The newest local TIMELINE position of `channel_id`, if it has one: a
/// cheap unread and activity read for the history priority (G2).
pub(super) fn newest_timeline_position(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<Option<(u64, RoomOperationId)>, ScopedRoomError> {
    let topic = channel_topic(room_id, channel_id)?;
    let mut start = topic.as_bytes().to_vec();
    start.extend_from_slice(&[0; 8]);
    start.extend_from_slice(&ZERO_ID);
    let mut end = topic.as_bytes().to_vec();
    end.extend_from_slice(&[0xFF; 8]);
    end.extend_from_slice(&MAX_ID);
    let Some((key, _)) = store
        .room_scoped_index_range_reverse(Table::Timeline, &start, &end, 1)?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let created_at_ms = u64::from_be_bytes(
        key.get(32..40)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(corrupt)?,
    );
    let operation_id = RoomOperationId::from_bytes(
        key.get(40..72)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(corrupt)?,
    );
    Ok(Some((created_at_ms, operation_id)))
}

// ---------------------------------------------------------------------------
// Row encodings. Every value is fixed-width per field, integers big-endian.
// ---------------------------------------------------------------------------

/// Appends the fields of one row value.
#[derive(Default)]
struct RowWriter(Vec<u8>);

impl RowWriter {
    fn bytes(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_be_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_be_bytes());
    }

    fn flag(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    fn optional_id(&mut self, id: Option<&[u8; 32]>) {
        match id {
            Some(id) => {
                self.u8(1);
                self.bytes(id);
            }
            None => {
                self.u8(0);
                self.bytes(&ZERO_ID);
            }
        }
    }

    fn optional_u64(&mut self, value: Option<u64>) {
        self.flag(value.is_some());
        self.u64(value.unwrap_or(0));
    }

    fn finish(self) -> Vec<u8> {
        self.0
    }
}

/// Reads the fields of one row value back, refusing a short or long value.
struct RowReader<'a>(&'a [u8]);

impl<'a> RowReader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], ScopedRoomError> {
        if self.0.len() < len {
            return Err(corrupt());
        }
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(head)
    }

    fn id(&mut self) -> Result<[u8; 32], ScopedRoomError> {
        self.take(32)?.try_into().map_err(|_| corrupt())
    }

    fn u8(&mut self) -> Result<u8, ScopedRoomError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, ScopedRoomError> {
        let bytes: [u8; 4] = self.take(4)?.try_into().map_err(|_| corrupt())?;
        Ok(u32::from_be_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, ScopedRoomError> {
        let bytes: [u8; 8] = self.take(8)?.try_into().map_err(|_| corrupt())?;
        Ok(u64::from_be_bytes(bytes))
    }

    fn flag(&mut self) -> Result<bool, ScopedRoomError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(corrupt()),
        }
    }

    fn optional_id(&mut self) -> Result<Option<[u8; 32]>, ScopedRoomError> {
        let present = self.flag()?;
        let id = self.id()?;
        Ok(present.then_some(id))
    }

    fn optional_u64(&mut self) -> Result<Option<u64>, ScopedRoomError> {
        let present = self.flag()?;
        let value = self.u64()?;
        Ok(present.then_some(value))
    }

    fn finish(self) -> Result<(), ScopedRoomError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(corrupt())
        }
    }
}

/// The reasons a stored row or a profile verdict can carry, by code: what
/// the content judge, an epoch and a fork give. Any other reason, which none
/// of them gives, encodes as code 0 and reads back as `InvalidPayload`.
///
/// Stored rows keep these codes: after the 0.0.2 tag this table and the
/// overlay codes ([`overlay_code`]) are only ever appended to, never
/// reordered or shortened (`code_table_tests` pins them).
const REASONS: [ScopedRejectReason; 20] = [
    ScopedRejectReason::IneffectiveReference,
    ScopedRejectReason::AfterDenialCutoff,
    ScopedRejectReason::PermissionRevoked,
    ScopedRejectReason::ChannelAccessRevoked,
    ScopedRejectReason::ChannelAccessDenied,
    ScopedRejectReason::SendMessagePermissionDenied,
    ScopedRejectReason::ChannelReadOnly,
    ScopedRejectReason::ReactionPermissionDenied,
    ScopedRejectReason::MessageDeletePermissionDenied,
    ScopedRejectReason::VoiceChannelContent,
    ScopedRejectReason::ChannelKeyEpochMismatch,
    ScopedRejectReason::Equivocation,
    ScopedRejectReason::AnchorBehindEpoch,
    ScopedRejectReason::AttachPermissionDenied,
    ScopedRejectReason::GroupStructureFixed,
    ScopedRejectReason::GroupRolesFixed,
    ScopedRejectReason::GroupSettingsInvalid,
    ScopedRejectReason::GroupInviteRequired,
    ScopedRejectReason::GroupApprovalRequired,
    ScopedRejectReason::Unanchored,
];

fn reason_code(reason: ScopedRejectReason) -> u8 {
    REASONS
        .iter()
        .position(|known| *known == reason)
        .and_then(|index| u8::try_from(index + 1).ok())
        .unwrap_or(0)
}

fn reason_of(code: u8) -> ScopedRejectReason {
    usize::from(code)
        .checked_sub(1)
        .and_then(|index| REASONS.get(index))
        .copied()
        .unwrap_or(ScopedRejectReason::InvalidPayload)
}

fn write_verdict(out: &mut RowWriter, verdict: LaneVerdict) {
    match verdict {
        LaneVerdict::Admit => out.bytes(&[0, 0]),
        LaneVerdict::NoEffect(reason) => out.bytes(&[1, reason_code(reason)]),
        LaneVerdict::NoSource => out.bytes(&[2, 0]),
    }
}

fn read_verdict(input: &mut RowReader<'_>) -> Result<LaneVerdict, ScopedRoomError> {
    let tag = input.u8()?;
    let reason = input.u8()?;
    match tag {
        0 => Ok(LaneVerdict::Admit),
        1 => Ok(LaneVerdict::NoEffect(reason_of(reason))),
        2 => Ok(LaneVerdict::NoSource),
        _ => Err(corrupt()),
    }
}

// ---------------------------------------------------------------------------
// Chains, content kinds and standings.
// ---------------------------------------------------------------------------

/// One writer-lane chain as the index keys it: the lane's own scope id,
/// which names its channel, account and incarnation, then the device and
/// its generation (design section 3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct IndexChain {
    lane: LaneChainId,
    lane_scope: RoomScopeId,
}

impl IndexChain {
    fn of(room_id: RoomId, lane: LaneChainId) -> Result<Self, ScopedRoomError> {
        let scope =
            authoring::writer_scope(room_id, lane.channel_id, lane.account_id, lane.membership);
        Ok(Self {
            lane,
            lane_scope: derive_room_scope_id(&scope)?,
        })
    }

    fn key(&self) -> [u8; LANE_CHAIN_KEY_BYTES] {
        lane_chain_key(
            self.lane_scope,
            self.lane.device_id,
            self.lane.device_generation,
        )
    }

    fn position_key(&self, seq: u64, operation_id: RoomOperationId) -> [u8; 108] {
        chain_positions_key(
            self.lane_scope,
            self.lane.device_id,
            self.lane.device_generation,
            seq,
            operation_id,
        )
    }

    /// The first and last possible position keys from `from_seq` through
    /// `to_seq`.
    fn positions(&self, from_seq: u64, to_seq: u64) -> ([u8; 108], [u8; 108]) {
        (
            self.position_key(from_seq, RoomOperationId::from_bytes(ZERO_ID)),
            self.position_key(to_seq, RoomOperationId::from_bytes(MAX_ID)),
        )
    }
}

/// What kind of content a writer-lane operation is: a lane `OPENED`, a
/// message create, edit or attachment origin, a tombstone, or
/// sealed epoch keys (ADR 0055 plan slice S46a), the anchor of the lane's
/// later operations (P-SPACE-AUTHZ); or one this build does not know
/// (P-FORWARD-COMPAT slice 4), stored so its author's lane chain stays whole,
/// with no effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContentKind {
    Opened,
    Create,
    Edit,
    Attachment,
    Tombstone,
    KeysSealed,
    Unknown,
    Anchored,
    /// A mini app state update (webxdc): judged as a message, listed
    /// nowhere; it waits in its instance's queue ([`Table::AppUpdateQueue`]).
    AppUpdate,
}

impl ContentKind {
    /// L1: whether its effect stands whatever forks its author's lane holds:
    /// a tombstone and a key seal, which are monotonic.
    const fn survives_forks(self) -> bool {
        matches!(self, Self::Tombstone | Self::KeysSealed)
    }

    const fn code(self) -> u8 {
        match self {
            Self::Opened => 0,
            Self::Create => 1,
            Self::Edit => 2,
            Self::Attachment => 3,
            Self::Tombstone => 5,
            Self::KeysSealed => 6,
            Self::Unknown => 7,
            Self::Anchored => 8,
            Self::AppUpdate => 9,
        }
    }

    fn of_code(code: u8) -> Result<Self, ScopedRoomError> {
        match code {
            0 => Ok(Self::Opened),
            1 => Ok(Self::Create),
            2 => Ok(Self::Edit),
            3 => Ok(Self::Attachment),
            5 => Ok(Self::Tombstone),
            6 => Ok(Self::KeysSealed),
            7 => Ok(Self::Unknown),
            8 => Ok(Self::Anchored),
            9 => Ok(Self::AppUpdate),
            _ => Err(corrupt()),
        }
    }

    /// What it needs of its author at its lane position (design section 3.6).
    const fn need(self) -> ContentNeed {
        match self {
            Self::Opened | Self::Unknown | Self::Anchored => ContentNeed::Lane,
            Self::KeysSealed => ContentNeed::Read,
            Self::Create | Self::Edit | Self::AppUpdate => ContentNeed::WriteSend,
            Self::Attachment => ContentNeed::WriteAttach,
            Self::Tombstone => ContentNeed::Tombstone,
        }
    }

    /// Whether a fallout of `needs`, a mask of need indices, re-judges it: a
    /// tombstone reads `ModDelete` too.
    const fn judged_by(self, needs: u8) -> bool {
        let own = needs & (1 << self.need().index()) != 0;
        let moderation =
            matches!(self, Self::Tombstone) && needs & (1 << ContentNeed::ModDelete.index()) != 0;
        own || moderation
    }

    const fn touches(self) -> bool {
        matches!(self, Self::Edit | Self::Tombstone)
    }

    /// OR-3: whether it changes what a channel shows, so waits for its time
    /// when dated ahead: a create, edit, attachment, tombstone or app update.
    const fn waits_for_its_time(self) -> bool {
        matches!(
            self,
            Self::Create | Self::Edit | Self::Attachment | Self::Tombstone | Self::AppUpdate
        )
    }
}

/// A content row's standing (design section 3.2): with effect, without it, or held
/// on an epoch not announced yet or until its time is due -- the only holds a row
/// is written with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContentStanding {
    Effective,
    NoEffect(ScopedRejectReason),
    EpochUnknown,
    /// OR-3: another account's message, edit, reaction or tombstone dated
    /// more than `ALLOWED_CLOCK_SKEW_MS` ahead of this device's clock, as a
    /// governance record waits (`hub_room::FUTURE_DATED_MS`): stored, with a
    /// due row beside it ([`not_due_key`]), but neither listed nor taking
    /// effect, until [`release_due_held`] judges it again once it is due.
    NotDue,
}

impl ContentStanding {
    fn write(self, out: &mut RowWriter) {
        match self {
            Self::Effective => out.bytes(&[0, 0]),
            Self::NoEffect(reason) => out.bytes(&[1, reason_code(reason)]),
            Self::EpochUnknown => out.bytes(&[2, 0]),
            Self::NotDue => out.bytes(&[3, 0]),
        }
    }

    fn read(input: &mut RowReader<'_>) -> Result<Self, ScopedRoomError> {
        let tag = input.u8()?;
        let reason = input.u8()?;
        match tag {
            0 => Ok(Self::Effective),
            1 => Ok(Self::NoEffect(reason_of(reason))),
            2 => Ok(Self::EpochUnknown),
            3 => Ok(Self::NotDue),
            _ => Err(corrupt()),
        }
    }
}

/// One stored writer-lane operation as the index keeps it (design section 3.3,
/// `RoomScopedIndexTable::Content`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ContentRow {
    chain: IndexChain,
    seq: u64,
    kind: ContentKind,
    created_at_ms: u64,
    epoch: Option<ChannelKeyEpochId>,
    /// The create an edit or tombstone names.
    target: Option<RoomOperationId>,
    /// The message a create, edit or tombstone identifies.
    message_id: Option<RoomMessageId>,
    standing: ContentStanding,
    /// For a tombstone, whether its author holds `delete_others_messages`
    /// at its position in the `Reach` reading.
    moderates: bool,
}

impl ContentRow {
    fn encode(&self) -> Vec<u8> {
        let lane = &self.chain.lane;
        let mut out = RowWriter::default();
        out.bytes(self.chain.lane_scope.as_bytes());
        out.bytes(lane.channel_id.as_bytes());
        out.bytes(lane.account_id.as_bytes());
        out.bytes(lane.membership.as_bytes());
        out.bytes(lane.device_id.as_bytes());
        out.u32(lane.device_generation);
        out.u64(self.seq);
        out.u8(self.kind.code());
        out.u64(self.created_at_ms);
        out.optional_id(self.epoch.as_ref().map(ChannelKeyEpochId::as_bytes));
        out.optional_id(self.target.as_ref().map(RoomOperationId::as_bytes));
        out.optional_id(self.message_id.as_ref().map(RoomMessageId::as_bytes));
        self.standing.write(&mut out);
        out.flag(self.moderates);
        out.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        let mut input = RowReader(bytes);
        let lane_scope = RoomScopeId::from_bytes(input.id()?);
        let lane = LaneChainId {
            channel_id: RoomChannelId::from_bytes(input.id()?),
            account_id: AccountId::from_bytes(input.id()?),
            membership: RoomOperationId::from_bytes(input.id()?),
            device_id: DeviceId::from_bytes(input.id()?),
            device_generation: input.u32()?,
        };
        let row = Self {
            chain: IndexChain { lane, lane_scope },
            seq: input.u64()?,
            kind: ContentKind::of_code(input.u8()?)?,
            created_at_ms: input.u64()?,
            epoch: input.optional_id()?.map(ChannelKeyEpochId::from_bytes),
            target: input.optional_id()?.map(RoomOperationId::from_bytes),
            message_id: input.optional_id()?.map(RoomMessageId::from_bytes),
            standing: ContentStanding::read(&mut input)?,
            moderates: input.flag()?,
        };
        input.finish()?;
        Ok(row)
    }

    /// Whether the timeline lists it: a create with effect or held on its
    /// epoch (design section 3.3).
    fn listed(&self) -> bool {
        self.kind == ContentKind::Create
            && matches!(
                self.standing,
                ContentStanding::Effective | ContentStanding::EpochUnknown
            )
    }
}

/// One create's message row (design section 3.3, `RoomScopedIndexTable::Messages`): where
/// it lies, who wrote it, its standing, how many tombstones with effect name
/// it, and its winning edit -- the greatest `(created_at, op)` of the edits
/// with effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MessageRow {
    chain: IndexChain,
    seq: u64,
    created_at_ms: u64,
    message_id: Option<RoomMessageId>,
    standing: ContentStanding,
    tombstones: u32,
    edit: Option<(u64, RoomOperationId)>,
    /// #37: when this device first stored the create, on its own clock: shown as
    /// "Received", never an order key. Kept through every rewrite of the row; `None` for a
    /// rebuilt row.
    received_at_ms: Option<u64>,
    /// ADR 0066: this device first stored the create when it already held a
    /// loss of its author signed after the create's claimed time -- the
    /// "arrived after removal" note. Local only, never synced; `false` for a
    /// rebuilt row.
    arrived_after_removal: bool,
}

impl MessageRow {
    fn encode(&self) -> Vec<u8> {
        let mut out = RowWriter::default();
        out.bytes(self.chain.lane_scope.as_bytes());
        out.bytes(self.chain.lane.device_id.as_bytes());
        out.u32(self.chain.lane.device_generation);
        out.u64(self.seq);
        out.bytes(self.chain.lane.account_id.as_bytes());
        out.u64(self.created_at_ms);
        out.optional_id(self.message_id.as_ref().map(RoomMessageId::as_bytes));
        self.standing.write(&mut out);
        out.u32(self.tombstones);
        out.optional_u64(self.edit.map(|(created_at_ms, _)| created_at_ms));
        out.optional_id(self.edit.as_ref().map(|(_, edit)| edit.as_bytes()));
        // Local facts, trailing and only when known: a rebuilt row has none.
        if self.received_at_ms.is_some() || self.arrived_after_removal {
            out.optional_u64(self.received_at_ms);
            out.flag(self.arrived_after_removal);
        }
        out.finish()
    }

    /// Reads it back beside `create`, its create's content row, which
    /// names its chain in full.
    fn decode(bytes: &[u8], create: &ContentRow) -> Result<Self, ScopedRoomError> {
        let mut input = RowReader(bytes);
        let _lane_scope = input.id()?;
        let _device = input.id()?;
        let _generation = input.u32()?;
        let seq = input.u64()?;
        let _author = input.id()?;
        let created_at_ms = input.u64()?;
        let message_id = input.optional_id()?.map(RoomMessageId::from_bytes);
        let standing = ContentStanding::read(&mut input)?;
        let tombstones = input.u32()?;
        let edit_at = input.optional_u64()?;
        let edit_id = input.optional_id()?;
        let (received_at_ms, arrived_after_removal) = if input.0.is_empty() {
            (None, false)
        } else {
            (input.optional_u64()?, input.flag()?)
        };
        input.finish()?;
        Ok(Self {
            chain: create.chain,
            seq,
            created_at_ms,
            message_id,
            standing,
            tombstones,
            edit: edit_at.zip(edit_id.map(RoomOperationId::from_bytes)),
            received_at_ms,
            arrived_after_removal,
        })
    }

    fn author(&self) -> AccountId {
        self.chain.lane.account_id
    }
}

/// Whether a touch and the create it names belong together: not known
/// while the create is not stored, else whether their contexts match (and,
/// for an edit, its author is the create's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Join {
    Unknown,
    Valid,
    Invalid,
}

/// One touch row (design section 3.3, `room_scoped_touches`): its author's chain
/// and position, its join and whether it takes effect on its message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TouchRow {
    joined: Join,
    effect: bool,
}

impl TouchRow {
    fn encode(&self, row: &ContentRow) -> Vec<u8> {
        let mut out = RowWriter::default();
        out.bytes(row.chain.lane.account_id.as_bytes());
        out.bytes(row.chain.lane_scope.as_bytes());
        out.bytes(row.chain.lane.device_id.as_bytes());
        out.u32(row.chain.lane.device_generation);
        out.u64(row.seq);
        out.u8(match self.joined {
            Join::Unknown => 0,
            Join::Valid => 1,
            Join::Invalid => 2,
        });
        out.flag(self.effect);
        out.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        let mut input = RowReader(bytes);
        input.take(32 + 32 + 32 + 4 + 8)?;
        let joined = match input.u8()? {
            0 => Join::Unknown,
            1 => Join::Valid,
            2 => Join::Invalid,
            _ => return Err(corrupt()),
        };
        let effect = input.flag()?;
        input.finish()?;
        Ok(Self { joined, effect })
    }
}

/// Never-brick SP-6: the index meta row holding a forked lane chain's fork
/// top, the highest position holding two of its stored operations -- what
/// `hub_room::LaneChainOperations::fork_top` derives from the held
/// operations. Keyed under its room, so the room's rows go with it; cleared
/// by an index upgrade's first phase and derived again from the positions
/// it audits; never lowered otherwise, as no stored lane operation is ever
/// removed. Absent on a chain that never forked; a forked chain without one
/// is judged from its fork floor on, as before the heal.
const FORK_TOP_TAG: u8 = 0x7d;

fn fork_top_key(room_id: RoomId, chain: &IndexChain) -> Vec<u8> {
    let mut key = room_id.as_bytes().to_vec();
    key.push(FORK_TOP_TAG);
    key.extend_from_slice(&chain.key());
    key
}

/// Every fork-top row of `room_id`.
fn fork_top_range(room_id: RoomId) -> (Vec<u8>, Vec<u8>) {
    let mut start = room_id.as_bytes().to_vec();
    start.push(FORK_TOP_TAG);
    let mut end = start.clone();
    end.extend([u8::MAX; LANE_CHAIN_KEY_BYTES]);
    (start, end)
}

fn decode_fork_top(raw: &[u8]) -> Option<u64> {
    <[u8; 8]>::try_from(raw).ok().map(u64::from_be_bytes)
}

/// One lane chain's state (design section 3.4, `room_scoped_chains`): its profile
/// against current governance, whether an `OPENED` of it is stored, its
/// greatest stored position, its fork floor and its store floor.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ChainState {
    profile: LaneProfile,
    opened: bool,
    tip: Option<(u64, RoomOperationId)>,
    fork_floor: Option<u64>,
    store_floor: Option<u64>,
}

impl ChainState {
    fn encode(&self, chain: &IndexChain) -> Vec<u8> {
        let lane = &chain.lane;
        let mut out = RowWriter::default();
        out.bytes(b"lane-profile-v1\0");
        out.bytes(lane.channel_id.as_bytes());
        out.bytes(lane.account_id.as_bytes());
        out.bytes(lane.membership.as_bytes());
        out.flag(self.opened);
        out.optional_u64(self.tip.map(|(seq, _)| seq));
        out.optional_id(self.tip.as_ref().map(|(_, tip)| tip.as_bytes()));
        out.optional_u64(self.fork_floor);
        out.optional_u64(self.store_floor);
        write_segments(&mut out, &self.profile.segments);
        out.finish()
    }

    /// Reads a chain's state back under `key`, its chain key, returning the
    /// chain with it.
    fn decode(key: &[u8], bytes: &[u8]) -> Result<(IndexChain, Self), ScopedRoomError> {
        let mut key_input = RowReader(key);
        let lane_scope = RoomScopeId::from_bytes(key_input.id()?);
        let device_id = DeviceId::from_bytes(key_input.id()?);
        let device_generation = key_input.u32()?;
        key_input.finish()?;
        let mut input = RowReader(bytes);
        if input.take(16)? != b"lane-profile-v1\0" {
            return Err(ScopedRoomError::Pending { missing: 0 });
        }
        let lane = LaneChainId {
            channel_id: RoomChannelId::from_bytes(input.id()?),
            account_id: AccountId::from_bytes(input.id()?),
            membership: RoomOperationId::from_bytes(input.id()?),
            device_id,
            device_generation,
        };
        let opened = input.flag()?;
        let tip_seq = input.optional_u64()?;
        let tip_id = input.optional_id()?;
        let fork_floor = input.optional_u64()?;
        let store_floor = input.optional_u64()?;
        let segments = read_segments(&mut input)?;
        input.finish()?;
        if segments.is_empty() {
            return Err(corrupt());
        }
        let state = Self {
            profile: LaneProfile { segments },
            opened,
            tip: tip_seq.zip(tip_id.map(RoomOperationId::from_bytes)),
            fork_floor,
            store_floor,
        };
        Ok((IndexChain { lane, lane_scope }, state))
    }
}

fn write_segments(out: &mut RowWriter, segments: &[LaneSegment]) {
    out.bytes(b"lane-profile-v1\0");
    out.u32(u32::try_from(segments.len()).unwrap_or(u32::MAX));
    for segment in segments {
        out.u64(segment.from_seq);
        for verdict in segment.reach {
            write_verdict(out, verdict);
        }
    }
}

fn read_segments(input: &mut RowReader<'_>) -> Result<Vec<LaneSegment>, ScopedRoomError> {
    if input.take(16)? != b"lane-profile-v1\0" {
        return Err(ScopedRoomError::Pending { missing: 0 });
    }
    let count = input.u32()?;
    let mut segments = Vec::new();
    for _ in 0..count {
        let from_seq = input.u64()?;
        let mut reach = [LaneVerdict::Admit; ContentNeed::COUNT];
        for verdict in &mut reach {
            *verdict = read_verdict(input)?;
        }
        segments.push(LaneSegment { from_seq, reach });
    }
    Ok(segments)
}

/// One queued fallout task (design section 5.8, `room_scoped_fallout`), with the
/// last row it re-judged.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FalloutTask {
    Derived(derived::PermissionDerivedTask),
    Aggregate {
        target: RoomOperationId,
        tombstone: bool,
        count: u32,
        latest: Option<(u64, RoomOperationId)>,
        cursor: Option<Vec<u8>>,
    },
    /// The edits a finished [`Self::Aggregate`] recount left below its
    /// winner, reclaimed a chunk at a time.
    AggregateReclaim {
        target: RoomOperationId,
        latest: (u64, RoomOperationId),
        cursor: Option<Vec<u8>>,
    },
    Permissions {
        channel: Option<RoomChannelId>,
        revision: u64,
        cursor: Option<Vec<u8>>,
    },
    /// The positions `lo..=hi` of a chain whose content needs `needs`, a
    /// mask of need indices: their `Reach` verdict or fork verdict moved.
    Chain {
        chain: [u8; LANE_CHAIN_KEY_BYTES],
        lo: u64,
        hi: u64,
        needs: u8,
        cursor: Option<Vec<u8>>,
    },
    /// The content bound to an epoch whose standing moved.
    Epoch {
        epoch: ChannelKeyEpochId,
        cursor: Option<Vec<u8>>,
    },
}

impl FalloutTask {
    fn encode(&self) -> Vec<u8> {
        let mut out = RowWriter::default();
        match self {
            Self::Derived(task) => {
                out.u8(4);
                out.bytes(task.target.as_bytes());
                out.u8(task.phase);
                write_cursor(&mut out, task.cursor.as_deref());
            }
            Self::Aggregate {
                target,
                tombstone,
                count,
                latest,
                cursor,
            } => {
                out.u8(3);
                out.bytes(target.as_bytes());
                out.flag(*tombstone);
                out.u32(*count);
                out.optional_u64(latest.map(|(time, _)| time));
                out.optional_id(latest.as_ref().map(|(_, id)| id.as_bytes()));
                write_cursor(&mut out, cursor.as_deref());
            }
            Self::AggregateReclaim {
                target,
                latest,
                cursor,
            } => {
                out.u8(5);
                out.bytes(target.as_bytes());
                out.u64(latest.0);
                out.bytes(latest.1.as_bytes());
                write_cursor(&mut out, cursor.as_deref());
            }
            Self::Chain {
                chain,
                lo,
                hi,
                needs,
                cursor,
            } => {
                out.u8(0);
                out.bytes(chain);
                out.u64(*lo);
                out.u64(*hi);
                out.u8(*needs);
                write_cursor(&mut out, cursor.as_deref());
            }
            Self::Permissions {
                channel,
                revision,
                cursor,
            } => {
                out.u8(2);
                out.u8(u8::from(channel.is_some()));
                if let Some(channel) = channel {
                    out.bytes(channel.as_bytes());
                }
                out.u64(*revision);
                write_cursor(&mut out, cursor.as_deref());
            }
            Self::Epoch { epoch, cursor } => {
                out.u8(1);
                out.bytes(epoch.as_bytes());
                write_cursor(&mut out, cursor.as_deref());
            }
        }
        out.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        let mut input = RowReader(bytes);
        let task = match input.u8()? {
            0 => Self::Chain {
                chain: input
                    .take(LANE_CHAIN_KEY_BYTES)?
                    .try_into()
                    .map_err(|_| corrupt())?,
                lo: input.u64()?,
                hi: input.u64()?,
                needs: input.u8()?,
                cursor: read_cursor(&mut input)?,
            },
            1 => Self::Epoch {
                epoch: ChannelKeyEpochId::from_bytes(input.id()?),
                cursor: read_cursor(&mut input)?,
            },
            2 => Self::Permissions {
                channel: if input.flag()? {
                    Some(RoomChannelId::from_bytes(input.id()?))
                } else {
                    None
                },
                revision: input.u64()?,
                cursor: read_cursor(&mut input)?,
            },
            3 => {
                let target = RoomOperationId::from_bytes(input.id()?);
                let tombstone = input.flag()?;
                let count = input.u32()?;
                let time = input.optional_u64()?;
                let id = input.optional_id()?.map(RoomOperationId::from_bytes);
                if time.is_some() != id.is_some() {
                    return Err(corrupt());
                }
                Self::Aggregate {
                    target,
                    tombstone,
                    count,
                    latest: time.zip(id),
                    cursor: read_cursor(&mut input)?,
                }
            }
            4 => {
                let target = RoomOperationId::from_bytes(input.id()?);
                let phase = input.u8()?;
                if !matches!(phase, 0 | 3 | 6) {
                    return Err(corrupt());
                }
                Self::Derived(derived::PermissionDerivedTask {
                    target,
                    phase,
                    cursor: read_cursor(&mut input)?,
                })
            }
            5 => Self::AggregateReclaim {
                target: RoomOperationId::from_bytes(input.id()?),
                latest: (input.u64()?, RoomOperationId::from_bytes(input.id()?)),
                cursor: read_cursor(&mut input)?,
            },
            _ => return Err(corrupt()),
        };
        input.finish()?;
        Ok(task)
    }
}

fn write_cursor(out: &mut RowWriter, cursor: Option<&[u8]>) {
    match cursor {
        Some(cursor) => {
            out.u8(1);
            out.u32(u32::try_from(cursor.len()).unwrap_or(u32::MAX));
            out.bytes(cursor);
        }
        None => out.u8(0),
    }
}

fn read_cursor(input: &mut RowReader<'_>) -> Result<Option<Vec<u8>>, ScopedRoomError> {
    if !input.flag()? {
        return Ok(None);
    }
    let len = usize::try_from(input.u32()?).map_err(|_| corrupt())?;
    Ok(Some(input.take(len)?.to_vec()))
}

/// The key right after `key`: a range from it starts past `key` and at or
/// before every longer key sharing its prefix.
fn after(key: &[u8]) -> Vec<u8> {
    let mut next = key.to_vec();
    next.push(0);
    next
}

/// The key right before `key`, for the same fixed-width keys [`after`] documents: an inclusive
/// range ending here reads everything strictly less than `key` (ADR 0055 plan slice S46e).
/// Decrementing the last byte, borrowing leftward, is exact for a fixed-width key space: no
/// shorter or longer key can ever fall strictly between the result and `key`.
fn before(key: &[u8]) -> Vec<u8> {
    let mut previous = key.to_vec();
    for byte in previous.iter_mut().rev() {
        if *byte == 0 {
            *byte = u8::MAX;
        } else {
            *byte -= 1;
            break;
        }
    }
    previous
}

/// One room's content-index meta row (design section 3.3): its version and
/// body rules, plus the fallout task numbering [`IndexBatch::enqueue`]
/// already kept there before this slice -- unrelated to the version, kept in
/// the same row since both are cheap, single-row, per-room facts.
///
/// A room at any other version or body rules stays stale throughout the
/// resumable rebuild. Its separate IndexMeta work receipt records the phase,
/// scope, head and chain cursors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IndexMeta {
    version: u32,
    /// The message body rules
    /// ([`hub_core::channel_message_payload::BODY_RULES_VERSION`]) the index
    /// was built under: other rules rebuild it, which fetches again the
    /// objects the old rules could not read (`flood::Reclaim::Unreadable`).
    body_rules: u32,
    fallout_seqno: u64,
}

impl IndexMeta {
    const fn ready(fallout_seqno: u64) -> Self {
        Self {
            version: INDEX_VERSION,
            body_rules: hub_core::channel_message_payload::BODY_RULES_VERSION,
            fallout_seqno,
        }
    }

    /// Whether this build reads the index as it stands: its format and its
    /// body rules are this build's.
    const fn current(&self) -> bool {
        self.version == INDEX_VERSION
            && self.body_rules == hub_core::channel_message_payload::BODY_RULES_VERSION
    }

    /// A meta row that reads as needing a rebuild whatever [`INDEX_VERSION`]
    /// is or ever becomes: version 0 names no real version this or any past
    /// slice ever wrote at [`Self::ready`] (`INDEX_VERSION` starts at 1 and
    /// only grows). [`IndexBatch::enqueue`]'s own fallback uses this instead
    /// of [`Self::ready`] for a meta row it cannot read back as this
    /// format (review round 1, M2): that row's very presence, undecodable,
    /// means real pre-existing content-index rows may already be here from
    /// before this slice, which `enqueue`'s own fast path has no way to
    /// audit -- claiming `Ready` there would let ordinary admission alone
    /// carry a stale room past [`ensure_index_ready`] forever, since every
    /// read after that first `enqueue` would find the meta row already
    /// "ready" and never rebuild it.
    const fn stale(fallout_seqno: u64) -> Self {
        Self {
            version: 0,
            body_rules: 0,
            fallout_seqno,
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = RowWriter::default();
        out.u32(self.version);
        out.u32(self.body_rules);
        out.u64(self.fallout_seqno);
        out.finish()
    }

    /// Decodes a meta row. [`read_index_meta`] and [`index_ready`] treat a
    /// row that does not decode, or is not [`Self::current`], as "needs a
    /// rebuild".
    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        let mut input = RowReader(bytes);
        let version = input.u32()?;
        let body_rules = input.u32()?;
        let fallout_seqno = input.u64()?;
        input.finish()?;
        Ok(Self {
            version,
            body_rules,
            fallout_seqno,
        })
    }
}

/// `room_id`'s index meta row, decoded; `None` for a room with none yet, or
/// whose row does not decode as this slice's own format (design section
/// 3.3, ADR 0055 plan slice S46e) -- both read as "needs a rebuild" by
/// [`ensure_index_ready`], never as a hard error.
fn read_index_meta(store: &Store, room_id: RoomId) -> Option<IndexMeta> {
    let raw = store
        .room_scoped_index_get(Table::IndexMeta, &index_meta_key(room_id))
        .ok()??;
    IndexMeta::decode(&raw).ok()
}

/// Every need whose `Reach` verdict differs between `old` and `new`, with
/// the positions it differs over, as `(lo, hi, needs)`; `None` when none
/// does.
fn reach_changes(old: &LaneProfile, new: &LaneProfile) -> Option<(u64, u64, u8)> {
    let points: BTreeSet<u64> = old
        .segments
        .iter()
        .chain(&new.segments)
        .map(|segment| segment.from_seq)
        .collect();
    let points: Vec<u64> = points.into_iter().collect();
    let mut changed: Option<(u64, u64, u8)> = None;
    for (index, from_seq) in points.iter().enumerate() {
        let to_seq = points
            .get(index + 1)
            .map_or(u64::MAX, |next| next.saturating_sub(1));
        let (before, now) = (old.at(*from_seq), new.at(*from_seq));
        for need in ContentNeed::ALL {
            if before.reach[need.index()] == now.reach[need.index()] {
                continue;
            }
            let bit = 1_u8 << need.index();
            changed = Some(match changed {
                Some((lo, _, needs)) => (lo, to_seq, needs | bit),
                None => (*from_seq, to_seq, bit),
            });
        }
    }
    changed
}

/// Every need, as a mask.
// Reserved local repair revision: re-judge every chain even if its fingerprint is unchanged.
const REPAIR_REVISION: u64 = u64::MAX;

const ALL_NEEDS: u8 = (1 << ContentNeed::COUNT) - 1;

/// A [`Table::ChainTimes`] key's time and position.
fn chain_time_of(key: &[u8]) -> Result<(u64, u64), ScopedRoomError> {
    if key.len() != hub_store::CHAIN_TIMES_KEY_BYTES {
        return Err(corrupt());
    }
    let at = LANE_CHAIN_KEY_BYTES;
    let time = u64::from_be_bytes(key[at..at + 8].try_into().map_err(|_| corrupt())?);
    let seq = u64::from_be_bytes(key[at + 8..at + 16].try_into().map_err(|_| corrupt())?);
    Ok((time, seq))
}

/// The latest-state times of `chain`'s lane (ADR 0066) a position signed at
/// `created_at_ms` passes first, the latest stored time below it being
/// `floor` (see [`IndexBatch::chain_time_floor`]).
fn moved_thresholds(
    state: &GovernanceState,
    chain: &IndexChain,
    floor: Option<u64>,
    created_at_ms: u64,
) -> Vec<u64> {
    lane_time_thresholds(state, &chain.lane)
        .into_iter()
        .filter(|threshold| {
            *threshold < created_at_ms && floor.is_none_or(|floor| floor <= *threshold)
        })
        .collect()
}

/// A writer-lane operation's content decoded from its payload.
struct ParsedContent {
    kind: ContentKind,
    epoch: Option<ChannelKeyEpochId>,
    target: Option<RoomOperationId>,
    message_id: Option<RoomMessageId>,
}

impl ParsedContent {
    /// Content this build does not know (P-FORWARD-COMPAT slice 4).
    const UNKNOWN: Self = Self {
        kind: ContentKind::Unknown,
        epoch: None,
        target: None,
        message_id: None,
    };

    /// Decodes `operation`'s content as the fold does, refusing what it
    /// refuses as it does: sealed keys that are malformed or not their
    /// author's own are `InvalidChannelKeyEpochSealedContext`, any other
    /// writer-lane control but `OPENED` is `Unsupported`, and a publication
    /// or tombstone that does not decode is `InvalidPayload`. An operation
    /// kind, a writer action, a publication kind or a critical field this
    /// build does not know is [`ContentKind::Unknown`] (P-FORWARD-COMPAT
    /// slice 4), never refused.
    fn of(operation: &SignedRoomScopedOperation) -> Result<Self, ScopedRejectReason> {
        match operation.unsigned.id_body.operation_kind {
            RoomOperationKind::WRITER_LANE_CONTROL => {
                let action_kind = match room_scoped_writer_action_kind(operation) {
                    Ok(kind) => Some(kind),
                    Err(RoomScopedWriterShapeError::Unknown(_)) => return Ok(Self::UNKNOWN),
                    Err(_) => None,
                };
                let sealed = action_kind == Some(RoomScopedWriterActionKind::KEYS_SEALED);
                let anchored = action_kind == Some(RoomScopedWriterActionKind::ANCHORED);
                let (kind, epoch) = if anchored {
                    match decode_room_scoped_writer_anchored(operation) {
                        Ok(_) => {}
                        Err(RoomScopedWriterShapeError::Unknown(_)) => return Ok(Self::UNKNOWN),
                        Err(_) => return Err(ScopedRejectReason::Unsupported),
                    }
                    (ContentKind::Anchored, None)
                } else if sealed {
                    let action = match decode_room_scoped_writer_keys_sealed(operation) {
                        Ok(action) => action,
                        Err(RoomScopedWriterShapeError::Unknown(_)) => return Ok(Self::UNKNOWN),
                        Err(_) => {
                            return Err(ScopedRejectReason::InvalidChannelKeyEpochSealedContext);
                        }
                    };
                    (ContentKind::KeysSealed, Some(action.epoch_id))
                } else {
                    match decode_room_scoped_writer_opened(operation) {
                        Ok(_) => {}
                        Err(RoomScopedWriterShapeError::Unknown(_)) => return Ok(Self::UNKNOWN),
                        Err(_) => return Err(ScopedRejectReason::Unsupported),
                    }
                    (ContentKind::Opened, None)
                };
                Ok(Self {
                    kind,
                    epoch,
                    target: None,
                    message_id: None,
                })
            }
            RoomOperationKind::MESSAGE => {
                let publication = match decode_scoped_channel_publication(operation) {
                    Ok(publication) => publication,
                    Err(ChannelPublicationError::Canonical(CanonicalWireError::Unknown(_))) => {
                        return Ok(Self::UNKNOWN);
                    }
                    Err(_) => return Err(ScopedRejectReason::InvalidPayload),
                };
                let kind = match publication.kind {
                    ChannelPublicationKind::MESSAGE_CREATED => ContentKind::Create,
                    ChannelPublicationKind::MESSAGE_EDITED => ContentKind::Edit,
                    ChannelPublicationKind::ATTACHMENT => ContentKind::Attachment,
                    ChannelPublicationKind::APP_UPDATE => ContentKind::AppUpdate,
                    _ => return Err(ScopedRejectReason::Unsupported),
                };
                let message_id = publication
                    .commitment
                    .identity
                    .message
                    .as_ref()
                    .map(derive_room_scoped_message_id)
                    .transpose()
                    .map_err(|_| ScopedRejectReason::InvalidPayload)?;
                let target = match kind {
                    ContentKind::Edit => Some(
                        publication
                            .original_create_operation_id
                            .ok_or(ScopedRejectReason::InvalidPayload)?,
                    ),
                    _ => None,
                };
                Ok(Self {
                    kind,
                    epoch: Some(publication.epoch_id),
                    target,
                    message_id,
                })
            }
            RoomOperationKind::MODERATION => {
                let tombstone = match decode_scoped_channel_tombstone(operation) {
                    Ok(tombstone) => tombstone,
                    Err(ChannelTombstoneError::Canonical(CanonicalWireError::Unknown(_))) => {
                        return Ok(Self::UNKNOWN);
                    }
                    Err(_) => return Err(ScopedRejectReason::InvalidPayload),
                };
                let message_id = derive_room_scoped_message_id(&tombstone.message)
                    .map_err(|_| ScopedRejectReason::InvalidPayload)?;
                Ok(Self {
                    kind: ContentKind::Tombstone,
                    epoch: None,
                    target: Some(tombstone.original_create_operation_id),
                    message_id: Some(message_id),
                })
            }
            kind if !kind.is_known() => Ok(Self::UNKNOWN),
            _ => Err(ScopedRejectReason::Unsupported),
        }
    }
}

/// What stage 3 of admission (design section 4.1) decides for one writer-lane
/// operation.
#[derive(Clone, Debug, PartialEq, Eq)]
// Admission returns its bounded row inline without allocating for each stored operation.
#[allow(clippy::large_enum_variant)]
pub(super) enum ContentJudgment {
    /// Stored with this row.
    Store(ContentRow),
    /// Waiting, never stored yet: on these missing references -- none for
    /// an author without any source of access to the channel.
    Pending(Vec<(RoomScopeIdBody, RoomOperationId)>),
    /// Refused for good, never stored.
    Reject(ScopedRejectReason),
    /// Above its chain's store floor plus [`STORE_BOUND`]: never stored,
    /// and asked for again only once the floor moves.
    Refused { store_floor: u64 },
    /// Retained hostile evidence is at its technical capacity. Existing
    /// signed rows stay intact; changing live causal heads cannot free it.
    HostileCapacity,
}

/// How [`IndexBatch::judge`] judges an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Judging {
    /// One an admission may store: an author without a source of access
    /// waits, and the store bound refuses.
    Admission,
    /// One the store holds already, rebuilt: it is stored whatever its
    /// standing, with a lost source as `ChannelAccessDenied`. Used by the
    /// test-only whole-room [`rebuild`] and by [`ensure_index_ready`]'s own
    /// production rebuild alike.
    Rebuild,
}

/// The index rows one batch reads and writes: the store's committed rows,
/// or for a rebuild none but this device's loss snapshots, under the
/// batch's own writes. `super::derived` writes this device's derived rows
/// through it, in the batch that changes what they derive from.
pub(super) struct Rows<'a> {
    pub(super) bounded_budget: Option<std::cell::Cell<usize>>,
    #[cfg(test)]
    permission_row_counter: Option<&'a std::sync::atomic::AtomicUsize>,
    /// Touch rows this batch read (BE-09): what an edit's aggregation costs.
    #[cfg(test)]
    touch_row_counter: Option<&'a std::sync::atomic::AtomicUsize>,
    /// Lane rows -- positions, chain times and content rows -- this batch
    /// read: what a loss's judgment costs on a long history (ADR 0066).
    #[cfg(test)]
    lane_row_counter: Option<&'a std::sync::atomic::AtomicUsize>,
    mirror: Option<(
        &'a hub_store::MirrorCustodySourceSnapshot,
        u64,
        &'a std::cell::Cell<usize>,
    )>,
    // Captured from the unchanged IndexBatch room; conversion cannot retag it.
    room_id: RoomId,
    /// The store's committed index, `None` for a rebuild from the stored
    /// operations alone.
    index: Option<&'a Store>,
    /// Where this device's loss snapshots are read, a rebuild's included.
    snapshots: &'a Store,
    writes: BTreeMap<(Table, Vec<u8>), Option<Vec<u8>>>,
    /// Every put and delete so far, counted once each: what the fallout
    /// budgets bound.
    written: usize,
}

impl<'a> Rows<'a> {
    pub(super) fn room_id(&self) -> RoomId {
        self.room_id
    }
    pub(super) fn write_count(&self) -> usize {
        self.written
    }
    pub(super) fn has_writes(&self) -> bool {
        !self.writes.is_empty()
    }
    fn new(store: &'a Store, room_id: RoomId) -> Self {
        Self {
            #[cfg(test)]
            permission_row_counter: None,
            #[cfg(test)]
            touch_row_counter: None,
            #[cfg(test)]
            lane_row_counter: None,
            bounded_budget: None,
            room_id,
            mirror: None,
            index: Some(store),
            snapshots: store,
            writes: BTreeMap::new(),
            written: 0,
        }
    }

    /// The rows of a rebuild: none of the committed index but this
    /// device's loss snapshots. Used by the test-only whole-room [`rebuild`];
    /// production rebuilds run as the bounded index upgrade instead.
    #[cfg(test)]
    fn rebuilding(store: &'a Store, room_id: RoomId) -> Self {
        Self {
            index: None,
            ..Self::new(store, room_id)
        }
    }

    /// The store under a batch's reads of `table`, if any.
    fn base_store(&self, _table: Table) -> Option<&'a Store> {
        self.index
    }

    pub(super) fn get(&self, table: Table, key: &[u8]) -> Result<Option<Vec<u8>>, ScopedRoomError> {
        #[cfg(test)]
        self.note_touch_rows(table, 1);
        if let Some(written) = self.writes.get(&(table, key.to_vec())) {
            return Ok(written.clone());
        }
        if let Some((source, setting, used)) = self.mirror {
            let budget =
                hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
                    .checked_sub(used.get())
                    .ok_or(ScopedRoomError::ActionAdmissionUnavailable)?;
            let value = self
                .snapshots
                .mirror_index_get_bounded(source, setting, table, key, budget)
                .map_err(|_| ScopedRoomError::ActionAdmissionUnavailable)?;
            if let Some(value) = &value {
                used.set(used.get() + key.len() + value.len());
            }
            return Ok(value);
        }
        match self.base_store(table) {
            Some(store) => Ok(store.room_scoped_index_get(table, key)?),
            None => Ok(None),
        }
    }

    /// Every row with `start <= key <= end`, ascending, at most `limit`:
    /// the store's under this batch's writes. A row this batch deleted can
    /// leave fewer than `limit` although more follow; a caller reads on
    /// from its last key.
    pub(super) fn range(
        &self,
        table: Table,
        start: &[u8],
        end: &[u8],
        limit: usize,
    ) -> Result<KeyValueRows, ScopedRoomError> {
        let mut rows: BTreeMap<Vec<u8>, Vec<u8>> =
            if let Some((source, setting, used)) = self.mirror {
                let budget =
                    hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
                        .checked_sub(used.get())
                        .ok_or(ScopedRoomError::ActionAdmissionUnavailable)?;
                let values = self
                    .snapshots
                    .mirror_index_range_bounded(source, setting, table, start, end, limit, budget)
                    .map_err(|_| ScopedRoomError::ActionAdmissionUnavailable)?;
                used.set(used.get() + values.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>());
                values.into_iter().collect()
            } else {
                match self.base_store(table) {
                    Some(store) => {
                        let values = if let Some(budget) = &self.bounded_budget {
                            let values = store.room_scoped_index_range_bounded(
                                table,
                                start,
                                end,
                                limit,
                                budget.get(),
                            )?;
                            let used = values
                                .iter()
                                .map(|(key, value)| key.len() + value.len())
                                .sum::<usize>();
                            budget.set(budget.get().checked_sub(used).ok_or_else(corrupt)?);
                            values
                        } else {
                            store.room_scoped_index_range(table, start, end, limit)?
                        };
                        values.into_iter().collect()
                    }
                    None => BTreeMap::new(),
                }
            };
        let from = (table, start.to_vec());
        let to = (table, end.to_vec());
        for ((_, key), value) in self.writes.range(from..=to) {
            match value {
                Some(value) => {
                    rows.insert(key.clone(), value.clone());
                }
                None => {
                    rows.remove(key);
                }
            }
        }
        let rows: Vec<_> = rows.into_iter().take(limit).collect();
        #[cfg(test)]
        if let Some(counter) = self.permission_row_counter {
            counter.fetch_add(rows.len(), std::sync::atomic::Ordering::Relaxed);
        }
        #[cfg(test)]
        self.note_touch_rows(table, rows.len());
        Ok(rows)
    }

    /// Highest row under this batch's puts/deletes. One reverse point read
    /// in the ordinary case; a deleted top refills rather than hiding the
    /// next committed anchor. Never reads the whole lane-anchor history.
    #[expect(
        clippy::type_complexity,
        reason = "The optional index entry returns owned key/value bytes."
    )]
    pub(super) fn last(
        &self,
        table: Table,
        start: &[u8],
        end: &[u8],
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>, ScopedRoomError> {
        if self.mirror.is_some() {
            // The source/snapshot guard is checked by range for every probe;
            // a live Store reverse lookup must never replace captured authority.
            // Both tables read here key one chain's rows by a big-endian u64
            // right after the lane chain -- a lane anchor's position, a chain
            // time row's signed time (ADR 0066) -- so the last row is found by
            // a bounded search on it.
            if !matches!(table, Table::LaneAnchors | Table::ChainTimes)
                || start.len() != end.len()
                || start.len() < 76
            {
                return Err(ScopedRoomError::ActionAdmissionUnavailable);
            }
            let first = self.range(table, start, end, 1)?;
            let Some((key, _)) = first.first() else {
                return Ok(None);
            };
            let (mut low, mut high) = (chain_ordinal(key)?, chain_ordinal(end)?);
            while low < high {
                let middle = low + (high - low) / 2 + 1;
                let mut floor = start.to_vec();
                floor[68..76].copy_from_slice(&middle.to_be_bytes());
                floor[76..].fill(0);
                match self.range(table, &floor, end, 1)?.first() {
                    Some((key, _)) => low = chain_ordinal(key)?,
                    None => high = middle - 1,
                }
            }
            let mut floor = start.to_vec();
            floor[68..76].copy_from_slice(&low.to_be_bytes());
            floor[76..].fill(0);
            return Ok(self.range(table, &floor, end, 1)?.into_iter().next());
        }

        if start > end {
            return Ok(None);
        }
        let from = (table, start.to_vec());
        let to = (table, end.to_vec());
        let overlay = self
            .writes
            .range(from..=to)
            .rev()
            .find_map(|((_, key), value)| value.as_ref().map(|value| (key.clone(), value.clone())));
        let Some(store) = self.base_store(table) else {
            return Ok(overlay);
        };
        let mut ceiling = end.to_vec();
        while ceiling.as_slice() >= start {
            let mut rows = store.room_scoped_index_range_reverse(table, start, &ceiling, 1)?;
            #[cfg(test)]
            if let Some(counter) = self.permission_row_counter {
                counter.fetch_add(rows.len(), std::sync::atomic::Ordering::Relaxed);
            }
            #[cfg(test)]
            self.note_touch_rows(table, rows.len());
            let Some((key, value)) = rows.pop() else {
                return Ok(overlay);
            };
            if overlay
                .as_ref()
                .is_some_and(|(overlay_key, _)| overlay_key >= &key)
            {
                return Ok(overlay);
            }
            if !self.writes.contains_key(&(table, key.clone())) {
                return Ok(Some((key, value)));
            }
            ceiling = key;
            let mut decremented = false;
            for byte in ceiling.iter_mut().rev() {
                if *byte != 0 {
                    *byte -= 1;
                    decremented = true;
                    break;
                } else {
                    *byte = 255;
                }
            }
            if !decremented {
                break;
            }
        }
        Ok(overlay)
    }

    /// Counts `rows` read of `table` when it is the touch table (BE-09), or
    /// a lane table (ADR 0066).
    #[cfg(test)]
    fn note_touch_rows(&self, table: Table, rows: usize) {
        if table == Table::Touches
            && let Some(counter) = self.touch_row_counter
        {
            counter.fetch_add(rows, std::sync::atomic::Ordering::Relaxed);
        }
        if matches!(
            table,
            Table::ChainPositions | Table::ChainTimes | Table::Content
        ) && let Some(counter) = self.lane_row_counter
        {
            counter.fetch_add(rows, std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub(super) fn put(&mut self, table: Table, key: &[u8], value: Vec<u8>) {
        self.writes.insert((table, key.to_vec()), Some(value));
        self.written += 1;
    }

    pub(super) fn delete(&mut self, table: Table, key: &[u8]) {
        self.writes.insert((table, key.to_vec()), None);
        self.written += 1;
    }

    /// The delta that commits these rows. Noting the room when they drop an
    /// attachment reference (`super::attachment_release`) before the commit
    /// is safe: the release takes the room lock, which the commit holds.
    fn into_delta(self, app: &HubApp) -> RoomScopedIndexDelta {
        let (start, end) = derived::release_range(self.room_id);
        if self
            .writes
            .range((Table::DecryptQueue, start.to_vec())..=(Table::DecryptQueue, end.to_vec()))
            .any(|(_, value)| value.is_some())
        {
            super::attachment_release::note(app, self.room_id);
        }
        let mut delta = RoomScopedIndexDelta::for_room(self.room_id);
        for ((table, key), value) in self.writes {
            match value {
                Some(value) => delta.put(table, &key, &value),
                None => delta.delete(table, &key),
            }
        }
        delta
    }
}

/// Controls that need no lane permission reconciliation. Epoch changes use
/// their own bounded queue; presentation-only changes do not touch profiles.
pub(super) fn content_neutral(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        decode_room_scoped_control_action(operation),
        Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(_)
            | DecodedRoomScopedControlAction::SpaceUpdated(_)
            | DecodedRoomScopedControlAction::ChannelUpdated(_)
            | DecodedRoomScopedControlAction::CategoryCreated(_)
            | DecodedRoomScopedControlAction::CategoryUpdated(_)
            | DecodedRoomScopedControlAction::CategoryArchived(_)
            | DecodedRoomScopedControlAction::ChannelPlacementSet(_)
            | DecodedRoomScopedControlAction::ChannelAppSet(_)
            | DecodedRoomScopedControlAction::SpaceAvatarSet(_)
            | DecodedRoomScopedControlAction::MessagePinned(_)
            | DecodedRoomScopedControlAction::MessageUnpinned(_)
            | DecodedRoomScopedControlAction::SpaceHistoryPolicySet(_)
            | DecodedRoomScopedControlAction::TargetInviteCreated(_)
            | DecodedRoomScopedControlAction::WordFilterSet(_)
            | DecodedRoomScopedControlAction::WordFilterEntriesSet(_)
            | DecodedRoomScopedControlAction::MessageApproved(_)
            | DecodedRoomScopedControlAction::MemberPurged(_)
            | DecodedRoomScopedControlAction::ContentPruned(_)
            | DecodedRoomScopedControlAction::ChannelSlowModeSet(_)
            | DecodedRoomScopedControlAction::NewMemberWaitSet(_)
            | DecodedRoomScopedControlAction::MemberTimedOut(_)
            | DecodedRoomScopedControlAction::SpaceJoinGuardSet(_)
            | DecodedRoomScopedControlAction::JoinLinkCreated(_)
            | DecodedRoomScopedControlAction::JoinLinkRevoked(_)
            // Soundboard: a Space sound pack record, and whether members may
            // play their own sounds, change no message.
            | DecodedRoomScopedControlAction::SpaceSoundAdded(_)
            | DecodedRoomScopedControlAction::SpaceSoundUpdated(_)
            | DecodedRoomScopedControlAction::SpaceSoundRemoved(_)
            | DecodedRoomScopedControlAction::SpacePersonalSoundsSet(_)
            // Threads: settings and tags change no message's standing.
            | DecodedRoomScopedControlAction::ThreadCreated(_)
            | DecodedRoomScopedControlAction::ThreadUpdated(_)
            | DecodedRoomScopedControlAction::ForumTagsSet(_)
            | DecodedRoomScopedControlAction::GovernanceCheckpoint(_)
            // ADR 0062 R3: a device's past fix changes no stored content's
            // standing; it refuses new positions at admission.
            | DecodedRoomScopedControlAction::DevicePastFixed(_)
            // B1.3: a creation-bucket step changes no message's standing.
            | DecodedRoomScopedControlAction::CreationBucketOpened(_)
            | DecodedRoomScopedControlAction::Unknown(_))
    )
}

/// The channels whose shown messages a moderation record among `operations`
/// changes (P-MODERATION-SCALE): a prune's or slow mode's own, and every
/// channel `state` holds for a purge, the new-member wait, a timeout, the
/// onboarding gate or a void (hostile audit GV-1: a voided purge or prune
/// shows its content again).
fn moderated_channels(
    state: &GovernanceState,
    operations: &[SignedRoomScopedOperation],
) -> BTreeSet<RoomChannelId> {
    let mut channels = BTreeSet::new();
    for operation in operations {
        match decode_room_scoped_control_action(operation) {
            Ok(
                DecodedRoomScopedControlAction::MemberPurged(_)
                | DecodedRoomScopedControlAction::NewMemberWaitSet(_)
                | DecodedRoomScopedControlAction::MemberTimedOut(_)
                | DecodedRoomScopedControlAction::LossVoided(_)
                | DecodedRoomScopedControlAction::OnboardingSet(_)
                | DecodedRoomScopedControlAction::OnboardingAccepted(_),
            ) => channels.extend(state.channels().map(|(channel_id, _)| channel_id)),
            Ok(
                DecodedRoomScopedControlAction::ContentPruned(_)
                | DecodedRoomScopedControlAction::ChannelSlowModeSet(_),
            ) => channels.extend(operation.unsigned.id_body.scope.channel_id),
            _ => {}
        }
    }
    channels
}

/// Whether a governance operation is a loss (design section 5.5), which the
/// transaction first storing it snapshots: an ownership transfer is its
/// offering account's loss of the Space's ownership at its heir's acceptance
/// (ADR 0063).
fn is_loss(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        decode_room_scoped_control_action(operation),
        Ok(DecodedRoomScopedControlAction::Denial(_)
            | DecodedRoomScopedControlAction::RoleUnassigned(_)
            | DecodedRoomScopedControlAction::RoleUpdated(_)
            | DecodedRoomScopedControlAction::RoleDeleted(_)
            | DecodedRoomScopedControlAction::AdminRemoved(_)
            | DecodedRoomScopedControlAction::ChannelAccessRevoked(_)
            | DecodedRoomScopedControlAction::OwnershipAccepted(_)
            | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_)
            | DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_)
            | DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_))
    )
}

/// A kick or a ban: a loss of a whole membership, whose subject's reaction
/// states are recounted in every channel it reaches (#51). Every other loss
/// is reconciled by reference.
fn is_kick_or_ban(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        decode_room_scoped_control_action(operation),
        Ok(DecodedRoomScopedControlAction::Denial(denial))
            if denial.kind != hub_core::room_scoped_control::RoomScopedDenialKind::MEMBER_LEFT
    )
}

/// SC-06/SP-07: a loss reconciled by reference that touches exactly one
/// account.
/// A denial names its subject. An unassignment names only the assignment it
/// ends, so the subject comes from the state's own loss expansion.
fn single_subject_loss(
    state: &GovernanceState,
    operation: &SignedRoomScopedOperation,
) -> Option<AccountId> {
    match decode_room_scoped_control_action(operation) {
        Ok(DecodedRoomScopedControlAction::Denial(action)) => Some(action.subject_account_id),
        Ok(DecodedRoomScopedControlAction::RoleUnassigned(_)) => {
            let mut subjects = state
                .loss_subjects(operation.unsigned.operation_id)
                .into_iter();
            let subject = subjects.next()?;
            subjects.next().is_none().then_some(subject)
        }
        _ => None,
    }
}

pub(super) const PERMISSION_PAIR_CHUNK: usize = 8;
/// The Space-wide walk examines this many pairs, lanes and chains per chunk;
/// it writes at most [`PERMISSION_PAIR_CHUNK`] recomputed chains.
const PERMISSION_SCAN_CHUNK: usize = 256;
/// The inline subject path may reconcile this many account x channel pairs
/// before falling back to the Space-wide walk.
const SUBJECT_PAIRS_INLINE: usize = 512;
const PERMISSION_MARKER_TAG: u8 = 0x71;
fn permission_marker_key(room: RoomId, channel: Option<RoomChannelId>) -> Vec<u8> {
    let mut key = room.as_bytes().to_vec();
    key.push(PERMISSION_MARKER_TAG);
    if let Some(channel) = channel {
        key.extend(channel.as_bytes());
    }
    key
}
fn permission_marker_range(room: RoomId) -> (Vec<u8>, Vec<u8>) {
    let first = permission_marker_key(room, None);
    let mut last = first.clone();
    last.extend([255; 32]);
    (first, last)
}
fn permission_control(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        decode_room_scoped_control_action(operation),
        Ok(
            DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_)
                | DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_)
                // ADR 0061: a category's override reaches its synced channels
                // by reference; a sync switches one channel's layer.
                | DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_)
                | DecodedRoomScopedControlAction::ChannelPermissionSyncSet(_)
        )
    )
}
pub(super) fn require_scope_permission_fresh(
    store: &Store,
    room: RoomId,
    channel: RoomChannelId,
) -> Result<(), ScopedRoomError> {
    if !index_ready(store, room) || permission_scope_dirty(store, room, channel)? {
        return Err(ScopedRoomError::Pending { missing: 0 });
    }
    Ok(())
}
/// Header-only serving guard. The exact retained signed tip supplies the room;
/// neither a profile array nor an account/channel directory is traversed.
fn require_lane_permission_fresh(
    store: &Store,
    scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> Result<(), ScopedRoomError> {
    let key = lane_chain_key(scope, device, generation);
    let Some(raw) = store.room_scoped_index_get(Table::Chains, &key)? else {
        let start = chain_positions_key(
            scope,
            device,
            generation,
            0,
            RoomOperationId::from_bytes(ZERO_ID),
        );
        let end = chain_positions_key(
            scope,
            device,
            generation,
            u64::MAX,
            RoomOperationId::from_bytes(MAX_ID),
        );
        if !store
            .room_scoped_index_range(Table::ChainPositions, &start, &end, 1)?
            .is_empty()
        {
            return Err(ScopedRoomError::Pending { missing: 0 });
        }
        return Ok(());
    };
    let mut input = RowReader(&raw);
    if input.take(16)? != b"lane-profile-v1\0" {
        return Err(ScopedRoomError::Pending { missing: 0 });
    }
    let channel = RoomChannelId::from_bytes(input.id()?);
    input.id()?;
    input.id()?;
    input.flag()?;
    input.optional_u64()?;
    let Some(tip) = input.optional_id()? else {
        return Err(ScopedRoomError::Pending { missing: 0 });
    };
    let Some(origin) =
        store.room_scoped_durable_operation(scope, RoomOperationId::from_bytes(tip))?
    else {
        return Err(ScopedRoomError::Pending { missing: 0 });
    };
    require_scope_permission_fresh(store, origin.unsigned.id_body.scope.room_id, channel)
}
fn permission_scope_dirty(
    store: &Store,
    room: RoomId,
    channel: RoomChannelId,
) -> Result<bool, ScopedRoomError> {
    Ok(store
        .room_scoped_index_get(Table::IndexMeta, &permission_marker_key(room, None))?
        .is_some()
        || store
            .room_scoped_index_get(
                Table::IndexMeta,
                &permission_marker_key(room, Some(channel)),
            )?
            .is_some())
}

/// The fallout budgets a test lowers (see [`IndexTestKnobs`]).
fn first_chunk_rows(app: &HubApp) -> usize {
    #[cfg(test)]
    if let Some(rows) = app.scoped_room_runtime.index_knobs().first_chunk_rows() {
        return rows;
    }
    let _ = app;
    FIRST_CHUNK_ROWS
}

fn drain_chunk_rows(app: &HubApp) -> usize {
    #[cfg(test)]
    if let Some(rows) = app.scoped_room_runtime.index_knobs().drain_chunk_rows() {
        return rows;
    }
    let _ = app;
    DRAIN_CHUNK_ROWS
}

/// The store bound a test lowers (see [`IndexTestKnobs`]).
fn store_bound(app: &HubApp) -> u64 {
    #[cfg(test)]
    if let Some(bound) = app.scoped_room_runtime.index_knobs().store_bound() {
        return bound;
    }
    let _ = app;
    STORE_BOUND
}

/// H2: the most heads a governance scope may hold, the store's own bound
/// (`hub_store`'s per-scope head bound); a test lowers it.
pub(super) fn governance_head_bound(app: &HubApp) -> usize {
    #[cfg(test)]
    if let Some(bound) = app.scoped_room_runtime.index_knobs().governance_heads() {
        return bound;
    }
    let _ = app;
    hub_core::limits::DOCUMENT_SYNC_HEADS
}

/// The lane fork head bound a test lowers (see [`IndexTestKnobs`]).
fn lane_fork_heads(app: &HubApp) -> usize {
    #[cfg(test)]
    if let Some(bound) = app.scoped_room_runtime.index_knobs().lane_fork_heads() {
        return bound;
    }
    let _ = app;
    MAX_LANE_FORK_HEADS
}

/// What [`IndexBatch::finish`] hands the commit: the rows its transaction
/// writes, and whether fallout is left queued once it commits, for
/// [`drain`] to apply -- none left, the drain after the commit reads nothing
/// and is skipped (PERF1).
pub(super) struct IndexFinish {
    pub(super) rows: RoomScopedIndexDelta,
    pub(super) fallout_left: bool,
    pub(super) own_read_candidates: Vec<RoomOperationId>,
}

/// One batch of index reads and writes: an admission's or an authored
/// commit's content rows and fallout, one drain transaction, a rebuild, or
/// the read-only judgment an authoring check makes.
pub(super) struct IndexBatch<'a> {
    app: &'a HubApp,
    room_id: RoomId,
    rows: Rows<'a>,
    judging: Judging,
    /// The room's governance its content is judged by (ADR 0055 plan slice
    /// S46m), read once per batch: every governance record the batch stores
    /// is in it already.
    pub(super) state: Option<Arc<GovernanceState>>,
    /// The local account's names and current role names, read once per batch:
    /// what a derived message's mention flag is matched against.
    mention_names: Option<Arc<derived::MentionNames>>,
    /// Only the owned deferred worker/rebuild may consume dirty derived rows.
    permission_reconciling: bool,
    /// Chain states read or computed, as last written.
    chains: BTreeMap<IndexChain, ChainState>,
    /// Fork verdicts of forked chains.
    forks: BTreeMap<IndexChain, LaneForks>,
    /// H2: each lane scope's heads as this batch judged them: those stored
    /// as the scope was first read, plus the forks the batch stores.
    lane_heads: BTreeMap<RoomScopeId, usize>,
    /// The writer-lane operations this batch stores.
    stored: BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    /// The local account's read marker of each channel a stored create's
    /// late-unread check read (PERF1), `None` for a channel without one:
    /// read once per batch.
    read_markers: BTreeMap<RoomChannelId, Option<RoomScopedReadMarkerPosition>>,
    own_read_candidates: BTreeSet<RoomOperationId>,
    /// P2.1: what this batch did to each channel's unread counters (see the
    /// module doc's "Unread counters"), settled before it commits.
    counters: BTreeMap<RoomChannelId, CounterChange>,
    /// RH: the floors a matched history page's seeds give the chains they
    /// seed, by chain key, read before the store's own floors for this batch
    /// alone; `None` holds the chain from its start.
    history_floors: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], Option<hub_store::RoomScopedLaneFloor>>,
    /// Slice D: the operations a matched history page's validated runs
    /// require, the only ones a chain's lower segment admits
    /// ([`Self::rests_below_floor`]) and history this batch fills in rather
    /// than late arrivals.
    history_required: BTreeSet<RoomOperationId>,
    /// OR-3: the latest signed time content of another account takes effect
    /// at -- this device's clock plus `ALLOWED_CLOCK_SKEW_MS` -- read once per
    /// batch.
    due_bound: Option<u64>,
    /// ADR 0066: this batch is a history page -- older history this device
    /// catches up on -- so nothing it stores carries the "arrived after
    /// removal" note.
    backfill: bool,
    /// S5, the decrypt fold: `None` while this batch queues what it derives
    /// for this device's worker; while an admission's batch folds
    /// ([`Self::fold_creates`]), the new creates noted to derive in its own
    /// transaction, each with the epoch it would be queued under.
    folds: Option<BTreeMap<RoomOperationId, ChannelKeyEpochId>>,
}

/// What one batch did to a channel's unread counters.
enum CounterChange {
    /// It stored these creates and changed nothing else the channel shows.
    Appended(Vec<RoomOperationId>),
    /// It changed what the channel shows otherwise: its counters go.
    Stale,
}

/// What an unread counter counts from: the read marker it was counted past,
/// and the history floor it was counted within.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CounterBasis {
    marker: Option<(u64, RoomOperationId)>,
    history_floor: u64,
}

impl CounterBasis {
    fn of(marker: Option<RoomScopedReadMarkerPosition>, history: ScopedChannelHistory) -> Self {
        Self {
            marker: marker.map(|marker| (marker.created_at_ms, marker.operation_id)),
            history_floor: match history {
                ScopedChannelHistory::AllRetained => 0,
                ScopedChannelHistory::FromAnchor(anchor) => anchor.floor_ms(),
            },
        }
    }

    /// The least timeline key of `topic` that counts: past the marker and
    /// within the history.
    fn floor_key(&self, topic: RoomScopeId) -> Vec<u8> {
        let marker_floor = match self.marker {
            Some((created_at_ms, operation_id)) => {
                after(&timeline_key(topic, created_at_ms, operation_id))
            }
            None => timeline_key(topic, 0, RoomOperationId::from_bytes(ZERO_ID)).to_vec(),
        };
        let history_floor = timeline_key(
            topic,
            self.history_floor,
            RoomOperationId::from_bytes(ZERO_ID),
        )
        .to_vec();
        marker_floor.max(history_floor)
    }
}

/// One unread counter row: its basis and the count, at most the badge's cap
/// (the cap reads as "at least").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UnreadCounter {
    basis: CounterBasis,
    count: u32,
}

/// The counter row's format.
const UNREAD_COUNTER_VERSION: u8 = 1;

impl UnreadCounter {
    fn encode(&self) -> Vec<u8> {
        let mut out = RowWriter::default();
        out.u8(UNREAD_COUNTER_VERSION);
        out.optional_u64(self.basis.marker.map(|(created_at_ms, _)| created_at_ms));
        out.optional_id(
            self.basis
                .marker
                .as_ref()
                .map(|(_, operation_id)| operation_id.as_bytes()),
        );
        out.u64(self.basis.history_floor);
        out.u32(self.count);
        out.finish()
    }

    /// The row `raw` holds; `None` for one this build does not read, which
    /// counts as no row.
    fn decode(raw: &[u8]) -> Option<Self> {
        let mut input = RowReader(raw);
        if input.u8().ok()? != UNREAD_COUNTER_VERSION {
            return None;
        }
        let created_at_ms = input.optional_u64().ok()?;
        let operation_id = input.optional_id().ok()?;
        let history_floor = input.u64().ok()?;
        let count = input.u32().ok()?;
        input.finish().ok()?;
        let marker = match (created_at_ms, operation_id) {
            (Some(created_at_ms), Some(operation_id)) => {
                Some((created_at_ms, RoomOperationId::from_bytes(operation_id)))
            }
            (None, None) => None,
            _ => return None,
        };
        Some(Self {
            basis: CounterBasis {
                marker,
                history_floor,
            },
            count,
        })
    }
}

impl<'a> IndexBatch<'a> {
    pub(super) fn new(app: &'a HubApp, room_id: RoomId) -> Self {
        let rows = Rows::new(app.store(), room_id);
        #[cfg(test)]
        let rows = Rows {
            permission_row_counter: Some(&app.scoped_room_runtime.index_knobs().permission_rows),
            touch_row_counter: Some(&app.scoped_room_runtime.index_knobs().touch_rows),
            lane_row_counter: Some(&app.scoped_room_runtime.index_knobs().lane_rows),
            ..rows
        };
        Self {
            app,
            room_id,
            rows,
            judging: Judging::Admission,
            state: None,
            mention_names: None,
            permission_reconciling: false,
            chains: BTreeMap::new(),
            forks: BTreeMap::new(),
            lane_heads: BTreeMap::new(),
            stored: BTreeMap::new(),
            read_markers: BTreeMap::new(),
            own_read_candidates: BTreeSet::new(),
            counters: BTreeMap::new(),
            history_floors: BTreeMap::new(),
            history_required: BTreeSet::new(),
            due_bound: None,
            backfill: false,
            folds: None,
        }
    }

    /// RH: judges the chains a matched history page seeds as held from the
    /// floors its seeds make (`floors`, by chain key): a chain held nothing
    /// of from its seed, and a chain held from a higher floor from the
    /// lowest operation of the page's run below it. The page's commit sets
    /// the same floors in the store. `required` is what the page's
    /// validated runs require: below a floor, only those fill a lower
    /// segment.
    pub(super) fn seed_history_floors(
        &mut self,
        floors: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], Option<hub_store::RoomScopedLaneFloor>>,
        required: BTreeSet<RoomOperationId>,
    ) {
        self.history_floors = floors;
        self.history_required = required;
    }

    /// ADR 0066: marks this batch a history page, whose creates never carry
    /// the "arrived after removal" note.
    pub(super) fn set_backfill(&mut self, backfill: bool) {
        self.backfill = backfill;
    }

    /// RH: whether this batch recorded `seed`, a matched history page's
    /// seed, as its chain's anchor, so every position it holds above is
    /// judged under the anchor a device holding the whole chain judges it
    /// under. A chain's start needs none: it is held the same way anywhere.
    pub(super) fn seed_anchored(
        &self,
        seed: &SignedRoomScopedOperation,
    ) -> Result<bool, ScopedRoomError> {
        let body = &seed.unsigned.id_body;
        if body.author_seq == 1 {
            return Ok(true);
        }
        let key = chain_positions_key(
            derive_room_scope_id(&body.scope)?,
            body.author_device_id,
            body.author_device_generation,
            body.author_seq,
            seed.unsigned.operation_id,
        );
        Ok(self.rows.get(Table::LaneAnchors, &key)?.is_some())
    }

    /// The room's governance as this batch's content is judged by
    /// (`super::governance`), read on first need.
    fn state(&mut self) -> Result<Arc<GovernanceState>, ScopedRoomError> {
        if let Some(state) = &self.state {
            return Ok(Arc::clone(state));
        }
        let state = governance::state(self.app, self.room_id)?;
        self.state = Some(Arc::clone(&state));
        Ok(state)
    }

    /// The local account's name and current role names, read once per batch
    /// and matched against every derived message's text (`derived::plan_revision`).
    /// docs/design/threads.md: whether `account` follows the thread `thread`
    /// names in `channel_id`: it joined it, or neither joined nor left it and
    /// started it or was named in it. A thread message's arrival reads this
    /// once, in O(1).
    pub(super) fn follows_thread(
        &mut self,
        account: AccountId,
        channel_id: RoomChannelId,
        thread: RoomOperationId,
    ) -> Result<bool, ScopedRoomError> {
        let local = self
            .app
            .store()
            .thread_local_state()
            .get(account, self.room_id, thread);
        Ok(match local.follow {
            hub_store::ThreadFollow::Joined => true,
            hub_store::ThreadFollow::Left => false,
            hub_store::ThreadFollow::Unset => {
                let state = self.state()?;
                let started = state
                    .thread_of_anchor(channel_id, thread)
                    .is_some_and(|record| record.creator == account);
                let topic = channel_topic(self.room_id, channel_id)?;
                let named = self
                    .rows
                    .get(
                        Table::ThreadCounts,
                        &hub_store::thread_counts_key(topic, thread),
                    )?
                    .map(|raw| derived::thread_count_value(&raw))
                    .transpose()?
                    .is_some_and(|(_, mentioned)| mentioned);
                started || named
            }
        })
    }

    pub(super) fn mention_names(&mut self) -> Result<Arc<derived::MentionNames>, ScopedRoomError> {
        if let Some(names) = &self.mention_names {
            return Ok(Arc::clone(names));
        }
        let state = self.state()?;
        let local_account_id = self
            .app
            .scoped_room_runtime
            .local_account_id(self.app.store())?;
        let names = Arc::new(derived::MentionNames::read(
            self.app,
            &state,
            local_account_id,
        ));
        self.mention_names = Some(Arc::clone(&names));
        Ok(names)
    }

    fn stored_content(
        &self,
        operation_id: RoomOperationId,
    ) -> Result<Option<ContentRow>, ScopedRoomError> {
        self.rows
            .get(Table::Content, &content_key(operation_id))?
            .map(|raw| ContentRow::decode(&raw))
            .transpose()
    }

    /// A content row whose projection is current.
    fn content(
        &self,
        operation_id: RoomOperationId,
    ) -> Result<Option<ContentRow>, ScopedRoomError> {
        let row = self.stored_content(operation_id)?;
        if let Some(row) = &row {
            self.require_permission_fresh(row.chain.lane.channel_id)?;
        }
        Ok(row)
    }

    /// A stored writer-lane operation of the lane `lane_scope`.
    fn operation(
        &self,
        lane_scope: RoomScopeId,
        operation_id: RoomOperationId,
    ) -> Result<Option<SignedRoomScopedOperation>, ScopedRoomError> {
        if let Some(operation) = self.stored.get(&operation_id) {
            return Ok(Some(operation.clone()));
        }
        if let Some((source, setting, used)) = self.rows.mirror {
            let budget =
                hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
                    .checked_sub(used.get())
                    .ok_or(ScopedRoomError::ActionAdmissionUnavailable)?;
            let value = self
                .app
                .store()
                .mirror_key_grant_source_operation(
                    source,
                    setting,
                    lane_scope,
                    operation_id,
                    budget,
                )
                .map_err(|_| ScopedRoomError::ActionAdmissionUnavailable)?;
            if let Some((_, bytes)) = &value {
                used.set(used.get() + bytes);
            }
            return Ok(value.map(|(operation, _)| operation));
        }
        Ok(self
            .app
            .store()
            .room_scoped_durable_operation(lane_scope, operation_id)?)
    }

    /// `chain`'s profile against `state`.
    fn profile(
        &self,
        chain: &IndexChain,
        state: &GovernanceState,
    ) -> Result<LaneProfile, ScopedRoomError> {
        let anchors = self.chain_anchors(chain, state)?;
        self.profile_with_anchors(chain, state, &anchors)
    }

    /// `chain`'s profile under `anchors`, prospective ones included.
    fn profile_with_anchors(
        &self,
        chain: &IndexChain,
        state: &GovernanceState,
        anchors: &ChainAnchors,
    ) -> Result<LaneProfile, ScopedRoomError> {
        Ok(lane_profile(state, chain.lane, anchors))
    }

    /// Records `operation`'s anchor (P-SPACE-AUTHZ), an effective
    /// `ANCHORED` at `seq` of `chain`, as the chain's anchor from there on,
    /// unless it does not hold the anchor before it: anchors only move
    /// forward, so such a one is ignored and the earlier stays in force.
    /// Whether it was recorded.
    fn store_anchor(
        &mut self,
        operation: &SignedRoomScopedOperation,
        chain: &IndexChain,
        seq: u64,
    ) -> Result<bool, ScopedRoomError> {
        let Some(anchor) = anchor_of(operation) else {
            return Ok(false);
        };
        let accepted = self.anchor_moves_forward(&anchor, chain, seq)?;
        let key = chain.position_key(seq, operation.unsigned.operation_id);
        let desired = accepted
            .then(|| encode_canonical_body(&anchor))
            .transpose()?;
        let topic = channel_topic(self.room_id, chain.lane.channel_id)?;
        let time_key = anchor_times_key(
            topic,
            operation.unsigned.id_body.created_at_ms,
            operation.unsigned.operation_id,
        );
        let time_value = anchor_times_value(
            chain.lane_scope,
            chain.lane.device_id,
            chain.lane.device_generation,
            seq,
        );
        let anchor_row = self.rows.get(Table::LaneAnchors, &key)?;
        let time_row = self.rows.get(Table::AnchorTimes, &time_key)?;
        let time_desired = desired.as_ref().map(|_| time_value.as_slice());
        if anchor_row.as_deref() == desired.as_deref() && time_row.as_deref() == time_desired {
            return Ok(false);
        }
        match desired {
            Some(value) => {
                self.rows.put(Table::LaneAnchors, &key, value);
                self.rows
                    .put(Table::AnchorTimes, &time_key, time_value.to_vec());
            }
            None => {
                self.rows.delete(Table::LaneAnchors, &key);
                self.rows.delete(Table::AnchorTimes, &time_key);
            }
        }
        Ok(true)
    }

    /// Both prospective judgment and the derived row obey the same
    /// monotonic anchor rule. A refused backwards anchor cannot authorize
    /// its own position while leaving the previous anchor in force.
    fn anchor_moves_forward(
        &self,
        anchor: &RoomScopedAnchor,
        chain: &IndexChain,
        seq: u64,
    ) -> Result<bool, ScopedRoomError> {
        let (start, end) = chain.positions(0, seq.saturating_sub(1));
        let earlier = self
            .rows
            .last(Table::LaneAnchors, &start, &end)?
            .map(|(_, value)| decode_canonical_body::<RoomScopedAnchor>(&value))
            .transpose()?;
        let accepted = if let Some(earlier) = earlier
            && !governance::anchor_covers(
                self.app,
                self.room_id,
                &anchor_heads(anchor),
                &anchor_heads(&earlier),
            )? {
            tracing::warn!(
                room = ?self.room_id,
                "scoped index: a lane's anchor moved backwards and is ignored"
            );
            false
        } else {
            true
        };
        Ok(accepted)
    }

    /// Anchors are derived from current standing, not arrival-time effect.
    /// Only the exact row is compared/changed; dependent positions use the
    /// existing bounded fallout cursor rather than a lane-history scan.
    fn reconcile_anchor(
        &mut self,
        operation_id: RoomOperationId,
        row: &ContentRow,
    ) -> Result<bool, ScopedRoomError> {
        if !matches!(row.kind, ContentKind::Opened | ContentKind::Anchored) {
            return Ok(false);
        }
        if row.standing == ContentStanding::Effective {
            let original = self
                .operation(row.chain.lane_scope, operation_id)?
                .ok_or_else(corrupt)?;
            return self.store_anchor(&original, &row.chain, row.seq);
        }
        let key = row.chain.position_key(row.seq, operation_id);
        if self.rows.get(Table::LaneAnchors, &key)?.is_none() {
            return Ok(false);
        }
        self.rows.delete(Table::LaneAnchors, &key);
        let topic = channel_topic(self.room_id, row.chain.lane.channel_id)?;
        self.rows.delete(
            Table::AnchorTimes,
            &anchor_times_key(topic, row.created_at_ms, operation_id),
        );
        Ok(true)
    }

    /// Where a position of `chain` at `seq` signed at `created_at_ms`, about
    /// to be stored, falls among the chain's stored times
    /// ([`Table::ChainTimes`], ADR 0066):
    /// `None` when a stored position at or below it is signed at or after
    /// it, so it moves no latest-state time; else the latest time a stored
    /// position below it is signed at, `None` inside for none. Every time
    /// from there up to `created_at_ms` then first passes at `seq`.
    fn chain_time_floor(
        &self,
        chain: &IndexChain,
        seq: u64,
        created_at_ms: u64,
    ) -> Result<Option<Option<u64>>, ScopedRoomError> {
        let key = |created_at_ms: u64, seq: u64| {
            chain_times_key(
                chain.lane_scope,
                chain.lane.device_id,
                chain.lane.device_generation,
                created_at_ms,
                seq,
            )
        };
        if let Some((later, _)) = self
            .rows
            .range(
                Table::ChainTimes,
                &key(created_at_ms, 0),
                &key(u64::MAX, u64::MAX),
                1,
            )?
            .into_iter()
            .next()
            && chain_time_of(&later)?.1 <= seq
        {
            return Ok(None);
        }
        // The rows signed earlier ascend by position: the last of them below
        // `seq` holds the latest time before it. Rows at or above `seq` are
        // the ones this position supersedes.
        let mut end = match created_at_ms.checked_sub(1) {
            Some(before) => key(before, u64::MAX),
            None => return Ok(Some(None)),
        };
        let start = key(0, 0);
        while let Some((earlier, _)) = self.rows.last(Table::ChainTimes, &start, &end)? {
            let (time, position) = chain_time_of(&earlier)?;
            if position < seq {
                return Ok(Some(Some(time)));
            }
            match position.checked_sub(1) {
                Some(below) => end = key(time, below),
                None => break,
            }
        }
        Ok(Some(None))
    }

    /// Counts a stored position in its chain's times ([`Table::ChainTimes`]):
    /// a position signed later than every stored one below it is recorded,
    /// and every recorded one above it signed no later is dropped, so the
    /// rows stay ascending by both time and position whatever order
    /// positions are stored in. Returns what [`Self::chain_time_floor`]
    /// returned for it.
    fn record_chain_time(
        &mut self,
        chain: &IndexChain,
        seq: u64,
        created_at_ms: u64,
    ) -> Result<Option<Option<u64>>, ScopedRoomError> {
        let floor = self.chain_time_floor(chain, seq, created_at_ms)?;
        if floor.is_none() {
            return Ok(None);
        }
        let key = |created_at_ms: u64, seq: u64| {
            chain_times_key(
                chain.lane_scope,
                chain.lane.device_id,
                chain.lane.device_generation,
                created_at_ms,
                seq,
            )
        };
        let (start, mut end) = (key(0, 0), key(created_at_ms, u64::MAX));
        while let Some((superseded, _)) = self.rows.last(Table::ChainTimes, &start, &end)? {
            let (time, position) = chain_time_of(&superseded)?;
            if position < seq {
                break;
            }
            self.rows.delete(Table::ChainTimes, &superseded);
            match position.checked_sub(1) {
                Some(below) => end = key(time, below),
                None => break,
            }
        }
        self.rows
            .put(Table::ChainTimes, &key(created_at_ms, seq), Vec::new());
        Ok(floor)
    }

    /// For each latest-state time `state` compares `chain`'s positions
    /// against ([`hub_room::lane_time_thresholds`], ADR 0066), the lowest
    /// stored position signed after it: the first [`Table::ChainTimes`] row
    /// after it, one read each.
    fn signed_after(
        &self,
        chain: &IndexChain,
        state: &GovernanceState,
    ) -> Result<BTreeMap<u64, u64>, ScopedRoomError> {
        let mut found = BTreeMap::new();
        for threshold in lane_time_thresholds(state, &chain.lane) {
            let Some(after) = threshold.checked_add(1) else {
                continue;
            };
            let key = |created_at_ms: u64, seq: u64| {
                chain_times_key(
                    chain.lane_scope,
                    chain.lane.device_id,
                    chain.lane.device_generation,
                    created_at_ms,
                    seq,
                )
            };
            if let Some((row, _)) = self
                .rows
                .range(
                    Table::ChainTimes,
                    &key(after, 0),
                    &key(u64::MAX, u64::MAX),
                    1,
                )?
                .into_iter()
                .next()
            {
                found.insert(threshold, chain_time_of(&row)?.1);
            }
        }
        Ok(found)
    }

    /// The anchors a position about to be stored is judged under, when they
    /// differ from what its chain's profile was built on: its anchor-bearing
    /// operation moves the chain's anchor forward (P-SPACE-AUTHZ), or its
    /// chain time is the first after one of the lane's latest-state times
    /// (ADR 0066). `None` when the chain's profile already judges it.
    /// Reads only the chain's times unless one of them moves.
    fn position_anchors(
        &mut self,
        state: &GovernanceState,
        chain: &IndexChain,
        seq: u64,
        created_at_ms: u64,
        anchor: Option<&RoomScopedAnchor>,
    ) -> Result<Option<ChainAnchors>, ScopedRoomError> {
        let moves_anchor = match anchor {
            Some(anchor) => self.anchor_moves_forward(anchor, chain, seq)?,
            None => false,
        };
        // Review G3: a position stored above every stored one -- the common
        // case -- reads only the chain's latest time, one row whatever the
        // lane's thresholds: a threshold moves at it when the position is
        // signed after it and nothing stored before it was. Below a stored
        // position it reads each threshold's first row. Forward reads only: a
        // mirror batch judges through here too.
        let thresholds = lane_time_thresholds(state, &chain.lane);
        let key = |created_at_ms: u64, seq: u64| {
            chain_times_key(
                chain.lane_scope,
                chain.lane.device_id,
                chain.lane.device_generation,
                created_at_ms,
                seq,
            )
        };
        let latest =
            match self
                .rows
                .last(Table::ChainTimes, &key(0, 0), &key(u64::MAX, u64::MAX))?
            {
                Some((row, _)) => Some(chain_time_of(&row)?),
                None => None,
            };
        let moved: Vec<u64> = match latest {
            Some((latest_ms, at)) if at < seq => thresholds
                .into_iter()
                .filter(|threshold| *threshold < created_at_ms && *threshold >= latest_ms)
                .collect(),
            None => thresholds
                .into_iter()
                .filter(|threshold| *threshold < created_at_ms)
                .collect(),
            Some(_) => {
                let signed_after = self.signed_after(chain, state)?;
                thresholds
                    .into_iter()
                    .filter(|threshold| {
                        *threshold < created_at_ms
                            && signed_after.get(threshold).is_none_or(|from| *from > seq)
                    })
                    .collect()
            }
        };
        if !moves_anchor && moved.is_empty() {
            return Ok(None);
        }
        let mut anchors = self.chain_anchors(chain, state)?;
        if moves_anchor && let Some(anchor) = anchor {
            anchors.anchored_from = Some(anchors.anchored_from.map_or(seq, |first| first.min(seq)));
            for loss in lane_losses(state, &chain.lane) {
                if governance::anchor_holds(self.app, self.room_id, &anchor_heads(anchor), loss)? {
                    anchors
                        .holds_from
                        .entry(loss)
                        .and_modify(|first| *first = (*first).min(seq))
                        .or_insert(seq);
                }
            }
        }
        for threshold in moved {
            anchors.signed_after.insert(threshold, seq);
        }
        Ok(Some(anchors))
    }

    /// What `chain`'s anchors hold of the losses reaching its lane in
    /// `state` (P-SPACE-AUTHZ): its recorded anchors in position order, and
    /// for each loss the first of them holding it, found by bisection since
    /// anchors only move forward.
    fn chain_anchors(
        &self,
        chain: &IndexChain,
        state: &GovernanceState,
    ) -> Result<ChainAnchors, ScopedRoomError> {
        let mut anchors = ChainAnchors {
            signed_after: self.signed_after(chain, state)?,
            ..ChainAnchors::default()
        };
        let (start, end) = chain.positions(0, u64::MAX);
        let Some((first_key, _)) = self
            .rows
            .range(Table::LaneAnchors, &start, &end, 1)?
            .into_iter()
            .next()
        else {
            return Ok(anchors);
        };
        let first = position_of(&first_key)?.0;
        let Some((last_key, last_value)) = self.rows.last(Table::LaneAnchors, &start, &end)? else {
            return Ok(anchors);
        };
        let last = position_of(&last_key)?.0;
        let last_anchor = decode_canonical_body::<RoomScopedAnchor>(&last_value)?;
        anchors.anchored_from = Some(first);
        for loss in lane_losses(state, &chain.lane) {
            if !governance::anchor_holds(self.app, self.room_id, &anchor_heads(&last_anchor), loss)?
            {
                continue;
            }
            let (mut low, mut high) = (first, last);
            while low < high {
                let middle = low + (high - low) / 2;
                let ceiling = chain.position_key(middle, RoomOperationId::from_bytes(MAX_ID));
                let previous = self.rows.last(Table::LaneAnchors, &start, &ceiling)?;
                let holds = if let Some((_, value)) = previous {
                    let anchor = decode_canonical_body::<RoomScopedAnchor>(&value)?;
                    governance::anchor_holds(self.app, self.room_id, &anchor_heads(&anchor), loss)?
                } else {
                    false
                };
                if holds {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            anchors.holds_from.insert(loss, low);
        }
        Ok(anchors)
    }

    /// `chain`'s store floor (design section 3.2): the lowest of its fork
    /// floor, 0 for a lane without effect, and for each denial of its
    /// incarnation the position below the chain's first one signed after the
    /// denial's window (ADR 0066), which every later position follows into
    /// no effect; `None` when none of them applies. What a member wrote
    /// before a denial never sets a floor, so it is always stored.
    fn store_floor(
        &self,
        state: &GovernanceState,
        chain: &IndexChain,
    ) -> Result<Option<u64>, ScopedRoomError> {
        let lane = &chain.lane;
        let lowered = |floor: Option<u64>, value: u64| Some(floor.map_or(value, |f| f.min(value)));
        let mut floor = None;
        if !state.incarnation_effective(lane.account_id, lane.membership) {
            floor = lowered(floor, 0);
        }
        let denials: Vec<RoomOperationId> = state
            .incarnation_denials(lane.account_id, lane.membership)
            .collect();
        if denials.is_empty() {
            return Ok(floor);
        }
        let signed_after = self.signed_after(chain, state)?;
        for denial_id in denials {
            let Some(after) = state
                .created_at(denial_id)
                .map(|created_at_ms| created_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS))
            else {
                continue;
            };
            if let Some(first) = signed_after.get(&after) {
                floor = lowered(floor, first.saturating_sub(1));
            }
        }
        Ok(floor)
    }

    /// `chain`'s state: as written, else computed afresh for a chain nothing
    /// of which is stored yet.
    fn chain_state(
        &mut self,
        chain: IndexChain,
        state: &GovernanceState,
    ) -> Result<ChainState, ScopedRoomError> {
        self.require_current_index_codec()?;
        if let Some(chain_state) = self.chains.get(&chain) {
            return Ok(chain_state.clone());
        }
        let mut chain_state = match self.rows.get(Table::Chains, &chain.key())? {
            Some(raw) => ChainState::decode(&chain.key(), &raw)?.1,
            None => ChainState {
                profile: self.profile(&chain, state)?,
                opened: false,
                tip: None,
                fork_floor: None,
                store_floor: self.store_floor(state, &chain)?,
            },
        };
        if self.rows.mirror.is_some() {
            // A derived source row cannot replace the captured current authority.
            chain_state.profile = self.profile(&chain, state)?;
        }
        self.chains.insert(chain, chain_state.clone());
        Ok(chain_state)
    }

    /// Writes `chain`'s state and its held-range overlay.
    fn write_chain(
        &mut self,
        chain: IndexChain,
        chain_state: ChainState,
    ) -> Result<(), ScopedRoomError> {
        // A profile that moved holds or releases positions of the channel,
        // but for a chain that stored nothing yet, which lists nothing: its
        // first operation -- an anchor, which moves it from no effect
        // (`Unanchored`) -- changes no count.
        if self
            .chains
            .get(&chain)
            .is_some_and(|old| old.tip.is_some() && old.profile != chain_state.profile)
        {
            self.counter_stale(chain.lane.channel_id)?;
        }
        self.rows
            .put(Table::Chains, &chain.key(), chain_state.encode(&chain));
        self.chains.insert(chain, chain_state);
        Ok(())
    }

    /// The fork verdicts of `chain`, forked at its state's fork floor.
    fn forks(
        &mut self,
        chain: IndexChain,
        chain_state: &ChainState,
    ) -> Result<LaneForks, ScopedRoomError> {
        if let Some(forks) = self.forks.get(&chain) {
            return Ok(*forks);
        }
        let floor = chain_state.fork_floor.unwrap_or(0);
        // Never-brick SP-6: only the forked range is read; the chain above its
        // fork top keeps its effect.
        let top = self.fork_top(&chain)?.unwrap_or(u64::MAX);
        let (start, end) = chain.positions(floor, top);
        let mut operations = LaneChainOperations::default();
        let positions = self.rows.range(
            Table::ChainPositions,
            &start,
            &end,
            HOSTILE_RETAINED_ROWS + 1,
        )?;
        self.note_fork_scan(positions.len());
        if positions.len() > HOSTILE_RETAINED_ROWS {
            tracing::warn!(room=?self.room_id,scope=?chain.lane_scope,device=?chain.lane.device_id,floor,"scoped writer retained fork evidence is quarantined at capacity");
            let forks = LaneForks::quarantined(floor);
            self.forks.insert(chain, forks);
            return Ok(forks);
        }
        for (key, _) in positions {
            let (seq, operation_id) = position_of(&key)?;
            operations.insert(operation_id, seq);
        }
        let forks = operations.forks();
        self.forks.insert(chain, forks);
        Ok(forks)
    }

    /// Never-brick SP-6: `chain`'s fork top ([`FORK_TOP`]), `None` while it
    /// has none.
    fn fork_top(&self, chain: &IndexChain) -> Result<Option<u64>, ScopedRoomError> {
        Ok(self
            .rows
            .get(Table::IndexMeta, &fork_top_key(self.room_id, chain))?
            .as_deref()
            .and_then(decode_fork_top))
    }

    /// Never-brick SP-6: raises `chain`'s fork top to `seq`, a position now
    /// holding two stored operations.
    fn raise_fork_top(&mut self, chain: &IndexChain, seq: u64) -> Result<(), ScopedRoomError> {
        let top = self.fork_top(chain)?.map_or(seq, |top| top.max(seq));
        self.rows.put(
            Table::IndexMeta,
            &fork_top_key(self.room_id, chain),
            top.to_be_bytes().to_vec(),
        );
        Ok(())
    }

    /// Never-brick SP-6: the stored rows of `chain` from `floor` to `top`,
    /// at most one past [`HOSTILE_RETAINED_ROWS`].
    fn forked_range_rows(
        &self,
        chain: &IndexChain,
        floor: u64,
        top: u64,
    ) -> Result<usize, ScopedRoomError> {
        let (start, end) = chain.positions(floor, top);
        let rows = self
            .rows
            .range(
                Table::ChainPositions,
                &start,
                &end,
                HOSTILE_RETAINED_ROWS + 1,
            )?
            .len();
        self.note_fork_scan(rows);
        Ok(rows)
    }

    fn note_fork_scan(&self, rows: usize) {
        #[cfg(test)]
        self.app
            .scoped_room_runtime
            .index_knobs()
            .note_fork_scan(rows);
        #[cfg(not(test))]
        let _ = rows;
    }

    /// First equivocation on a previously long unambiguous chain is retained
    /// as real signed evidence, then quarantined. An already forked chain
    /// cannot grow its retained suffix beyond capacity. Returns whether the
    /// fork verdicts are at capacity, whether this is the first oversized
    /// fork, whether this is a fork, and whether it lowers the fork floor.
    fn retained_fork_capacity(
        &mut self,
        chain: &IndexChain,
        chain_state: &ChainState,
        seq: u64,
        operation_id: RoomOperationId,
    ) -> Result<(bool, bool, bool, bool), ScopedRoomError> {
        if chain_state.fork_floor.is_none() && chain_state.tip.is_none_or(|(tip, _)| seq > tip) {
            return Ok((false, false, false, false));
        }
        if self.content(operation_id)?.is_some() {
            return Ok((false, false, false, false));
        }
        let (at_start, at_end) = chain.positions(seq, seq);
        let alternatives = self
            .rows
            .range(Table::ChainPositions, &at_start, &at_end, 1)?;
        self.note_fork_scan(alternatives.len());
        let forks_here = !alternatives.is_empty();
        // M2: evidence that lowers the fork floor is never refused for the
        // budget: the floor, and the quarantine its verdicts read from it
        // ([`Self::forks`]), then end the same whatever order the chain's
        // operations arrived in.
        if forks_here && chain_state.fork_floor.is_some_and(|floor| seq < floor) {
            return Ok((false, false, true, true));
        }
        let fork_top = self.fork_top(chain)?;
        // Never-brick SP-6: a chain whose forked range holds more than
        // `HOSTILE_RETAINED_ROWS` rows is quarantined from its floor on
        // ([`Self::forks`]); it retains at most that many rows from its floor,
        // whatever their positions, so a writer extending two branches step
        // by step stores no more.
        if let Some(floor) = chain_state.fork_floor {
            let quarantined = match fork_top {
                Some(top) => self.forked_range_rows(chain, floor, top)? > HOSTILE_RETAINED_ROWS,
                None => true,
            };
            if quarantined {
                let retained = self.forked_range_rows(chain, floor, u64::MAX)?;
                return Ok((retained >= HOSTILE_RETAINED_ROWS, false, forks_here, false));
            }
        }
        // One operation at a position above the fork top continues the chain
        // linearly; it is stored as any linear one.
        if !forks_here && fork_top.is_some_and(|top| seq > top) {
            return Ok((false, false, false, false));
        }
        // Evidence that raises the fork top is retained even when it takes
        // the forked range past the budget, so the range, and the quarantine
        // its row count decides, end the same whatever order the forks
        // arrived in; after that the quarantine refuses what comes. It still
        // adds a head, so the lane's head bound refuses it alone (H2).
        if forks_here && fork_top.is_some_and(|top| seq > top) {
            return Ok((false, false, true, false));
        }
        let floor = match (chain_state.fork_floor, forks_here) {
            (Some(floor), true) => floor.min(seq),
            (Some(floor), false) => floor,
            (None, true) => seq,
            (None, false) => return Ok((false, false, false, false)),
        };
        // The retained evidence is the forked range, with this position.
        let top = fork_top.map_or(seq, |top| top.max(seq));
        let retained = self.forked_range_rows(chain, floor, top)?;
        Ok((
            chain_state.fork_floor.is_some() && retained >= HOSTILE_RETAINED_ROWS,
            chain_state.fork_floor.is_none() && retained >= HOSTILE_RETAINED_ROWS,
            forks_here,
            chain_state.fork_floor.is_none() && forks_here,
        ))
    }

    /// H2: whether one more fork would take `lane_scope` past
    /// [`MAX_LANE_FORK_HEADS`]; the scope's stored heads are read once a batch.
    fn lane_heads_full(&mut self, lane_scope: RoomScopeId) -> Result<bool, ScopedRoomError> {
        let heads = match self.lane_heads.get(&lane_scope) {
            Some(heads) => *heads,
            None => {
                let generation = authoring::genesis_generation_id(lane_scope)?;
                let heads = self
                    .app
                    .store()
                    .room_scoped_heads(lane_scope, generation)
                    .map_err(ScopedRoomError::from)?
                    .len();
                self.lane_heads.insert(lane_scope, heads);
                heads
            }
        };
        Ok(heads >= lane_fork_heads(self.app))
    }

    /// J_reach for one operation (design section 3.2): its chain's `Reach` verdict
    /// for what it needs, then its epoch's standing, then the fork verdict.
    #[allow(clippy::too_many_arguments)]
    /// OR-3: whether content of `kind` in `chain`, dated `created_at_ms`,
    /// waits for its time: it changes what a channel shows, another account
    /// wrote it -- the local account's own content shows on its own devices
    /// as written -- and it is dated past this device's clock plus
    /// `ALLOWED_CLOCK_SKEW_MS`, the bound a governance record waits for
    /// (`hub_room::FUTURE_DATED_MS`). Every device holds it until its own
    /// clock reaches that time, so all come to judge it alike.
    fn waits_for_its_time(
        &mut self,
        chain: &IndexChain,
        kind: ContentKind,
        created_at_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        if !kind.waits_for_its_time() || created_at_ms <= self.due_bound()? {
            return Ok(false);
        }
        Ok(self
            .app
            .scoped_room_runtime
            .local_account_id(self.app.store())
            .map_or(true, |local| local != chain.lane.account_id))
    }

    /// OR-3: the latest signed time content takes effect at here: this
    /// device's clock plus `ALLOWED_CLOCK_SKEW_MS`, read once per batch.
    fn due_bound(&mut self) -> Result<u64, ScopedRoomError> {
        if let Some(bound) = self.due_bound {
            return Ok(bound);
        }
        let bound = governance::content_clock_ms(self.app)?
            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        self.due_bound = Some(bound);
        Ok(bound)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Index judgment binds one chain and epoch to its exact sequence, operation, original anchor and creation time."
    )]
    fn standing(
        &mut self,
        state: &GovernanceState,
        chain: IndexChain,
        chain_state: &ChainState,
        seq: u64,
        operation_id: RoomOperationId,
        kind: ContentKind,
        epoch: Option<ChannelKeyEpochId>,
        created_at_ms: u64,
        original_anchor: Option<&RoomScopedAnchor>,
    ) -> Result<ContentStanding, ScopedRoomError> {
        if self.waits_for_its_time(&chain, kind, created_at_ms)? {
            return Ok(ContentStanding::NotDue);
        }
        // An anchor-bearing original is its own signed governance basis,
        // including when its derived row was removed by equivocation. Only
        // this candidate sees the prospective anchor; other content and
        // history seeds still see effective derived anchors exclusively.
        let original = if original_anchor.is_none()
            && matches!(kind, ContentKind::Opened | ContentKind::Anchored)
        {
            self.operation(chain.lane_scope, operation_id)?
                .and_then(|operation| anchor_of(&operation))
        } else {
            None
        };
        let prospective = original_anchor.or(original.as_ref());
        // ADR 0066: a position about to be stored is judged by its own
        // signed time too, before the chain's times count it.
        let reach = match self.position_anchors(state, &chain, seq, created_at_ms, prospective)? {
            Some(anchors) => {
                self.profile_with_anchors(&chain, state, &anchors)?
                    .at(seq)
                    .reach[kind.need().index()]
            }
            None => chain_state.profile.at(seq).reach[kind.need().index()],
        };
        // P-SPACE-AUTHZ section 1: a position no anchor covers has no effect,
        // decided after its chain's forks.
        let unanchored = reach == LaneVerdict::NoEffect(ScopedRejectReason::Unanchored);
        match reach {
            _ if unanchored => {}
            LaneVerdict::NoEffect(reason) => return Ok(ContentStanding::NoEffect(reason)),
            // A stored operation whose author lost every source of access
            // later has no effect (design section 3.2).
            LaneVerdict::NoSource => {
                return Ok(ContentStanding::NoEffect(
                    ScopedRejectReason::ChannelAccessDenied,
                ));
            }
            LaneVerdict::Admit => {}
        }
        // A losing fork cannot borrow an anchor from its former effect.
        // Judge the selected predecessor path before epoch-dependent reads;
        // removal of its anchor must not rename the same signed fork, so a
        // fork's verdict stands before the missing anchor its removal leaves,
        // which, unlike it, withholds the operation's object for good.
        // L1: a deletion or a key seal keeps its effect when its author's
        // lane is later found forked: both only ever take away or hand out
        // what the author could already, so a fork never un-deletes a message
        // or un-seals a key.
        if chain_state.fork_floor.is_some()
            && !kind.survives_forks()
            && let Some(reason) = self.forks(chain, chain_state)?.verdict(seq)
        {
            return Ok(ContentStanding::NoEffect(reason));
        }
        if unanchored {
            return Ok(ContentStanding::NoEffect(ScopedRejectReason::Unanchored));
        }
        if let Some(epoch_id) = epoch {
            // A Space root is a grant carrier, never a shared content key. Only
            // signed physical-channel bindings may name audience-derived content.
            if kind != ContentKind::KeysSealed
                && state
                    .audience_binding(epoch_id)
                    .is_some_and(|binding| binding.operation.is_none())
            {
                return Ok(ContentStanding::NoEffect(
                    ScopedRejectReason::ChannelKeyEpochMismatch,
                ));
            }
            let at_line = if state.is_space_line_epoch(epoch_id) {
                self.line_at_anchor(state, &chain, seq)?
            } else {
                chain.lane.channel_id
            };
            match state.channel_key_epoch_verdict(chain.lane.channel_id, at_line, epoch_id) {
                ScopedAuthorization::Admit => {}
                ScopedAuthorization::Pending { .. } => return Ok(ContentStanding::EpochUnknown),
                ScopedAuthorization::NoEffect(reason) | ScopedAuthorization::Reject(reason) => {
                    return Ok(ContentStanding::NoEffect(reason));
                }
            }
            if kind != ContentKind::KeysSealed
                && !self.rests_on_epoch(state, &chain, seq, epoch_id)?
            {
                return Ok(ContentStanding::NoEffect(
                    ScopedRejectReason::AnchorBehindEpoch,
                ));
            }
        }
        Ok(ContentStanding::Effective)
    }

    /// P-KEY-BUNDLE: the key line `chain`'s channel was on at the anchor in
    /// force at `seq` -- the Space's while the channel was everyone's there.
    fn line_at_anchor(
        &self,
        state: &GovernanceState,
        chain: &IndexChain,
        seq: u64,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        governance::channel_line_at(
            self.app,
            self.room_id,
            chain.lane.channel_id,
            state.space_line(),
            &self.anchor_for(chain.lane.at(seq))?,
        )
    }

    /// P-SPACE-AUTHZ rule 4: whether content of `chain` at `seq`, encrypted
    /// under `epoch_id`, rests on the epoch's announcement -- the anchor in
    /// force there holds every Space head the announcement's anchor names,
    /// so it holds every loss the announcer had admitted when it rotated. An
    /// announcement naming no anchor asks nothing.
    fn rests_on_epoch(
        &self,
        state: &GovernanceState,
        chain: &IndexChain,
        seq: u64,
        epoch_id: ChannelKeyEpochId,
    ) -> Result<bool, ScopedRoomError> {
        let Some(epoch) = state.channel_key_epoch_by_id(chain.lane.channel_id, epoch_id) else {
            return Ok(true);
        };
        let Some(required) =
            governance::record_anchor_heads(self.app, self.room_id, epoch.operation_id)?
        else {
            return Ok(true);
        };
        let heads = self.anchor_for(chain.lane.at(seq))?;
        governance::anchor_covers(self.app, self.room_id, &heads, &required)
    }

    /// Whether `operation`'s previous operation and causal parents are
    /// stored in its own lane, as the fold's direct-dependency check
    /// requires (design section 4.1 stage 3): `Err` with its judgment otherwise.
    ///
    /// P-RANGED-HISTORY part 1: what lies below a floor this device holds
    /// a chain of the lane from counts as stored -- its own chain's previous
    /// position when that lies below the chain's floor. M3: a causal parent
    /// other than the previous operation never blocks, on any device, held
    /// whole or from a floor: causal parents order content, they are not
    /// authority, so the verdict never depends on what a device holds.
    /// Below its own chain's floor an operation is taken
    /// only as the one the floor's operation names as previous, which
    /// extends the floor down when stored, or as part of the chain's lower
    /// segment ([`Self::rests_below_floor`]); any other waits for the
    /// floor's previous. Below a floor this batch's page seeds, the previous
    /// waits too: the page's commit holds the chain from exactly its seed.
    /// The pass's next page, or a later admission, brings it.
    /// Floors are never read by a verdict: they only say what is held.
    fn dependencies(
        &self,
        operation: &SignedRoomScopedOperation,
    ) -> Result<Result<(), ContentJudgment>, ScopedRoomError> {
        let body = &operation.unsigned.id_body;
        let lane_scope = derive_room_scope_id(&body.scope)?;
        let store = self.app.store();
        let chain_key = lane_chain_key(
            lane_scope,
            body.author_device_id,
            body.author_device_generation,
        );
        let (floor, seeded_here) = match self.history_floors.get(&chain_key) {
            Some(floor) => (*floor, true),
            None => (
                store.room_scoped_lane_floor(
                    lane_scope,
                    body.author_device_id,
                    body.author_device_generation,
                )?,
                false,
            ),
        };
        if let Some(floor) = floor
            && body.author_seq < floor.seq
        {
            let extends_floor = body.author_seq.saturating_add(1) == floor.seq
                && floor.previous == operation.unsigned.operation_id;
            if extends_floor && seeded_here {
                // It is what the floor waits for, so it names nothing.
                return Ok(Err(ContentJudgment::Pending(Vec::new())));
            }
            if !extends_floor && !self.rests_below_floor(lane_scope, operation)? {
                return Ok(Err(ContentJudgment::Pending(vec![(
                    body.scope,
                    floor.previous,
                )])));
            }
        }
        let mut candidates = body.causal_parents.as_slice().to_vec();
        candidates.extend(body.previous_operation_id);
        candidates.sort_unstable();
        candidates.dedup();
        let mut missing = Vec::new();
        for parent_id in candidates {
            let Some(parent) = self.operation(lane_scope, parent_id)? else {
                // A writer-lane operation of another lane is never a parent.
                if self.content(parent_id)?.is_some() {
                    return Ok(Err(ContentJudgment::Reject(
                        ScopedRejectReason::CrossScopeDependency,
                    )));
                }
                let waits = body.previous_operation_id == Some(parent_id)
                    && floor.is_none_or(|floor| body.author_seq > floor.seq);
                if waits {
                    missing.push((body.scope, parent_id));
                }
                continue;
            };
            let parent_body = &parent.unsigned.id_body;
            if parent_body.scope != body.scope {
                return Ok(Err(ContentJudgment::Reject(
                    ScopedRejectReason::CrossScopeDependency,
                )));
            }
            let same_lane = parent_body.author_account_id == body.author_account_id
                && parent_body.author_device_id == body.author_device_id
                && parent_body.author_device_generation == body.author_device_generation;
            let predecessor = if body.previous_operation_id == Some(parent_id) {
                same_lane && parent_body.author_seq.checked_add(1) == Some(body.author_seq)
            } else {
                !same_lane || parent_body.author_seq < body.author_seq
            };
            if !predecessor {
                return Ok(Err(ContentJudgment::Reject(
                    ScopedRejectReason::InvalidWriterLanePredecessor,
                )));
            }
            // ADR 0062 R4: never dated before a parent it names, beyond the
            // future-dated slack; the author's own previous operation is
            // exempt (H4), so a clock that stepped back never wedges a lane.
            if body.previous_operation_id != Some(parent_id)
                && parent_body.created_at_ms
                    > body.created_at_ms.saturating_add(hub_room::FUTURE_DATED_MS)
            {
                return Ok(Err(ContentJudgment::Reject(
                    ScopedRejectReason::ClockBeforeParent,
                )));
            }
        }
        if missing.is_empty() {
            Ok(Ok(()))
        } else {
            Ok(Err(ContentJudgment::Pending(missing)))
        }
    }

    /// Slice D: whether `operation`, below its chain's floor, fills the
    /// chain's lower segment, held upward from a seed a matched history page
    /// named: it is one of the operations this batch's page requires, whose
    /// runs the page's validation linked to the segment, and its own
    /// chain's previous position is stored -- in the store or by this batch.
    /// Nothing that arrives otherwise (gossip, a push, the pending buffer)
    /// is admitted below a floor, so the segment moves only by validated
    /// pages; every anchor at or below the operation is held, as on a device
    /// holding the whole chain.
    fn rests_below_floor(
        &self,
        lane_scope: RoomScopeId,
        operation: &SignedRoomScopedOperation,
    ) -> Result<bool, ScopedRoomError> {
        let body = &operation.unsigned.id_body;
        if !self
            .history_required
            .contains(&operation.unsigned.operation_id)
        {
            return Ok(false);
        }
        let Some(previous) = body.previous_operation_id else {
            return Ok(false);
        };
        Ok(self.operation(lane_scope, previous)?.is_some_and(|parent| {
            let parent_body = &parent.unsigned.id_body;
            parent_body.author_account_id == body.author_account_id
                && parent_body.author_device_id == body.author_device_id
                && parent_body.author_device_generation == body.author_device_generation
                && parent_body.author_seq.checked_add(1) == Some(body.author_seq)
        }))
    }

    /// The store floor refusing a position `seq` of `chain` (design section
    /// 3.2): its chain's refusal marker covers it, or it lies more than the
    /// store bound above the chain's store floor; `None` when it is within
    /// the bound.
    fn refusal_floor(
        &mut self,
        chain: &IndexChain,
        chain_state: &ChainState,
        seq: u64,
    ) -> Result<Option<u64>, ScopedRoomError> {
        let Some(store_floor) = chain_state.store_floor else {
            return Ok(None);
        };
        let marker = refusals_key(
            chain.lane_scope,
            chain.lane.device_id,
            chain.lane.device_generation,
        );
        if let Some(raw) = self.rows.get(Table::Refusals, &marker)?
            && seq >= refusal_from(&raw)?
        {
            return Ok(Some(store_floor));
        }
        let above = seq > store_floor.saturating_add(store_bound(self.app));
        Ok(above.then_some(store_floor))
    }

    /// Stage 3 of admission (design section 4.1) for one writer-lane operation:
    /// its content, its lane's incarnation, its chain's store bound, its
    /// dependencies and last its standing, which a missing source of access
    /// leaves pending.
    pub(super) fn judge(
        &mut self,
        operation: &SignedRoomScopedOperation,
    ) -> Result<ContentJudgment, ScopedRoomError> {
        let body = &operation.unsigned.id_body;
        if body.scope.kind != RoomScopeKind::WRITER_LANE {
            return Ok(ContentJudgment::Reject(
                ScopedRejectReason::InvalidWriterLaneScope,
            ));
        }
        let Some(lane) = LaneChainId::of(operation) else {
            return Ok(ContentJudgment::Reject(
                ScopedRejectReason::InvalidWriterLaneScope,
            ));
        };
        if body.scope.subject_account_id != Some(lane.account_id) {
            return Ok(ContentJudgment::Reject(
                ScopedRejectReason::InvalidWriterLaneScope,
            ));
        }
        if !self.permission_reconciling
            && self.judging != Judging::Rebuild
            && self.permission_dirty(lane.channel_id)?
            && (!matches!(
                room_scoped_writer_action_kind(operation),
                Ok(RoomScopedWriterActionKind::OPENED
                    | RoomScopedWriterActionKind::ANCHORED
                    | RoomScopedWriterActionKind::KEYS_SEALED)
            ) || !self.prepare_structural_profile(&lane)?)
        {
            return Ok(ContentJudgment::Pending(Vec::new()));
        }
        let parsed = match ParsedContent::of(operation) {
            Ok(parsed) => parsed,
            Err(reason) => return Ok(ContentJudgment::Reject(reason)),
        };
        let state = self.state()?;
        if !state.is_admitted(lane.membership) {
            return Ok(ContentJudgment::Pending(vec![(
                body.authority.space_scope,
                lane.membership,
            )]));
        }
        if !state.founds_incarnation(lane.membership, lane.account_id) {
            return Ok(ContentJudgment::Reject(
                ScopedRejectReason::WriterMembershipMismatch,
            ));
        }
        let chain = IndexChain::of(self.room_id, lane)?;
        let chain_state = self.chain_state(chain, &state)?;
        let seq = body.author_seq;
        let (at_capacity, first_oversized_fork, fork, lowers_floor) = if self.judging
            == Judging::Admission
        {
            self.retained_fork_capacity(&chain, &chain_state, seq, operation.unsigned.operation_id)?
        } else {
            (false, false, false, false)
        };
        // H2: a fork adds a head to its lane scope, which every device chain
        // of the account shares; past the bound it is refused alone, so no
        // commit ever reaches the store's head bound. S2: a fork that lowers
        // the floor is exempt, so M2's deterministic floor holds at the bound
        // too.
        if at_capacity || (fork && !lowers_floor && self.lane_heads_full(chain.lane_scope)?) {
            return Ok(ContentJudgment::HostileCapacity);
        }
        // The store bound comes before the dependencies: a position above it
        // is refused whether or not what it rests on is stored, so an
        // operation after a refused one is refused with it, never left
        // waiting on it (design section 3.2).
        if self.judging == Judging::Admission
            && let Some(store_floor) = self.refusal_floor(&chain, &chain_state, seq)?
        {
            return Ok(ContentJudgment::Refused { store_floor });
        }
        if let Err(judgment) = self.dependencies(operation)? {
            return Ok(judgment);
        }
        // P-SPACE-AUTHZ rule 1: an anchor names governance this device holds.
        if let Some(anchor) = anchor_of(operation) {
            let space = authoring::space_scope(self.room_id);
            let channel = authoring::channel_scope(self.room_id, lane.channel_id);
            let missing: Vec<(RoomScopeIdBody, RoomOperationId)> = anchor
                .space
                .as_slice()
                .iter()
                .map(|head| (space, *head))
                .chain(
                    anchor
                        .channel
                        .as_slice()
                        .iter()
                        .map(|head| (channel, *head)),
                )
                .filter(|(_, head)| state.created_at(*head).is_none())
                .collect();
            if !missing.is_empty() {
                return Ok(ContentJudgment::Pending(missing));
            }
        }
        let original_anchor = anchor_of(operation);
        let prospective = self.position_anchors(
            &state,
            &chain,
            seq,
            body.created_at_ms,
            original_anchor.as_ref(),
        )?;
        let profile = match &prospective {
            Some(anchors) => {
                std::borrow::Cow::Owned(self.profile_with_anchors(&chain, &state, anchors)?)
            }
            None => std::borrow::Cow::Borrowed(&chain_state.profile),
        };
        let segment = profile.at(seq);
        if self.judging == Judging::Admission
            && segment.reach[parsed.kind.need().index()] == LaneVerdict::NoSource
        {
            return Ok(ContentJudgment::Pending(Vec::new()));
        }
        let moderates = parsed.kind == ContentKind::Tombstone
            && segment.reach[ContentNeed::ModDelete.index()] == LaneVerdict::Admit;
        let operation_id = operation.unsigned.operation_id;
        let mut standing = self.standing(
            &state,
            chain,
            &chain_state,
            seq,
            operation_id,
            parsed.kind,
            parsed.epoch,
            body.created_at_ms,
            original_anchor.as_ref(),
        )?;
        if fork && let Some(heads) = self.lane_heads.get_mut(&chain.lane_scope) {
            *heads += 1;
        }
        if first_oversized_fork && !parsed.kind.survives_forks() {
            // Preserve the first opposing signature, but never temporarily
            // show it as effective while bounded fallout quarantines history.
            standing = ContentStanding::NoEffect(ScopedRejectReason::Equivocation);
            tracing::warn!(room=?self.room_id,scope=?chain.lane_scope,device=?chain.lane.device_id,operation=?operation_id,
                "first signed writer equivocation retained; oversized prior suffix quarantined");
        }
        Ok(ContentJudgment::Store(ContentRow {
            chain,
            seq,
            kind: parsed.kind,
            created_at_ms: body.created_at_ms,
            epoch: parsed.epoch,
            target: parsed.target,
            message_id: parsed.message_id,
            standing,
            moderates,
        }))
    }

    /// Writes every row of `operation`, stored with `row` (design section 3.6):
    /// its content row and position, its lane and chain, and by kind its
    /// message, timeline, message-id and epoch rows or its touch, joined to
    /// the create it names when that is stored, and every touch waiting on
    /// a create joined to it. A second operation at one position forks the
    /// chain, and a statement's tip arriving releases what it held: both
    /// re-judge the chain.
    pub(super) fn store(
        &mut self,
        operation: &SignedRoomScopedOperation,
        row: ContentRow,
    ) -> Result<(), ScopedRoomError> {
        if self.judging != Judging::Rebuild
            && self
                .rows
                .get(Table::IndexMeta, &index_meta_key(self.room_id))?
                .is_none()
            && empty_index_source(self.app.store(), self.room_id)?
        {
            self.rows.put(
                Table::IndexMeta,
                &index_meta_key(self.room_id),
                IndexMeta::ready(0).encode(),
            );
        }

        let operation_id = operation.unsigned.operation_id;
        let previous = operation.unsigned.id_body.previous_operation_id;
        let chain = row.chain;
        let (start, end) = chain.positions(row.seq, row.seq);
        let forks_here = self
            .rows
            .range(Table::ChainPositions, &start, &end, 1)?
            .iter()
            .any(|(key, _)| position_of(key).is_ok_and(|(_, other)| other != operation_id));
        self.track_own_read(operation_id, &row);
        self.stored.insert(operation_id, operation.clone());
        let position_key = chain.position_key(row.seq, operation_id);
        self.rows.put(
            Table::ChainPositions,
            &position_key,
            encode_position(row.kind, previous),
        );
        let already_stored = self
            .rows
            .get(Table::Content, &content_key(operation_id))?
            .is_some();
        self.rows
            .put(Table::Content, &content_key(operation_id), row.encode());
        if row.standing == ContentStanding::NotDue {
            self.keep_due_row(operation_id, &row, true);
        }
        let anchored = self.reconcile_anchor(operation_id, &row)?;
        let time_floor = self.record_chain_time(&chain, row.seq, row.created_at_ms)?;

        let state = self.state()?;
        // A chain row can exist before any of its operations is stored, so the
        // lane row keys on the lane, not the chain.
        let lane_key = lanes_key(
            channel_topic(self.room_id, chain.lane.channel_id)?,
            chain.lane.account_id,
            chain.lane.membership,
        );
        if self.rows.get(Table::Lanes, &lane_key)?.is_none() {
            self.lane_stored(&chain, &state)?;
        }
        let old = self.chain_state(chain, &state)?;
        let mut updated = old.clone();
        updated.opened |= row.kind == ContentKind::Opened;
        updated.tip = updated.tip.max(Some((row.seq, operation_id)));
        if forks_here {
            let floor = updated
                .fork_floor
                .map_or(row.seq, |floor| floor.min(row.seq));
            updated.fork_floor = Some(floor);
            // Never-brick SP-6: the forked range reaches this position.
            self.raise_fork_top(&chain, row.seq)?;
        }
        // ADR 0066: the first position signed after a loss's window or a
        // grant's start moves where the lane's standing changes.
        let times_moved = time_floor.is_some_and(|floor| {
            !moved_thresholds(&state, &chain, floor, row.created_at_ms).is_empty()
        });
        let fork_floor = updated.fork_floor;
        if forks_here || anchored || times_moved {
            self.forks.remove(&chain);
            self.recompute_chain(chain, &old, updated, &state)?;
        } else {
            self.write_chain(chain, updated)?;
        }
        // Never-brick SP-6: a fork that raises the fork top takes positions
        // above the old top out of effect; the chain is judged again from its
        // floor.
        if forks_here && let Some(floor) = fork_floor {
            self.enqueue_chain(&chain, floor, u64::MAX, ALL_NEEDS)?;
        }
        if anchored {
            self.enqueue_chain(&chain, row.seq, u64::MAX, ALL_NEEDS)?;
        }

        match row.kind {
            ContentKind::Create => self.store_create(operation_id, &row, already_stored)?,
            ContentKind::Edit | ContentKind::Tombstone => {
                self.store_touch(operation_id, &row)?;
            }
            ContentKind::KeysSealed => self.write_seal(operation, &row)?,
            ContentKind::AppUpdate => self.store_app_update(operation, &row)?,
            ContentKind::Attachment
            | ContentKind::Opened
            | ContentKind::Unknown
            | ContentKind::Anchored => {}
        }
        if let Some(epoch) = row.epoch {
            self.rows.put(
                Table::EpochContent,
                &epoch_content_key(epoch, operation_id),
                Vec::new(),
            );
        }
        Ok(())
    }

    /// The first operation of `chain` is stored: its lane is recorded, and
    /// its (channel, account) pair's fingerprint, should it have none yet.
    fn lane_stored(
        &mut self,
        chain: &IndexChain,
        state: &GovernanceState,
    ) -> Result<(), ScopedRoomError> {
        let lane = &chain.lane;
        let topic = channel_topic(self.room_id, lane.channel_id)?;
        let lane_key = lanes_key(topic, lane.account_id, lane.membership);
        if self.rows.get(Table::Lanes, &lane_key)?.is_none() {
            self.rows.put(
                Table::Lanes,
                &lane_key,
                chain.lane_scope.as_bytes().to_vec(),
            );
        }
        let fingerprint_key = fingerprints_key(self.room_id, topic, lane.account_id);
        if self
            .rows
            .get(Table::Fingerprints, &fingerprint_key)?
            .is_none()
        {
            let fingerprint = content_fingerprint(state, lane.channel_id, lane.account_id);
            self.rows
                .put(Table::Fingerprints, &fingerprint_key, fingerprint.to_vec());
        }
        Ok(())
    }

    /// `chain`, whose state was `old` and whose structure is now
    /// `updated`'s, judged again against `state`: its profile and store
    /// floor recomputed, the positions whose `Reach` verdict moved queued,
    /// and, on a forked chain whose fork floor moved, every position from
    /// its fork floor on. A store floor that moved clears the
    /// chain's refusal marker (design section 5.2).
    fn recompute_chain(
        &mut self,
        chain: IndexChain,
        old: &ChainState,
        updated: ChainState,
        state: &GovernanceState,
    ) -> Result<(), ScopedRoomError> {
        let profile = self.profile(&chain, state)?;
        let store_floor = self.store_floor(state, &chain)?;
        let recomputed = ChainState {
            profile,
            store_floor,
            ..updated
        };
        if old.profile != recomputed.profile {
            self.app
                .scoped_room_runtime
                .pin_projection
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .chain_changed(self.room_id, chain.key());
        }
        if let Some((lo, hi, needs)) = reach_changes(&old.profile, &recomputed.profile) {
            self.enqueue_chain(&chain, lo, hi, needs)?;
        }
        if let Some(fork_floor) = recomputed.fork_floor
            && old.fork_floor != recomputed.fork_floor
        {
            self.forks.remove(&chain);
            self.enqueue_chain(&chain, fork_floor, u64::MAX, ALL_NEEDS)?;
        }
        // A governance change that holds or releases positions changes what
        // the channel counts unread. `write_chain` sees that only for a chain
        // this batch read through `chain_state`; a chain planned straight
        // from its row is compared here, against the state it had. A chain
        // that stored nothing yet lists nothing to count.
        if old.tip.is_some() && old.profile != recomputed.profile {
            self.counter_stale(chain.lane.channel_id)?;
        }
        if recomputed.store_floor != old.store_floor {
            let marker = refusals_key(
                chain.lane_scope,
                chain.lane.device_id,
                chain.lane.device_generation,
            );
            if self.rows.get(Table::Refusals, &marker)?.is_some() {
                self.rows.delete(Table::Refusals, &marker);
            }
        }
        self.write_chain(chain, recomputed)
    }

    /// A stored create's rows: its message row, its timeline row when
    /// listed, its message-id row, then every touch already stored that
    /// names it, joined now.
    fn store_create(
        &mut self,
        operation_id: RoomOperationId,
        row: &ContentRow,
        already_stored: bool,
    ) -> Result<(), ScopedRoomError> {
        let live = self.judging != Judging::Rebuild;
        let arrived_after_removal = live && !self.backfill && {
            let held_since = self
                .rows
                .get(
                    Table::IndexMeta,
                    &super::governance::held_since_key(self.room_id),
                )?
                .and_then(|raw| <[u8; 8]>::try_from(raw.as_slice()).ok())
                .map(u64::from_be_bytes);
            match held_since {
                Some(held_since) => {
                    let state = self.state()?;
                    arrived_after_loss(&state, &row.chain.lane, row.created_at_ms, held_since)
                }
                None => false,
            }
        };
        let mut message = MessageRow {
            chain: row.chain,
            seq: row.seq,
            created_at_ms: row.created_at_ms,
            message_id: row.message_id,
            standing: row.standing,
            tombstones: 0,
            edit: None,
            received_at_ms: live.then(|| hub_core::time::unix_now_ms().ok()).flatten(),
            arrived_after_removal,
        };
        // A re-store recounts the create from its touches; keep the aggregate
        // this device already derived so the recount can drop its outgoing
        // winner's reference before reclaiming it.
        if already_stored
            && let Some(raw) = self
                .rows
                .get(Table::Messages, &messages_key(operation_id))?
        {
            let previous = MessageRow::decode(&raw, row)?;
            message.tombstones = previous.tombstones;
            message.edit = previous.edit;
            message.received_at_ms = previous.received_at_ms;
            message.arrived_after_removal = previous.arrived_after_removal;
        }
        self.rows.put(
            Table::Messages,
            &messages_key(operation_id),
            message.encode(),
        );
        // Space flood #1: a create keeps its object, however many edits name
        // the same one.
        if !already_stored {
            self.hold_create_object(operation_id)?;
        }
        #[cfg(feature = "swarm-hooks")]
        if self.judging != Judging::Rebuild && row.listed() {
            crate::swarm_hooks::note_message_projected(
                self.history_required.contains(&operation_id),
            );
        }
        let topic = channel_topic(self.room_id, row.chain.lane.channel_id)?;
        // P2: a listed create at or below the newest the channel already shows is a late
        // arrival, not an append: an after-read cannot return it.
        let mut late = false;
        if row.listed() && self.judging != Judging::Rebuild {
            let floor = timeline_key(topic, 0, RoomOperationId::from_bytes(ZERO_ID));
            let ceiling = timeline_key(topic, u64::MAX, RoomOperationId::from_bytes(MAX_ID));
            late = self
                .rows
                .last(Table::Timeline, &floor, &ceiling)?
                .is_some_and(|(key, _)| {
                    timeline_position(&key)
                        .is_ok_and(|newest| newest >= (row.created_at_ms, operation_id))
                });
        }
        if row.listed() {
            self.rows.put(
                Table::Timeline,
                &timeline_key(topic, row.created_at_ms, operation_id),
                timeline_value(row),
            );
            self.write_author_row(topic, operation_id, row, true);
            self.counter_appended(row.chain.lane.channel_id, operation_id);
            if late {
                self.note_channel_changed(row.chain.lane.channel_id)?;
            }
        }
        if let Some(message_id) = row.message_id {
            self.rows.put(
                Table::MessageIds,
                &message_ids_key(topic, message_id, row.created_at_ms, operation_id),
                Vec::new(),
            );
        }
        let (start, end) = (
            touches_key(operation_id, 0, 0, RoomOperationId::from_bytes(ZERO_ID)),
            touches_key(
                operation_id,
                u8::MAX,
                u64::MAX,
                RoomOperationId::from_bytes(MAX_ID),
            ),
        );
        let touches = self.rows.range(Table::Touches, &start, &end, usize::MAX)?;
        let touched = !touches.is_empty();
        for (key, _) in touches {
            let (_, _, touch_id) = touch_of(&key)?;
            let touch = self.content(touch_id)?.ok_or_else(corrupt)?;
            let joined = self.join(touch_id, &touch, operation_id, row)?;
            let effect = self.touch_effect(&touch, joined, &message);
            self.rows.put(
                Table::Touches,
                &key,
                TouchRow { joined, effect }.encode(&touch),
            );
        }
        if touched {
            self.aggregate(operation_id, ContentKind::Edit)?;
            self.aggregate(operation_id, ContentKind::Tombstone)?;
            self.derive_message(operation_id, false)?;
        } else if derives(row.standing, 0) {
            // PERF1: a create nothing touches yet aggregates nothing and has
            // no reaction states yet, so its own revision is all it derives -- what
            // `derive_message` would find, without reading the touches of
            // each kind again.
            let visible = self.activity_visible(operation_id, row, 0)?;
            activity::record(
                &mut self.rows,
                self.room_id,
                row.chain.lane.channel_id,
                operation_id,
                row.created_at_ms,
                true,
                visible,
            )?;
            self.derive_create(operation_id)?;
        }
        self.note_late_arrival_if_needed(row, operation_id)
    }

    /// Design section 3.7 (M8): when `row` is listed and this device's
    /// local account already holds a read marker for its channel that
    /// `operation_id` sorts before, remembers it in `room_scoped_late_unread`
    /// -- at most [`MAX_LATE_UNREAD_PER_CHANNEL`] per channel, the oldest
    /// dropped -- so an unread badge counts it once even though the
    /// marker-bounded timeline scan never reaches it. A channel with no
    /// marker yet has nothing "late" to record: everything there already
    /// counts as unread from the scan alone, and an account not yet
    /// resolved locally (an import before this device has one) records
    /// nothing either.
    fn note_late_arrival_if_needed(
        &mut self,
        row: &ContentRow,
        operation_id: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        if self.judging == Judging::Rebuild {
            // Review round 1, M2: a rebuild replays every writer-lane operation the store
            // already durably holds, from scratch, so this is not a new arrival to notice --
            // it is history the rebuild is reproducing. `Rows::rebuilding`'s reads are
            // committed-blind for this table exactly like every other (`Rows::base_store`), so
            // this pass could never see, and so never dedup against, whatever late rows already
            // exist either: every listed create older than the marker would be re-recorded on
            // every single rebuild, up to the cap. Preserve existing late rows instead;
            // nothing in this replay re-populates or consumes them.
            return Ok(());
        }
        // Slice D: what a matched history page fills in is old history
        // reaching this device, never a late arrival to count as unread.
        if !row.listed() || self.history_required.contains(&operation_id) {
            return Ok(());
        }
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::LateUnread);
        let Ok(local_account_id) = self
            .app
            .scoped_room_runtime
            .local_account_id(self.app.store())
        else {
            return Ok(());
        };
        let channel_id = row.chain.lane.channel_id;
        // The lane's account is cryptographically admitted; a sibling device is still ourselves.
        if row.chain.lane.account_id == local_account_id {
            return Ok(());
        }
        let Some(marker) = self.read_marker(local_account_id, channel_id)? else {
            return Ok(());
        };
        if (row.created_at_ms, operation_id) >= (marker.created_at_ms, marker.operation_id) {
            return Ok(());
        }
        // A create from before this device's own history entitlement (a
        // `FROM_GRANT` anchor) never shows at all, so it is never late
        // either -- only what the local account's history actually shows
        // can inflate its badge.
        let state = self.state()?;
        if state
            .channel_history(local_account_id, channel_id)
            .is_some_and(|history| !history.shows(row.created_at_ms))
        {
            return Ok(());
        }
        let (start, end) = late_unread_range(local_account_id, self.room_id, channel_id);
        let existing = self
            .rows
            .range(Table::LateUnread, &start, &end, usize::MAX)?;
        // Never twice for the same create: a re-store this device's rebuild replays (design
        // section 3.3's index version stamp) must not inflate its badge.
        if existing
            .iter()
            .any(|(_, value)| value.as_slice() == operation_id.as_bytes())
        {
            return Ok(());
        }
        let next_rev = existing
            .last()
            .map(|(key, _)| late_unread_rev(key))
            .transpose()?
            .map_or(0, |rev| rev.saturating_add(1));
        self.rows.put(
            Table::LateUnread,
            &late_unread_key(local_account_id, self.room_id, channel_id, next_rev),
            operation_id.as_bytes().to_vec(),
        );
        if existing.len() + 1 > MAX_LATE_UNREAD_PER_CHANNEL
            && let Some((oldest_key, _)) = existing.first()
        {
            self.rows.delete(Table::LateUnread, oldest_key);
        }
        Ok(())
    }

    /// A stored edit's or tombstone's rows: its touch under the
    /// create it names, joined when that is stored, and its chain touch.
    fn store_touch(
        &mut self,
        operation_id: RoomOperationId,
        row: &ContentRow,
    ) -> Result<(), ScopedRoomError> {
        let target = row.target.ok_or_else(corrupt)?;
        let create = self
            .content(target)?
            .filter(|create| create.kind == ContentKind::Create);
        let (joined, effect, shown) = match create {
            Some(create) => {
                let joined = self.join(operation_id, row, target, &create)?;
                let message = self.message(target, &create)?;
                (
                    joined,
                    self.touch_effect(row, joined, &message),
                    derives(create.standing, message.tombstones),
                )
            }
            None => (Join::Unknown, false, false),
        };
        let key = touches_key(target, row.kind.code(), row.created_at_ms, operation_id);
        // An edit or tombstone stored again moves its message row only by what its own effect
        // changes (BE-09).
        let had_effect = if matches!(row.kind, ContentKind::Edit | ContentKind::Tombstone) {
            self.rows
                .get(Table::Touches, &key)?
                .map(|raw| TouchRow::decode(&raw))
                .transpose()?
                .is_some_and(|touch| touch.effect)
        } else {
            false
        };
        self.rows.put(
            Table::Touches,
            &key,
            TouchRow { joined, effect }.encode(row),
        );
        // Space flood #1: the rate rule reads an author's edits by time.
        if row.kind == ContentKind::Edit {
            self.write_author_edit_row(operation_id, row)?;
        }
        // R5-D-01: an edit's time row stands while its message shows
        // ([`IndexBatch::derive_message`] keeps it so after).
        if row.kind == ContentKind::Edit && shown {
            self.rows.put(
                Table::IndexMeta,
                &edit_time_key(
                    self.room_id,
                    row.chain.lane.channel_id,
                    row.created_at_ms,
                    operation_id,
                ),
                target.as_bytes().to_vec(),
            );
        }
        let mut value = target.as_bytes().to_vec();
        value.push(row.kind.code());
        self.rows.put(
            Table::ChainTouches,
            &chain_touches_key(
                row.chain.lane_scope,
                row.chain.lane.device_id,
                row.chain.lane.device_generation,
                row.seq,
                operation_id,
            ),
            value,
        );
        if effect != had_effect {
            self.aggregate_touch(target, row.kind, (row.created_at_ms, operation_id), effect)?;
        }
        // P2: an edit or delete below an after-cursor changes a row the reader already shows.
        self.note_channel_changed(row.chain.lane.channel_id)?;
        Ok(())
    }

    /// Whether the touch `touch_id`, stored as `touch`, and the create
    /// `create_id`, stored as `create`, belong together, as the fold checks
    /// them: an edit binds the create's exact identity and is its author's,
    /// and a tombstone binds it.
    fn join(
        &self,
        touch_id: RoomOperationId,
        touch: &ContentRow,
        create_id: RoomOperationId,
        create: &ContentRow,
    ) -> Result<Join, ScopedRoomError> {
        let touching = self
            .operation(touch.chain.lane_scope, touch_id)?
            .ok_or_else(corrupt)?;
        let original = self
            .operation(create.chain.lane_scope, create_id)?
            .ok_or_else(corrupt)?;
        let valid = match touch.kind {
            ContentKind::Edit => {
                validate_channel_message_edit_context(&touching, &original).is_ok()
                    && touch.chain.lane.account_id == create.chain.lane.account_id
            }
            ContentKind::Tombstone => {
                validate_channel_tombstone_context(&touching, &original).is_ok()
            }
            ContentKind::Opened
            | ContentKind::Create
            | ContentKind::Attachment
            | ContentKind::AppUpdate
            | ContentKind::KeysSealed
            | ContentKind::Unknown
            | ContentKind::Anchored => false,
        };
        Ok(if valid { Join::Valid } else { Join::Invalid })
    }

    /// Whether a touch stored as `touch` and `joined` so takes effect on
    /// `message` (design section 5.4): it has effect itself, it joined, and a
    /// tombstone of another author's message is its author's to make.
    fn touch_effect(&self, touch: &ContentRow, joined: Join, message: &MessageRow) -> bool {
        joined == Join::Valid
            && touch.standing == ContentStanding::Effective
            && (touch.kind != ContentKind::Tombstone
                || touch.chain.lane.account_id == message.author()
                || touch.moderates)
    }

    /// The message row of the create `create_id`, stored as `create`.
    fn message(
        &self,
        create_id: RoomOperationId,
        create: &ContentRow,
    ) -> Result<MessageRow, ScopedRoomError> {
        self.require_permission_fresh(create.chain.lane.channel_id)?;
        let raw = self
            .rows
            .get(Table::Messages, &messages_key(create_id))?
            .ok_or_else(corrupt)?;
        MessageRow::decode(&raw, create)
    }

    /// Recounts what the touches of `kind` of `target` add to its message
    /// row from every one of them: the tombstones with effect, or the
    /// greatest edit with effect. Reactions add nothing to it. Only a create
    /// stored after touches naming it recounts so, once; a touch stored or
    /// re-judged later moves the row by itself ([`Self::aggregate_touch`]).
    fn aggregate(
        &mut self,
        target: RoomOperationId,
        kind: ContentKind,
    ) -> Result<(), ScopedRoomError> {
        if !matches!(kind, ContentKind::Edit | ContentKind::Tombstone) {
            return Ok(());
        }
        if self.permission_reconciling {
            self.queue_aggregate(target, kind == ContentKind::Tombstone);
            return Ok(());
        }
        let Some(create) = self
            .content(target)?
            .filter(|create| create.kind == ContentKind::Create)
        else {
            return Ok(());
        };
        let mut message = self.message(target, &create)?;
        let (start, end) = (
            touches_key(target, kind.code(), 0, RoomOperationId::from_bytes(ZERO_ID)),
            touches_key(
                target,
                kind.code(),
                u64::MAX,
                RoomOperationId::from_bytes(MAX_ID),
            ),
        );
        let mut effective = Vec::new();
        for (key, value) in self.rows.range(Table::Touches, &start, &end, usize::MAX)? {
            if TouchRow::decode(&value)?.effect {
                let (_, created_at_ms, touch_id) = touch_of(&key)?;
                effective.push((created_at_ms, touch_id));
            }
        }
        let before = message;
        let mut superseded = Vec::new();
        if kind == ContentKind::Tombstone {
            message.tombstones = u32::try_from(effective.len()).unwrap_or(u32::MAX);
        } else {
            // Touch keys ascend by `(created_at, op)`: the last one wins.
            message.edit = effective.last().copied();
            superseded.extend(effective.iter().rev().skip(1).map(|(_, edit)| *edit));
        }
        self.write_aggregate(
            target,
            &create,
            before,
            message,
            kind == ContentKind::Tombstone,
        )?;
        // Space flood #1: every edit below the winner keeps no object. Reclaim
        // after the row moves, so an outgoing winner's reference has dropped.
        for edit in superseded {
            self.reclaim_object(edit, flood::Reclaim::Superseded)?;
        }
        Ok(())
    }

    /// What one touch of `kind` of `target`, at `touch` (its `(created_at, op)`), starting
    /// (`effective`) or ceasing to take effect changes in the message row, read from that row
    /// alone (BE-09), so a message's N edits cost O(N) rows in all: a tombstone moves the count
    /// by one, an edit above the winner wins, and when the winner itself ceases the greatest edit
    /// with effect below it wins, found walking down at most [`EDIT_WINNER_WALK_ROWS`] touch rows.
    /// Past that walk, for a count that would fall below zero, and while a recount of the row is
    /// queued, the row is recounted instead ([`Self::queue_aggregate`]).
    fn aggregate_touch(
        &mut self,
        target: RoomOperationId,
        kind: ContentKind,
        touch: (u64, RoomOperationId),
        effective: bool,
    ) -> Result<(), ScopedRoomError> {
        if !matches!(kind, ContentKind::Edit | ContentKind::Tombstone) {
            return Ok(());
        }
        let tombstone = kind == ContentKind::Tombstone;
        if self.permission_reconciling
            || self
                .rows
                .get(Table::Fallout, &self.aggregate_task_key(target, tombstone))?
                .is_some()
        {
            self.queue_aggregate(target, tombstone);
            return Ok(());
        }
        let Some(create) = self
            .content(target)?
            .filter(|create| create.kind == ContentKind::Create)
        else {
            return Ok(());
        };
        let mut message = self.message(target, &create)?;
        let before = message;
        if tombstone {
            let count = if effective {
                Some(message.tombstones.saturating_add(1))
            } else {
                message.tombstones.checked_sub(1)
            };
            let Some(count) = count else {
                self.queue_recount(target, true);
                return Ok(());
            };
            message.tombstones = count;
        } else if effective {
            if message.edit.is_none_or(|winner| touch > winner) {
                message.edit = Some(touch);
            }
        } else if message.edit == Some(touch) {
            let Some(previous) = self.previous_effective_edit(target, touch)? else {
                self.queue_recount(target, false);
                return Ok(());
            };
            message.edit = previous;
        }
        // Space flood #1: an edit that is not the current revision keeps no
        // object. Reclaim after the message row moves: the outgoing winner is
        // still counted as live until `settle_winner` drops it.
        let superseded = !tombstone && message.edit != Some(touch);
        self.write_aggregate(target, &create, before, message, tombstone)?;
        if superseded {
            self.reclaim_object(touch.1, flood::Reclaim::Superseded)?;
        }
        Ok(())
    }

    /// The greatest edit of `target` with effect below `below`, walking down at most
    /// [`EDIT_WINNER_WALK_ROWS`] touch rows: `Some(None)` when it has none, `None` when the walk
    /// ends first.
    #[allow(clippy::type_complexity)]
    fn previous_effective_edit(
        &self,
        target: RoomOperationId,
        below: (u64, RoomOperationId),
    ) -> Result<Option<Option<(u64, RoomOperationId)>>, ScopedRoomError> {
        let kind = ContentKind::Edit.code();
        let start = touches_key(target, kind, 0, RoomOperationId::from_bytes(ZERO_ID));
        let mut ceiling = touches_key(target, kind, below.0, below.1).to_vec();
        for _ in 0..EDIT_WINNER_WALK_ROWS {
            if ceiling.as_slice() <= start.as_slice() {
                return Ok(Some(None));
            }
            let Some((key, value)) = self.rows.last(Table::Touches, &start, &before(&ceiling))?
            else {
                return Ok(Some(None));
            };
            if TouchRow::decode(&value)?.effect {
                let (_, created_at_ms, edit) = touch_of(&key)?;
                return Ok(Some(Some((created_at_ms, edit))));
            }
            ceiling = key;
        }
        Ok(None)
    }

    /// The fallout key of the queued recount of `target`'s tombstones or winning edit: one per
    /// row and kind, so queuing it again starts it over.
    fn aggregate_task_key(&self, target: RoomOperationId, tombstone: bool) -> Vec<u8> {
        fallout_key(
            self.room_id,
            RoomScopeId::from_bytes(*target.as_bytes()),
            u64::MAX - if tombstone { 2 } else { 1 },
        )
        .to_vec()
    }

    /// [`Self::queue_aggregate`] where an incremental move cannot say the row's next value.
    fn queue_recount(&mut self, target: RoomOperationId, tombstone: bool) {
        #[cfg(test)]
        self.app
            .scoped_room_runtime
            .index_knobs()
            .recounts
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.queue_aggregate(target, tombstone);
    }

    /// Queues a recount of `target`'s tombstones or winning edit from every touch stored so far,
    /// which the fallout drain runs a few rows per transaction ([`Self::run_aggregate_task`]).
    /// One already queued starts over, so it also counts what was stored since it started.
    fn queue_aggregate(&mut self, target: RoomOperationId, tombstone: bool) {
        let key = self.aggregate_task_key(target, tombstone);
        self.rows.put(
            Table::Fallout,
            &key,
            FalloutTask::Aggregate {
                target,
                tombstone,
                count: 0,
                latest: None,
                cursor: None,
            }
            .encode(),
        );
    }

    /// Writes `message`, the message row of the create `target` stored as `create`, when it
    /// moved from `before`, and what follows from it: a tombstone count derives the message
    /// again; another winning edit drops the references the one before derived until the new
    /// winner's are derived.
    fn write_aggregate(
        &mut self,
        target: RoomOperationId,
        create: &ContentRow,
        before: MessageRow,
        message: MessageRow,
        tombstone: bool,
    ) -> Result<(), ScopedRoomError> {
        if message == before {
            return Ok(());
        }
        // Space flood #1: only the current revision's object is kept.
        if !tombstone {
            self.settle_winner(before.edit, message.edit)?;
        }
        self.rows
            .put(Table::Messages, &messages_key(target), message.encode());
        // P2: the message's view changed in place, below any cursor above it.
        self.note_channel_changed(create.chain.lane.channel_id)?;
        let derived_before = derives(create.standing, before.tombstones);
        if tombstone {
            return self.derive_message(target, derived_before);
        }
        if derived_before {
            let topic = channel_topic(self.room_id, create.chain.lane.channel_id)?;
            derived::forget_references(&mut self.rows, topic, target, create.created_at_ms)?;
            self.derive(message.edit.map_or(target, |(_, edit)| edit))?;
        }
        Ok(())
    }

    fn defer_derived(
        &mut self,
        task: derived::PermissionDerivedTask,
    ) -> Result<(), ScopedRoomError> {
        let mut hasher = blake3::Hasher::new_derive_key("iroh-hub permission derived job v1");
        hasher.update(task.target.as_bytes());
        hasher.update(&[task.phase]);
        let topic = RoomScopeId::from_bytes(*hasher.finalize().as_bytes());
        self.rows.put(
            Table::Fallout,
            &fallout_key(self.room_id, topic, u64::MAX - 3),
            FalloutTask::Derived(task).encode(),
        );
        Ok(())
    }
    fn run_derived_task(
        &mut self,
        key: &[u8],
        mut task: derived::PermissionDerivedTask,
    ) -> Result<bool, ScopedRoomError> {
        let Some(create) = self
            .content(task.target)?
            .filter(|row| row.kind == ContentKind::Create)
        else {
            self.rows.delete(Table::Fallout, key);
            return Ok(true);
        };
        let topic = channel_topic(self.room_id, create.chain.lane.channel_id)?;
        let message = self.message(task.target, &create)?;
        if derives(create.standing, message.tombstones) {
            if task.phase != 6 {
                super::reaction_states::unhide_target(&mut self.rows, topic, task.target)?;
                super::poll_states::unhide_target(&mut self.rows, topic, task.target);
                task.phase = 6;
                task.cursor = None;
                self.derive(message.edit.map_or(task.target, |(_, edit)| edit))?;
            }
            // #51: each reaction state of the message is judged again.
            let values = derived::requeue_states(
                &mut self.rows,
                self.room_id,
                topic,
                task.target,
                task.cursor.as_deref(),
                PERMISSION_PAIR_CHUNK,
            )?;
            task.cursor = values.clone();
            if values.is_none() {
                self.rows.delete(Table::Fallout, key);
                return Ok(true);
            }
            self.rows
                .put(Table::Fallout, key, FalloutTask::Derived(task).encode());
            return Ok(false);
        }
        let done = derived::run_permission_derived(&mut self.rows, topic, &mut task)?;
        if done {
            derived::forget_references(&mut self.rows, topic, task.target, create.created_at_ms)?;
            self.rows.delete(Table::Fallout, key);
            return Ok(true);
        }
        self.rows
            .put(Table::Fallout, key, FalloutTask::Derived(task).encode());
        Ok(false)
    }

    fn run_aggregate_task(
        &mut self,
        key: &[u8],
        target: RoomOperationId,
        tombstone: bool,
        mut count: u32,
        mut latest: Option<(u64, RoomOperationId)>,
        cursor: Option<Vec<u8>>,
    ) -> Result<bool, ScopedRoomError> {
        let kind = if tombstone {
            ContentKind::Tombstone
        } else {
            ContentKind::Edit
        };
        let start =
            touches_key(target, kind.code(), 0, RoomOperationId::from_bytes(ZERO_ID)).to_vec();
        let end = touches_key(
            target,
            kind.code(),
            u64::MAX,
            RoomOperationId::from_bytes(MAX_ID),
        );
        let from = cursor.as_deref().map_or(start, after);
        let rows = self
            .rows
            .range(Table::Touches, &from, &end, PERMISSION_PAIR_CHUNK)?;
        let mut done = cursor;
        for (row_key, value) in &rows {
            if TouchRow::decode(value)?.effect {
                let (_, time, id) = touch_of(row_key)?;
                count = count.saturating_add(1);
                latest = Some((time, id));
            }
            done = Some(row_key.clone());
        }
        if !rows.is_empty() {
            self.rows.put(
                Table::Fallout,
                key,
                FalloutTask::Aggregate {
                    target,
                    tombstone,
                    count,
                    latest,
                    cursor: done,
                }
                .encode(),
            );
            return Ok(false);
        }
        let Some(create) = self
            .content(target)?
            .filter(|row| row.kind == ContentKind::Create)
        else {
            self.rows.delete(Table::Fallout, key);
            return Ok(true);
        };
        let mut message = self.message(target, &create)?;
        let before = message;
        if tombstone {
            message.tombstones = count;
        } else {
            message.edit = latest;
        }
        self.write_aggregate(target, &create, before, message, tombstone)?;
        if !tombstone && let Some(latest) = latest {
            // The inline aggregate reclaims the losing edits after the row
            // moves; the queued runner finishes that here, a chunk at a time.
            self.rows.put(
                Table::Fallout,
                key,
                FalloutTask::AggregateReclaim {
                    target,
                    latest,
                    cursor: None,
                }
                .encode(),
            );
            return Ok(false);
        }
        self.rows.delete(Table::Fallout, key);
        Ok(true)
    }

    /// Reclaims the effective edits below `latest` that [`Self::Aggregate`]
    /// left, one touch chunk per call.
    fn run_aggregate_reclaim_task(
        &mut self,
        key: &[u8],
        target: RoomOperationId,
        latest: (u64, RoomOperationId),
        cursor: Option<Vec<u8>>,
    ) -> Result<bool, ScopedRoomError> {
        let start = touches_key(
            target,
            ContentKind::Edit.code(),
            0,
            RoomOperationId::from_bytes(ZERO_ID),
        )
        .to_vec();
        let end = touches_key(
            target,
            ContentKind::Edit.code(),
            u64::MAX,
            RoomOperationId::from_bytes(MAX_ID),
        );
        let from = cursor.as_deref().map_or(start, after);
        let rows = self
            .rows
            .range(Table::Touches, &from, &end, PERMISSION_PAIR_CHUNK)?;
        let mut done = cursor;
        for (row_key, value) in &rows {
            if TouchRow::decode(value)?.effect {
                let (_, _, edit) = touch_of(row_key)?;
                if edit != latest.1 {
                    self.reclaim_object(edit, flood::Reclaim::Superseded)?;
                }
            }
            done = Some(row_key.clone());
        }
        if rows.is_empty() {
            self.rows.delete(Table::Fallout, key);
            return Ok(true);
        }
        self.rows.put(
            Table::Fallout,
            key,
            FalloutTask::AggregateReclaim {
                target,
                latest,
                cursor: done,
            }
            .encode(),
        );
        Ok(false)
    }

    /// OR-3: writes `operation_id`'s due row while `row`, its content row,
    /// is held back as not due (`held`), and drops it once it is not, so
    /// [`release_due_held`] finds what came due by time alone.
    fn keep_due_row(&mut self, operation_id: RoomOperationId, row: &ContentRow, held: bool) {
        let key = not_due_key(self.room_id, row.created_at_ms, operation_id);
        if held {
            self.rows.put(Table::IndexMeta, &key, Vec::new());
            self.app
                .scoped_room_runtime
                .note_content_due(self.room_id, row.created_at_ms);
        } else {
            self.rows.delete(Table::IndexMeta, &key);
        }
    }

    /// Re-judges one stored operation against the current chain states and
    /// governance (design section 5.2 `recompute_op`), rewriting its rows where its
    /// standing moved.
    fn recompute(&mut self, operation_id: RoomOperationId) -> Result<(), ScopedRoomError> {
        let Some(mut row) = self.content(operation_id)? else {
            return Ok(());
        };
        self.track_own_read(operation_id, &row);
        let state = self.state()?;
        let chain_state = self.chain_state(row.chain, &state)?;
        let standing = self.standing(
            &state,
            row.chain,
            &chain_state,
            row.seq,
            operation_id,
            row.kind,
            row.epoch,
            row.created_at_ms,
            None,
        )?;
        let moderates = row.kind == ContentKind::Tombstone
            && chain_state.profile.at(row.seq).reach[ContentNeed::ModDelete.index()]
                == LaneVerdict::Admit;
        let mut judged_anchor = row;
        judged_anchor.standing = standing;
        let anchor_changed = self.reconcile_anchor(operation_id, &judged_anchor)?;
        if anchor_changed {
            self.recompute_chain(row.chain, &chain_state, chain_state.clone(), &state)?;
            self.enqueue_chain(&row.chain, row.seq, u64::MAX, ALL_NEEDS)?;
        }
        if standing == row.standing && moderates == row.moderates {
            // A pre-v11 rebuild must backfill unchanged creates too. Ordinary rejudgment
            // keeps an existing activity row; only a missing live projection is written.
            if row.kind == ContentKind::Create
                && activity::missing(
                    &self.rows,
                    self.room_id,
                    row.chain.lane.channel_id,
                    operation_id,
                    row.created_at_ms,
                )?
            {
                let message = self.message(operation_id, &row)?;
                if derives(row.standing, message.tombstones) {
                    let visible = self.activity_visible(operation_id, &row, message.tombstones)?;
                    activity::record(
                        &mut self.rows,
                        self.room_id,
                        row.chain.lane.channel_id,
                        operation_id,
                        row.created_at_ms,
                        true,
                        visible,
                    )?;
                }
            }

            return Ok(());
        }
        let was_listed = row.listed();
        let was_effective = row.standing == ContentStanding::Effective;
        let was_not_due = row.standing == ContentStanding::NotDue;
        row.standing = standing;
        row.moderates = moderates;
        self.rows
            .put(Table::Content, &content_key(operation_id), row.encode());
        if was_not_due != (standing == ContentStanding::NotDue) {
            self.keep_due_row(operation_id, &row, !was_not_due);
            // Its object was not kept while it was dated ahead: now it is wanted.
            if was_not_due {
                self.want_object(row.chain.lane_scope, operation_id)?;
            }
        }
        match row.kind {
            ContentKind::Create => {
                self.counter_stale(row.chain.lane.channel_id)?;
                let mut message = self.message(operation_id, &row)?;
                let derived_before = derives(message.standing, message.tombstones);
                message.standing = standing;
                self.rows.put(
                    Table::Messages,
                    &messages_key(operation_id),
                    message.encode(),
                );
                let topic = channel_topic(self.room_id, row.chain.lane.channel_id)?;
                let key = timeline_key(topic, row.created_at_ms, operation_id);
                match (was_listed, row.listed()) {
                    (false, true) => {
                        self.rows.put(Table::Timeline, &key, timeline_value(&row));
                        self.write_author_row(topic, operation_id, &row, true);
                    }
                    (true, false) => {
                        self.rows.delete(Table::Timeline, &key);
                        self.write_author_row(topic, operation_id, &row, false);
                    }
                    _ => {}
                }
                self.derive_message(operation_id, derived_before)?;
            }
            ContentKind::Edit | ContentKind::Tombstone => {
                self.recompute_touch(operation_id, &row)?;
            }
            // Its grants count, or stop counting, with its effect.
            ContentKind::KeysSealed => {
                if was_effective != (standing == ContentStanding::Effective) {
                    let operation = self
                        .operation(row.chain.lane_scope, operation_id)?
                        .ok_or_else(corrupt)?;
                    self.write_seal(&operation, &row)?;
                }
            }
            // One that gains effect waits again for its app, which may have judged it
            // without effect and let it go.
            ContentKind::AppUpdate => {
                tracing::debug!(
                    target: super::diag::APPS,
                    op = %crate::latency_trace::Short(operation_id.as_bytes()),
                    was_effective,
                    standing = ?standing,
                    requeue = !was_effective && standing == ContentStanding::Effective,
                    "app queue: standing moved"
                );
                if !was_effective && standing == ContentStanding::Effective {
                    let operation = self
                        .operation(row.chain.lane_scope, operation_id)?
                        .ok_or_else(corrupt)?;
                    self.store_app_update(&operation, &row)?;
                }
            }
            ContentKind::Opened
            | ContentKind::Attachment
            | ContentKind::Unknown
            | ContentKind::Anchored => {}
        }
        Ok(())
    }

    /// Queues `operation`, a mini app update stored as `row`, under the
    /// create its publication names, for that app's next sync
    /// ([`queued_app_updates`]). Written whatever the row's standing; the
    /// sync judges the row.
    fn store_app_update(
        &mut self,
        operation: &SignedRoomScopedOperation,
        row: &ContentRow,
    ) -> Result<(), ScopedRoomError> {
        let instance_create = decode_scoped_channel_publication(operation)
            .ok()
            .and_then(|publication| publication.original_create_operation_id)
            .ok_or_else(corrupt)?;
        // HUNT-apps-8: an update naming a deleted app message is never queued, as nothing
        // reads that queue again (the sync that sees the delete drops what waited before it).
        if let Some(create) = self.content(instance_create)?
            && create.kind == ContentKind::Create
            && let Some(raw) = self
                .rows
                .get(Table::Messages, &messages_key(instance_create))?
            && MessageRow::decode(&raw, &create)?.tombstones > 0
        {
            app_queue_note(instance_create, operation, row, "skip_instance_deleted");
            return Ok(());
        }
        // Contract 4.5: past its author's pace an update has no effect on any reader.
        if self.app_paced(row)? {
            app_queue_note(instance_create, operation, row, "skip_paced");
            return Ok(());
        }
        app_queue_note(instance_create, operation, row, "queued");
        let key = app_update_queue_key(
            instance_create,
            row.created_at_ms,
            operation.unsigned.operation_id,
        );
        self.rows.put(Table::AppUpdateQueue, &key, Vec::new());
        self.rows.put(Table::AppUpdateLog, &key, Vec::new());
        Ok(())
    }

    /// Contract 4.5: whether the app update stored as `row` is past its author's pace. Judged
    /// once per lane position, in lane order (a lane arrives in order and never changes), from
    /// the signed times of the same lane's earlier effective updates: at most a burst of point
    /// reads, the same verdict on every device in any arrival order. A judged update is judged
    /// the same again. No author is exempt.
    fn app_paced(&mut self, row: &ContentRow) -> Result<bool, ScopedRoomError> {
        let pace = hub_core::webxdc_records::APP_UPDATE_PACE;
        // An inactive mirror read writes no queue to judge for.
        if self.rows.mirror.is_some() {
            return Ok(false);
        }
        let chain = row.chain.key();
        let effective = app_pace_key(&chain, false, row.seq);
        let paced = app_pace_key(&chain, true, row.seq);
        if self.rows.get(Table::AppPace, &effective)?.is_some() {
            return Ok(false);
        }
        if self.rows.get(Table::AppPace, &paced)?.is_some() {
            return Ok(true);
        }
        let start = app_pace_key(&chain, false, 0);
        let mut ceiling = before(&effective);
        let mut previous = Vec::with_capacity(pace.burst);
        while previous.len() < pace.burst && ceiling.as_slice() >= start.as_slice() {
            let Some((key, value)) = self.rows.last(Table::AppPace, &start, &ceiling)? else {
                break;
            };
            let mut input = RowReader(&value);
            previous.push(input.u64()?);
            input.finish()?;
            ceiling = before(&key);
        }
        let verdict = pace.paced(row.created_at_ms, &previous);
        if verdict {
            self.rows.put(Table::AppPace, &paced, Vec::new());
        } else {
            self.rows.put(
                Table::AppPace,
                &effective,
                row.created_at_ms.to_be_bytes().to_vec(),
            );
        }
        Ok(verdict)
    }

    /// Writes the rows of `operation`, a `KEYS_SEALED` stored as `row`
    /// (see the module doc's "Sealed keys"): one holder row naming every key
    /// it carries ([`SealHolders`]), and for each key to a device of this
    /// device's own account its key-grant and seal-recipient rows, recording
    /// whether the seal has effect, and a history row for a grant that
    /// carries its epoch's history key (P-SPACE-SCALE R-SPACE-1 C). Keys to
    /// other accounts' devices get no row of their own (kick cost 1b): who
    /// holds them is the holder row's. A seal with effect releases its epoch
    /// for this device's decrypt worker, which tries the grants sealed to it
    /// once more.
    fn write_seal(
        &mut self,
        operation: &SignedRoomScopedOperation,
        row: &ContentRow,
    ) -> Result<(), ScopedRoomError> {
        let (epoch_id, grants) = sealed_grants(operation)?;
        // P-SPACE-SCALE SS5: whatever was found complete in the room is checked again.
        self.app.scoped_room_runtime.note_seal_written(self.room_id);
        let operation_id = operation.unsigned.operation_id;
        let effective = row.standing == ContentStanding::Effective;
        let own = self
            .app
            .scoped_room_runtime
            .local_account_id(self.app.store())?;
        let holders = SealHolders {
            lane_scope: row.chain.lane_scope,
            grantor: keys_sealed_grantor(operation).account_id,
            effective,
            grants: grants
                .iter()
                .map(|grant| {
                    (
                        grant.recipient,
                        grant.target_account_id,
                        grant.target_device_id,
                        grant.target_device_generation,
                    )
                })
                .collect(),
        };
        self.rows.put(
            Table::SealHolders,
            &seal_holders_key(epoch_id, operation_id),
            holders.encode(),
        );
        for (index, grant) in grants.iter().enumerate() {
            let index = u16::try_from(index).map_err(|_| corrupt())?;
            if grant.target_account_id != own {
                continue;
            }
            let value = KeyGrantValue {
                lane_scope: row.chain.lane_scope,
                recipient: grant.recipient,
                target_account_id: grant.target_account_id,
                target_device_generation: grant.target_device_generation,
                seal_effective: effective,
            };
            let key = key_grants_key(epoch_id, grant.target_device_id, operation_id, index);
            self.rows.put(Table::KeyGrants, &key, value.encode());
            if grant.history {
                self.rows.put(Table::KeyHistoryGrants, &key, Vec::new());
            }
            self.rows.put(
                Table::SealRecipients,
                &seal_recipients_key(grant.recipient, operation_id),
                Vec::new(),
            );
        }
        if effective {
            self.release_epoch(epoch_id)?;
        }
        Ok(())
    }

    fn release_epoch(&mut self, epoch: ChannelKeyEpochId) -> Result<(), ScopedRoomError> {
        // S9: a key that arrives makes the content waiting for it readable, which changes what a
        // reader's page shows below its after-cursor. Only a release that found something waiting
        // changes a channel.
        let mut changed = BTreeSet::new();
        if derived::release(&mut self.rows, self.room_id, epoch)? {
            let state = self.state()?;
            changed.extend(
                state
                    .channels()
                    .filter(|(channel, _)| {
                        state
                            .channel_key_epochs(*channel)
                            .any(|candidate| candidate.epoch_id == epoch)
                    })
                    .map(|(channel, _)| channel),
            );
        }
        let state = self.state()?;
        if state.is_space_line_epoch(epoch) {
            for (channel, _) in state.channels() {
                for bound in state
                    .channel_key_epochs(channel)
                    .filter(|e| e.audience.is_some_and(|b| b.epoch == epoch))
                {
                    if derived::release(&mut self.rows, self.room_id, bound.epoch_id)? {
                        changed.insert(channel);
                    }
                }
            }
        }
        for channel in changed {
            self.note_channel_changed(channel)?;
        }
        Ok(())
    }

    /// Releases, for this device's decrypt worker, the epoch of every seal
    /// with effect naming one of `operations`, governance this batch stores,
    /// as the incarnation its grant goes to: such a grant counts from the
    /// moment its incarnation has effect (ADR 0055 plan slice S46a). One
    /// range read of seal-recipient rows per acceptance or genesis, the
    /// records that found an incarnation. A seal's row is read as stored,
    /// whether or not permission work of its channel waits: the worker judges
    /// what a release gives it afresh, and a seal that work finds with effect
    /// releases its epoch then ([`Self::recompute`]).
    fn release_named_seals(
        &mut self,
        operations: &[SignedRoomScopedOperation],
    ) -> Result<(), ScopedRoomError> {
        for operation in operations {
            let founding = matches!(
                decode_room_scoped_control_action(operation),
                Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(_)
                    | DecodedRoomScopedControlAction::SpaceCreated(_))
            );
            if !founding {
                continue;
            }
            let incarnation = operation.unsigned.operation_id;
            let (start, end) = (
                seal_recipients_key(incarnation, RoomOperationId::from_bytes(ZERO_ID)),
                seal_recipients_key(incarnation, RoomOperationId::from_bytes(MAX_ID)),
            );
            for (key, _) in self
                .rows
                .range(Table::SealRecipients, &start, &end, usize::MAX)?
            {
                let seal = RoomOperationId::from_bytes(
                    key.get(32..64)
                        .and_then(|bytes| bytes.try_into().ok())
                        .ok_or_else(corrupt)?,
                );
                if let Some(row) = self.stored_content(seal)?
                    && row.standing == ContentStanding::Effective
                    && let Some(epoch) = row.epoch
                {
                    self.release_epoch(epoch)?;
                }
            }
        }
        Ok(())
    }

    /// Re-judges whether one touch, `row` now, takes effect on its message
    /// (design section 5.4 `recompute_touch`).
    fn recompute_touch(
        &mut self,
        operation_id: RoomOperationId,
        row: &ContentRow,
    ) -> Result<(), ScopedRoomError> {
        let target = row.target.ok_or_else(corrupt)?;
        let key = touches_key(target, row.kind.code(), row.created_at_ms, operation_id);
        let raw = self.rows.get(Table::Touches, &key)?.ok_or_else(corrupt)?;
        let touch = TouchRow::decode(&raw)?;
        let Some(create) = self
            .content(target)?
            .filter(|create| create.kind == ContentKind::Create)
        else {
            return Ok(());
        };
        let message = self.message(target, &create)?;
        let effect = self.touch_effect(row, touch.joined, &message);
        if effect == touch.effect {
            return Ok(());
        }
        self.rows.put(
            Table::Touches,
            &key,
            TouchRow {
                joined: touch.joined,
                effect,
            }
            .encode(row),
        );
        self.aggregate_touch(target, row.kind, (row.created_at_ms, operation_id), effect)
    }

    /// Queues one fallout task of `topic` (design section 5.8), numbered after
    /// the room's last.
    fn enqueue(&mut self, topic: RoomScopeId, task: &FalloutTask) -> Result<(), ScopedRoomError> {
        let meta_key = index_meta_key(self.room_id);
        // [`Self::enqueue`] runs from within ordinary admission, never from
        // a rebuild's own read-nothing batch, so an already-`Ready` row's
        // version is left exactly as it was (design section 3.3, ADR 0055
        // plan slice S46e). A row this exact format cannot read back
        // defaults to [`IndexMeta::stale`], never [`IndexMeta::ready`]
        // (review round 1, M2): claiming `Ready` for a room `enqueue`
        // cannot itself audit would let ordinary admission alone carry it
        // past [`ensure_index_ready`] forever. An absent row is a room
        // indexed from its first admission, and stays ready.
        let meta = match self.rows.get(Table::IndexMeta, &meta_key)? {
            Some(raw) => IndexMeta::decode(&raw).unwrap_or(IndexMeta::stale(0)),
            // Missing derived metadata is not evidence of an empty signed source.
            None if empty_index_source(self.app.store(), self.room_id)? => IndexMeta::ready(0),
            None => IndexMeta::stale(0),
        };
        let seqno = meta.fallout_seqno;
        self.rows.put(
            Table::IndexMeta,
            &meta_key,
            IndexMeta {
                fallout_seqno: seqno.saturating_add(1),
                ..meta
            }
            .encode(),
        );
        self.rows.put(
            Table::Fallout,
            &fallout_key(self.room_id, topic, seqno),
            task.encode(),
        );
        Ok(())
    }

    fn enqueue_chain(
        &mut self,
        chain: &IndexChain,
        lo: u64,
        hi: u64,
        needs: u8,
    ) -> Result<(), ScopedRoomError> {
        let topic = channel_topic(self.room_id, chain.lane.channel_id)?;
        let task = FalloutTask::Chain {
            chain: chain.key(),
            lo,
            hi,
            needs,
            cursor: None,
        };
        self.enqueue(topic, &task)
    }

    /// Plans index work against governance the batch already admitted. Individual
    /// gains visit only their subjects' lanes; broad changes retain a bounded,
    /// restartable reconciliation job. Content-neutral records plan nothing.
    pub(super) fn plan_governance(
        &mut self,
        changed_epochs: &BTreeSet<(RoomChannelId, ChannelKeyEpochId)>,
        operations: &[SignedRoomScopedOperation],
        changed: &BTreeSet<RoomOperationId>,
    ) -> Result<(), ScopedRoomError> {
        if operations.is_empty() && changed.is_empty() {
            return Ok(());
        }
        if self.rows.get(Table::IndexMeta, &index_meta_key(self.room_id))?.is_none()
            && operations.iter().any(|operation| matches!(decode_room_scoped_control_action(operation),
                Ok(DecodedRoomScopedControlAction::SpaceCreated(action)) if action.kind == hub_core::room_scoped_control::RoomSpaceCreatedKind::GENESIS))
            && empty_index_source(self.app.store(), self.room_id)? {
            self.rows.put(Table::IndexMeta, &index_meta_key(self.room_id), IndexMeta::ready(0).encode());
        }
        // Root seals can precede their Space announcement. Rejudge them through the
        // existing bounded epoch fallout queue when that dependency arrives.
        let state = self.state()?;
        let stored: BTreeSet<_> = operations
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        if !changed.is_subset(&stored) {
            let mut scopes = operations
                .iter()
                .filter(|operation| !content_neutral(operation))
                .map(|operation| operation.unsigned.id_body.scope.channel_id);
            let first = scopes.next().flatten();
            let scope = first.filter(|channel| scopes.all(|scope| scope == Some(*channel)));
            self.defer_permission_scope(scope, false)?;
            self.recount_permission_scope(scope, None)?;
        }
        for (line, epoch) in changed_epochs {
            if *line == state.space_line() {
                for (channel, _) in state.channels() {
                    self.enqueue(
                        channel_topic(self.room_id, channel)?,
                        &FalloutTask::Epoch {
                            epoch: *epoch,
                            cursor: None,
                        },
                    )?;
                }
            }
        }
        self.release_named_seals(operations)?;
        // S9: a pin, unpin or approval changes what a page a reader already holds shows, which
        // an append-only after-read can never return. Both this device's own operations and a
        // peer's admitted ones pass through here.
        for operation in operations {
            if matches!(
                decode_room_scoped_control_action(operation),
                Ok(DecodedRoomScopedControlAction::MessagePinned(_)
                    | DecodedRoomScopedControlAction::MessageUnpinned(_)
                    | DecodedRoomScopedControlAction::MessageApproved(_)
                    | DecodedRoomScopedControlAction::ThreadCreated(_)
                    | DecodedRoomScopedControlAction::ThreadUpdated(_))
            ) && let Some(channel_id) = operation.unsigned.id_body.scope.channel_id
            {
                self.note_channel_changed(channel_id)?;
            }
        }
        // Retained states can count again without a new reaction arriving.
        for operation in operations {
            let reactor = match decode_room_scoped_control_action(operation) {
                Ok(DecodedRoomScopedControlAction::RoleAssigned(action)) => {
                    Some(action.subject_account_id)
                }
                Ok(DecodedRoomScopedControlAction::AdminAppointed(action)) => {
                    Some(action.subject_account_id)
                }
                Ok(DecodedRoomScopedControlAction::ChannelAccessGranted(action)) => {
                    match action.grantee {
                        hub_core::room_scoped_control::RoomChannelAccessGrantee::Member {
                            account_id,
                            ..
                        } => Some(account_id),
                        _ => None,
                    }
                }
                Ok(
                    DecodedRoomScopedControlAction::RoleUpdated(_)
                    | DecodedRoomScopedControlAction::OwnershipAccepted(_),
                ) => None,
                _ => continue,
            };
            self.recount_permission_scope(operation.unsigned.id_body.scope.channel_id, reactor)?;
        }

        // Losses are retained once in governance. Keep their reconciliation
        // by reference, not one row per room member.
        let deferred: BTreeSet<_> = operations
            .iter()
            .filter(|operation| {
                (permission_control(operation)
                    || (is_loss(operation) && !is_kick_or_ban(operation)))
                    && single_subject_loss(&state, operation).is_none()
            })
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        for operation in operations
            .iter()
            .filter(|operation| deferred.contains(&operation.unsigned.operation_id))
        {
            self.defer_permissions(operation)?;
            self.recount_permission_scope(operation.unsigned.id_body.scope.channel_id, None)?;
        }
        // A loss of one account takes the same subject path as a kick: its
        // receipt and its reaction recount, never the Space-wide marker.
        for operation in operations {
            let operation_id = operation.unsigned.operation_id;
            let would_defer = is_loss(operation) && !is_kick_or_ban(operation);
            if would_defer
                && !deferred.contains(&operation_id)
                && let Some(subject) = single_subject_loss(&state, operation)
            {
                self.recount_permission_scope(
                    operation.unsigned.id_body.scope.channel_id,
                    Some(subject),
                )?;
            }
        }
        let created_channels: BTreeSet<_> = operations
            .iter()
            .filter(|operation| {
                matches!(
                    decode_room_scoped_control_action(operation),
                    Ok(DecodedRoomScopedControlAction::ChannelCreated(_))
                )
            })
            .filter_map(|operation| operation.unsigned.id_body.scope.channel_id)
            .collect();
        let planned: Vec<&SignedRoomScopedOperation> = operations
            .iter()
            .filter(|operation| {
                !content_neutral(operation)
                    && !deferred.contains(&operation.unsigned.operation_id)
                    && !operation
                        .unsigned
                        .id_body
                        .scope
                        .channel_id
                        .is_some_and(|channel| created_channels.contains(&channel))
            })
            .collect();
        // A join or individual grant changes only its subject's writer lanes.
        // Unknown/broad controls use the existing durable bounded worker.
        let mut affected = Some(BTreeSet::new());
        for operation in &planned {
            use hub_core::room_scoped_control::RoomChannelAccessGrantee;
            if matches!(
                decode_room_scoped_control_action(operation),
                Ok(DecodedRoomScopedControlAction::SpaceCreated(_)
                    | DecodedRoomScopedControlAction::ChannelCreated(_)
                    | DecodedRoomScopedControlAction::RoleDefined(_)
                    | DecodedRoomScopedControlAction::ChannelKeyEpoch(_))
            ) {
                continue;
            }
            let subject = single_subject_loss(&state, operation).or_else(|| {
                match decode_room_scoped_control_action(operation) {
                    Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(action)) => {
                        Some(action.target_account_id)
                    }
                    // Space onboarding: an acceptance lifts the gate from
                    // its author's content, which is judged again; the
                    // Space's onboarding itself takes the broad path.
                    Ok(DecodedRoomScopedControlAction::OnboardingAccepted(_)) => {
                        Some(operation.unsigned.id_body.author_account_id)
                    }
                    Ok(DecodedRoomScopedControlAction::RoleAssigned(action)) => {
                        Some(action.subject_account_id)
                    }
                    Ok(DecodedRoomScopedControlAction::AdminAppointed(action)) => {
                        Some(action.subject_account_id)
                    }
                    Ok(DecodedRoomScopedControlAction::ChannelAccessGranted(action)) => {
                        match action.grantee {
                            RoomChannelAccessGrantee::Member { account_id, .. } => Some(account_id),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            });
            match (affected.as_mut(), subject) {
                (Some(accounts), Some(account)) => {
                    accounts.insert(account);
                }
                _ => affected = None,
            }
        }
        if affected.is_none() {
            for operation in &planned {
                self.defer_permissions(operation)?;
            }
        }
        let mut channels: BTreeSet<RoomChannelId> = BTreeSet::new();
        if !self.permission_work_pending()?
            && planned
                .iter()
                .any(|operation| operation.unsigned.id_body.scope.channel_id.is_none())
        {
            channels.extend(self.state()?.channels().map(|(channel_id, _)| channel_id));
        }
        channels.extend(
            planned
                .iter()
                .filter_map(|operation| operation.unsigned.id_body.scope.channel_id),
        );
        channels.extend(changed_epochs.iter().map(|(channel_id, _)| *channel_id));
        // P-MODERATION-SCALE: a moderation record changes no content row, only
        // what its channels show, which their unread counters count again.
        for channel_id in moderated_channels(&*self.state()?, operations) {
            self.counter_stale(channel_id)?;
        }
        self.recount_loss_reactions(operations)?;
        if affected.as_ref().is_some_and(|accounts| {
            accounts.len().saturating_mul(channels.len()) > SUBJECT_PAIRS_INLINE
        }) {
            self.defer_permission_scope(None, false)?;
        }
        if self.permission_work_pending()? {
            // A permission loss batch must not fall back into the eager
            // all-pair scanner: coalesce its scopes into the same owned
            // revision work.
            for operation in &planned {
                self.defer_permissions(operation)?;
            }
            for (channel, epoch) in changed_epochs {
                self.enqueue(
                    channel_topic(self.room_id, *channel)?,
                    &FalloutTask::Epoch {
                        epoch: *epoch,
                        cursor: None,
                    },
                )?;
            }
        } else {
            for channel_id in channels {
                self.plan_channel(
                    channel_id,
                    affected.as_ref().expect("broad work was deferred"),
                    changed_epochs,
                )?;
            }
        }
        Ok(())
    }

    fn recount_permission_scope(
        &mut self,
        channel: Option<RoomChannelId>,
        reactor: Option<AccountId>,
    ) -> Result<(), ScopedRoomError> {
        let channels = match channel {
            Some(channel) => vec![channel],
            None => self
                .state()?
                .channels()
                .map(|(channel, _)| channel)
                .collect(),
        };
        for channel in channels {
            let topic = channel_topic(self.room_id, channel)?;
            let (table, first, last) = match reactor {
                Some(reactor) => (
                    Table::ReactionReactors,
                    hub_store::reaction_reactors_key(
                        topic,
                        reactor,
                        RoomOperationId::from_bytes(ZERO_ID),
                    ),
                    hub_store::reaction_reactors_key(
                        topic,
                        reactor,
                        RoomOperationId::from_bytes(MAX_ID),
                    ),
                ),
                None => (
                    Table::ReactionStates,
                    hub_store::reaction_states_key(
                        topic,
                        RoomOperationId::from_bytes(ZERO_ID),
                        AccountId::from_bytes(ZERO_ID),
                    ),
                    hub_store::reaction_states_key(
                        topic,
                        RoomOperationId::from_bytes(MAX_ID),
                        AccountId::from_bytes(MAX_ID),
                    ),
                ),
            };
            if !self.rows.range(table, &first, &last, 1)?.is_empty() {
                super::reaction_states::recount(&mut self.rows, self.room_id, topic, reactor);
            }
            if super::poll_states::has_votes(&self.rows, topic, reactor)? {
                match reactor {
                    Some(voter) => {
                        super::poll_states::recount_voter(
                            &mut self.rows,
                            self.room_id,
                            topic,
                            voter,
                        )?;
                    }
                    None => {
                        super::poll_states::recount_channel(&mut self.rows, self.room_id, topic)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// [`Self::plan_governance`] for one channel.
    fn plan_channel(
        &mut self,
        channel_id: RoomChannelId,
        accounts: &BTreeSet<AccountId>,
        changed_epochs: &BTreeSet<(RoomChannelId, ChannelKeyEpochId)>,
    ) -> Result<(), ScopedRoomError> {
        let state = self.state()?;
        let topic = channel_topic(self.room_id, channel_id)?;
        for account_id in accounts.iter().copied() {
            let lanes = self.rows.range(
                Table::Lanes,
                &lanes_key(topic, account_id, RoomOperationId::from_bytes(ZERO_ID)),
                &lanes_key(topic, account_id, RoomOperationId::from_bytes(MAX_ID)),
                PERMISSION_PAIR_CHUNK + 1,
            )?;
            #[cfg(test)]
            self.app
                .scoped_room_runtime
                .index_knobs()
                .note_permission_pairs(1);
            if lanes.is_empty() {
                continue;
            }
            if lanes.len() > PERMISSION_PAIR_CHUNK {
                self.defer_permission_scope(Some(channel_id), false)?;
                return Ok(());
            }
            let mut scopes = Vec::with_capacity(lanes.len());
            for (_, value) in lanes {
                let mut input = RowReader(&value);
                scopes.push(RoomScopeId::from_bytes(input.id()?));
                input.finish()?;
            }
            let fingerprint = content_fingerprint(&*state, channel_id, account_id);
            let key = fingerprints_key(self.room_id, topic, account_id);
            let changed =
                self.rows.get(Table::Fingerprints, &key)?.as_deref() != Some(&fingerprint[..]);
            for lane_scope in scopes {
                let (start, end) = (
                    lane_chain_key(lane_scope, DeviceId::from_bytes(ZERO_ID), 0),
                    lane_chain_key(lane_scope, DeviceId::from_bytes(MAX_ID), u32::MAX),
                );
                let chains =
                    self.rows
                        .range(Table::Chains, &start, &end, PERMISSION_PAIR_CHUNK + 1)?;
                if chains.len() > PERMISSION_PAIR_CHUNK {
                    self.defer_permission_scope(Some(channel_id), false)?;
                    return Ok(());
                }
                #[cfg(test)]
                self.app
                    .scoped_room_runtime
                    .index_knobs()
                    .note_permission_chains(chains.len());
                for (chain_key, value) in chains {
                    let (chain, old) = ChainState::decode(&chain_key, &value)?;
                    if changed {
                        self.recompute_chain(chain, &old, old.clone(), &state)?;
                    }
                }
            }
            self.rows
                .put(Table::Fingerprints, &key, fingerprint.to_vec());
        }
        let epochs = changed_epochs
            .iter()
            .filter(|(epoch_channel, _)| *epoch_channel == channel_id)
            .map(|(_, epoch)| *epoch);
        for epoch in epochs {
            let task = FalloutTask::Epoch {
                epoch,
                cursor: None,
            };
            self.enqueue(topic, &task)?;
        }
        Ok(())
    }

    /// #51: the reaction states of every denial's subjects in `operations`
    /// are judged again, in each channel the denial reaches. Role, Admin and
    /// access losses recount through their permission work instead.
    fn recount_loss_reactions(
        &mut self,
        operations: &[SignedRoomScopedOperation],
    ) -> Result<(), ScopedRoomError> {
        let losses: Vec<(RoomOperationId, Option<RoomChannelId>)> = operations
            .iter()
            .filter(|operation| is_kick_or_ban(operation))
            .map(|operation| {
                (
                    operation.unsigned.operation_id,
                    operation.unsigned.id_body.scope.channel_id,
                )
            })
            .collect();
        if losses.is_empty() {
            return Ok(());
        }
        let known: Vec<RoomChannelId> = self
            .state()?
            .channels()
            .map(|(channel_id, _)| channel_id)
            .collect();
        for (loss_id, own_channel) in losses {
            let channels: Vec<RoomChannelId> = match own_channel {
                Some(channel_id) => vec![channel_id],
                None => known.clone(),
            };
            for channel_id in channels {
                self.recount_loss(loss_id, channel_id)?;
            }
        }
        Ok(())
    }

    /// [`Self::recount_loss_reactions`] for one loss in one channel: #51, the
    /// subjects' reaction states are judged again. Nothing else is written
    /// per subject; their content is judged by the loss's signed time (ADR
    /// 0066).
    fn recount_loss(
        &mut self,
        loss_id: RoomOperationId,
        channel_id: RoomChannelId,
    ) -> Result<(), ScopedRoomError> {
        let state = self.state()?;
        let topic = channel_topic(self.room_id, channel_id)?;
        let subjects = state.loss_subjects(loss_id);
        super::reaction_states::recount_losses(&mut self.rows, self.room_id, topic, &subjects);
        Ok(())
    }

    fn require_current_index_codec(&self) -> Result<(), ScopedRoomError> {
        if self.judging == Judging::Rebuild {
            return Ok(());
        }
        if let Some(raw) = self
            .rows
            .get(Table::IndexMeta, &index_meta_key(self.room_id))?
        {
            if IndexMeta::decode(&raw).map_or(true, |meta| !meta.current()) {
                return Err(ScopedRoomError::Pending { missing: 0 });
            }
        } else if !empty_index_source(self.app.store(), self.room_id)? {
            return Err(ScopedRoomError::Pending { missing: 0 });
        }
        Ok(())
    }
    fn require_permission_fresh(&self, channel: RoomChannelId) -> Result<(), ScopedRoomError> {
        self.require_current_index_codec()?;
        if !self.permission_reconciling
            && self.judging != Judging::Rebuild
            && self.rows.mirror.is_none()
            && self.permission_dirty(channel)?
        {
            return Err(ScopedRoomError::Pending { missing: 0 });
        }
        Ok(())
    }
    // Loss batches carry keys/anchors too. Reconcile just that writer when
    // necessary; ordinary content and index repairs still wait. Updating one
    // chain must not mark the account's other chains fresh.
    fn prepare_structural_profile(&mut self, lane: &LaneChainId) -> Result<bool, ScopedRoomError> {
        match self.require_current_index_codec() {
            Ok(()) => {}
            Err(ScopedRoomError::Pending { .. }) => return Ok(false),
            Err(error) => return Err(error),
        }
        let repair = REPAIR_REVISION.to_be_bytes();
        for channel in [None, Some(lane.channel_id)] {
            if self
                .rows
                .get(
                    Table::IndexMeta,
                    &permission_marker_key(self.room_id, channel),
                )?
                .is_some_and(|raw| raw.as_slice() == repair)
            {
                return Ok(false);
            }
        }
        let topic = channel_topic(self.room_id, lane.channel_id)?;
        let state = self.state()?;
        let stored = self.rows.get(
            Table::Fingerprints,
            &fingerprints_key(self.room_id, topic, lane.account_id),
        )?;
        let Some(stored) = stored else {
            return Ok(self
                .rows
                .range(
                    Table::Lanes,
                    &lanes_key(topic, lane.account_id, RoomOperationId::from_bytes(ZERO_ID)),
                    &lanes_key(topic, lane.account_id, RoomOperationId::from_bytes(MAX_ID)),
                    1,
                )?
                .is_empty());
        };
        if stored.as_slice() == content_fingerprint(&*state, lane.channel_id, lane.account_id) {
            return Ok(true);
        }
        let chain = IndexChain::of(self.room_id, *lane)?;
        if let Some(raw) = self.rows.get(Table::Chains, &chain.key())? {
            let (_, old) = ChainState::decode(&chain.key(), &raw)?;
            self.recompute_chain(chain, &old, old.clone(), &state)?;
        }
        Ok(true)
    }

    fn permission_dirty(&self, channel: RoomChannelId) -> Result<bool, ScopedRoomError> {
        Ok(self
            .rows
            .get(Table::IndexMeta, &permission_marker_key(self.room_id, None))?
            .is_some()
            || self
                .rows
                .get(
                    Table::IndexMeta,
                    &permission_marker_key(self.room_id, Some(channel)),
                )?
                .is_some())
    }
    fn permission_work_pending(&self) -> Result<bool, ScopedRoomError> {
        let (start, end) = permission_marker_range(self.room_id);
        Ok(!self
            .rows
            .range(Table::IndexMeta, &start, &end, 1)?
            .is_empty())
    }
    fn defer_permissions(
        &mut self,
        operation: &SignedRoomScopedOperation,
    ) -> Result<(), ScopedRoomError> {
        self.defer_permission_scope(operation.unsigned.id_body.scope.channel_id, false)?;
        Ok(())
    }

    fn mark_permission_scope(
        &mut self,
        channel: Option<RoomChannelId>,
        repair: bool,
    ) -> Result<u64, ScopedRoomError> {
        let meta_key = index_meta_key(self.room_id);
        let meta = match self.rows.get(Table::IndexMeta, &meta_key)? {
            Some(raw) => IndexMeta::decode(&raw).unwrap_or(IndexMeta::stale(0)),
            None if empty_index_source(self.app.store(), self.room_id)? => IndexMeta::ready(0),
            None => IndexMeta::stale(0),
        };
        let seqno = meta
            .fallout_seqno
            .checked_add(1)
            .filter(|value| *value < REPAIR_REVISION)
            .ok_or_else(corrupt)?;
        let marker = permission_marker_key(self.room_id, channel);
        let repairing = self.rows.get(Table::IndexMeta, &marker)?.as_deref()
            == Some(REPAIR_REVISION.to_be_bytes().as_slice());
        let revision = if repair || repairing {
            REPAIR_REVISION
        } else {
            seqno
        };
        self.rows.put(
            Table::IndexMeta,
            &meta_key,
            IndexMeta {
                fallout_seqno: seqno,
                ..meta
            }
            .encode(),
        );
        self.rows.put(
            Table::IndexMeta,
            &permission_marker_key(self.room_id, channel),
            revision.to_be_bytes().to_vec(),
        );
        let topic = match channel {
            Some(channel) => channel_topic(self.room_id, channel)?,
            None => derive_room_scope_id(&authoring::space_scope(self.room_id))?,
        };
        // One replaceable job per dirty scope, outside ordinary task sequence keys.
        self.rows.put(
            Table::Fallout,
            &fallout_key(self.room_id, topic, u64::MAX),
            FalloutTask::Permissions {
                channel,
                revision,
                cursor: None,
            }
            .encode(),
        );
        Ok(revision)
    }

    fn defer_permission_scope(
        &mut self,
        channel: Option<RoomChannelId>,
        repair: bool,
    ) -> Result<(), ScopedRoomError> {
        self.mark_permission_scope(channel, repair)?;
        Ok(())
    }

    fn run_permission_task(
        &mut self,
        key: &[u8],
        channel: Option<RoomChannelId>,
        revision: u64,
        cursor: Option<Vec<u8>>,
    ) -> Result<bool, ScopedRoomError> {
        let source = self.rows.get(
            Table::IndexMeta,
            &permission_marker_key(self.room_id, channel),
        )?;
        if source.as_deref() != Some(revision.to_be_bytes().as_slice()) {
            self.rows.delete(Table::Fallout, key);
            return Ok(true);
        }
        let (mut pair_cursor, mut lane_cursor, mut chain_cursor, mut in_pair) =
            (None, None, None, false);
        if let Some(cursor) = &cursor {
            let mut input = RowReader(cursor);
            in_pair = input.flag()?;
            pair_cursor = Some(input.take(96)?.to_vec());
            if in_pair {
                lane_cursor = Some(input.take(96)?.to_vec());
                chain_cursor = read_cursor(&mut input)?;
            }
            input.finish()?;
        }
        let (low, high) = match channel {
            Some(channel) => {
                let topic = channel_topic(self.room_id, channel)?;
                (topic, topic)
            }
            None => (
                RoomScopeId::from_bytes(ZERO_ID),
                RoomScopeId::from_bytes(MAX_ID),
            ),
        };
        let start = fingerprints_key(self.room_id, low, AccountId::from_bytes(ZERO_ID)).to_vec();
        let end = fingerprints_key(self.room_id, high, AccountId::from_bytes(MAX_ID)).to_vec();
        let from = pair_cursor
            .as_deref()
            .map_or(start, |key| if in_pair { key.to_vec() } else { after(key) });
        let pairs = self
            .rows
            .range(Table::Fingerprints, &from, &end, PERMISSION_SCAN_CHUNK)?;
        #[cfg(test)]
        self.app
            .scoped_room_runtime
            .index_knobs()
            .note_permission_pairs(pairs.len());
        if pairs.is_empty() {
            self.rows.delete(Table::Fallout, key);
            return Ok(true);
        }
        let state = self.state()?;
        let (mut examined_lanes, mut examined_chains) = (0_usize, 0_usize);
        let mut recomputed = 0_usize;
        let mut last_completed: Option<Vec<u8>> = None;
        let mut last_topic: Option<(RoomScopeId, RoomChannelId)> = None;
        for (pair_key, old_fingerprint) in pairs {
            let resuming = in_pair && pair_cursor.as_ref() == Some(&pair_key);
            let mut input = RowReader(&pair_key);
            input.id()?;
            let topic = RoomScopeId::from_bytes(input.id()?);
            let account = AccountId::from_bytes(input.id()?);
            input.finish()?;
            let first_lane =
                lanes_key(topic, account, RoomOperationId::from_bytes(ZERO_ID)).to_vec();
            let last_lane = lanes_key(topic, account, RoomOperationId::from_bytes(MAX_ID));
            let lane_from = if resuming {
                lane_cursor.as_deref().map_or(first_lane, |lane| {
                    if chain_cursor.is_some() {
                        lane.to_vec()
                    } else {
                        after(lane)
                    }
                })
            } else {
                first_lane
            };
            let lanes = self.rows.range(
                Table::Lanes,
                &lane_from,
                &last_lane,
                PERMISSION_SCAN_CHUNK - examined_lanes,
            )?;
            let actual_channel = match last_topic {
                Some((known, channel)) if known == topic => channel,
                _ => {
                    let channel = self
                        .app
                        .store()
                        .room_scoped_known_scope(self.room_id, topic)?
                        .filter(|scope| {
                            scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
                                && derive_room_scope_id(scope).ok() == Some(topic)
                        })
                        .and_then(|scope| scope.channel_id)
                        .ok_or_else(corrupt)?;
                    last_topic = Some((topic, channel));
                    channel
                }
            };
            let fingerprint = content_fingerprint(&*state, actual_channel, account);
            for (lane_key, value) in lanes {
                examined_lanes += 1;
                let same_lane = resuming && lane_cursor.as_ref() == Some(&lane_key);
                let mut input = RowReader(&value);
                let scope = RoomScopeId::from_bytes(input.id()?);
                input.finish()?;
                let first_chain = lane_chain_key(scope, DeviceId::from_bytes(ZERO_ID), 0).to_vec();
                let last_chain = lane_chain_key(scope, DeviceId::from_bytes(MAX_ID), u32::MAX);
                let from_chain = if same_lane {
                    chain_cursor.as_deref().map_or(first_chain, after)
                } else {
                    first_chain
                };
                let chains = self.rows.range(
                    Table::Chains,
                    &from_chain,
                    &last_chain,
                    PERMISSION_SCAN_CHUNK - examined_chains,
                )?;
                #[cfg(test)]
                self.app
                    .scoped_room_runtime
                    .index_knobs()
                    .note_permission_chains(chains.len());
                for (chain_key, value) in chains {
                    examined_chains += 1;
                    let (chain, old) = ChainState::decode(&chain_key, &value)?;
                    let actual_channel = chain.lane.channel_id;
                    let current = content_fingerprint(&*state, actual_channel, account);
                    if revision == REPAIR_REVISION
                        || old_fingerprint.as_slice() != current.as_slice()
                    {
                        self.recompute_chain(chain, &old, old.clone(), &state)?;
                        recomputed += 1;
                        #[cfg(test)]
                        self.app
                            .scoped_room_runtime
                            .index_knobs()
                            .note_permission_recompute();
                        if revision == REPAIR_REVISION {
                            self.enqueue_chain(&chain, 0, u64::MAX, ALL_NEEDS)?;
                            self.counter_stale(actual_channel)?;
                            super::reaction_states::recount(
                                &mut self.rows,
                                self.room_id,
                                topic,
                                None,
                            );
                            super::poll_states::recount_channel(
                                &mut self.rows,
                                self.room_id,
                                topic,
                            )?;
                        }
                        if self
                            .rows
                            .get(
                                Table::IndexMeta,
                                &permission_marker_key(self.room_id, Some(actual_channel)),
                            )?
                            .is_none()
                        {
                            self.rows.put(
                                Table::IndexMeta,
                                &permission_marker_key(self.room_id, Some(actual_channel)),
                                revision.to_be_bytes().to_vec(),
                            );
                        }
                    }
                    if recomputed == PERMISSION_PAIR_CHUNK {
                        self.keep_permission_cursor(
                            key,
                            channel,
                            revision,
                            &pair_key,
                            Some(&lane_key),
                            Some(&chain_key),
                        );
                        return Ok(false);
                    }
                    if examined_chains == PERMISSION_SCAN_CHUNK {
                        self.keep_permission_cursor(
                            key,
                            channel,
                            revision,
                            &pair_key,
                            Some(&lane_key),
                            Some(&chain_key),
                        );
                        return Ok(false);
                    }
                }
                chain_cursor = None;
                if examined_lanes == PERMISSION_SCAN_CHUNK {
                    self.keep_permission_cursor(
                        key,
                        channel,
                        revision,
                        &pair_key,
                        Some(&lane_key),
                        None,
                    );
                    return Ok(false);
                }
            }
            // Every lane/chain of this pair has completed. Update its cached
            // fingerprint only here, so a paused pair never skips its suffix.
            self.rows
                .put(Table::Fingerprints, &pair_key, fingerprint.to_vec());
            last_completed = Some(pair_key.clone());
            pair_cursor = Some(pair_key);
            in_pair = false;
            lane_cursor = None;
            chain_cursor = None;
        }
        if let Some(pair) = last_completed {
            let next = after(&pair);
            if self
                .rows
                .range(Table::Fingerprints, &next, &end, 1)?
                .is_empty()
            {
                self.rows.delete(Table::Fallout, key);
                return Ok(true);
            }
            self.keep_permission_cursor(key, channel, revision, &pair, None, None);
        }
        Ok(false)
    }
    fn keep_permission_cursor(
        &mut self,
        key: &[u8],
        channel: Option<RoomChannelId>,
        revision: u64,
        pair: &[u8],
        lane: Option<&[u8]>,
        chain: Option<&[u8]>,
    ) {
        let mut out = RowWriter::default();
        out.flag(lane.is_some());
        out.bytes(pair);
        if let Some(lane) = lane {
            out.bytes(lane);
            write_cursor(&mut out, chain);
        }
        self.rows.put(
            Table::Fallout,
            key,
            FalloutTask::Permissions {
                channel,
                revision,
                cursor: Some(out.finish()),
            }
            .encode(),
        );
    }

    /// Records that `operation`'s chain refuses everything from its
    /// position on until its store floor moves (design section 3.2).
    pub(super) fn refuse(
        &mut self,
        operation: &SignedRoomScopedOperation,
    ) -> Result<(), ScopedRoomError> {
        let body = &operation.unsigned.id_body;
        let lane_scope = derive_room_scope_id(&body.scope)?;
        let key = refusals_key(
            lane_scope,
            body.author_device_id,
            body.author_device_generation,
        );
        let from_seq = match self.rows.get(Table::Refusals, &key)? {
            Some(raw) => refusal_from(&raw)?.min(body.author_seq),
            None => body.author_seq,
        };
        self.rows
            .put(Table::Refusals, &key, from_seq.to_be_bytes().to_vec());
        Ok(())
    }

    /// Re-judges queued fallout, oldest first per topic, until the queue is
    /// empty or about `budget` rows are written; returns whether it emptied.
    /// A call that has written nothing yet always starts a task, so every
    /// drain transaction makes progress whatever its budget.
    fn run_fallout(&mut self, budget: usize) -> Result<bool, ScopedRoomError> {
        if !self.permission_reconciling && self.permission_work_pending()? {
            return Ok(true);
        }
        let spent_before = self.rows.written;
        let (start, end) = (
            fallout_key(self.room_id, RoomScopeId::from_bytes(ZERO_ID), 0),
            fallout_key(self.room_id, RoomScopeId::from_bytes(MAX_ID), u64::MAX),
        );
        let read_limit = if self.permission_reconciling || self.rows.bounded_budget.is_some() {
            PERMISSION_PAIR_CHUNK
        } else {
            FALLOUT_READ_ROWS
        };
        for (key, value) in self.rows.range(Table::Fallout, &start, &end, read_limit)? {
            let spent = self.rows.written - spent_before;
            if spent > 0 && spent.saturating_add(MAX_RECOMPUTE_ROWS) > budget {
                return Ok(false);
            }
            let task = match FalloutTask::decode(&value) {
                Ok(task) => task,
                Err(error) => {
                    // Only this derived job is lost. Its signed sources remain untouched;
                    // the scope stays unreadable until the owned repair has re-judged them.
                    tracing::warn!(room = ?self.room_id, ?error, "malformed fallout job replaced by scope repair");
                    let topic = key
                        .get(32..64)
                        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                        .map(RoomScopeId::from_bytes);
                    let channel = match topic {
                        Some(topic) => self
                            .app
                            .store()
                            .room_scoped_known_scope(self.room_id, topic)?
                            .and_then(|scope| scope.channel_id),
                        None => None,
                    };
                    self.rows.delete(Table::Fallout, &key);
                    self.defer_permission_scope(channel, true)?;
                    continue;
                }
            };
            if !self.run_task(&key, task, spent_before, budget)? {
                return Ok(false);
            }
        }
        Ok(self.rows.range(Table::Fallout, &start, &end, 1)?.is_empty())
    }

    /// Runs one fallout task, stored under `key`, until it is done -- then
    /// it leaves the queue -- or the batch has written about `budget` rows
    /// since `spent_before` -- then its cursor is kept. Always re-judges at
    /// least one row.
    fn run_task(
        &mut self,
        key: &[u8],
        task: FalloutTask,
        spent_before: usize,
        budget: usize,
    ) -> Result<bool, ScopedRoomError> {
        if let FalloutTask::Derived(task) = &task {
            return self.run_derived_task(key, task.clone());
        }
        if let FalloutTask::Aggregate {
            target,
            tombstone,
            count,
            latest,
            cursor,
        } = &task
        {
            return self.run_aggregate_task(
                key,
                *target,
                *tombstone,
                *count,
                *latest,
                cursor.clone(),
            );
        }
        if let FalloutTask::AggregateReclaim {
            target,
            latest,
            cursor,
        } = &task
        {
            return self.run_aggregate_reclaim_task(key, *target, *latest, cursor.clone());
        }
        if let FalloutTask::Permissions {
            channel,
            revision,
            cursor,
        } = &task
        {
            return self.run_permission_task(key, *channel, *revision, cursor.clone());
        }
        let (table, start, end, cursor) = match &task {
            FalloutTask::Permissions { .. }
            | FalloutTask::Aggregate { .. }
            | FalloutTask::AggregateReclaim { .. }
            | FalloutTask::Derived(_) => {
                unreachable!("handled above")
            }
            FalloutTask::Chain {
                chain,
                lo,
                hi,
                cursor,
                ..
            } => {
                let mut key_input = RowReader(chain);
                let lane_scope = RoomScopeId::from_bytes(key_input.id()?);
                let device_id = DeviceId::from_bytes(key_input.id()?);
                let generation = key_input.u32()?;
                key_input.finish()?;
                let first = chain_positions_key(
                    lane_scope,
                    device_id,
                    generation,
                    *lo,
                    RoomOperationId::from_bytes(ZERO_ID),
                );
                let last = chain_positions_key(
                    lane_scope,
                    device_id,
                    generation,
                    *hi,
                    RoomOperationId::from_bytes(MAX_ID),
                );
                (
                    Table::ChainPositions,
                    first.to_vec(),
                    last.to_vec(),
                    cursor.clone(),
                )
            }
            FalloutTask::Epoch { epoch, cursor } => (
                Table::EpochContent,
                epoch_content_key(*epoch, RoomOperationId::from_bytes(ZERO_ID)).to_vec(),
                epoch_content_key(*epoch, RoomOperationId::from_bytes(MAX_ID)).to_vec(),
                cursor.clone(),
            ),
        };
        let mut done = cursor;
        let mut progressed = false;
        let mut examined = 0_usize;
        loop {
            let from = done.as_deref().map_or_else(|| start.clone(), after);
            let limit = if self.permission_reconciling || self.rows.bounded_budget.is_some() {
                PERMISSION_PAIR_CHUNK
            } else {
                FALLOUT_READ_ROWS
            };
            let rows = self.rows.range(table, &from, &end, limit)?;
            if rows.is_empty() {
                self.rows.delete(Table::Fallout, key);
                return Ok(true);
            }
            for (row_key, value) in rows {
                let spent = self.rows.written - spent_before;
                if progressed && spent.saturating_add(MAX_RECOMPUTE_ROWS) > budget {
                    self.persist_cursor(key, &task, done);
                    return Ok(false);
                }
                let operation_id = match &task {
                    FalloutTask::Chain { needs, .. } => {
                        let (kind, _) = decode_position(&value)?;
                        let (_, operation_id) = position_of(&row_key)?;
                        kind.judged_by(*needs).then_some(operation_id)
                    }
                    FalloutTask::Permissions { .. }
                    | FalloutTask::Aggregate { .. }
                    | FalloutTask::AggregateReclaim { .. }
                    | FalloutTask::Derived(_) => {
                        unreachable!("handled above")
                    }
                    FalloutTask::Epoch { .. } => Some(RoomOperationId::from_bytes(
                        row_key
                            .get(32..64)
                            .and_then(|bytes| bytes.try_into().ok())
                            .ok_or_else(corrupt)?,
                    )),
                };
                if let Some(operation_id) = operation_id {
                    self.recompute(operation_id)?;
                }
                progressed = true;
                done = Some(row_key);
                examined += 1;
                if (self.permission_reconciling || self.rows.bounded_budget.is_some())
                    && examined == PERMISSION_PAIR_CHUNK
                {
                    self.persist_cursor(key, &task, done);
                    return Ok(false);
                }
            }
        }
    }

    /// Keeps `task`, stored under `key`, with `cursor`, the last row it
    /// re-judged (`None` for none yet).
    fn persist_cursor(&mut self, key: &[u8], task: &FalloutTask, cursor: Option<Vec<u8>>) {
        let kept = match task {
            FalloutTask::Derived(task) => {
                let mut task = task.clone();
                task.cursor = cursor;
                FalloutTask::Derived(task)
            }
            FalloutTask::Aggregate {
                target,
                tombstone,
                count,
                latest,
                ..
            } => FalloutTask::Aggregate {
                target: *target,
                tombstone: *tombstone,
                count: *count,
                latest: *latest,
                cursor,
            },
            FalloutTask::AggregateReclaim { .. } => {
                unreachable!("aggregate reclaim keeps its own cursor")
            }
            FalloutTask::Permissions {
                channel, revision, ..
            } => FalloutTask::Permissions {
                channel: *channel,
                revision: *revision,
                cursor,
            },
            FalloutTask::Chain {
                chain,
                lo,
                hi,
                needs,
                ..
            } => FalloutTask::Chain {
                chain: *chain,
                lo: *lo,
                hi: *hi,
                needs: *needs,
                cursor,
            },
            FalloutTask::Epoch { epoch, .. } => FalloutTask::Epoch {
                epoch: *epoch,
                cursor,
            },
        };
        self.rows.put(Table::Fallout, key, kept.encode());
    }

    /// Everything this batch writes, with the first [`FIRST_CHUNK_ROWS`]
    /// rows of fallout applied: what its
    /// admission's or authored commit's transaction writes beside the
    /// operations, and whether fallout is left for [`drain`].
    pub(super) fn finish(mut self) -> Result<IndexFinish, ScopedRoomError> {
        // A create noted to fold that no [`Self::derive_folded`] took is the
        // worker's.
        for (operation_id, epoch) in self.folds.take().unwrap_or_default() {
            derived::queue(&mut self.rows, self.room_id, epoch, operation_id)?;
        }
        let budget = first_chunk_rows(self.app);
        let fallout_left = !self.run_fallout(budget)?;
        self.settle_counters()?;
        self.note_pin_changes();
        Ok(IndexFinish {
            rows: self.rows.into_delta(self.app),
            fallout_left,
            own_read_candidates: self.own_read_candidates.into_iter().collect(),
        })
    }

    /// Why an operation this device authors, judged as `row`, would not be
    /// shown, as the refusal authoring reports (see [`require_content`]).
    pub(super) fn require_shown(
        &mut self,
        operation: &SignedRoomScopedOperation,
        row: &ContentRow,
    ) -> Result<(), ScopedRoomError> {
        match row.standing {
            ContentStanding::NoEffect(reason) => return Err(ScopedRoomError::Rejected(reason)),
            ContentStanding::EpochUnknown | ContentStanding::NotDue => {
                return Err(ScopedRoomError::Pending { missing: 0 });
            }
            ContentStanding::Effective => {}
        }
        let state = self.state()?;
        let chain_state = self.chain_state(row.chain, &state)?;
        let segment = chain_state.profile.at(row.seq);
        if !row.kind.touches() {
            return Ok(());
        }
        let target = row.target.ok_or_else(corrupt)?;
        let Some(create) = self
            .content(target)?
            .filter(|create| create.kind == ContentKind::Create)
        else {
            return Err(ScopedRoomError::Pending { missing: 1 });
        };
        let original = self
            .operation(create.chain.lane_scope, target)?
            .ok_or_else(corrupt)?;
        let rejected = |reason: ScopedRejectReason| -> Result<(), ScopedRoomError> {
            Err(ScopedRoomError::Rejected(reason))
        };
        match row.kind {
            ContentKind::Edit => {
                if validate_channel_message_edit_context(operation, &original).is_err() {
                    return rejected(ScopedRejectReason::InvalidMessageEditContext);
                }
                if create.chain.lane.account_id != row.chain.lane.account_id {
                    return rejected(ScopedRejectReason::MessageEditAuthorMismatch);
                }
            }
            ContentKind::Tombstone => {
                if validate_channel_tombstone_context(operation, &original).is_err() {
                    return rejected(ScopedRejectReason::InvalidMessageTombstoneContext);
                }
                if create.chain.lane.account_id != row.chain.lane.account_id {
                    let moderation = ContentNeed::ModDelete.index();
                    match segment.reach[moderation] {
                        LaneVerdict::Admit => {}
                        LaneVerdict::NoEffect(reason) => return rejected(reason),
                        LaneVerdict::NoSource => {
                            return rejected(ScopedRejectReason::MessageDeletePermissionDenied);
                        }
                    }
                }
            }
            ContentKind::Opened
            | ContentKind::Create
            | ContentKind::Attachment
            | ContentKind::AppUpdate
            | ContentKind::KeysSealed
            | ContentKind::Unknown
            | ContentKind::Anchored => {}
        }
        Ok(())
    }
}

/// Whether a create stored as `standing`, with `tombstones` tombstones with
/// effect, shows undeleted, as what this device's decrypt worker derives
/// from it requires (ADR 0055 plan slice S46f, `super::derived`).
fn derives(standing: ContentStanding, tombstones: u32) -> bool {
    standing == ContentStanding::Effective && tombstones == 0
}

/// What this device's decrypt worker is handed (ADR 0055 plan slice S46f,
/// `super::derived`): the content each flip makes count is queued, the rows
/// derived from what stops counting leave, and the worker judges each item
/// again before it derives it.
impl<'a> IndexBatch<'a> {
    /// The rows this batch reads and writes, for the worker's own.
    pub(super) fn rows(&mut self) -> &mut Rows<'a> {
        &mut self.rows
    }

    /// Everything this batch writes, with no fallout applied: a worker
    /// transaction's.
    fn note_pin_changes(&self) {
        let mut pins = self
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (table, key) in self.rows.writes.keys() {
            if matches!(table, Table::Messages | Table::MessagePayloadRefs)
                && let Ok(id) = <[u8; 32]>::try_from(key.as_slice())
            {
                pins.target_changed(self.room_id, RoomOperationId::from_bytes(id));
            }
        }
    }

    pub(super) fn into_delta(mut self) -> Result<RoomScopedIndexDelta, ScopedRoomError> {
        self.settle_counters()?;
        self.note_pin_changes();
        Ok(self.rows.into_delta(self.app))
    }

    /// Queues `operation_id` for the worker again: stored content whose
    /// object this batch's admission brings only now (ADR 0055 plan slice
    /// S46g's objects-only pull), which the worker dropped while it was
    /// missing. The worker judges it afresh before it derives anything.
    ///
    /// A create whose message an edit revises now is derived through that
    /// edit, which takes its attachments and reply from the create's object
    /// (`derived`'s revision items): the create itself no longer counts.
    pub(super) fn derive_again(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        if let Some(create) = self
            .content(operation_id)?
            .filter(|row| row.kind == ContentKind::Create)
            && let Some((_, edit)) = self.message(operation_id, &create)?.edit
        {
            return self.derive(edit);
        }
        self.derive(operation_id)
    }

    /// Queues `operation_id`, stored content that came to count on its
    /// message, for the worker, when it is one the worker derives
    /// ([`Self::derivation_epoch`]).
    fn derive(&mut self, operation_id: RoomOperationId) -> Result<(), ScopedRoomError> {
        if let Some(epoch) = self.derivation_epoch(operation_id)? {
            derived::queue(&mut self.rows, self.room_id, epoch, operation_id)?;
        }
        Ok(())
    }

    /// [`Self::derive`] for `operation_id`, a create this batch stores that
    /// no touch names yet: while the batch folds ([`Self::fold_creates`]),
    /// it is noted rather than queued, and derived in this transaction once
    /// the batch knows the objects it commits ([`Self::derive_folded`]).
    fn derive_create(&mut self, operation_id: RoomOperationId) -> Result<(), ScopedRoomError> {
        let Some(epoch) = self.derivation_epoch(operation_id)? else {
            return Ok(());
        };
        let folding = !self.permission_reconciling && self.judging != Judging::Rebuild;
        if folding && let Some(folds) = &mut self.folds {
            folds.insert(operation_id, epoch);
            return Ok(());
        }
        derived::queue(&mut self.rows, self.room_id, epoch, operation_id)
    }

    /// The epoch `operation_id`, stored content that came to count on its
    /// message, is derived under -- `None` when the local account's history
    /// of its channel starts at an anchor after it was created
    /// (`FROM_GRANT`, the S46 design's O3), whose content this device never
    /// derives, or it is a revision too short to reference an attachment.
    fn derivation_epoch(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<Option<ChannelKeyEpochId>, ScopedRoomError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::DeriveQueue);
        let Some(row) = self.content(operation_id)? else {
            return Ok(None);
        };
        let Some(epoch) = row.epoch else {
            return Ok(None);
        };
        let local_account_id = self
            .app
            .scoped_room_runtime
            .local_account_id(self.app.store())?;
        let channel_id = row.chain.lane.channel_id;
        let state = self.state()?;
        if state
            .channel_history(local_account_id, channel_id)
            .is_some_and(|history| !history.shows(row.created_at_ms))
        {
            return Ok(None);
        }
        Ok(Some(epoch))
    }

    /// Has this batch, an admission's, note the creates it stores for the
    /// decrypt fold ([`Self::derive_create`], [`Self::derive_folded`]).
    pub(super) fn fold_creates(&mut self) {
        self.folds = Some(BTreeMap::new());
    }

    /// S5, the decrypt fold: derives in this transaction what this device's
    /// worker would derive from the creates this batch noted
    /// ([`Self::fold_creates`]) -- each judged again as the worker judges
    /// it ([`Self::derivable`]) and filed by the worker's own code
    /// (`derived::plan_revision`) -- opened with the epoch key this process
    /// holds already (`super::cached_channel_epoch_key`) and its object, as
    /// `objects` gives the ones the batch commits, or the store holds it.
    /// Every other create is queued for the worker as before: one whose key
    /// is not cached, whose object is not held or does not open, whose
    /// position its chain holds, or of a room with permission work left --
    /// the worker derives only once none is. A create whose derivation
    /// fails is queued too, with nothing of it written: the fold never fails
    /// its admission. Returns the channels it derived in, which
    /// [`derived::publish_channels`] invalidates once the batch commits.
    pub(super) fn derive_folded<'o>(
        &mut self,
        objects: impl Fn(ChannelObjectCommitmentDigest) -> Option<&'o [u8]>,
        mentioned: &mut BTreeSet<RoomChannelId>,
        thread_notices: &mut Vec<derived::ThreadNotice>,
    ) -> Result<BTreeSet<RoomChannelId>, ScopedRoomError> {
        let mut channels = BTreeSet::new();
        let Some(folds) = self.folds.take() else {
            return Ok(channels);
        };
        let mut keys = BTreeMap::new();
        for (operation_id, epoch) in folds {
            match self.fold(operation_id, &objects, &mut keys) {
                Ok(Some((channel_id, planned))) => {
                    if planned.mentions_reader() {
                        mentioned.insert(channel_id);
                    }
                    thread_notices.extend(planned.thread_notices().iter().copied());
                    planned.apply(&mut self.rows);
                    channels.insert(channel_id);
                }
                Ok(None) => derived::queue(&mut self.rows, self.room_id, epoch, operation_id)?,
                Err(error) => {
                    tracing::debug!(
                        room = ?self.room_id,
                        operation = ?operation_id,
                        ?error,
                        "decrypt fold: left to the worker"
                    );
                    derived::queue(&mut self.rows, self.room_id, epoch, operation_id)?;
                }
            }
        }
        Ok(channels)
    }

    /// Plans deriving `operation_id`, a create noted to fold, as this
    /// device's worker would (see [`Self::derive_folded`]): its channel and
    /// the rows to write, nothing written yet; `None` for one the fold
    /// leaves to the worker. `keys` holds the epoch keys looked up so far.
    fn fold<'o>(
        &mut self,
        operation_id: RoomOperationId,
        objects: &impl Fn(ChannelObjectCommitmentDigest) -> Option<&'o [u8]>,
        keys: &mut BTreeMap<ChannelKeyEpochId, Option<Arc<ChannelEpochKey>>>,
    ) -> Result<Option<(RoomChannelId, derived::PlannedRows)>, ScopedRoomError> {
        // The worker derives only once no permission work is left in the
        // room (`reconcile_permission_chunk`): a reply's target in another
        // channel reads that channel's rows too.
        if self.permission_reconciling
            || self.judging == Judging::Rebuild
            || self.permission_work_pending()?
        {
            return Ok(None);
        }
        let Some(raw) = self.rows.get(Table::Content, &content_key(operation_id))? else {
            return Ok(None);
        };
        let row = ContentRow::decode(&raw)?;
        if row.kind != ContentKind::Create {
            return Ok(None);
        }
        let state = self.state()?;
        let Some(item) = self.derivable(operation_id)? else {
            return Ok(None);
        };
        let key = match keys.entry(item.epoch) {
            btree_map::Entry::Occupied(entry) => entry.get().clone(),
            btree_map::Entry::Vacant(entry) => entry
                .insert(super::cached_channel_epoch_key(
                    self.app,
                    &state,
                    item.channel_id,
                    item.epoch,
                )?)
                .clone(),
        };
        let Some(key) = key else {
            return Ok(None);
        };
        let Some(operation) = self.stored.get(&operation_id) else {
            return Ok(None);
        };
        let store = self.app.store();
        let Some(plaintext) = derived::open_publication(operation, &key, |object_id| {
            if let Some(ciphertext) = objects(object_id) {
                return Ok(Some(Cow::Borrowed(ciphertext)));
            }
            Ok(store
                .room_scoped_object(object_id)?
                .map(|object| Cow::Owned(object.ciphertext)))
        })?
        else {
            return Ok(None);
        };
        // Space flood #1: a body that does not decode is the worker's to
        // reclaim.
        let Some(body) = ChannelMessageBody::decode(&plaintext)
            .ok()
            .filter(derived::within_character_limit)
        else {
            return Ok(None);
        };
        let planned = derived::plan_revision(self, &item, Some(&body))?;
        #[cfg(test)]
        if self.app.scoped_room_runtime.index_knobs().fold_fails() {
            return Err(corrupt());
        }
        Ok(Some((item.channel_id, planned)))
    }

    fn activity_visible(
        &mut self,
        operation: RoomOperationId,
        row: &ContentRow,
        tombstones: u32,
    ) -> Result<bool, ScopedRoomError> {
        if !derives(row.standing, tombstones) {
            return Ok(false);
        }
        Ok(self.moderation_cover(operation, row)?.is_none())
    }

    /// The create `target`, whose derived rows stood as `before` says, now
    /// shows undeleted or not as its content and message rows say: newly,
    /// its current revision and every reaction state of it are queued; no
    /// longer, every row derived from it leaves.
    fn derive_message(
        &mut self,
        target: RoomOperationId,
        before: bool,
    ) -> Result<(), ScopedRoomError> {
        let Some(create) = self
            .content(target)?
            .filter(|create| create.kind == ContentKind::Create)
        else {
            return Ok(());
        };
        let message = self.message(target, &create)?;
        let now = derives(create.standing, message.tombstones);
        if now == before {
            return Ok(());
        }
        let visible = self.activity_visible(target, &create, message.tombstones)?;
        activity::record(
            &mut self.rows,
            self.room_id,
            create.chain.lane.channel_id,
            target,
            create.created_at_ms,
            now,
            visible,
        )?;
        edit_times(
            &mut self.rows,
            self.room_id,
            create.chain.lane.channel_id,
            target,
            now,
        )?;
        if self.permission_reconciling {
            return self.defer_derived(derived::PermissionDerivedTask::new(target));
        }
        if !now {
            let topic = channel_topic(self.room_id, create.chain.lane.channel_id)?;
            return derived::forget_message(&mut self.rows, topic, target, create.created_at_ms);
        }
        self.derive(message.edit.map_or(target, |(_, edit)| edit))?;
        let topic = channel_topic(self.room_id, create.chain.lane.channel_id)?;
        super::reaction_states::restore_target(&mut self.rows, topic, target)?;
        super::poll_states::unhide_target(&mut self.rows, topic, target);
        Ok(())
    }

    /// The local account `account_id`'s read marker of `channel_id`, read
    /// once per batch.
    fn read_marker(
        &mut self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Result<Option<RoomScopedReadMarkerPosition>, ScopedRoomError> {
        if let Some(marker) = self.read_markers.get(&channel_id) {
            return Ok(*marker);
        }
        let marker =
            self.app
                .store()
                .room_scoped_read_marker(account_id, self.room_id, channel_id)?;
        self.read_markers.insert(channel_id, marker);
        Ok(marker)
    }

    /// Notes `operation_id`, a create this batch lists in `channel_id`.
    fn counter_appended(&mut self, channel_id: RoomChannelId, operation_id: RoomOperationId) {
        if let CounterChange::Appended(creates) = self
            .counters
            .entry(channel_id)
            .or_insert_with(|| CounterChange::Appended(Vec::new()))
        {
            creates.push(operation_id);
        }
    }

    /// Notes that this batch changed what `channel_id` shows otherwise.
    fn counter_stale(&mut self, channel_id: RoomChannelId) -> Result<(), ScopedRoomError> {
        activity::invalidate(&mut self.rows, self.room_id, channel_id);
        self.counters.insert(channel_id, CounterChange::Stale);
        self.note_channel_changed(channel_id)
    }

    /// P2: raises `channel_id`'s durable change counter in this batch's own write. A normal
    /// append does not call it; an edit, delete, reaction or late create does.
    pub(super) fn note_channel_changed(
        &mut self,
        channel_id: RoomChannelId,
    ) -> Result<(), ScopedRoomError> {
        // A rebuild reproduces history, not new changes; bumping per row would overwrite the
        // committed counter with the rebuild's blind copy of it.
        if self.judging == Judging::Rebuild {
            return Ok(());
        }
        let key = channel_change_key(self.room_id, channel_id);
        let next = self
            .rows
            .get(Table::IndexMeta, &key)?
            .and_then(|raw| <[u8; 8]>::try_from(raw.as_slice()).ok())
            .map(u64::from_be_bytes)
            .unwrap_or(0)
            .saturating_add(1);
        self.rows
            .put(Table::IndexMeta, &key, next.to_be_bytes().to_vec());
        Ok(())
    }

    /// Whether the listed create `operation_id` counts as unread for
    /// `account_id`: another account's, and shown.
    fn counts_unread(
        &mut self,
        operation_id: RoomOperationId,
        account_id: AccountId,
    ) -> Result<bool, ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(false);
        };
        // docs/design/threads.md: a thread's messages never count on their
        // channel's badge.
        if self
            .rows
            .get(Table::ThreadOf, &hub_store::thread_of_key(operation_id))?
            .is_some()
        {
            return Ok(false);
        }
        Ok(row.chain.lane.account_id != account_id && self.listing(operation_id, &row)?.shown)
    }

    /// `account_id`'s unread creates of the channel `topic` names from
    /// `basis`, counted from the timeline: at most
    /// [`projection::MAX_SCOPED_CHANNEL_UNREAD_COUNT`] counted among at most
    /// [`UNREAD_BADGE_SCAN_ROWS`] rows.
    fn count_unread(
        &mut self,
        topic: RoomScopeId,
        account_id: AccountId,
        basis: &CounterBasis,
    ) -> Result<u32, ScopedRoomError> {
        let floor = basis.floor_key(topic);
        let ceiling = timeline_key(topic, u64::MAX, RoomOperationId::from_bytes(MAX_ID));
        let rows = self
            .rows
            .range(Table::Timeline, &floor, &ceiling, UNREAD_BADGE_SCAN_ROWS)?;
        let cap = projection::MAX_SCOPED_CHANNEL_UNREAD_COUNT;
        let mut counted: u32 = 0;
        for (key, _) in &rows {
            if counted >= cap {
                break;
            }
            let (_, operation_id) = timeline_position(key)?;
            if self.counts_unread(operation_id, account_id)? {
                counted += 1;
            }
        }
        Ok(counted)
    }

    /// `account_id`'s counter of the channel `topic` names, when it counts
    /// from `basis`.
    fn held_counter(
        &self,
        account_id: AccountId,
        topic: RoomScopeId,
        basis: &CounterBasis,
    ) -> Result<Option<u32>, ScopedRoomError> {
        Ok(self
            .rows
            .get(
                Table::UnreadCounters,
                &unread_counters_key(topic, account_id),
            )?
            .and_then(|raw| UnreadCounter::decode(&raw))
            .filter(|counter| counter.basis == *basis)
            .map(|counter| counter.count))
    }

    /// Writes the local account's counters of every channel this batch
    /// touched (see the module doc's "Unread counters"): a stale one goes,
    /// and one of a channel it only added creates to counts them on top of
    /// its row, or counts from the timeline when the row does not count
    /// from the marker and history of now.
    fn settle_counters(&mut self) -> Result<(), ScopedRoomError> {
        if self.counters.is_empty() {
            return Ok(());
        }
        let changes = std::mem::take(&mut self.counters);
        let Ok(account_id) = self
            .app
            .scoped_room_runtime
            .local_account_id(self.app.store())
        else {
            return Ok(());
        };
        let state = self.state()?;
        let cap = projection::MAX_SCOPED_CHANNEL_UNREAD_COUNT;
        for (channel_id, change) in changes {
            let topic = channel_topic(self.room_id, channel_id)?;
            let key = unread_counters_key(topic, account_id);
            let history = state.channel_history(account_id, channel_id);
            let (CounterChange::Appended(creates), Some(history)) = (change, history) else {
                if self.rows.get(Table::UnreadCounters, &key)?.is_some() {
                    self.rows.delete(Table::UnreadCounters, &key);
                }
                continue;
            };
            let marker = self.read_marker(account_id, channel_id)?;
            let basis = CounterBasis::of(marker, history);
            let count = match self.held_counter(account_id, topic, &basis)? {
                Some(mut count) => {
                    let floor = basis.floor_key(topic);
                    for operation_id in creates {
                        if count >= cap {
                            break;
                        }
                        let Some(row) = self.content(operation_id)? else {
                            continue;
                        };
                        let position = timeline_key(topic, row.created_at_ms, operation_id);
                        if position.as_slice() >= floor.as_slice()
                            && self.counts_unread(operation_id, account_id)?
                        {
                            count += 1;
                        }
                    }
                    count
                }
                None => self.count_unread(topic, account_id, &basis)?,
            };
            self.rows.put(
                Table::UnreadCounters,
                &key,
                UnreadCounter { basis, count }.encode(),
            );
        }
        Ok(())
    }

    /// The create `operation_id`'s creation time and author, while it is
    /// stored: what the worker files a mention under, and reads a reply's
    /// target by.
    pub(super) fn create_of(
        &self,
        operation_id: RoomOperationId,
    ) -> Result<Option<(u64, AccountId)>, ScopedRoomError> {
        Ok(self
            .content(operation_id)?
            .filter(|row| row.kind == ContentKind::Create)
            .map(|row| (row.created_at_ms, row.chain.lane.account_id)))
    }

    /// What the worker derives from `operation_id`, judged now: the current
    /// revision of a message that shows undeleted; `None` for anything else,
    /// which leaves the queue underived.
    pub(super) fn derivable(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<Option<DeriveItem>, ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(None);
        };
        let Some(epoch) = row.epoch else {
            return Ok(None);
        };
        let (kind, target) = match row.kind {
            ContentKind::Create => (DerivedKind::Revision, operation_id),
            ContentKind::Edit => (DerivedKind::Revision, row.target.ok_or_else(corrupt)?),
            ContentKind::Opened
            | ContentKind::Attachment
            | ContentKind::AppUpdate
            | ContentKind::Tombstone
            | ContentKind::KeysSealed
            | ContentKind::Unknown
            | ContentKind::Anchored => {
                return Ok(None);
            }
        };
        let Some(create) = self
            .content(target)?
            .filter(|create| create.kind == ContentKind::Create)
        else {
            return Ok(None);
        };
        let message = self.message(target, &create)?;
        if !derives(create.standing, message.tombstones) {
            return Ok(None);
        }
        if kind == DerivedKind::Revision
            && message.edit.map_or(target, |(_, edit)| edit) != operation_id
        {
            return Ok(None);
        }
        let channel_id = row.chain.lane.channel_id;
        Ok(Some(DeriveItem {
            kind,
            channel_id,
            topic: channel_topic(self.room_id, channel_id)?,
            lane_scope: row.chain.lane_scope,
            epoch,
            target,
            target_lane_scope: create.chain.lane_scope,
            target_epoch: create.epoch,
            account_id: row.chain.lane.account_id,
        }))
    }

    // Receiving a state needs immutable target facts; its marks are judged by
    // the worker after reconciliation. A pending projection must not drop it.
    pub(super) fn reaction_target_in_history(
        &self,
        target: RoomOperationId,
        channel: RoomChannelId,
        history: &ScopedChannelHistory,
    ) -> Result<bool, ScopedRoomError> {
        self.require_current_index_codec()?;
        Ok(self.stored_content(target)?.is_some_and(|create| {
            create.kind == ContentKind::Create
                && create.epoch.is_some()
                && create.chain.lane.channel_id == channel
                && history.shows(create.created_at_ms)
        }))
    }

    /// #51: the create `target` as a reaction state needs it: its channel,
    /// the epoch its object binds and whether it shows its marks (shown and
    /// not deleted); `None` for anything but a stored message create.
    pub(super) fn reaction_target(
        &mut self,
        target: RoomOperationId,
    ) -> Result<Option<ReactionTarget>, ScopedRoomError> {
        let Some(create) = self
            .content(target)?
            .filter(|create| create.kind == ContentKind::Create)
        else {
            return Ok(None);
        };
        let Some(epoch) = create.epoch else {
            return Ok(None);
        };
        let listed = self.listing(target, &create)?;
        Ok(Some(ReactionTarget {
            channel_id: create.chain.lane.channel_id,
            epoch,
            created_at_ms: create.created_at_ms,
            marks: listed.shown && !listed.deleted,
        }))
    }
}

/// #51: see [`IndexBatch::reaction_target`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ReactionTarget {
    pub(super) channel_id: RoomChannelId,
    pub(super) epoch: ChannelKeyEpochId,
    pub(super) created_at_ms: u64,
    pub(super) marks: bool,
}

/// The value of a timeline row: the create's chain, position and author.
fn timeline_value(row: &ContentRow) -> Vec<u8> {
    let mut out = RowWriter::default();
    out.bytes(row.chain.lane_scope.as_bytes());
    out.bytes(row.chain.lane.device_id.as_bytes());
    out.u32(row.chain.lane.device_generation);
    out.u64(row.seq);
    out.bytes(row.chain.lane.account_id.as_bytes());
    out.finish()
}

/// A chain position's value: its operation's kind and predecessor.
fn encode_position(kind: ContentKind, previous: Option<RoomOperationId>) -> Vec<u8> {
    let mut out = RowWriter::default();
    out.u8(kind.code());
    out.optional_id(previous.as_ref().map(RoomOperationId::as_bytes));
    out.finish()
}

fn decode_position(
    bytes: &[u8],
) -> Result<(ContentKind, Option<RoomOperationId>), ScopedRoomError> {
    let mut input = RowReader(bytes);
    let kind = ContentKind::of_code(input.u8()?)?;
    let previous = input.optional_id()?.map(RoomOperationId::from_bytes);
    input.finish()?;
    Ok((kind, previous))
}

/// The position and operation a chain position key names.
/// The big-endian u64 right after a key's lane chain: a lane anchor's
/// position, or a chain time row's signed time.
fn chain_ordinal(key: &[u8]) -> Result<u64, ScopedRoomError> {
    key.get(LANE_CHAIN_KEY_BYTES..LANE_CHAIN_KEY_BYTES + 8)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_be_bytes)
        .ok_or_else(corrupt)
}

fn position_of(key: &[u8]) -> Result<(u64, RoomOperationId), ScopedRoomError> {
    let mut input = RowReader(key);
    input.take(LANE_CHAIN_KEY_BYTES)?;
    let seq = input.u64()?;
    let operation_id = RoomOperationId::from_bytes(input.id()?);
    input.finish()?;
    Ok((seq, operation_id))
}

/// The anchor an `ANCHORED` or `OPENED` writer-lane operation names, `None`
/// for any other.
fn anchor_of(operation: &SignedRoomScopedOperation) -> Option<RoomScopedAnchor> {
    match decode_room_scoped_writer_anchored(operation) {
        Ok(action) => Some(action.anchor),
        Err(_) => decode_room_scoped_writer_opened(operation)
            .ok()
            .and_then(|action| action.ext.anchor),
    }
}

/// Every head `anchor` names, its Space's then its channel's.
pub(super) fn anchor_heads(anchor: &RoomScopedAnchor) -> Vec<RoomOperationId> {
    let mut heads = anchor.space.as_slice().to_vec();
    heads.extend(anchor.channel.as_slice());
    heads
}

/// The kind, creation time and operation a touch key names.
fn touch_of(key: &[u8]) -> Result<(u8, u64, RoomOperationId), ScopedRoomError> {
    let mut input = RowReader(key);
    input.id()?;
    let kind = input.u8()?;
    let created_at_ms = input.u64()?;
    let operation_id = RoomOperationId::from_bytes(input.id()?);
    input.finish()?;
    Ok((kind, created_at_ms, operation_id))
}

fn refusal_from(bytes: &[u8]) -> Result<u64, ScopedRoomError> {
    let mut input = RowReader(bytes);
    let from_seq = input.u64()?;
    input.finish()?;
    Ok(from_seq)
}

/// The `rev` a [`hub_store::late_unread_key`] key ends with (design section
/// 3.7, M8): its last 8 bytes, big-endian.
fn late_unread_rev(key: &[u8]) -> Result<u64, ScopedRoomError> {
    let bytes: [u8; 8] = key
        .get(key.len().saturating_sub(8)..)
        .and_then(|tail| tail.try_into().ok())
        .ok_or_else(corrupt)?;
    Ok(u64::from_be_bytes(bytes))
}

/// A key-grant row's value (ADR 0055 plan slice S46a,
/// `room_scoped_key_grants`): the lane of the seal carrying the grant, the
/// grant's recipient incarnation and target, and whether the seal has
/// effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeyGrantValue {
    lane_scope: RoomScopeId,
    recipient: RoomOperationId,
    target_account_id: AccountId,
    target_device_generation: u32,
    seal_effective: bool,
}

impl KeyGrantValue {
    fn encode(&self) -> Vec<u8> {
        let mut out = RowWriter::default();
        out.bytes(self.lane_scope.as_bytes());
        out.bytes(self.recipient.as_bytes());
        out.bytes(self.target_account_id.as_bytes());
        out.u32(self.target_device_generation);
        out.flag(self.seal_effective);
        out.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        let mut input = RowReader(bytes);
        let value = Self {
            lane_scope: RoomScopeId::from_bytes(input.id()?),
            recipient: RoomOperationId::from_bytes(input.id()?),
            target_account_id: AccountId::from_bytes(input.id()?),
            target_device_generation: input.u32()?,
            seal_effective: input.flag()?,
        };
        input.finish()?;
        Ok(value)
    }
}

/// Kick cost 1b: one seal's holder row ([`hub_store::seal_holders_key`]):
/// the account that sealed it, whether the seal has effect, and each key it
/// carries as (recipient incarnation, account, device, generation).
pub(super) struct SealHolders {
    pub(super) lane_scope: RoomScopeId,
    pub(super) grantor: AccountId,
    pub(super) effective: bool,
    pub(super) grants: Vec<(RoomOperationId, AccountId, DeviceId, u32)>,
}

impl SealHolders {
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = RowWriter::default();
        out.bytes(self.lane_scope.as_bytes());
        out.bytes(self.grantor.as_bytes());
        out.flag(self.effective);
        out.u32(u32::try_from(self.grants.len()).unwrap_or(u32::MAX));
        for (recipient, account, device, generation) in &self.grants {
            out.bytes(recipient.as_bytes());
            out.bytes(account.as_bytes());
            out.bytes(device.as_bytes());
            out.u32(*generation);
        }
        out.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, ScopedRoomError> {
        let mut input = RowReader(bytes);
        let lane_scope = RoomScopeId::from_bytes(input.id()?);
        let grantor = AccountId::from_bytes(input.id()?);
        let effective = input.flag()?;
        let count = input.u32()? as usize;
        let mut grants = Vec::with_capacity(count.min(4_096));
        for _ in 0..count {
            grants.push((
                RoomOperationId::from_bytes(input.id()?),
                AccountId::from_bytes(input.id()?),
                DeviceId::from_bytes(input.id()?),
                input.u32()?,
            ));
        }
        input.finish()?;
        Ok(Self {
            lane_scope,
            grantor,
            effective,
            grants,
        })
    }
}

/// One grant of a seal as the index rows name it: its recipient incarnation
/// and target, and whether it carries its epoch's history key.
struct SealedGrantRow {
    recipient: RoomOperationId,
    target_account_id: AccountId,
    target_device_id: DeviceId,
    target_device_generation: u32,
    history: bool,
}

/// The epoch `operation`, a `KEYS_SEALED`, seals and its grants in their
/// place order.
fn sealed_grants(
    operation: &SignedRoomScopedOperation,
) -> Result<(ChannelKeyEpochId, Vec<SealedGrantRow>), ScopedRoomError> {
    let action = decode_room_scoped_writer_keys_sealed(operation).map_err(|_| corrupt())?;
    let grants = action
        .groups
        .as_slice()
        .iter()
        .flat_map(|group| {
            group
                .devices
                .as_slice()
                .iter()
                .map(|device| SealedGrantRow {
                    recipient: group.recipient_membership_operation_id,
                    target_account_id: group.target_account_id,
                    target_device_id: device.device_id,
                    target_device_generation: device.device_generation,
                    history: device.wrapped_history_key.is_some(),
                })
        })
        .collect();
    Ok((action.epoch_id, grants))
}

/// One sealed key as its `KEYS_SEALED` seal carries it: a compact grant
/// with its group and grantor (P-KEY-BUNDLE).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SealedKeyGrant {
    pub(super) epoch_id: ChannelKeyEpochId,
    pub(super) audience_root: Option<[u8; 32]>,
    pub(super) grantor: KeyGrantor,
    pub(super) group: CompactKeyGrantGroup,
    pub(super) device: CompactKeyGrantDevice,
}

impl SealedKeyGrant {
    /// The grant at `index` of `operation`, a `KEYS_SEALED`: a grant's
    /// place counts the devices across the groups in order.
    fn of_seal(
        operation: &SignedRoomScopedOperation,
        index: usize,
    ) -> Result<Self, ScopedRoomError> {
        let action = decode_room_scoped_writer_keys_sealed(operation).map_err(|_| corrupt())?;
        let (group, device) = action
            .groups
            .as_slice()
            .iter()
            .flat_map(|group| {
                group
                    .devices
                    .as_slice()
                    .iter()
                    .map(move |device| (group, device))
            })
            .nth(index)
            .ok_or_else(corrupt)?;
        Ok(Self {
            epoch_id: action.epoch_id,
            audience_root: action.ext.audience_root,
            grantor: keys_sealed_grantor(operation),
            group: group.clone(),
            device: device.clone(),
        })
    }

    /// The account that sealed the key.
    pub(super) fn grantor_account_id(&self) -> AccountId {
        self.grantor.account_id
    }
}

/// One sealed epoch key grant that counts (ADR 0055 plan slice S46a): its
/// key-grant row's key, which names it, the account and device it is sealed
/// to, and the grant itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CountedKeyGrant {
    pub(super) key: Vec<u8>,
    pub(super) target_account_id: AccountId,
    pub(super) target_device_id: DeviceId,
    pub(super) target_device_generation: u32,
    pub(super) grant: SealedKeyGrant,
}

/// One key-grant row that counts (see [`counted_key_rows`]): its key, the
/// lane and seal carrying the grant, the grant's place in that seal, and
/// the account, device and device generation it is sealed to.
struct CountedKeyRow {
    key: Vec<u8>,
    lane_scope: RoomScopeId,
    seal: RoomOperationId,
    index: usize,
    target_account_id: AccountId,
    target_device_id: DeviceId,
    target_device_generation: u32,
}

/// Fixed raw row selects a source only after exact recipient/device filtering.
/// No authority, signature or key operation happens during this discovery.
pub(super) fn mirror_grant_source(
    row: &hub_store::MirrorKeyGrantRow,
    state: &GovernanceState,
    epoch: ChannelKeyEpochId,
    account: AccountId,
    device: DeviceId,
    generation: u32,
) -> Result<Option<(RoomScopeId, RoomOperationId)>, ScopedRoomError> {
    let value = KeyGrantValue::decode(row.value())?;
    let mut input = RowReader(row.key());
    let found_epoch = ChannelKeyEpochId::from_bytes(input.id()?);
    let target_device = DeviceId::from_bytes(input.id()?);
    let seal = RoomOperationId::from_bytes(input.id()?);
    input.take(2)?;
    input.finish()?;
    if found_epoch != epoch || target_device != device {
        return Err(corrupt());
    }
    if !value.seal_effective
        || value.target_account_id != account
        || value.target_device_generation != generation
        || !state.incarnation_effective(value.target_account_id, value.recipient)
    {
        return Ok(None);
    }
    Ok(Some((value.lane_scope, seal)))
}

/// Reuses the exact canonical seal decoder and corroborates EVERY raw selector.
/// The operation is subsequently signature-verified against captured authority.
#[expect(
    clippy::too_many_arguments,
    reason = "The retained grant is checked against its current account, device generation, channel, epoch and signed source."
)]
pub(super) fn mirror_grant_from_source(
    row: &hub_store::MirrorKeyGrantRow,
    state: &GovernanceState,
    epoch: ChannelKeyEpochId,
    account: AccountId,
    device: DeviceId,
    generation: u32,
    channel: RoomChannelId,
    operation: &SignedRoomScopedOperation,
) -> Result<CountedKeyGrant, ScopedRoomError> {
    let Some((scope, seal)) = mirror_grant_source(row, state, epoch, account, device, generation)?
    else {
        return Err(corrupt());
    };
    let root = state
        .is_space_line_epoch(epoch)
        .then(|| state.audience_binding(epoch))
        .flatten()
        .filter(|binding| {
            state
                .channel_key_epochs(channel)
                .any(|e| e.audience.is_some_and(|b| b.root_id == binding.root_id))
        });
    if operation.unsigned.operation_id != seal
        || derive_room_scope_id(&operation.unsigned.id_body.scope)? != scope
        || operation.unsigned.id_body.scope.room_id != state.room_id()
        || (operation.unsigned.id_body.scope.channel_id != Some(channel) && root.is_none())
        || operation.unsigned.id_body.scope.kind != hub_core::room_scope::RoomScopeKind::WRITER_LANE
    {
        return Err(corrupt());
    }
    let value = KeyGrantValue::decode(row.value())?;
    let index = usize::from(u16::from_be_bytes(
        row.key()[96..98].try_into().map_err(|_| corrupt())?,
    ));
    let (actual_epoch, selectors) = sealed_grants(operation)?;
    let selected = selectors.get(index).ok_or_else(corrupt)?;
    if actual_epoch != epoch
        || selected.recipient != value.recipient
        || selected.target_account_id != value.target_account_id
        || selected.target_device_id != device
        || selected.target_device_generation != generation
    {
        return Err(corrupt());
    }
    let grant = SealedKeyGrant::of_seal(operation, index)?;
    if root.is_some_and(|binding| grant.audience_root != Some(binding.root_id)) {
        return Err(corrupt());
    }
    Ok(CountedKeyGrant {
        key: row.key().to_vec(),
        target_account_id: account,
        target_device_id: device,
        target_device_generation: generation,
        grant,
    })
}

/// Every key-grant row of `epoch_id` whose grant counts in `state`, the
/// room's governance -- its seal has effect and its recipient incarnation
/// does -- sealed to `device_id`, or to any device for `None`, in key order:
/// by device, then by the seal's operation id, then by the grant's place in
/// the seal (see the module doc's "Sealed keys"). One range read of the
/// epoch's key-grant rows; no operation is read.
fn counted_key_rows(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
    device_id: Option<DeviceId>,
) -> Result<Vec<CountedKeyRow>, ScopedRoomError> {
    let (low, high) = device_id.map_or(
        (DeviceId::from_bytes(ZERO_ID), DeviceId::from_bytes(MAX_ID)),
        |device_id| (device_id, device_id),
    );
    let (start, end) = (
        key_grants_key(epoch_id, low, RoomOperationId::from_bytes(ZERO_ID), 0),
        key_grants_key(
            epoch_id,
            high,
            RoomOperationId::from_bytes(MAX_ID),
            u16::MAX,
        ),
    );
    let mut counted = Vec::new();
    for (key, value) in store.room_scoped_index_range(Table::KeyGrants, &start, &end, usize::MAX)? {
        let value = KeyGrantValue::decode(&value)?;
        if !value.seal_effective
            || !state.incarnation_effective(value.target_account_id, value.recipient)
        {
            continue;
        }
        let mut key_input = RowReader(&key);
        key_input.id()?;
        let target_device_id = DeviceId::from_bytes(key_input.id()?);
        let seal = RoomOperationId::from_bytes(key_input.id()?);
        let index: [u8; 2] = key_input.take(2)?.try_into().map_err(|_| corrupt())?;
        let index = usize::from(u16::from_be_bytes(index));
        key_input.finish()?;
        counted.push(CountedKeyRow {
            key,
            lane_scope: value.lane_scope,
            seal,
            index,
            target_account_id: value.target_account_id,
            target_device_id,
            target_device_generation: value.target_device_generation,
        });
    }
    Ok(counted)
}

/// Every (account, device, device generation) a key of `epoch_id` that
/// counts in `state` is sealed to, one per key, in seal order (ADR 0055
/// plan slice S46a): who holds the epoch's key, read from the seals' holder
/// rows alone, never from the seals -- what every holder check needs
/// (P-SPACE-SCALE R-SPACE-1 A). A key counts when its seal has effect, its
/// recipient incarnation does, and -- review finding 2 -- its sealer may
/// vouch for it: an account holding `manage_channels` now, or the key's own
/// account sealing its own devices. A
/// member who seals junk to another leaves that one unsealed, for a
/// `manage_channels` holder to seal. A seal
/// a device said its key does not open (`super::key_wanted`) is left out
/// for that device.
pub(super) fn counted_key_holders(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
) -> Result<Vec<(AccountId, DeviceId, u32)>, ScopedRoomError> {
    let mut holders = counted_key_holders_exact(store, state, epoch_id)?;
    if let Some(binding) = state
        .audience_binding(epoch_id)
        .filter(|b| b.epoch != epoch_id)
    {
        holders.extend(counted_key_holders_exact(store, state, binding.epoch)?);
    }
    Ok(holders)
}

pub(super) fn counted_key_holders_exact(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
) -> Result<Vec<(AccountId, DeviceId, u32)>, ScopedRoomError> {
    Ok(sealed_key_holders_exact(store, state, epoch_id, None)?
        .into_iter()
        .map(|(account, device, generation, _)| (account, device, generation))
        .collect())
}

/// Audit 2026-12-10 HIGH-1: every (account, device, device generation) a key of `epoch_id`
/// is sealed to in `state` by a seal with effect, its recipient incarnation with effect and
/// its device not having said it does not open (`super::key_wanted`), whose sealer either may
/// vouch for it -- the key counts ([`counted_key_holders`]), the last field true -- or reads
/// `channel_id` now: a member's seal, which no other account counts (review finding 2) but
/// whose recipient opens it against the announcement's commitment. What a sweep that seals
/// another account's devices without `manage_channels` takes for held, so that the first such
/// seal is not authored again by every member after it.
pub(super) fn claimed_key_holders(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
    channel_id: RoomChannelId,
) -> Result<Vec<(AccountId, DeviceId, u32, bool)>, ScopedRoomError> {
    let mut holders = sealed_key_holders_exact(store, state, epoch_id, Some(channel_id))?;
    if let Some(binding) = state
        .audience_binding(epoch_id)
        .filter(|b| b.epoch != epoch_id)
    {
        holders.extend(sealed_key_holders_exact(
            store,
            state,
            binding.epoch,
            Some(channel_id),
        )?);
    }
    Ok(holders)
}

/// [`counted_key_holders_exact`] with whether each key counts, and -- for `reader_channel` --
/// beside the counted keys, those a member reading that channel sealed
/// ([`claimed_key_holders`]).
fn sealed_key_holders_exact(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
    reader_channel: Option<RoomChannelId>,
) -> Result<Vec<(AccountId, DeviceId, u32, bool)>, ScopedRoomError> {
    let (start, end) = (
        seal_holders_key(epoch_id, RoomOperationId::from_bytes(ZERO_ID)),
        seal_holders_key(epoch_id, RoomOperationId::from_bytes(MAX_ID)),
    );
    let vouches = |grantor: AccountId, target: AccountId| {
        grantor == target || super::epoch_rotation::may_rotate(state, grantor)
    };
    let disowned = super::key_wanted::disowned(store, epoch_id)?;
    let mut holders = Vec::new();
    for (key, value) in
        store.room_scoped_index_range(Table::SealHolders, &start, &end, usize::MAX)?
    {
        let seal = RoomOperationId::from_bytes(
            key.get(32..64)
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(corrupt)?,
        );
        let row = SealHolders::decode(&value)?;
        if !row.effective {
            continue;
        }
        let reads = reader_channel
            .is_some_and(|channel| state.channel_lane_basis(channel, row.grantor).is_some());
        for (recipient, account, device, generation) in row.grants {
            if !state.incarnation_effective(account, recipient)
                || disowned.contains(&(device, generation, seal))
            {
                continue;
            }
            let counts = vouches(row.grantor, account);
            if counts || reads {
                holders.push((account, device, generation, counts));
            }
        }
    }
    Ok(holders)
}

/// The seals of `epoch` whose holder rows carry a key to `device` at
/// `generation`, whether or not it counts (`super::key_wanted`).
pub(super) fn seals_to_device(
    store: &Store,
    epoch: ChannelKeyEpochId,
    device: DeviceId,
    generation: u32,
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    let (start, end) = (
        seal_holders_key(epoch, RoomOperationId::from_bytes(ZERO_ID)),
        seal_holders_key(epoch, RoomOperationId::from_bytes(MAX_ID)),
    );
    let mut seals = Vec::new();
    for (key, value) in
        store.room_scoped_index_range(Table::SealHolders, &start, &end, usize::MAX)?
    {
        let row = SealHolders::decode(&value)?;
        if row
            .grants
            .iter()
            .any(|(_, _, held, held_generation)| *held == device && *held_generation == generation)
        {
            seals.push(RoomOperationId::from_bytes(
                key.get(32..64)
                    .and_then(|bytes| bytes.try_into().ok())
                    .ok_or_else(corrupt)?,
            ));
        }
    }
    Ok(seals)
}

/// Whether a key of `epoch` that counts ([`counted_key_holders`]) reaches
/// `account`'s `device` at `generation`.
pub(super) fn counted_account_device_holds(
    store: &Store,
    state: &GovernanceState,
    epoch: ChannelKeyEpochId,
    account: AccountId,
    device: DeviceId,
    generation: u32,
) -> Result<bool, ScopedRoomError> {
    Ok(counted_key_holders(store, state, epoch)?.contains(&(account, device, generation)))
}

/// Every grant of `epoch_id` that counts in `state`, the room's governance
/// -- sealed to `device_id`, or to any device for `None` -- in the order of
/// [`counted_key_rows`], with the grant itself, to open: one range read of
/// the epoch's key-grant rows and one read and decode of the seal carrying
/// each counting grant. Who holds a key is [`counted_key_holders`]'s, which
/// reads no seal.
pub(super) fn counted_key_grants(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
    device_id: Option<DeviceId>,
) -> Result<Vec<CountedKeyGrant>, ScopedRoomError> {
    let mut grants = counted_key_grants_exact(store, state, epoch_id, device_id)?;
    if let Some(binding) = state
        .audience_binding(epoch_id)
        .filter(|b| b.epoch != epoch_id)
    {
        grants.extend(
            counted_key_grants_exact(store, state, binding.epoch, device_id)?
                .into_iter()
                .filter(|g| g.grant.audience_root == Some(binding.root_id)),
        );
    }
    Ok(grants)
}

pub(super) fn counted_key_grants_exact(
    store: &Store,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
    device_id: Option<DeviceId>,
) -> Result<Vec<CountedKeyGrant>, ScopedRoomError> {
    let mut counted = Vec::new();
    // Kick cost 1b: other accounts' keys have no key-grant row; every key
    // is read from the seals' holder rows.
    if device_id.is_none() {
        let (start, end) = (
            seal_holders_key(epoch_id, RoomOperationId::from_bytes(ZERO_ID)),
            seal_holders_key(epoch_id, RoomOperationId::from_bytes(MAX_ID)),
        );
        for (key, value) in
            store.room_scoped_index_range(Table::SealHolders, &start, &end, usize::MAX)?
        {
            let seal = RoomOperationId::from_bytes(
                key.get(32..64)
                    .and_then(|bytes| bytes.try_into().ok())
                    .ok_or_else(corrupt)?,
            );
            let row = SealHolders::decode(&value)?;
            if !row.effective {
                continue;
            }
            let mut operation = None;
            for (index, (recipient, account, device, generation)) in
                row.grants.into_iter().enumerate()
            {
                if !state.incarnation_effective(account, recipient) {
                    continue;
                }
                if operation.is_none() {
                    #[cfg(test)]
                    KEYS_SEALED_READS.with(|reads| reads.set(reads.get() + 1));
                    operation = Some(
                        store
                            .room_scoped_durable_operation(row.lane_scope, seal)?
                            .ok_or_else(corrupt)?,
                    );
                }
                let Some(operation) = &operation else {
                    continue;
                };
                let place = u16::try_from(index).map_err(|_| corrupt())?;
                counted.push(CountedKeyGrant {
                    key: key_grants_key(epoch_id, device, seal, place).to_vec(),
                    target_account_id: account,
                    target_device_id: device,
                    target_device_generation: generation,
                    grant: SealedKeyGrant::of_seal(operation, index)?,
                });
            }
        }
        return Ok(counted);
    }
    for row in counted_key_rows(store, state, epoch_id, device_id)? {
        #[cfg(test)]
        KEYS_SEALED_READS.with(|reads| reads.set(reads.get() + 1));
        let operation = store
            .room_scoped_durable_operation(row.lane_scope, row.seal)?
            .ok_or_else(corrupt)?;
        let grant = SealedKeyGrant::of_seal(&operation, row.index)?;
        counted.push(CountedKeyGrant {
            key: row.key,
            target_account_id: row.target_account_id,
            target_device_id: row.target_device_id,
            target_device_generation: row.target_device_generation,
            grant,
        });
    }
    Ok(counted)
}

#[cfg(test)]
thread_local! {
    /// Test-only: the seals [`counted_key_grants`] read and decoded on this
    /// thread since the last [`take_keys_sealed_reads`] (P-SPACE-SCALE
    /// R-SPACE-1's cost guard).
    static KEYS_SEALED_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Test-only: the seals [`counted_key_grants`] read and decoded on this
/// thread since the last call, starting the count afresh.
#[cfg(test)]
pub(super) fn take_keys_sealed_reads() -> u64 {
    KEYS_SEALED_READS.with(|reads| reads.replace(0))
}

/// Applies the room's queued fallout (design section 5.8) in transactions of at
/// most [`DRAIN_CHUNK_ROWS`] rows each until the queue is empty. Run under
/// the room lock after every admission and authored commit, and before
/// them, which finishes a queue a crash left behind. Every row it writes is
/// derived again from the queue it removes, so it does not wait for the
/// disk: a durable commit here would also put a relayed admission before it
/// on disk, which its sender never asked for.
pub(super) fn drain(app: &HubApp, room_id: RoomId) -> Result<(), ScopedRoomError> {
    let mut own_read_candidates = BTreeSet::new();
    #[cfg(test)]
    let mut transactions = 0_usize;
    loop {
        #[cfg(test)]
        {
            if app
                .scoped_room_runtime
                .index_knobs()
                .drain_transactions()
                .is_some_and(|limit| transactions >= limit)
            {
                return Ok(());
            }
            transactions += 1;
        }
        let mut batch = IndexBatch::new(app, room_id);
        let emptied = batch.run_fallout(drain_chunk_rows(app))?;
        batch.settle_counters()?;
        own_read_candidates.extend(batch.own_read_candidates);
        let delta = batch.rows.into_delta(app);
        #[cfg(test)]
        app.scoped_room_runtime
            .index_knobs()
            .note_drain(delta.len());
        if !delta.is_empty() {
            app.store().commit_room_scoped_index_deferred(&delta)?;
        }
        if emptied {
            reconcile_own_read_through(
                app,
                room_id,
                &own_read_candidates.into_iter().collect::<Vec<_>>(),
                &BTreeSet::new(),
            )?;
            // OR-3: what the room held back until now is released by the
            // admission that finds it due, under the lock it holds. A failure
            // leaves it held for the next one, never failing this drain.
            if app
                .scoped_room_runtime
                .content_due_by(room_id, governance::content_clock_ms(app)?)
                && let Err(error) = release_due_held(app, room_id)
            {
                tracing::warn!(
                    room = ?room_id,
                    ?error,
                    "scoped index: showing content that came due failed; trying again later"
                );
            }
            return Ok(());
        }
    }
}

/// OR-3: the IndexMeta key family of the content a room holds back as not
/// due ([`ContentStanding::NotDue`]), by its signed time: room ++ tag ++
/// time ++ operation, so what is due at a time is one range from the start.
const NOT_DUE_TAG: u8 = 0x75;
const NOT_DUE_KEY_BYTES: usize = 32 + 1 + 8 + 32;

fn not_due_key(room: RoomId, created_at_ms: u64, operation_id: RoomOperationId) -> Vec<u8> {
    let mut key = Vec::with_capacity(NOT_DUE_KEY_BYTES);
    key.extend(room.as_bytes());
    key.push(NOT_DUE_TAG);
    key.extend(created_at_ms.to_be_bytes());
    key.extend(operation_id.as_bytes());
    key
}

/// The signed time and operation a [`not_due_key`] names.
fn not_due_of(key: &[u8]) -> Result<(u64, RoomOperationId), ScopedRoomError> {
    if key.len() != NOT_DUE_KEY_BYTES {
        return Err(corrupt());
    }
    let created_at_ms = key
        .get(33..41)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_be_bytes)
        .ok_or_else(corrupt)?;
    let operation_id = key
        .get(41..)
        .and_then(|bytes| bytes.try_into().ok())
        .map(RoomOperationId::from_bytes)
        .ok_or_else(corrupt)?;
    Ok((created_at_ms, operation_id))
}

/// R5-D-01: the IndexMeta key family of a channel's edits by their own
/// signed time: room ++ tag ++ channel ++ time ++ edit, valued with the
/// create it edits, so the review queue finds a recent edit of an old
/// message with one range read from its window's start.
const EDIT_TIME_TAG: u8 = 0x76;
const EDIT_TIME_KEY_BYTES: usize = 32 + 1 + 32 + 8 + 32;

fn edit_time_key(
    room: RoomId,
    channel: RoomChannelId,
    created_at_ms: u64,
    operation_id: RoomOperationId,
) -> Vec<u8> {
    let mut key = Vec::with_capacity(EDIT_TIME_KEY_BYTES);
    key.extend(room.as_bytes());
    key.push(EDIT_TIME_TAG);
    key.extend(channel.as_bytes());
    key.extend(created_at_ms.to_be_bytes());
    key.extend(operation_id.as_bytes());
    key
}

/// R5-D-01: puts, when `shown`, or deletes the time rows ([`edit_time_key`])
/// of every edit of `target`, a create of `channel_id`, this device stores:
/// they stand while the message shows, so a deleted, lost or purged
/// message's edits never take the review queue's reads.
pub(super) fn edit_times(
    rows: &mut Rows<'_>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    target: RoomOperationId,
    shown: bool,
) -> Result<(), ScopedRoomError> {
    let kind = ContentKind::Edit.code();
    let (start, end) = (
        touches_key(target, kind, 0, RoomOperationId::from_bytes(ZERO_ID)),
        touches_key(target, kind, u64::MAX, RoomOperationId::from_bytes(MAX_ID)),
    );
    for (key, _) in rows.range(Table::Touches, &start, &end, usize::MAX)? {
        let (_, created_at_ms, edit) = touch_of(&key)?;
        let row = edit_time_key(room_id, channel_id, created_at_ms, edit);
        if shown {
            rows.put(Table::IndexMeta, &row, target.as_bytes().to_vec());
        } else {
            rows.delete(Table::IndexMeta, &row);
        }
    }
    Ok(())
}

/// R5-D-01: the creates whose edits in `channel_id` this device stores signed
/// at or after `oldest_ms`, newest edit first, at most `limit` edits read: a
/// create once per edit.
pub(super) fn edited_since(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
    oldest_ms: u64,
    limit: usize,
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    let (start, end) = (
        edit_time_key(
            room_id,
            channel_id,
            oldest_ms,
            RoomOperationId::from_bytes(ZERO_ID),
        ),
        edit_time_key(
            room_id,
            channel_id,
            u64::MAX,
            RoomOperationId::from_bytes(MAX_ID),
        ),
    );
    store
        .room_scoped_index_range_reverse(Table::IndexMeta, &start, &end, limit)?
        .into_iter()
        .map(|(_, value)| {
            <[u8; 32]>::try_from(value.as_slice())
                .map(RoomOperationId::from_bytes)
                .map_err(|_| corrupt())
        })
        .collect()
}

/// OR-3: the earliest signed time of the content `room_id` holds back as not
/// due, `None` while it holds none: one row read.
pub(super) fn next_due(store: &Store, room_id: RoomId) -> Result<Option<u64>, ScopedRoomError> {
    let (start, end) = (
        not_due_key(room_id, 0, RoomOperationId::from_bytes(ZERO_ID)),
        not_due_key(room_id, u64::MAX, RoomOperationId::from_bytes(MAX_ID)),
    );
    store
        .room_scoped_index_range(Table::IndexMeta, &start, &end, 1)?
        .first()
        .map(|(key, _)| not_due_of(key).map(|(created_at_ms, _)| created_at_ms))
        .transpose()
}

/// OR-3: judges again everything `room_id` holds back as not due that is due
/// at this device's clock -- in transactions of at most [`DUE_RELEASE_ROWS`]
/// operations, oldest first -- so each lists, counts, derives and takes
/// effect as any other content; then drains what that queued, notes the
/// room's next due time and tells the channels that changed. Run under the
/// room lock.
pub(super) fn release_due_held(app: &HubApp, room_id: RoomId) -> Result<(), ScopedRoomError> {
    let mut channels = BTreeSet::new();
    loop {
        let mut batch = IndexBatch::new(app, room_id);
        let bound = batch.due_bound()?;
        let (start, end) = (
            not_due_key(room_id, 0, RoomOperationId::from_bytes(ZERO_ID)),
            not_due_key(room_id, bound, RoomOperationId::from_bytes(MAX_ID)),
        );
        let due = batch
            .rows
            .range(Table::IndexMeta, &start, &end, DUE_RELEASE_ROWS)?;
        if due.is_empty() {
            break;
        }
        let more = due.len() == DUE_RELEASE_ROWS;
        for (key, _) in due {
            let (_, operation_id) = not_due_of(&key)?;
            if let Some(row) = batch.content(operation_id)? {
                channels.insert(row.chain.lane.channel_id);
            }
            batch.recompute(operation_id)?;
            batch.rows.delete(Table::IndexMeta, &key);
        }
        batch.settle_counters()?;
        let delta = batch.rows.into_delta(app);
        app.store().commit_room_scoped_index(&delta)?;
        if !more {
            break;
        }
    }
    app.scoped_room_runtime
        .set_content_due(room_id, next_due(app.store(), room_id)?);
    if !channels.is_empty() {
        drain(app, room_id)?;
        derived::publish_channels(app, room_id, &channels, &BTreeSet::new());
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct PermissionChunk {
    pub(super) pending: bool,
    pub(super) channels: BTreeSet<RoomChannelId>,
    /// This chunk cleared the room's last permission marker: what the
    /// pending buffer took while it stood is judged again at once.
    pub(super) settled: bool,
}
/// One owned, resumable permission chunk. Caller holds the room owner lock.
/// Queue/markers/cursors and source-sensitive rows land in one deferred writer.
pub(super) fn reconcile_permission_chunk(
    app: &HubApp,
    room_id: RoomId,
) -> Result<PermissionChunk, ScopedRoomError> {
    let mut batch = IndexBatch::new(app, room_id);
    if !batch.permission_work_pending()? {
        return Ok(PermissionChunk::default());
    }
    batch.permission_reconciling = true;
    batch.rows.bounded_budget = Some(std::cell::Cell::new(
        hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    ));
    let empty = batch.run_fallout(drain_chunk_rows(app))?;
    let mut channels = BTreeSet::new();
    if empty {
        let (start, end) = permission_marker_range(room_id);
        for (key, _) in batch
            .rows
            .range(Table::IndexMeta, &start, &end, PERMISSION_PAIR_CHUNK)?
        {
            if key.len() == 65 {
                channels.insert(RoomChannelId::from_bytes(
                    key[33..].try_into().map_err(|_| corrupt())?,
                ));
            }
            batch.rows.delete(Table::IndexMeta, &key);
        }
    }
    batch.settle_counters()?;
    let pending = batch.permission_work_pending()?;
    if !pending {
        // Content admitted while a marker stood waits on no operation that
        // could wake it: the whole buffer is judged by the next admission,
        // which the caller starts at once (`ScopedRoomUseCases::settle_permissions`,
        // the decrypt worker).
        app.scoped_room_runtime.request_pending_sweep(room_id);
    }
    let own = batch
        .own_read_candidates
        .iter()
        .copied()
        .collect::<Vec<_>>();
    app.store()
        .commit_room_scoped_index_deferred(&batch.rows.into_delta(app))?;
    if !pending {
        // A room-wide marker can finish without changing a channel row. History
        // waiters still need to learn that their permission fence is now clear.
        app.scoped_room_runtime
            .history_backfill()
            .index_room_ready(app, room_id);
        reconcile_own_read_through(app, room_id, &own, &BTreeSet::new())?;
    }
    Ok(PermissionChunk {
        pending,
        channels,
        settled: !pending,
    })
}

/// Test-only: forces the old Space-wide permission walk after the subject
/// path has run, so a test can compare the rows both leave behind.
#[cfg(test)]
pub(super) fn force_space_wide_permission_walk(
    app: &HubApp,
    room_id: RoomId,
) -> Result<(), ScopedRoomError> {
    let mut batch = IndexBatch::new(app, room_id);
    batch.defer_permission_scope(None, false)?;
    app.store()
        .commit_room_scoped_index_deferred(&batch.rows.into_delta(app))?;
    Ok(())
}

/// How long a write reconciles the permission work it would wait on, chunk by
/// chunk, before it is refused as waiting ([`settle_permissions_held`]). One
/// chunk writes at most a drain budget of rows; on a desktop disk it commits in
/// a few to tens of milliseconds, so this lets a Space whose content fits a few
/// dozen chunks write at once after an Everyone change, while a write never
/// holds the room lock for longer than a user would wait for a send.
pub(super) const PERMISSION_SETTLE_BUDGET: std::time::Duration =
    std::time::Duration::from_millis(1_000);

/// Which owned permission work a foreground action needs.
#[derive(Clone, Copy)]
pub(super) enum PermissionTarget {
    /// A new channel needs the room-wide work, not unrelated channel work.
    Global,
    Channel(RoomChannelId),
    /// Roles and removals can seal or rotate keys in every channel.
    All,
}

impl PermissionTarget {
    pub(super) fn pending(self, store: &Store, room: RoomId) -> Result<bool, ScopedRoomError> {
        if !index_ready(store, room) {
            return Ok(true);
        }
        match self {
            Self::Global => permission_target_dirty(store, room, None),
            Self::Channel(channel) => permission_target_dirty(store, room, Some(channel)),
            Self::All => {
                let (start, end) = permission_marker_range(room);
                Ok(!store
                    .room_scoped_index_range(Table::IndexMeta, &start, &end, 1)?
                    .is_empty())
            }
        }
    }
}

/// Foreground work uses the same durable chunks as the worker, under the room
/// owner. The deadline is shared across upgrades and permission reconciliation.
/// A timeout leaves resumable cursors and signs no user operation.
pub(super) fn settle_permissions_held(
    app: &HubApp,
    room_id: RoomId,
    target: PermissionTarget,
    budget: std::time::Duration,
) -> Result<bool, ScopedRoomError> {
    let started = std::time::Instant::now();
    let mut settled = false;
    while target.pending(app.store(), room_id)? {
        if started.elapsed() >= budget {
            return Err(ScopedRoomError::Pending { missing: 0 });
        }
        if !reconcile_index_upgrade_chunk(app, room_id)? {
            continue;
        }
        let chunk = reconcile_permission_chunk(app, room_id)?;
        derived::publish_channels(app, room_id, &chunk.channels, &BTreeSet::new());
        settled |= chunk.settled;
    }
    Ok(settled)
}

/// Whether a write in `channel` (see [`settle_permissions_held`]) of `room_id`
/// waits on permission work: the Space's marker, or the channel's own.
pub(super) fn permission_target_dirty(
    store: &Store,
    room_id: RoomId,
    channel: Option<RoomChannelId>,
) -> Result<bool, ScopedRoomError> {
    match channel {
        Some(channel) => permission_scope_dirty(store, room_id, channel),
        None => Ok(store
            .room_scoped_index_get(Table::IndexMeta, &permission_marker_key(room_id, None))?
            .is_some()),
    }
}

/// Whether `operation`, a writer-lane operation, lies at or above its
/// chain's refusal marker (design section 3.2): refused at once, before its
/// signature is checked.
pub(super) fn refused(
    store: &Store,
    operation: &SignedRoomScopedOperation,
) -> Result<bool, ScopedRoomError> {
    let body = &operation.unsigned.id_body;
    if body.scope.kind != RoomScopeKind::WRITER_LANE {
        return Ok(false);
    }
    let lane_scope = derive_room_scope_id(&body.scope)?;
    let key = refusals_key(
        lane_scope,
        body.author_device_id,
        body.author_device_generation,
    );
    Ok(match store.room_scoped_index_get(Table::Refusals, &key)? {
        Some(raw) => body.author_seq >= refusal_from(&raw)?,
        None => false,
    })
}

/// Refuses, before it is committed, a writer-lane operation this device
/// authors that its index would not show (design section 3.2): one refused for
/// good or above its store bound, one waiting, one without effect or held,
/// and an edit, reaction or tombstone that would not take effect on the
/// message it names -- each with the reason the fold would give.
pub(super) fn require_content(
    app: &HubApp,
    room_id: RoomId,
    operation: &SignedRoomScopedOperation,
) -> Result<(), ScopedRoomError> {
    let mut batch = IndexBatch::new(app, room_id);
    let row = match batch.judge(operation)? {
        ContentJudgment::Store(row) => row,
        ContentJudgment::Pending(missing) => {
            return Err(ScopedRoomError::Pending {
                missing: missing.len(),
            });
        }
        ContentJudgment::Reject(reason) => return Err(ScopedRoomError::Rejected(reason)),
        // A chain refused above its store floor was cut there.
        ContentJudgment::Refused { .. } => {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::AfterDenialCutoff,
            ));
        }
        ContentJudgment::HostileCapacity => {
            return Err(ScopedRoomError::HostileChainCapacity {
                limit: HOSTILE_RETAINED_ROWS,
            });
        }
    };
    batch.require_shown(operation, &row)
}

/// Whether `lane`'s chain holds an `OPENED` (design section 3.6): one point read.
/// The anchor `lane`'s operations are written under from its last recorded
/// `ANCHORED` on (P-SPACE-AUTHZ), with its position, and when that operation
/// was created; `None` before its first. One read of the chain's last anchor
/// row.
pub(super) fn lane_anchor_at(
    store: &Store,
    room_id: RoomId,
    lane: LaneChainId,
    seq: u64,
) -> Result<Option<(u64, RoomScopedAnchor, u64)>, ScopedRoomError> {
    let chain = IndexChain::of(room_id, lane)?;
    let (start, end) = chain.positions(0, seq);
    let Some((key, value)) = store
        .room_scoped_index_range_reverse(Table::LaneAnchors, &start, &end, 1)?
        .pop()
    else {
        return Ok(None);
    };
    let (anchor_seq, operation_id) = position_of(&key)?;
    let created_at_ms = history_position_time(store, operation_id)?.ok_or_else(corrupt)?;
    Ok(Some((
        anchor_seq,
        decode_canonical_body::<RoomScopedAnchor>(&value)?,
        created_at_ms,
    )))
}

/// What sync compares and lists for `lane_scope` when one of its chains is
/// forked (S3): `None` while none is, so the store's heads serve.
pub(super) struct LaneSyncHeads {
    /// What the topic's heads digest hashes for the scope.
    pub(super) digest: Vec<RoomOperationId>,
    /// What a heads frame lists for the scope.
    pub(super) listed: Vec<RoomOperationId>,
}

/// S3: a forked lane chain contributes its floor, never the forks above it,
/// so peers holding different forks compare equal; once it goes on above its
/// fork top (never-brick SP-6), it contributes that tip too, so the healed
/// continuation syncs as any linear chain's. A chain without a fork
/// contributes its tip. `None` while no chain of the scope is forked.
pub(super) fn lane_sync_heads(
    store: &Store,
    room_id: RoomId,
    lane_scope: RoomScopeId,
) -> Result<Option<LaneSyncHeads>, ScopedRoomError> {
    let (start, end) = (
        lane_chain_key(lane_scope, DeviceId::from_bytes(ZERO_ID), 0),
        lane_chain_key(lane_scope, DeviceId::from_bytes(MAX_ID), u32::MAX),
    );
    let chains =
        store.room_scoped_index_range(Table::Chains, &start, &end, MAX_LANE_FORK_HEADS + 8)?;
    let mut forked = false;
    let mut digest = Vec::new();
    let mut listed = Vec::new();
    for (key, value) in chains {
        let (chain, state) = ChainState::decode(&key, &value)?;
        if let Some(floor) = state.fork_floor {
            forked = true;
            let (start, end) = chain.positions(floor, floor);
            for (key, _) in store.room_scoped_index_range(Table::ChainPositions, &start, &end, 2)? {
                listed.push(position_of(&key)?.1);
            }
            let mut material = Vec::with_capacity(32 + 32 + 4 + 8);
            material.extend_from_slice(lane_scope.as_bytes());
            material.extend_from_slice(chain.lane.device_id.as_bytes());
            material.extend_from_slice(&chain.lane.device_generation.to_be_bytes());
            material.extend_from_slice(&floor.to_be_bytes());
            digest.push(RoomOperationId::from_bytes(blake3::derive_key(
                "hub.sync.forked-chain.v1",
                &material,
            )));
            let top = store
                .room_scoped_index_get(Table::IndexMeta, &fork_top_key(room_id, &chain))?
                .as_deref()
                .and_then(decode_fork_top);
            if let (Some(top), Some((tip_seq, tip))) = (top, state.tip)
                && tip_seq > top
            {
                digest.push(tip);
                listed.push(tip);
            }
        } else if let Some((_, tip)) = state.tip {
            digest.push(tip);
            listed.push(tip);
        }
    }
    if !forked {
        return Ok(None);
    }
    digest.sort_unstable();
    digest.dedup();
    listed.sort_unstable();
    listed.dedup();
    Ok(Some(LaneSyncHeads { digest, listed }))
}

/// The bounded writer-chain context shared by full and ranged-history readers.
pub(super) fn revision_anchor(
    app: &HubApp,
    room: RoomId,
    revision: RoomOperationId,
) -> Result<Option<(RoomScopedAnchor, u64)>, ScopedRoomError> {
    let row = IndexBatch::new(app, room)
        .content(revision)?
        .ok_or(ScopedRoomError::Pending { missing: 1 })?;
    Ok(lane_anchor_at(app.store(), room, row.chain.lane, row.seq)?
        .map(|(_, anchor, created_at_ms)| (anchor, created_at_ms)))
}

pub(super) fn lane_open(
    store: &Store,
    room_id: RoomId,
    lane: LaneChainId,
) -> Result<bool, ScopedRoomError> {
    let chain = IndexChain::of(room_id, lane)?;
    Ok(
        match store.room_scoped_index_get(Table::Chains, &chain.key())? {
            Some(raw) => ChainState::decode(&chain.key(), &raw)?.1.opened,
            None => false,
        },
    )
}

/// One message as the index shows it to its channel's authors (see
/// [`ScopedRoomUseCases::indexed_message`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IndexedMessage {
    /// The identity its create binds.
    pub(super) identity: RoomScopedMessageIdBody,
    pub(super) author_account_id: AccountId,
    /// Whether a tombstone with effect names it.
    pub(super) deleted: bool,
}

impl ScopedRoomUseCases {
    /// The message `create_operation_id` creates in `channel_id`, when this
    /// device stores that create with effect and shows it (ADR 0055 plan
    /// slice S46d, design section 3.6): what an edit or a tombstone binds, read
    /// from its content and message rows. `None` for any other operation,
    /// and for a create this device does not store, gave no effect, holds or
    /// a moderation rule covers (P-MODERATION-SCALE).
    pub(super) fn indexed_message(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<Option<IndexedMessage>, ScopedRoomError> {
        let mut batch = IndexBatch::new(&self.app, room_id);
        let Some(create) = batch.content(create_operation_id)? else {
            return Ok(None);
        };
        if create.kind != ContentKind::Create
            || create.chain.lane.channel_id != channel_id
            || create.standing != ContentStanding::Effective
        {
            return Ok(None);
        }
        if !batch.listing(create_operation_id, &create)?.shown {
            return Ok(None);
        }
        let operation = batch
            .operation(create.chain.lane_scope, create_operation_id)?
            .ok_or_else(corrupt)?;
        let publication = decode_scoped_channel_publication(&operation)?;
        let Some(identity) = publication.commitment.identity.message else {
            return Ok(None);
        };
        let message = batch.message(create_operation_id, &create)?;
        Ok(Some(IndexedMessage {
            identity,
            author_account_id: create.chain.lane.account_id,
            deleted: message.tombstones > 0,
        }))
    }
}

/// ADR 0062 F4: the creates `device` (a device id and generation) signed in the writer lane
/// `lane_scope` at or after `since_ms` that this device shows and no tombstone deletes, newest
/// first: what removing that device may clean up. Walks the device's own chain down from its
/// tip, a window of positions at a time, and stops at the first window older than `since_ms`;
/// it never reads the channel's other lanes.
pub(super) fn device_creates_since(
    app: &HubApp,
    room_id: RoomId,
    lane_scope: RoomScopeId,
    device: (DeviceId, u32),
    since_ms: u64,
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    const WINDOW: u64 = 64;
    let store = app.store();
    let Some(tip) = lane_chain_tips(store, lane_scope)?
        .into_iter()
        .find(|tip| (tip.device_id, tip.device_generation) == device)
    else {
        return Ok(Vec::new());
    };
    let mut batch = IndexBatch::new(app, room_id);
    let mut creates = Vec::new();
    let mut to_seq = tip.seq;
    while to_seq > 0 {
        let from_seq = to_seq.saturating_sub(WINDOW - 1).max(1);
        let positions = chain_positions(
            store,
            lane_scope,
            device.0,
            device.1,
            from_seq,
            to_seq,
            usize::MAX,
        )?;
        let mut older = true;
        for (_, operation_id) in positions.into_iter().rev() {
            let Some(row) = batch.content(operation_id)? else {
                continue;
            };
            if row.created_at_ms < since_ms {
                continue;
            }
            older = false;
            if row.kind != ContentKind::Create {
                continue;
            }
            let listed = batch.listing(operation_id, &row)?;
            if listed.shown && !listed.deleted {
                creates.push(operation_id);
            }
        }
        if older {
            break;
        }
        to_seq = from_seq - 1;
    }
    Ok(creates)
}

/// One message of a channel as a reader names it (ADR 0055 plan slice
/// S46f): its create, that create's creation time, whether it shows --
/// stored with effect, not held and no moderation rule covering it -- whether
/// a moderation rule covers it (P-MODERATION-SCALE, `moderation`), and
/// whether a tombstone with effect deletes it.
/// ADR 0066: whether a post by `lane`'s author claiming `created_at_ms` was
/// first stored here after this device already held a loss of its author
/// signed later than that and later than `held_since`, when this device
/// began holding the Space (`governance::held_since_key`): a loss it caught
/// up on with the history it came with marks nothing. Presentational only,
/// never a verdict.
fn arrived_after_loss(
    state: &GovernanceState,
    lane: &LaneChainId,
    created_at_ms: u64,
    held_since: u64,
) -> bool {
    let after = created_at_ms.max(held_since);
    lane_losses(state, lane).into_iter().any(|loss| {
        state
            .created_at(loss)
            .is_some_and(|loss_at| loss_at > after)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ListedMessage {
    pub(super) create_operation_id: RoomOperationId,
    pub(super) created_at_ms: u64,
    pub(super) shown: bool,
    pub(super) moderated: bool,
    pub(super) deleted: bool,
    /// #37: when this device first stored it ([`MessageRow`]).
    pub(super) received_at_ms: Option<u64>,
    /// ADR 0066: the "arrived after removal" note ([`MessageRow`]).
    pub(super) arrived_after_removal: bool,
}

impl IndexBatch<'_> {
    /// The create `create_operation_id`, stored as `create`, as a reader
    /// lists it.
    fn listing(
        &mut self,
        create_operation_id: RoomOperationId,
        create: &ContentRow,
    ) -> Result<ListedMessage, ScopedRoomError> {
        self.require_permission_fresh(create.chain.lane.channel_id)?;
        let (shown, moderated) = if create.standing == ContentStanding::Effective {
            let moderated = self
                .moderation_cover(create_operation_id, create)?
                .is_some();
            (!moderated, moderated)
        } else {
            (false, false)
        };
        let message = self.message(create_operation_id, create)?;
        Ok(ListedMessage {
            create_operation_id,
            created_at_ms: create.created_at_ms,
            shown,
            moderated,
            deleted: message.tombstones > 0,
            received_at_ms: message.received_at_ms,
            arrived_after_removal: message.arrived_after_removal,
        })
    }
}

/// The message `message_id` names in `channel_id` (ADR 0055 plan slice
/// S46f): of the creates stored with that id and not without effect -- two
/// share one only when their author reused a nonce -- the first by
/// `(created_at, op)`; `None` when this device stores none. A few point
/// reads, however long the channel's history.
/// The author of the message create `target`, if this device stores it as a
/// create. A poll definition's and early end's clear `author_account_id`
/// must match it.
pub(super) fn message_author(
    app: &HubApp,
    room_id: RoomId,
    target: RoomOperationId,
) -> Result<Option<AccountId>, ScopedRoomError> {
    let batch = IndexBatch::new(app, room_id);
    let Some(row) = batch.stored_content(target)? else {
        return Ok(None);
    };
    Ok((row.kind == ContentKind::Create).then_some(row.chain.lane.account_id))
}

pub(super) fn listed_message(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    message_id: RoomMessageId,
) -> Result<Option<ListedMessage>, ScopedRoomError> {
    let topic = channel_topic(room_id, channel_id)?;
    let (start, end) = (
        message_ids_key(topic, message_id, 0, RoomOperationId::from_bytes(ZERO_ID)),
        message_ids_key(
            topic,
            message_id,
            u64::MAX,
            RoomOperationId::from_bytes(MAX_ID),
        ),
    );
    let mut batch = IndexBatch::new(app, room_id);
    for (key, _) in batch
        .rows
        .range(Table::MessageIds, &start, &end, usize::MAX)?
    {
        let create_operation_id = RoomOperationId::from_bytes(
            key.get(72..104)
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(corrupt)?,
        );
        let Some(create) = batch.content(create_operation_id)? else {
            continue;
        };
        if create.kind == ContentKind::Create
            && !matches!(create.standing, ContentStanding::NoEffect(_))
        {
            return batch.listing(create_operation_id, &create).map(Some);
        }
    }
    Ok(None)
}

/// Whether the create `create_operation_id` of `channel_id` carries its
/// reactions and pin, and keeps its attachments live (ADR 0055 plan slice
/// S46f): it shows and is not deleted. `false` for any other operation.
pub(super) fn shows_marks(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    shows_marks_in_history(app, room_id, channel_id, create_operation_id, None)
}

/// Liveness and requester history apply to the referencing create, not the
/// attachment publication: a newly visible re-share can name an older origin.
pub(super) fn shows_marks_in_history(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    history: Option<hub_room::ScopedChannelHistory>,
) -> Result<bool, ScopedRoomError> {
    let mut batch = IndexBatch::new(app, room_id);
    let Some(create) = batch.content(create_operation_id)? else {
        return Ok(false);
    };
    if create.kind != ContentKind::Create || create.chain.lane.channel_id != channel_id {
        return Ok(false);
    }
    let listed = batch.listing(create_operation_id, &create)?;
    Ok(listed.shown
        && !listed.deleted
        && history.is_none_or(|history| history.shows(listed.created_at_ms)))
}

pub(super) struct MirrorMessageSelection {
    pub scope: RoomScopeId,
    pub create: RoomOperationId,
    pub revision: RoomOperationId,
    pub created_at_ms: u64,
}
impl ScopedRoomUseCases {
    pub(super) fn mirror_message_selection<'a>(
        &'a self,
        source: &'a hub_store::MirrorCustodySourceSnapshot,
        setting: u64,
        state: Arc<GovernanceState>,
        used: &'a std::cell::Cell<usize>,
    ) -> Result<Option<MirrorMessageSelection>, ScopedRoomError> {
        let target = source.target();
        let mut batch = IndexBatch {
            state: Some(state),
            ..IndexBatch::new(&self.app, target.room_id)
        };
        batch.rows.mirror = Some((source, setting, used));
        let Some(create) = batch.content(target.create_operation_id)? else {
            return Ok(None);
        };
        if create.kind != ContentKind::Create || create.chain.lane.channel_id != target.channel_id {
            return Ok(None);
        }
        let listed = batch.listing(target.create_operation_id, &create)?;
        if !listed.shown || listed.deleted {
            return Ok(None);
        }
        let message = batch.message(target.create_operation_id, &create)?;
        Ok(Some(MirrorMessageSelection {
            scope: create.chain.lane_scope,
            create: target.create_operation_id,
            revision: message
                .edit
                .map_or(target.create_operation_id, |(_, id)| id),
            created_at_ms: listed.created_at_ms,
        }))
    }
}

/// One attachment origin this device stores with effect (ADR 0055 plan
/// slice S46f, design section 7 "Attachments"): the writer lane it lies in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IndexedAttachment {
    pub(super) channel_id: RoomChannelId,
    pub(super) account_id: AccountId,
    pub(super) membership_operation_id: RoomOperationId,
}

/// RH: one writer-lane chain of a channel as ranged history walks it: its
/// lane, by account and membership incarnation, and its device chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HistoryChain {
    pub(super) account_id: AccountId,
    pub(super) membership: RoomOperationId,
    pub(super) lane_scope: RoomScopeId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
}

/// A chain and the position of its tip, for a caller that must name a chain
/// it did not serve as its page's continuation.
pub(super) type HistoryChainTip = (HistoryChain, (u64, RoomOperationId));

impl HistoryChain {
    /// The chain the stored writer-lane operation at `place` lies in.
    pub(super) fn of(place: &ContentPlace) -> Self {
        Self {
            account_id: place.account_id,
            membership: place.membership,
            lane_scope: place.lane_scope,
            device_id: place.device_id,
            device_generation: place.device_generation,
        }
    }

    /// The chain's position identity, which is all a segment walk needs.
    pub(super) fn reference(&self) -> HistoryChainRef {
        HistoryChainRef {
            lane_scope: self.lane_scope,
            device_id: self.device_id,
            device_generation: self.device_generation,
        }
    }
}

/// One writer-lane chain by lane scope, device and generation: the key every
/// history walk reads positions under (P-RANGED-HISTORY, 2026-11-16).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct HistoryChainRef {
    pub(super) lane_scope: RoomScopeId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
}

impl HistoryChainRef {
    fn position_key(&self, seq: u64, operation_id: RoomOperationId) -> [u8; 108] {
        chain_positions_key(
            self.lane_scope,
            self.device_id,
            self.device_generation,
            seq,
            operation_id,
        )
    }
}

/// Ranged history's walks spend one of `work` per index row they read and
/// stop when none is left, so one request reads a bounded number of rows.
pub(super) fn spend(work: &mut usize) -> Result<(), ScopedRoomError> {
    *work = work
        .checked_sub(1)
        .ok_or(ScopedRoomError::ActionAdmissionUnavailable)?;
    Ok(())
}

/// The first chain of `channel_id` this device stores an operation of after
/// `after_chain`, in ranged history's walk order: lanes by account and
/// incarnation, then each lane's chains by device and generation; `None`
/// past the last. One bounded row read per lane or chain it passes, never a
/// scan of the channel's lanes.
pub(super) fn history_next_chain(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
    after_chain: Option<HistoryChain>,
    work: &mut usize,
) -> Result<Option<HistoryChain>, ScopedRoomError> {
    Ok(
        history_next_chain_with_tip(store, room_id, channel_id, after_chain, work)?
            .map(|(chain, _)| chain),
    )
}

/// [`history_next_chain`] with the chain's tip position, for a caller that
/// must name a chain it did not serve as its page's continuation.
pub(super) fn history_next_chain_with_tip(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
    after_chain: Option<HistoryChain>,
    work: &mut usize,
) -> Result<Option<HistoryChainTip>, ScopedRoomError> {
    let topic = channel_topic(room_id, channel_id)?;
    let budget = hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES;
    let mut lane = after_chain.map(|chain| (chain.account_id, chain.membership, chain.lane_scope));
    let mut from = after_chain.map(|chain| {
        after(&lane_chain_key(
            chain.lane_scope,
            chain.device_id,
            chain.device_generation,
        ))
    });
    loop {
        if let (Some((account_id, membership, lane_scope)), Some(start)) = (lane, from.as_ref()) {
            let end = lane_chain_key(lane_scope, DeviceId::from_bytes(MAX_ID), u32::MAX);
            spend(work)?;
            let row = store
                .room_scoped_index_range_bounded(Table::Chains, start, &end, 1, budget)?
                .into_iter()
                .next();
            if let Some((key, value)) = row {
                let (chain, state) = ChainState::decode(&key, &value)?;
                if let Some(tip) = state.tip {
                    return Ok(Some((
                        HistoryChain {
                            account_id,
                            membership,
                            lane_scope,
                            device_id: chain.lane.device_id,
                            device_generation: chain.lane.device_generation,
                        },
                        tip,
                    )));
                }
                from = Some(after(&key));
                continue;
            }
        }
        let start = match lane {
            Some((account_id, membership, _)) => after(&lanes_key(topic, account_id, membership)),
            None => lanes_key(
                topic,
                AccountId::from_bytes(ZERO_ID),
                RoomOperationId::from_bytes(ZERO_ID),
            )
            .to_vec(),
        };
        let end = lanes_key(
            topic,
            AccountId::from_bytes(MAX_ID),
            RoomOperationId::from_bytes(MAX_ID),
        );
        spend(work)?;
        let Some((key, value)) = store
            .room_scoped_index_range_bounded(Table::Lanes, &start, &end, 1, budget)?
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        let mut input = RowReader(&key);
        input.id()?;
        let account_id = AccountId::from_bytes(input.id()?);
        let membership = RoomOperationId::from_bytes(input.id()?);
        input.finish()?;
        let lane_scope = derive_room_scope_id(&super::authoring::writer_scope(
            room_id, channel_id, account_id, membership,
        ))?;
        if value.as_slice() != lane_scope.as_bytes().as_slice() {
            return Err(corrupt());
        }
        lane = Some((account_id, membership, lane_scope));
        from = Some(lane_chain_key(lane_scope, DeviceId::from_bytes(ZERO_ID), 0).to_vec());
    }
}

/// Order 2's seed (P-RANGED-HISTORY, 2026-11-16): `chain`'s highest recorded
/// anchor created at or before `since_ms`, and nothing when the chain holds
/// no anchor that old -- its whole history lies in the walk's segments,
/// which order 1 already serves.
pub(super) fn history_seed_below(
    store: &Store,
    chain: &HistoryChainRef,
    since_ms: u64,
    work: &mut usize,
) -> Result<Option<(u64, RoomOperationId)>, ScopedRoomError> {
    spend(work)?;
    history_anchor_below_time(store, chain, since_ms, work)
}

/// M9: the highest recorded anchor of `chain` created at or before `at`,
/// sought by halving the chain's positions so a chain anchoring at every
/// operation costs a bounded number of reads rather than one per anchor
/// above the window. A writer's anchors are made in order; where their
/// times are not, an anchor found is still at or below `at`, a lower seed
/// than the highest at worst.
fn history_anchor_below_time(
    store: &Store,
    chain: &HistoryChainRef,
    at: u64,
    work: &mut usize,
) -> Result<Option<(u64, RoomOperationId)>, ScopedRoomError> {
    let floor =
        store.room_scoped_lane_floor(chain.lane_scope, chain.device_id, chain.device_generation)?;
    let floor_seq = floor.map_or(0, |floor| floor.seq);
    let start = chain.position_key(floor_seq, RoomOperationId::from_bytes(ZERO_ID));
    let mut anchor_at = |seq: u64| -> Result<Option<(u64, RoomOperationId, u64)>, ScopedRoomError> {
        spend(work)?;
        let ceiling = match seq.checked_add(1) {
            Some(next) => chain.position_key(next, RoomOperationId::from_bytes(ZERO_ID)),
            None => chain.position_key(u64::MAX, RoomOperationId::from_bytes(MAX_ID)),
        };
        let Some((key, _)) = store
            .room_scoped_index_range_reverse(Table::LaneAnchors, &start, &ceiling, 1)?
            .pop()
        else {
            return Ok(None);
        };
        let (anchor_seq, operation_id) = position_of(&key)?;
        let created = history_position_time(store, operation_id)?.ok_or_else(corrupt)?;
        Ok(Some((anchor_seq, operation_id, created)))
    };
    let Some((seq, operation_id, created)) = anchor_at(u64::MAX)? else {
        return Ok(None);
    };
    if created <= at {
        return Ok(Some((seq, operation_id)));
    }
    let mut found = None;
    let (mut low, mut high) = (floor_seq, seq);
    while low < high {
        let middle = low + (high - low) / 2;
        match anchor_at(middle)? {
            Some((seq, operation_id, created)) if created <= at => {
                found = Some((seq, operation_id));
                low = middle + 1;
            }
            Some((seq, _, _)) => high = seq,
            None => low = middle + 1,
        }
    }
    Ok(found)
}

/// One recorded anchor as the newest-first walk reads it from
/// [`Table::AnchorTimes`]: its chain, position, operation and the time it
/// was created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HistoryAnchorTime {
    pub(super) chain: HistoryChainRef,
    pub(super) seq: u64,
    pub(super) operation_id: RoomOperationId,
    pub(super) created_at_ms: u64,
}

/// Order 1's walk (P-RANGED-HISTORY, 2026-11-16): up to `limit` anchors of
/// `topic` created strictly after `since_ms`, newest first, strictly below
/// `below` when it names an already read anchor. One range read per call;
/// the caller keeps the cursor. Reads at most `work` index rows.
pub(super) fn history_anchor_times(
    store: &Store,
    topic: RoomScopeId,
    since_ms: u64,
    below: Option<(u64, RoomOperationId)>,
    limit: usize,
    work: &mut usize,
) -> Result<Vec<HistoryAnchorTime>, ScopedRoomError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let Some(after_ms) = since_ms.checked_add(1) else {
        return Ok(Vec::new());
    };
    let start = anchor_times_key(topic, after_ms, RoomOperationId::from_bytes(ZERO_ID));
    let end = below.map_or_else(
        || anchor_times_key(topic, u64::MAX, RoomOperationId::from_bytes(MAX_ID)),
        |(time, operation_id)| anchor_times_key(topic, time, operation_id),
    );
    if start > end {
        return Ok(Vec::new());
    }
    spend(work)?;
    let rows = store.room_scoped_index_range_reverse(
        Table::AnchorTimes,
        &start,
        &end,
        limit + usize::from(below.is_some()),
    )?;
    let mut anchors = Vec::with_capacity(rows.len().min(limit));
    for (key, value) in rows {
        if key.len() != hub_store::ANCHOR_TIMES_KEY_BYTES
            || value.len() != hub_store::ANCHOR_TIMES_VALUE_BYTES
        {
            return Err(corrupt());
        }
        let created_at_ms = u64::from_be_bytes(key[32..40].try_into().map_err(|_| corrupt())?);
        let operation_id =
            RoomOperationId::from_bytes(key[40..72].try_into().map_err(|_| corrupt())?);
        // `below` is inclusive in the store's range; the pass goes on
        // strictly below it.
        if below == Some((created_at_ms, operation_id)) {
            continue;
        }
        if created_at_ms <= since_ms {
            continue;
        }
        let chain = HistoryChainRef {
            lane_scope: RoomScopeId::from_bytes(value[..32].try_into().map_err(|_| corrupt())?),
            device_id: DeviceId::from_bytes(value[32..64].try_into().map_err(|_| corrupt())?),
            device_generation: u32::from_be_bytes(value[64..68].try_into().map_err(|_| corrupt())?),
        };
        let seq = u64::from_be_bytes(value[68..76].try_into().map_err(|_| corrupt())?);
        anchors.push(HistoryAnchorTime {
            chain,
            seq,
            operation_id,
            created_at_ms,
        });
        if anchors.len() == limit {
            break;
        }
    }
    Ok(anchors)
}

/// The last recorded anchor of `chain` at or below `seq`, with its position,
/// operation and creation time; `None` below its first.
pub(super) fn history_anchor_at_or_below(
    store: &Store,
    chain: &HistoryChainRef,
    seq: u64,
    work: &mut usize,
) -> Result<Option<(u64, RoomOperationId, u64)>, ScopedRoomError> {
    spend(work)?;
    let start = chain.position_key(0, RoomOperationId::from_bytes(ZERO_ID));
    let end = chain.position_key(seq, RoomOperationId::from_bytes(MAX_ID));
    let Some((key, _)) = store
        .room_scoped_index_range_reverse(Table::LaneAnchors, &start, &end, 1)?
        .pop()
    else {
        return Ok(None);
    };
    let (anchor_seq, operation_id) = position_of(&key)?;
    let created_at_ms = history_position_time(store, operation_id)?.ok_or_else(corrupt)?;
    Ok(Some((anchor_seq, operation_id, created_at_ms)))
}

/// The first recorded anchor position of `chain` strictly after `seq`:
/// where the segment starting at or below `seq` ends.
pub(super) fn history_next_anchor_after(
    store: &Store,
    chain: &HistoryChainRef,
    seq: u64,
    work: &mut usize,
) -> Result<Option<u64>, ScopedRoomError> {
    let Some(next) = seq.checked_add(1) else {
        return Ok(None);
    };
    spend(work)?;
    let start = chain.position_key(next, RoomOperationId::from_bytes(ZERO_ID));
    let end = chain.position_key(u64::MAX, RoomOperationId::from_bytes(MAX_ID));
    store
        .room_scoped_index_range(Table::LaneAnchors, &start, &end, 1)?
        .first()
        .map(|(key, _)| position_of(key).map(|(seq, _)| seq))
        .transpose()
}

/// C3-02: the positions at or above `from` of the recorded anchors of the
/// chain (`lane_scope`, `device_id`, `device_generation`) that a device of
/// another account may hold the chain from -- a ranged-history floor is
/// always such an anchor, created at or before its window's start, so only
/// one created at or before `old_by_ms` qualifies -- ascending, reading at
/// most `limit` anchors. With them the position the read covered up to, or
/// `None` once it reached the chain's last anchor.
pub(super) fn floor_anchors_from(
    store: &Store,
    lane_scope: RoomScopeId,
    device_id: DeviceId,
    device_generation: u32,
    from: u64,
    old_by_ms: u64,
    limit: usize,
) -> Result<(Vec<u64>, Option<u64>), ScopedRoomError> {
    let start = chain_positions_key(
        lane_scope,
        device_id,
        device_generation,
        from,
        RoomOperationId::from_bytes(ZERO_ID),
    );
    let end = chain_positions_key(
        lane_scope,
        device_id,
        device_generation,
        u64::MAX,
        RoomOperationId::from_bytes(MAX_ID),
    );
    let anchors = store.room_scoped_index_range(Table::LaneAnchors, &start, &end, limit)?;
    let mut floors = Vec::new();
    let mut covered = None;
    for (key, _) in &anchors {
        let (seq, operation_id) = position_of(key)?;
        covered = Some(seq);
        if history_position_time(store, operation_id)?.is_none_or(|created| created <= old_by_ms) {
            floors.push(seq);
        }
    }
    Ok((floors, covered.filter(|_| anchors.len() >= limit)))
}

/// Slice D: whether some writer chain of `channel_id` this device stores is
/// held from a floor, reading at most `work` index and floor rows: once
/// when a pass finishes the channel. With `above_ms`, only a floor created
/// after it counts: a window's pass ends with each chain held from a seed at
/// or below its start, so a floor above it is history the window still
/// lacks (a floor whose time this device does not record counts too).
/// `None` when the bound ends the walk first.
pub(super) fn channel_floored(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
    above_ms: Option<u64>,
    mut work: usize,
) -> Result<Option<bool>, ScopedRoomError> {
    let mut after = None;
    loop {
        let chain = match history_next_chain(store, room_id, channel_id, after, &mut work) {
            Ok(Some(chain)) => chain,
            Ok(None) => return Ok(Some(false)),
            Err(ScopedRoomError::ActionAdmissionUnavailable) => return Ok(None),
            Err(error) => return Err(error),
        };
        if spend(&mut work).is_err() {
            return Ok(None);
        }
        if let Some(floor) = store.room_scoped_lane_floor(
            chain.lane_scope,
            chain.device_id,
            chain.device_generation,
        )? {
            let Some(above_ms) = above_ms else {
                return Ok(Some(true));
            };
            if spend(&mut work).is_err() {
                return Ok(None);
            }
            if history_position_time(store, floor.operation_id)?
                .is_none_or(|created| created > above_ms)
            {
                return Ok(Some(true));
            }
        }
        after = Some(chain);
    }
}

/// The stored position of `chain` after `(seq, operation_id)` on its link:
/// the operation there naming it as previous; `None` at the chain's tip.
pub(super) fn history_successor(
    store: &Store,
    chain: &HistoryChainRef,
    seq: u64,
    operation_id: RoomOperationId,
    work: &mut usize,
) -> Result<Option<(u64, RoomOperationId)>, ScopedRoomError> {
    spend(work)?;
    let next = seq.checked_add(1).ok_or_else(corrupt)?;
    let start = chain.position_key(next, RoomOperationId::from_bytes(ZERO_ID));
    let end = chain.position_key(next, RoomOperationId::from_bytes(MAX_ID));
    for (key, value) in store.room_scoped_index_range(Table::ChainPositions, &start, &end, 8)? {
        let (_, previous) = decode_position(&value)?;
        if previous == Some(operation_id) {
            return Ok(Some(position_of(&key)?));
        }
    }
    Ok(None)
}

/// Whether `operation` carries an anchor (P-SPACE-AUTHZ): an `ANCHORED`, or
/// an `OPENED` naming one -- what a ranged history seed above its chain's
/// start must be.
pub(super) fn carries_anchor(operation: &SignedRoomScopedOperation) -> bool {
    anchor_of(operation).is_some()
}

/// L4: the lanes of `channel_id` this device indexes for `account_id` alone
/// (one per membership incarnation): one range read of the account's rows,
/// never of every member's.
pub(super) fn account_channel_lanes(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> Result<BTreeSet<RoomOperationId>, ScopedRoomError> {
    let topic = channel_topic(room_id, channel_id)?;
    let (start, end) = (
        lanes_key(topic, account_id, RoomOperationId::from_bytes(ZERO_ID)),
        lanes_key(topic, account_id, RoomOperationId::from_bytes(MAX_ID)),
    );
    let mut memberships = BTreeSet::new();
    for (key, _) in store.room_scoped_index_range(Table::Lanes, &start, &end, usize::MAX)? {
        let mut key_input = RowReader(&key);
        key_input.id()?;
        key_input.id()?;
        memberships.insert(RoomOperationId::from_bytes(key_input.id()?));
        key_input.finish()?;
    }
    Ok(memberships)
}

#[cfg(test)]
thread_local! {
    /// Test-only (P6-S1): how many times this thread listed a channel's lanes.
    pub(super) static CHANNEL_LANES_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(super) fn channel_lanes(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<BTreeSet<(AccountId, RoomOperationId)>, ScopedRoomError> {
    #[cfg(test)]
    CHANNEL_LANES_READS.with(|reads| reads.set(reads.get() + 1));
    let topic = channel_topic(room_id, channel_id)?;
    let (start, end) = (
        lanes_key(
            topic,
            AccountId::from_bytes(ZERO_ID),
            RoomOperationId::from_bytes(ZERO_ID),
        ),
        lanes_key(
            topic,
            AccountId::from_bytes(MAX_ID),
            RoomOperationId::from_bytes(MAX_ID),
        ),
    );
    let mut lanes = BTreeSet::new();
    for (key, _) in store.room_scoped_index_range(Table::Lanes, &start, &end, usize::MAX)? {
        let mut key_input = RowReader(&key);
        key_input.id()?;
        let account_id = AccountId::from_bytes(key_input.id()?);
        let membership = RoomOperationId::from_bytes(key_input.id()?);
        key_input.finish()?;
        lanes.insert((account_id, membership));
    }
    Ok(lanes)
}

/// The attachment origin `origin_operation_id`, when this device stores it
/// with effect: one point read of its content row. `None` for any other
/// operation.
pub(super) fn mirror_indexed_attachment(
    app: &HubApp,
    state: Arc<GovernanceState>,
    source: &hub_store::MirrorCustodySourceSnapshot,
    setting: u64,
    used: &std::cell::Cell<usize>,
) -> Result<Option<IndexedAttachment>, ScopedRoomError> {
    let target = source.target();
    let mut batch = IndexBatch {
        state: Some(Arc::clone(&state)),
        ..IndexBatch::new(app, target.room_id)
    };
    batch.rows.mirror = Some((source, setting, used));
    let Some(row) = batch.content(target.origin_operation_id)? else {
        return Ok(None);
    };
    if row.kind != ContentKind::Attachment || row.chain.lane.channel_id != target.channel_id {
        return Ok(None);
    }
    let chain = batch.chain_state(row.chain, &state)?;
    if batch.standing(
        &state,
        row.chain,
        &chain,
        row.seq,
        target.origin_operation_id,
        row.kind,
        row.epoch,
        row.created_at_ms,
        None,
    )? != ContentStanding::Effective
    {
        return Ok(None);
    }
    Ok(Some(IndexedAttachment {
        channel_id: row.chain.lane.channel_id,
        account_id: row.chain.lane.account_id,
        membership_operation_id: row.chain.lane.membership,
    }))
}

/// The most queued app updates one pass reads (review 5.7): a pass materializes a
/// page, writes it, publishes it, and reads the next.
pub(crate) const APP_QUEUE_PAGE: usize = 512;

fn app_queue_rows(
    store: &Store,
    table: Table,
    start: &[u8],
    end: &[u8],
    limit: usize,
) -> Result<Vec<(u64, RoomOperationId)>, ScopedRoomError> {
    store
        .room_scoped_index_range(table, start, end, limit)?
        .into_iter()
        .map(|(key, _)| {
            let mut input = RowReader(&key);
            input.id()?;
            let created_at_ms = input.u64()?;
            let operation_id = RoomOperationId::from_bytes(input.id()?);
            input.finish()?;
            Ok((created_at_ms, operation_id))
        })
        .collect()
}

/// Copies every row of `table` in `start..=end` into `queue`, a page per write. Returns how
/// many it copied.
fn copy_app_rows(
    store: &Store,
    room_id: RoomId,
    (table, queue): (Table, Table),
    start: &[u8],
    end: &[u8],
) -> Result<usize, ScopedRoomError> {
    let mut start = start.to_vec();
    let mut copied = 0;
    loop {
        let page = store.room_scoped_index_range(table, &start, end, APP_QUEUE_PAGE)?;
        let Some((last, _)) = page.last() else {
            return Ok(copied);
        };
        let mut next = last.clone();
        let mut delta = RoomScopedIndexDelta::for_room(room_id);
        for (key, _) in &page {
            delta.put(queue, key, &[]);
        }
        store.commit_room_scoped_index(&delta)?;
        copied += page.len();
        if page.len() < APP_QUEUE_PAGE {
            return Ok(copied);
        }
        // The next key after the page's last: the same bytes with one more.
        next.push(0);
        start = next;
    }
}

/// Deletes every row of `table` in `start..=end`, a page per write.
fn drop_app_rows(
    store: &Store,
    room_id: RoomId,
    table: Table,
    start: &[u8],
    end: &[u8],
) -> Result<(), ScopedRoomError> {
    loop {
        let page = store.room_scoped_index_range(table, start, end, APP_QUEUE_PAGE)?;
        if page.is_empty() {
            return Ok(());
        }
        let mut delta = RoomScopedIndexDelta::for_room(room_id);
        for (key, _) in &page {
            delta.delete(table, key);
        }
        store.commit_room_scoped_index(&delta)?;
    }
}

fn app_update_range(instance: RoomOperationId) -> (Vec<u8>, Vec<u8>) {
    (
        app_update_queue_key(instance, 0, RoomOperationId::from_bytes(ZERO_ID)).to_vec(),
        app_update_queue_key(instance, u64::MAX, RoomOperationId::from_bytes(MAX_ID)).to_vec(),
    )
}

/// The mini app updates waiting in the queue of the instance `instance_create` (an instance
/// message's create, or an app room's epoch lane id), oldest first (by signed time, then id),
/// at most `limit`, each as `(created_at_ms, operation id)`: one prefix range, whatever their
/// standing ([`indexed_app_update`] judges each). Only what arrived, gained effect or was
/// requeued since the app's last pass is there.
pub(crate) fn queued_app_updates(
    store: &Store,
    instance_create: RoomOperationId,
    after: Option<(u64, RoomOperationId)>,
    limit: usize,
) -> Result<Vec<(u64, RoomOperationId)>, ScopedRoomError> {
    let (mut start, end) = app_update_range(instance_create);
    if let Some((created_at_ms, operation_id)) = after {
        // The next key after the page's last: the same bytes with one more.
        start = app_update_queue_key(instance_create, created_at_ms, operation_id).to_vec();
        start.push(0);
    }
    app_queue_rows(store, Table::AppUpdateQueue, &start, &end, limit)
}

/// Removes the judged updates `done` from the queue of `instance_create` in `room_id`, in one
/// write.
pub(crate) fn dequeue_app_updates(
    store: &Store,
    room_id: RoomId,
    instance_create: RoomOperationId,
    done: &[(u64, RoomOperationId)],
) -> Result<(), ScopedRoomError> {
    if done.is_empty() {
        return Ok(());
    }
    let mut delta = RoomScopedIndexDelta::for_room(room_id);
    for (created_at_ms, operation_id) in done {
        delta.delete(
            Table::AppUpdateQueue,
            &app_update_queue_key(instance_create, *created_at_ms, *operation_id),
        );
    }
    store.commit_room_scoped_index(&delta)?;
    Ok(())
}

/// Yapps rescan (review 5.8): queues every `APP_UPDATE` this device stores for
/// `instance_create` again, a page per write, so a fresh or rebuilt instance row gets its whole
/// log back. The store's dedupe makes it idempotent. Returns how many it queued.
pub(crate) fn requeue_app_updates(
    store: &Store,
    room_id: RoomId,
    instance_create: RoomOperationId,
) -> Result<usize, ScopedRoomError> {
    let (start, end) = app_update_range(instance_create);
    copy_app_rows(
        store,
        room_id,
        (Table::AppUpdateLog, Table::AppUpdateQueue),
        &start,
        &end,
    )
}

/// Drops the update queue and the update log of `instance_create` in `room_id`: its instance
/// message is gone, or it is an earlier app room epoch. Nothing reads them again (HUNT-apps-8).
pub(crate) fn drop_app_update_queue(
    store: &Store,
    room_id: RoomId,
    instance_create: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    let (start, end) = app_update_range(instance_create);
    for table in [Table::AppUpdateQueue, Table::AppUpdateLog] {
        drop_app_rows(store, room_id, table, &start, &end)?;
    }
    Ok(())
}

/// Contract 4.5, the author's side: when the next app update this device signs in the writer
/// lane `lane` has effect again, if one signed now would have none (read before anything is
/// signed). `None` while the lane holds fewer than a burst.
pub(crate) fn app_pace_free_at(
    store: &Store,
    room_id: RoomId,
    lane: LaneChainId,
) -> Result<Option<u64>, ScopedRoomError> {
    let pace = hub_core::webxdc_records::APP_UPDATE_PACE;
    let chain = IndexChain::of(room_id, lane)?.key();
    let start = app_pace_key(&chain, false, 0);
    let end = app_pace_key(&chain, false, u64::MAX);
    let previous = store
        .room_scoped_index_range_reverse(Table::AppPace, &start, &end, pace.burst)?
        .into_iter()
        .map(|(_, value)| {
            let mut input = RowReader(&value);
            let at = input.u64()?;
            input.finish()?;
            Ok(at)
        })
        .collect::<Result<Vec<_>, ScopedRoomError>>()?;
    Ok(pace.free_at(&previous))
}

/// Rank 69 diagnostics: what storing the app update `operation`, stored as
/// `row`, did with the queue of `instance`.
fn app_queue_note(
    instance: RoomOperationId,
    operation: &SignedRoomScopedOperation,
    row: &ContentRow,
    what: &'static str,
) {
    tracing::debug!(
        target: super::diag::APPS,
        instance = %crate::latency_trace::Short(instance.as_bytes()),
        op = %crate::latency_trace::Short(operation.unsigned.operation_id.as_bytes()),
        seq = row.seq,
        standing = ?row.standing,
        what,
        "app queue: stored"
    );
}

/// What the reader of a channel mini app makes of one queued update.
pub(crate) enum AppUpdateRead {
    /// Stored with effect in the app's channel: apply it.
    Shown(Box<SignedRoomScopedOperation>),
    /// Without effect (written after its author lost `send_message` or write
    /// access, was kicked or banned, on a lane a denial cut), held on its
    /// epoch or time, or not an object of this channel: let it go. One that
    /// gains effect later is queued again by the index.
    Gone,
    /// The channel's permissions are not settled yet, or its operation is not
    /// here: keep it queued.
    Later,
}

/// [`AppUpdateRead`] for the queued update `operation_id` of `channel_id`:
/// one point read of its content row and one of its operation.
pub(crate) fn indexed_app_update(
    store: &Store,
    channel_id: RoomChannelId,
    operation_id: RoomOperationId,
) -> Result<AppUpdateRead, ScopedRoomError> {
    let why = |reason: &str| {
        tracing::debug!(
            target: super::diag::APPS,
            op = %crate::latency_trace::Short(operation_id.as_bytes()),
            reason,
            "app queue: index read"
        );
    };
    let Some(raw) = store.room_scoped_index_get(Table::Content, &content_key(operation_id))? else {
        why("later_no_content_row");
        return Ok(AppUpdateRead::Later);
    };
    let row = ContentRow::decode(&raw)?;
    if row.kind != ContentKind::AppUpdate
        || row.standing != ContentStanding::Effective
        || row.chain.lane.channel_id != channel_id
    {
        tracing::debug!(
            target: super::diag::APPS,
            op = %crate::latency_trace::Short(operation_id.as_bytes()),
            kind = ?row.kind,
            standing = ?row.standing,
            other_channel = row.chain.lane.channel_id != channel_id,
            "app queue: index read gone"
        );
        return Ok(AppUpdateRead::Gone);
    }
    let Some(operation) =
        store.room_scoped_durable_operation(row.chain.lane_scope, operation_id)?
    else {
        why("later_no_operation");
        return Ok(AppUpdateRead::Later);
    };
    if permission_scope_dirty(store, operation.unsigned.id_body.scope.room_id, channel_id)? {
        why("later_permissions_dirty");
        return Ok(AppUpdateRead::Later);
    }
    Ok(AppUpdateRead::Shown(Box::new(operation)))
}

pub(super) fn indexed_attachment(
    store: &Store,
    origin_operation_id: RoomOperationId,
) -> Result<Option<IndexedAttachment>, ScopedRoomError> {
    let Some(raw) =
        store.room_scoped_index_get(Table::Content, &content_key(origin_operation_id))?
    else {
        return Ok(None);
    };
    let row = ContentRow::decode(&raw)?;
    if let Some(origin) =
        store.room_scoped_durable_operation(row.chain.lane_scope, origin_operation_id)?
    {
        if permission_scope_dirty(
            store,
            origin.unsigned.id_body.scope.room_id,
            row.chain.lane.channel_id,
        )? {
            return Ok(None);
        }
    } else {
        return Ok(None);
    }
    if row.kind != ContentKind::Attachment || row.standing != ContentStanding::Effective {
        return Ok(None);
    }
    Ok(Some(IndexedAttachment {
        channel_id: row.chain.lane.channel_id,
        account_id: row.chain.lane.account_id,
        membership_operation_id: row.chain.lane.membership,
    }))
}

/// SW-4b: the device that authored the attachment origin
/// `origin_operation_id`, when this device stores it as one: one point read
/// of its content row and one of the operation. Only what a fetch asks
/// first; never an authorization.
pub(super) fn attachment_origin_device(
    store: &Store,
    origin_operation_id: RoomOperationId,
) -> Result<Option<DeviceId>, ScopedRoomError> {
    Ok(attachment_origin(store, origin_operation_id)?
        .map(|origin| origin.unsigned.id_body.author_device_id))
}

/// The attachment origin `origin_operation_id`, when this device stores it
/// as one, whatever its standing: one point read of its content row and one
/// of the operation. What it binds names the file; never an authorization.
pub(super) fn attachment_origin(
    store: &Store,
    origin_operation_id: RoomOperationId,
) -> Result<Option<SignedRoomScopedOperation>, ScopedRoomError> {
    let Some(raw) =
        store.room_scoped_index_get(Table::Content, &content_key(origin_operation_id))?
    else {
        return Ok(None);
    };
    let row = ContentRow::decode(&raw)?;
    if row.kind != ContentKind::Attachment {
        return Ok(None);
    }
    Ok(store.room_scoped_durable_operation(row.chain.lane_scope, origin_operation_id)?)
}

/// The channel the operation `operation_id` lies in, when this device stores
/// it as channel content -- any `MESSAGE` operation, with or without effect
/// -- and whether it is a message's create (test round 1, T20): what a reply
/// being authored checks its target against. One point read of its content
/// row; `None` for any other operation and one not stored here.
pub(super) fn indexed_content_channel(
    store: &Store,
    operation_id: RoomOperationId,
) -> Result<Option<(RoomChannelId, bool)>, ScopedRoomError> {
    let Some(raw) = store.room_scoped_index_get(Table::Content, &content_key(operation_id))? else {
        return Ok(None);
    };
    let row = ContentRow::decode(&raw)?;
    Ok(Some((
        row.chain.lane.channel_id,
        row.kind == ContentKind::Create,
    )))
}

/// Where one stored writer-lane operation lies, as sync reads it (ADR 0055
/// plan slice S46g, design section 6.1): its chain, its position and, for
/// an edit, reaction or tombstone, the create it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ContentPlace {
    pub(super) lane_scope: RoomScopeId,
    /// The lane's channel, account and incarnation, which its scope body
    /// names.
    pub(super) channel_id: RoomChannelId,
    pub(super) account_id: AccountId,
    pub(super) membership: RoomOperationId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) seq: u64,
    pub(super) target: Option<RoomOperationId>,
}

impl ContentPlace {
    /// Its chain's key (`hub_store::lane_chain_key`).
    pub(super) fn chain_key(&self) -> [u8; LANE_CHAIN_KEY_BYTES] {
        lane_chain_key(self.lane_scope, self.device_id, self.device_generation)
    }
}

/// Where the stored writer-lane operation `operation_id` lies: one point
/// read of its content row, `None` for any other operation.
/// The stored content row's time, before the local fetch-window clamp.
/// This includes edits/reactions/tombstones/control/seals, unlike Timeline.
pub(super) fn history_position_time(
    store: &Store,
    operation_id: RoomOperationId,
) -> Result<Option<u64>, ScopedRoomError> {
    store
        .room_scoped_index_get(Table::Content, &content_key(operation_id))?
        .map(|raw| ContentRow::decode(&raw).map(|row| row.created_at_ms))
        .transpose()
}

pub(super) fn content_place(
    store: &Store,
    operation_id: RoomOperationId,
) -> Result<Option<ContentPlace>, ScopedRoomError> {
    let Some(raw) = store.room_scoped_index_get(Table::Content, &content_key(operation_id))? else {
        return Ok(None);
    };
    let row = ContentRow::decode(&raw)?;
    Ok(Some(ContentPlace {
        lane_scope: row.chain.lane_scope,
        channel_id: row.chain.lane.channel_id,
        account_id: row.chain.lane.account_id,
        membership: row.chain.lane.membership,
        device_id: row.chain.lane.device_id,
        device_generation: row.chain.lane.device_generation,
        seq: row.seq,
        target: row.target.filter(|_| row.kind.touches()),
    }))
}

/// The create `operation`, a writer-lane operation, touches -- an edit's,
/// reaction's or tombstone's -- read off the operation itself: what
/// [`content_place`] names as its target once it is stored. `None` for any
/// other content, and for content that does not decode.
pub(super) fn touch_target(operation: &SignedRoomScopedOperation) -> Option<RoomOperationId> {
    let parsed = ParsedContent::of(operation).ok()?;
    parsed.target.filter(|_| parsed.kind.touches())
}

/// One chain of a writer lane and its greatest stored position (ADR 0055
/// plan slice S46g).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LaneChainTip {
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) seq: u64,
    pub(super) operation_id: RoomOperationId,
}

pub(super) fn lane_chain_tips(
    store: &Store,
    lane_scope: RoomScopeId,
) -> Result<Vec<LaneChainTip>, ScopedRoomError> {
    let (start, end) = (
        lane_chain_key(lane_scope, DeviceId::from_bytes(ZERO_ID), 0),
        lane_chain_key(lane_scope, DeviceId::from_bytes(MAX_ID), u32::MAX),
    );
    let mut tips = Vec::new();
    for (key, value) in store.room_scoped_index_range(Table::Chains, &start, &end, usize::MAX)? {
        let (chain, chain_state) = ChainState::decode(&key, &value)?;
        if let Some((seq, operation_id)) = chain_state.tip {
            tips.push(LaneChainTip {
                device_id: chain.lane.device_id,
                device_generation: chain.lane.device_generation,
                seq,
                operation_id,
            });
        }
    }
    Ok(tips)
}

/// SR-A1: the tip of one lane chain -- the lane `lane_scope`'s chain of
/// `device_id` at `device_generation` -- as its greatest stored position and
/// the operation there: one point read of its chain state, `None` for a
/// chain this device stores nothing of. A chain is stored contiguously, so
/// its tip is where a range repair of it goes on from (`super::repair`).
pub(super) fn lane_chain_tip(
    store: &Store,
    lane_scope: RoomScopeId,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<Option<(u64, RoomOperationId)>, ScopedRoomError> {
    let key = lane_chain_key(lane_scope, device_id, device_generation);
    let Some(raw) = store.room_scoped_index_get(Table::Chains, &key)? else {
        return Ok(None);
    };
    let (_, chain_state) = ChainState::decode(&key, &raw)?;
    Ok(chain_state.tip)
}

/// The stored positions of one lane chain -- the lane `lane_scope`'s chain
/// of `device_id` at `device_generation` -- from `from_seq` through
/// `to_seq`, ascending, at most `limit` of them: every operation at each,
/// both sides of a fork included (ADR 0055 plan slice S46g).
pub(super) fn chain_positions(
    store: &Store,
    lane_scope: RoomScopeId,
    device_id: DeviceId,
    device_generation: u32,
    from_seq: u64,
    to_seq: u64,
    limit: usize,
) -> Result<Vec<(u64, RoomOperationId)>, ScopedRoomError> {
    chain_positions_after(
        store,
        lane_scope,
        device_id,
        device_generation,
        from_seq,
        to_seq,
        None,
        limit,
    )
}

/// Exclusive full-key pagination within one exact scope/device/generation.
/// A sequence-only anchor (None id) includes every alternative at that seq.
#[allow(clippy::too_many_arguments)]
pub(super) fn chain_positions_after(
    store: &Store,
    lane_scope: RoomScopeId,
    device_id: DeviceId,
    device_generation: u32,
    from_seq: u64,
    to_seq: u64,
    cursor: Option<(u64, Option<RoomOperationId>)>,
    limit: usize,
) -> Result<Vec<(u64, RoomOperationId)>, ScopedRoomError> {
    require_lane_permission_fresh(store, lane_scope, device_id, device_generation)?;
    if from_seq > to_seq {
        return Ok(Vec::new());
    }
    let chain = |seq: u64, id: [u8; 32]| {
        chain_positions_key(
            lane_scope,
            device_id,
            device_generation,
            seq,
            RoomOperationId::from_bytes(id),
        )
    };
    let mut start = chain(from_seq, ZERO_ID).to_vec();
    let end = chain(to_seq, MAX_ID);
    if let Some((seq, id)) = cursor {
        let cursor_start = match id {
            Some(id) => after(&chain(seq, *id.as_bytes())),
            None => chain(seq, ZERO_ID).to_vec(),
        };
        start = start.max(cursor_start);
    }
    if start.as_slice() > end.as_slice() {
        return Ok(Vec::new());
    }
    store
        .room_scoped_index_range(Table::ChainPositions, &start, &end, limit)?
        .iter()
        .map(|(key, _)| position_of(key))
        .collect()
}

/// Whether gossip forwards the stored operation `operation_id` of `room_id`
/// (ADR 0055 plan slice S46g, design section 6.1): every one but a
/// writer-lane operation this device holds back -- one on an epoch not
/// announced yet, at a position its chain's profile holds, a create a
/// moderation rule leaves without effect (P-MODERATION-SCALE, so a flood
/// stops at the first honest hop), or one no anchor covers (P-SPACE-AUTHZ
/// section 1, likewise) -- which travels by anti-entropy alone. Any other
/// operation the judge gave no effect is forwarded.
pub(super) fn gossip_forwards(
    app: &HubApp,
    room_id: RoomId,
    operation_id: RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    let store = app.store();
    let Some(raw) = store.room_scoped_index_get(Table::Content, &content_key(operation_id))? else {
        return Ok(true);
    };
    let row = ContentRow::decode(&raw)?;
    if require_lane_permission_fresh(
        store,
        row.chain.lane_scope,
        row.chain.lane.device_id,
        row.chain.lane.device_generation,
    )
    .is_err()
    {
        return Ok(false);
    }
    match row.standing {
        // P-SPACE-AUTHZ section 1: content no anchor covers is held as chain
        // evidence and served on request, as content over the rate limit.
        ContentStanding::EpochUnknown
        | ContentStanding::NotDue
        | ContentStanding::NoEffect(ScopedRejectReason::Unanchored) => return Ok(false),
        ContentStanding::NoEffect(_) => return Ok(true),
        ContentStanding::Effective => {}
    }
    let chain_key = row.chain.key();
    let Some(raw) = store.room_scoped_index_get(Table::Chains, &chain_key)? else {
        return Ok(true);
    };
    ChainState::decode(&chain_key, &raw)?;
    if row.kind != ContentKind::Create {
        return Ok(true);
    }
    Ok(IndexBatch::new(app, room_id)
        .moderation_cover(operation_id, &row)?
        .is_none())
}

/// The lock every admission and [`ensure_index_ready`]'s own rebuild take for `room_id`, so
/// neither ever runs while the other does (mirrors `ScopedRoomUseCases::room_owner`, which a free
/// function taking `&HubApp` cannot reach directly).
fn room_owner(app: &HubApp, room_id: RoomId) -> Result<Arc<std::sync::Mutex<()>>, ScopedRoomError> {
    app.room_owners
        .owner(room_id)
        .map_err(|_| ScopedRoomError::RoomLockUnavailable)
}

/// Whether `room_id`'s content index is ready to read at [`INDEX_VERSION`] (design section 3.3).
/// A room with no meta row at all is: schema 72 started every store empty and every admission
/// since has indexed what it stored, so only a row naming another version, or one that does not
/// decode, means a rebuild is due.
fn empty_index_source(store: &Store, room: RoomId) -> Result<bool, ScopedRoomError> {
    if store.room_scoped_revision(room)? != 0 {
        return Ok(false);
    }
    if !store
        .room_scoped_known_scopes_page(room, None, 1)?
        .is_empty()
    {
        return Ok(false);
    }
    let space = derive_room_scope_id(&authoring::space_scope(room))?;
    if store.room_scoped_has_original(space)? {
        return Ok(false);
    }
    Ok(store
        .room_scoped_heads(space, authoring::genesis_generation_id(space)?)?
        .is_empty())
}
pub(super) fn index_ready(store: &Store, room_id: RoomId) -> bool {
    match store.room_scoped_index_get(Table::IndexMeta, &index_meta_key(room_id)) {
        Ok(None) => empty_index_source(store, room_id).unwrap_or(false),
        Ok(Some(raw)) => IndexMeta::decode(&raw).is_ok_and(|meta| meta.current()),
        Err(_) => false,
    }
}

/// Exact, current interpretation of a retained tombstone, without applying
/// pending fallout. Missing originals cannot establish history visibility.
pub(super) struct ModerationTombstone {
    pub target: RoomOperationId,
    pub target_account: AccountId,
    pub original_created_at_ms: u64,
    pub status: &'static str,
    pub reason: Option<&'static str>,
}

pub(super) enum ModerationTombstoneRead {
    Read(Option<ModerationTombstone>),
    RetryNextPage,
}

pub(super) struct ModerationLogReader<'a> {
    batch: IndexBatch<'a>,
    profiled: BTreeSet<IndexChain>,
    oversized: BTreeSet<IndexChain>,
}

impl<'a> ModerationLogReader<'a> {
    pub(super) fn new(app: &'a HubApp, room_id: RoomId) -> Self {
        Self {
            batch: IndexBatch::new(app, room_id),
            profiled: BTreeSet::new(),
            oversized: BTreeSet::new(),
        }
    }
    pub(super) fn tombstone(
        &mut self,
        operation: &SignedRoomScopedOperation,
        budget: &mut usize,
    ) -> Result<ModerationTombstoneRead, ScopedRoomError> {
        use ModerationTombstoneRead::{Read, RetryNextPage};
        // Reuse admission's retained suffix budget; diagnostics never rebuild
        // arbitrarily long historical fork evidence on the UI thread.
        const FORK_POSITIONS: usize = STORE_BOUND as usize;
        let batch = &mut self.batch;
        let id = operation.unsigned.operation_id;
        let Some(mut touch) = batch
            .content(id)?
            .filter(|row| row.kind == ContentKind::Tombstone)
        else {
            return Ok(Read(None));
        };
        let target = touch.target.ok_or_else(corrupt)?;
        let Some(create) = batch
            .content(target)?
            .filter(|row| row.kind == ContentKind::Create)
        else {
            return Ok(Read(None));
        };
        // A guessed target in another channel must not reveal its author or time.
        if create.chain.lane.channel_id != touch.chain.lane.channel_id {
            return Ok(Read(None));
        }
        let joined = batch.join(id, &touch, target, &create)?;
        if joined != Join::Valid {
            return Ok(Read(None));
        }
        let state = batch.state()?;
        let mut chain = batch.chain_state(touch.chain, &state)?;
        if self.profiled.insert(touch.chain) {
            chain.profile = batch.profile(&touch.chain, &state)?;
            batch.chains.insert(touch.chain, chain.clone());
        }
        if self.oversized.contains(&touch.chain) {
            return Ok(Read(None));
        }
        if let Some(floor) = chain.fork_floor
            && !batch.forks.contains_key(&touch.chain)
        {
            if *budget < FORK_POSITIONS + 1 {
                return Ok(RetryNextPage);
            }
            let top = batch.fork_top(&touch.chain)?.unwrap_or(u64::MAX);
            let (start, end) = touch.chain.positions(floor, top);
            let positions =
                batch
                    .rows
                    .range(Table::ChainPositions, &start, &end, FORK_POSITIONS + 1)?;
            *budget -= positions.len();
            if positions.len() > FORK_POSITIONS {
                self.oversized.insert(touch.chain);
                return Ok(Read(None));
            }
            let mut operations = LaneChainOperations::default();
            for (key, _) in positions {
                let (seq, operation_id) = position_of(&key)?;
                operations.insert(operation_id, seq);
            }
            batch.forks.insert(touch.chain, operations.forks());
        }
        touch.standing = batch.standing(
            &state,
            touch.chain,
            &chain,
            touch.seq,
            id,
            touch.kind,
            touch.epoch,
            touch.created_at_ms,
            None,
        )?;
        let segment = chain.profile.at(touch.seq);
        touch.moderates = segment.reach[ContentNeed::ModDelete.index()] == LaneVerdict::Admit;
        let message = batch.message(target, &create)?;
        let (status, reason) = if matches!(
            touch.standing,
            ContentStanding::EpochUnknown | ContentStanding::NotDue
        ) {
            ("held", Some("awaiting_evidence"))
        } else if batch.touch_effect(&touch, joined, &message) {
            ("effective", None)
        } else {
            ("without_effect", Some("rules_without_effect"))
        };
        Ok(Read(Some(ModerationTombstone {
            target,
            target_account: create.chain.lane.account_id,
            original_created_at_ms: create.created_at_ms,
            status,
            reason,
        })))
    }
}

/// Makes at most one durable upgrade/permission chunk under the owner.
/// Authority reads stay Pending until their target scope is fresh.
pub(super) fn ensure_index_ready(
    app: &Arc<HubApp>,
    room_id: RoomId,
) -> Result<(), ScopedRoomError> {
    let (permission_start, permission_end) = permission_marker_range(room_id);
    let permission_pending = !app
        .store()
        .room_scoped_index_range(Table::IndexMeta, &permission_start, &permission_end, 1)?
        .is_empty();
    if index_ready(app.store(), room_id)
        && !own_read_needs_bootstrap(app, room_id)
        && !permission_pending
    {
        return Ok(());
    }
    let owner = room_owner(app, room_id)?;
    let _guard = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ensure_index_ready_held(app, room_id)
}

pub(super) fn ensure_index_ready_held(
    app: &Arc<HubApp>,
    room_id: RoomId,
) -> Result<(), ScopedRoomError> {
    if !reconcile_index_upgrade_chunk(app, room_id)? {
        return Err(ScopedRoomError::Pending { missing: 0 });
    }
    app.scoped_room_runtime
        .bundle_sources()
        .permission_room_ready(app, room_id);
    app.scoped_room_runtime
        .history_backfill()
        .index_room_ready(app, room_id);
    let chunk = reconcile_permission_chunk(app, room_id)?;
    derived::publish_channels(app, room_id, &chunk.channels, &BTreeSet::new());
    // R6-I-02: whoever clears the room's last marker -- this read, the
    // worker or a write -- has the pending buffer swept at once, since
    // nothing else comes back for it. One task a room; the room lock before
    // the registry's, as `ScopedRoomUseCases::settle_permissions_held` takes
    // them.
    if !chunk.pending && !app.scoped_room_runtime.pending_ids(room_id).is_empty() {
        super::admission::arm_pending_sweep_now(app, room_id);
    }
    // Dirty channel A does not block an otherwise fresh channel B. Every
    // target read applies its own marker guard. Global bootstrap waits.
    if chunk.pending {
        return Ok(());
    }
    bootstrap_own_read(app, room_id)
}

// Bounded derived-version upgrade (the chain codec remains v1). All scratch keys live in the existing IndexMeta
// namespace; they are work receipts, never permission or content authority.
const UPGRADE_TAG: u8 = 0x73;
const UPGRADE_WORK_TAG: u8 = 0x74;
const UPGRADE_READ_BYTES: usize = 256 * 1024;
fn upgrade_rows(
    rows: &Rows<'_>,
    table: Table,
    start: &[u8],
    end: &[u8],
    limit: usize,
) -> Result<KeyValueRows, ScopedRoomError> {
    rows.range(table, start, end, limit.min(PERMISSION_PAIR_CHUNK))
}
#[derive(Clone)]
struct IndexUpgrade {
    phase: u8,
    scope: Option<RoomScopeId>,
    head: u32,
    chain: Option<Vec<u8>>,
}
impl IndexUpgrade {
    fn encode(&self) -> Vec<u8> {
        let mut out = RowWriter::default();
        out.u8(self.phase);
        out.optional_id(self.scope.as_ref().map(RoomScopeId::as_bytes));
        out.u32(self.head);
        write_cursor(&mut out, self.chain.as_deref());
        out.finish()
    }
    fn decode(raw: &[u8]) -> Result<Self, ScopedRoomError> {
        let mut input = RowReader(raw);
        let result = Self {
            phase: input.u8()?,
            scope: input.optional_id()?.map(RoomScopeId::from_bytes),
            head: input.u32()?,
            chain: read_cursor(&mut input)?,
        };
        input.finish()?;
        if result.phase > 5 {
            return Err(corrupt());
        }
        Ok(result)
    }
}
fn upgrade_key(room: RoomId) -> Vec<u8> {
    let mut key = room.as_bytes().to_vec();
    key.push(UPGRADE_TAG);
    key
}
fn upgrade_work_key(room: RoomId, done: bool, scope: RoomScopeId, id: RoomOperationId) -> Vec<u8> {
    let mut key = room.as_bytes().to_vec();
    key.extend([UPGRADE_WORK_TAG, u8::from(done)]);
    key.extend(scope.as_bytes());
    key.extend(id.as_bytes());
    key
}
fn upgrade_work_range(room: RoomId, done: Option<bool>) -> (Vec<u8>, Vec<u8>) {
    let mut start = room.as_bytes().to_vec();
    start.push(UPGRADE_WORK_TAG);
    if let Some(done) = done {
        start.push(u8::from(done));
    }
    let mut end = start.clone();
    end.extend([255; 65]);
    (start, end)
}
fn upgrade_opened_key(room: RoomId, chain: &IndexChain) -> Vec<u8> {
    let mut key = room.as_bytes().to_vec();
    key.extend([UPGRADE_WORK_TAG, 2]);
    key.extend(chain.key());
    key
}
// This reads only the fixed header, behind the current profile prefix: a row
// without it is corrupt, never read as another layout.
#[expect(
    clippy::type_complexity,
    reason = "The decoded row restores chain identity, freeze state and optional source boundaries."
)]
fn upgrade_chain_header(
    key: &[u8],
    raw: &[u8],
) -> Result<
    (
        IndexChain,
        bool,
        Option<(u64, RoomOperationId)>,
        Option<u64>,
        Option<u64>,
    ),
    ScopedRoomError,
> {
    let mut k = RowReader(key);
    let lane_scope = RoomScopeId::from_bytes(k.id()?);
    let device_id = DeviceId::from_bytes(k.id()?);
    let device_generation = k.u32()?;
    k.finish()?;
    let mut input = RowReader(raw);
    if input.take(16)? != b"lane-profile-v1\0" {
        return Err(corrupt());
    }
    let lane = LaneChainId {
        channel_id: RoomChannelId::from_bytes(input.id()?),
        account_id: AccountId::from_bytes(input.id()?),
        membership: RoomOperationId::from_bytes(input.id()?),
        device_id,
        device_generation,
    };
    let opened = input.flag()?;
    let seq = input.optional_u64()?;
    let tip = input.optional_id()?.map(RoomOperationId::from_bytes);
    if seq.is_some() != tip.is_some() {
        return Err(corrupt());
    }
    let fork = input.optional_u64()?;
    let floor = input.optional_u64()?;
    Ok((
        IndexChain { lane, lane_scope },
        opened,
        seq.zip(tip),
        fork,
        floor,
    ))
}
fn upgrade_pending<T>() -> Result<T, ScopedRoomError> {
    Err(ScopedRoomError::Pending { missing: 0 })
}
fn upgrade_validate_header(
    app: &HubApp,
    room: RoomId,
    chain: IndexChain,
    tip: Option<(u64, RoomOperationId)>,
) -> Result<(), ScopedRoomError> {
    let Some((seq, id)) = tip else {
        return upgrade_pending();
    };
    let Some(original) = app
        .store()
        .room_scoped_durable_operation(chain.lane_scope, id)?
    else {
        return upgrade_pending();
    };
    let body = &original.unsigned.id_body;
    if body.scope.room_id != room
        || LaneChainId::of(&original) != Some(chain.lane)
        || derive_room_scope_id(&body.scope)? != chain.lane_scope
        || body.author_seq != seq
    {
        return upgrade_pending();
    }
    let authoritative =
        app.store()
            .room_scoped_author_chain_tip(&hub_store::RoomScopedAuthorChain {
                room_id: room,
                scope_id: chain.lane_scope,
                author_account_id: chain.lane.account_id,
                author_device_id: chain.lane.device_id,
                author_device_generation: chain.lane.device_generation,
            })?;
    if authoritative.is_none_or(|tip| tip.author_seq != seq || tip.operation_id != id) {
        return upgrade_pending();
    }
    Ok(())
}
/// How long one call of [`reconcile_index_upgrade_chunk`] runs chunks while
/// its caller holds the room lock, so an upgrade neither stalls a send nor
/// takes one transaction per lock hold in a room that is busy meanwhile.
const UPGRADE_HOLD: std::time::Duration = std::time::Duration::from_millis(75);

/// Upgrade chunks, under the room owner, for about [`UPGRADE_HOLD`]: at least
/// one, each its own transaction. False means actual durable work remains;
/// missing ORIGINAL/index coverage returns Pending and waits for an
/// admission/recovery event, rather than creating an idle retry loop.
///
/// Progress survives admissions between calls. While the index is stale, no
/// writer-lane content or object is admitted: judging one needs the current
/// index codec (`IndexBatch::require_current_index_codec`), and its
/// `Pending` refuses the whole batch. What an admission still commits --
/// governance, keys -- records the topics it touches as permission markers
/// and fallout (`IndexBatch::plan_governance`), which the last phase drains
/// with every chain header current, re-scanning just those topics. So the
/// job carries on at its phase whatever the room's revision did, and every
/// call moves it at least one chunk.
pub(super) fn reconcile_index_upgrade_chunk(
    app: &HubApp,
    room: RoomId,
) -> Result<bool, ScopedRoomError> {
    #[cfg(test)]
    let hold = UPGRADE_HOLD_OVERRIDE
        .with(std::cell::Cell::get)
        .unwrap_or(UPGRADE_HOLD);
    #[cfg(not(test))]
    let hold = UPGRADE_HOLD;
    let started = std::time::Instant::now();
    #[cfg(test)]
    let mut chunks = 0_u64;
    loop {
        if reconcile_index_upgrade_step(app, room)? {
            return Ok(true);
        }
        #[cfg(test)]
        {
            chunks += 1;
            UPGRADE_CALL_CHUNKS.with(|last| last.set(chunks));
        }
        if started.elapsed() >= hold {
            return Ok(false);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: how many chunks this thread's last upgrade call committed
    /// before it returned unfinished.
    pub(super) static UPGRADE_CALL_CHUNKS: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
    /// Test-only: the lock-hold budget this thread's upgrade calls use in
    /// place of [`UPGRADE_HOLD`].
    pub(super) static UPGRADE_HOLD_OVERRIDE: std::cell::Cell<Option<std::time::Duration>> =
        const { std::cell::Cell::new(None) };
}

/// One upgrade chunk ([`reconcile_index_upgrade_chunk`]).
fn reconcile_index_upgrade_step(app: &HubApp, room: RoomId) -> Result<bool, ScopedRoomError> {
    if index_ready(app.store(), room) {
        return Ok(true);
    }
    let source = app.store().room_scoped_revision(room)?;
    let job_key = upgrade_key(room);
    // An admission since the last chunk moved the revision but none of the
    // work done (see `reconcile_index_upgrade_chunk`): the job carries on.
    let mut job = app
        .store()
        .room_scoped_index_get(Table::IndexMeta, &job_key)?
        .and_then(|raw| IndexUpgrade::decode(&raw).ok())
        .unwrap_or(IndexUpgrade {
            phase: 0,
            scope: None,
            head: 0,
            chain: None,
        });
    let mut batch = IndexBatch::new(app, room);
    // Rebuild is a private judging context, never an early Ready stamp. It
    // permits the upgrader to read its already-tagged suffix while ordinary
    // authoring, DTO and serving reads remain blocked on the old meta version.
    batch.judging = Judging::Rebuild;
    batch.permission_reconciling = true;
    batch.rows.bounded_budget = Some(std::cell::Cell::new(UPGRADE_READ_BYTES));
    if batch
        .rows
        .get(Table::IndexMeta, &index_meta_key(room))?
        .is_none()
    {
        batch.rows.put(
            Table::IndexMeta,
            &index_meta_key(room),
            IndexMeta::stale(0).encode(),
        );
    }
    match job.phase {
        0 => {
            // Invalidate every old resumable accumulator when the upgrade
            // starts. Prefix rows already written are re-judged after this purge.
            let (start, end) = (
                fallout_key(room, RoomScopeId::from_bytes(ZERO_ID), 0),
                fallout_key(room, RoomScopeId::from_bytes(MAX_ID), u64::MAX),
            );
            let rows = upgrade_rows(
                &batch.rows,
                Table::Fallout,
                &start,
                &end,
                PERMISSION_PAIR_CHUNK,
            )?;
            for (key, _) in &rows {
                batch.rows.delete(Table::Fallout, key);
            }
            // Never-brick SP-6: the fork tops are derived again from the
            // positions the audit reads.
            let (top_start, top_end) = fork_top_range(room);
            let tops = upgrade_rows(
                &batch.rows,
                Table::IndexMeta,
                &top_start,
                &top_end,
                PERMISSION_PAIR_CHUNK,
            )?;
            for (key, _) in &tops {
                batch.rows.delete(Table::IndexMeta, key);
            }
            if rows.is_empty() && tops.is_empty() {
                let (start, end) = upgrade_work_range(room, None);
                let rows = upgrade_rows(
                    &batch.rows,
                    Table::IndexMeta,
                    &start,
                    &end,
                    PERMISSION_PAIR_CHUNK,
                )?;
                for (key, _) in &rows {
                    batch.rows.delete(Table::IndexMeta, key);
                }
                if rows.is_empty() {
                    // Never-brick SP-2: the room's byte rates start again from
                    // nothing and are not charged with the history held, which
                    // would hold a prolific author back for hours; only new
                    // objects charge them.
                    let (start, end) = (
                        hub_store::object_budgets_key(
                            room,
                            RoomScopeId::from_bytes(ZERO_ID),
                            AccountId::from_bytes(ZERO_ID),
                        ),
                        hub_store::object_budgets_key(
                            room,
                            RoomScopeId::from_bytes(MAX_ID),
                            AccountId::from_bytes(MAX_ID),
                        ),
                    );
                    let rows = upgrade_rows(
                        &batch.rows,
                        Table::ObjectBudgets,
                        &start,
                        &end,
                        PERMISSION_PAIR_CHUNK,
                    )?;
                    for (key, _) in &rows {
                        batch.rows.delete(Table::ObjectBudgets, key);
                    }
                    if rows.is_empty() {
                        // Space flood #1: the room's live object references,
                        // too, start again from nothing; the audit below
                        // counts each create and each current edit anew.
                        let (start, end) = (
                            hub_store::object_references_key(
                                room,
                                ChannelObjectCommitmentDigest::from_bytes(ZERO_ID),
                            ),
                            hub_store::object_references_key(
                                room,
                                ChannelObjectCommitmentDigest::from_bytes(MAX_ID),
                            ),
                        );
                        let rows = upgrade_rows(
                            &batch.rows,
                            Table::ObjectReferences,
                            &start,
                            &end,
                            PERMISSION_PAIR_CHUNK,
                        )?;
                        for (key, _) in &rows {
                            batch.rows.delete(Table::ObjectReferences, key);
                        }
                        if rows.is_empty() {
                            job.phase = 1;
                        }
                    }
                }
            }
        }
        1 => {
            // The authoritative scope registry is paged directly. A missing
            // Fingerprints/Lanes row can never make a signed lane disappear.
            let scopes = app
                .store()
                .room_scoped_known_scopes_page(room, job.scope, 1)?;
            #[cfg(test)]
            app.scoped_room_runtime
                .index_knobs()
                .note_upgrade_work(scopes.len());
            if let Some(scope) = scopes.first() {
                job.scope = Some(derive_room_scope_id(scope)?);
                job.head = 0;
                job.chain = None;
                if scope.kind == RoomScopeKind::WRITER_LANE {
                    job.phase = 2;
                }
            } else {
                job.phase = 5;
            }
        }
        2 => {
            let scope = job.scope.ok_or_else(corrupt)?;
            let heads = app
                .store()
                .room_scoped_heads(scope, authoring::genesis_generation_id(scope)?)?;
            let offset = usize::try_from(job.head).map_err(|_| corrupt())?;
            #[cfg(test)]
            app.scoped_room_runtime.index_knobs().note_upgrade_work(
                heads
                    .len()
                    .saturating_sub(offset)
                    .min(PERMISSION_PAIR_CHUNK),
            );
            for id in heads.iter().skip(offset).take(PERMISSION_PAIR_CHUNK) {
                batch.rows.put(
                    Table::IndexMeta,
                    &upgrade_work_key(room, false, scope, *id),
                    vec![0],
                );
                job.head = job.head.checked_add(1).ok_or_else(corrupt)?;
            }
            if usize::try_from(job.head).map_err(|_| corrupt())? >= heads.len() {
                job.phase = 3;
            }
        }
        3 => {
            let (start, end) = upgrade_work_range(room, Some(false));
            // A legacy profile can itself consume most of the raw-byte cap.
            // Audit one ORIGINAL per transaction so its fixed header probe
            // cannot strand a valid page by multiplying that allocation.
            let pending = upgrade_rows(&batch.rows, Table::IndexMeta, &start, &end, 1)?;
            #[cfg(test)]
            app.scoped_room_runtime
                .index_knobs()
                .note_upgrade_work(pending.len());
            for (key, _) in &pending {
                if key.len() != 98 {
                    return Err(corrupt());
                }
                let scope = RoomScopeId::from_bytes(key[34..66].try_into().map_err(|_| corrupt())?);
                let id = RoomOperationId::from_bytes(key[66..].try_into().map_err(|_| corrupt())?);
                let Some(original) = app.store().room_scoped_durable_operation(scope, id)? else {
                    return upgrade_pending();
                };
                let body = &original.unsigned.id_body;
                let lane = LaneChainId::of(&original).ok_or_else(corrupt)?;
                if body.scope.room_id != room || derive_room_scope_id(&body.scope)? != scope {
                    return upgrade_pending();
                }
                let chain = IndexChain::of(room, lane)?;
                let Some(content) = batch.rows.get(Table::Content, &content_key(id))? else {
                    return upgrade_pending();
                };
                let content = ContentRow::decode(&content)
                    .map_err(|_| ScopedRoomError::Pending { missing: 0 })?;
                let parsed = ParsedContent::of(&original)
                    .map_err(|_| ScopedRoomError::Pending { missing: 0 })?;
                if content.chain != chain
                    || content.seq != body.author_seq
                    || content.kind != parsed.kind
                    || content.epoch != parsed.epoch
                    || content.target != parsed.target
                    || content.message_id != parsed.message_id
                    || content.created_at_ms != body.created_at_ms
                {
                    return upgrade_pending();
                }
                if parsed.kind == ContentKind::Opened {
                    batch
                        .rows
                        .put(Table::IndexMeta, &upgrade_opened_key(room, &chain), vec![1]);
                }
                // Space flood #1: the room's object references, cleared in
                // phase 0, are counted again from the live revisions held. A
                // live admission between chunks cannot be counted twice: every
                // commit that stores an object or a publication bumps the
                // room's revision (`hub_store`'s admission commit), and a job
                // of another `source` starts over at phase 0, which clears the
                // references again. The byte rates are not charged here
                // (never-brick SP-2).
                if matches!(parsed.kind, ContentKind::Create | ContentKind::Edit) {
                    batch.recount_object_reference(id, &content)?;
                }
                // ADR 0066: the chain's times are derived from its stored
                // positions; the chain's header is judged after them.
                batch.record_chain_time(&chain, body.author_seq, body.created_at_ms)?;
                let position = chain_positions_key(
                    scope,
                    lane.device_id,
                    lane.device_generation,
                    body.author_seq,
                    id,
                );
                if batch.rows.get(Table::ChainPositions, &position)?.is_none() {
                    return upgrade_pending();
                }
                // Never-brick SP-6: a position holding two operations raises
                // the chain's fork top, derived again after phase 0 cleared it.
                let (at_start, at_end) = chain.positions(body.author_seq, body.author_seq);
                if batch
                    .rows
                    .range(Table::ChainPositions, &at_start, &at_end, 2)?
                    .len()
                    > 1
                {
                    batch.raise_fork_top(&chain, body.author_seq)?;
                }
                let Some((_, raw)) =
                    upgrade_rows(&batch.rows, Table::Chains, &chain.key(), &chain.key(), 1)?.pop()
                else {
                    return upgrade_pending();
                };
                let (header, _, tip, _, _) = upgrade_chain_header(&chain.key(), &raw)
                    .map_err(|_| ScopedRoomError::Pending { missing: 0 })?;
                if header != chain {
                    return upgrade_pending();
                }
                upgrade_validate_header(app, room, header, tip)?;
                let channel_topic = channel_topic(room, lane.channel_id)?;
                if batch
                    .rows
                    .get(
                        Table::Lanes,
                        &lanes_key(channel_topic, lane.account_id, lane.membership),
                    )?
                    .as_deref()
                    != Some(scope.as_bytes().as_slice())
                    || batch
                        .rows
                        .get(
                            Table::Fingerprints,
                            &fingerprints_key(room, channel_topic, lane.account_id),
                        )?
                        .is_none()
                {
                    return upgrade_pending();
                }
                batch.rows.delete(Table::IndexMeta, key);
                batch.rows.put(
                    Table::IndexMeta,
                    &upgrade_work_key(room, true, scope, id),
                    vec![1],
                );
                for dependency in body
                    .causal_parents
                    .as_slice()
                    .iter()
                    .copied()
                    .chain(body.previous_operation_id)
                {
                    let done = upgrade_work_key(room, true, scope, dependency);
                    if batch.rows.get(Table::IndexMeta, &done)?.is_none() {
                        batch.rows.put(
                            Table::IndexMeta,
                            &upgrade_work_key(room, false, scope, dependency),
                            vec![0],
                        );
                    }
                }
            }
            if pending.is_empty() {
                job.phase = 4;
            }
        }
        4 => {
            let scope = job.scope.ok_or_else(corrupt)?;
            let first = lane_chain_key(scope, DeviceId::from_bytes(ZERO_ID), 0).to_vec();
            let end = lane_chain_key(scope, DeviceId::from_bytes(MAX_ID), u32::MAX);
            let start = job.chain.as_deref().map_or(first, after);
            let rows = upgrade_rows(&batch.rows, Table::Chains, &start, &end, 1)?;
            #[cfg(test)]
            app.scoped_room_runtime
                .index_knobs()
                .note_upgrade_work(rows.len());
            let state = batch.state()?;
            for (key, raw) in &rows {
                let (chain, opened, tip, fork_floor, _) = upgrade_chain_header(key, raw)
                    .map_err(|_| ScopedRoomError::Pending { missing: 0 })?;
                upgrade_validate_header(app, room, chain, tip)?;
                if opened
                    != batch
                        .rows
                        .get(Table::IndexMeta, &upgrade_opened_key(room, &chain))?
                        .is_some()
                {
                    return upgrade_pending();
                }
                let profile = batch.profile(&chain, &state)?;
                let snapshot_header = ChainState {
                    profile: profile.clone(),
                    opened,
                    tip,
                    fork_floor,
                    store_floor: None,
                };
                let topic = channel_topic(room, chain.lane.channel_id)?;
                let store_floor = batch.store_floor(&state, &chain)?;
                batch.write_chain(
                    chain,
                    ChainState {
                        store_floor,
                        ..snapshot_header
                    },
                )?;
                batch.counter_stale(chain.lane.channel_id)?;
                batch.enqueue_chain(&chain, 0, u64::MAX, ALL_NEEDS)?;
                batch.rows.put(
                    Table::Fingerprints,
                    &fingerprints_key(room, topic, chain.lane.account_id),
                    content_fingerprint(&*state, chain.lane.channel_id, chain.lane.account_id)
                        .to_vec(),
                );
                job.chain = Some(key.clone());
            }
            if rows.is_empty() {
                job.phase = 1;
                job.chain = None;
            }
        }
        5 => {
            // All headers are current, so bounded fallout may join cross-chain
            // targets safely. Ready waits for all derived/aggregate work too.
            if batch.run_fallout(PERMISSION_PAIR_CHUNK)? {
                let (start, end) = upgrade_work_range(room, None);
                let rows = upgrade_rows(
                    &batch.rows,
                    Table::IndexMeta,
                    &start,
                    &end,
                    PERMISSION_PAIR_CHUNK,
                )?;
                for (key, _) in &rows {
                    batch.rows.delete(Table::IndexMeta, key);
                }
                if rows.is_empty() {
                    let (start, end) = permission_marker_range(room);
                    let markers = upgrade_rows(
                        &batch.rows,
                        Table::IndexMeta,
                        &start,
                        &end,
                        PERMISSION_PAIR_CHUNK,
                    )?;
                    for (key, _) in &markers {
                        batch.rows.delete(Table::IndexMeta, key);
                    }
                    if markers.is_empty() {
                        let sequence =
                            read_index_meta(app.store(), room).map_or(0, |meta| meta.fallout_seqno);
                        batch.rows.put(
                            Table::IndexMeta,
                            &index_meta_key(room),
                            IndexMeta::ready(sequence).encode(),
                        );
                        batch.rows.delete(Table::IndexMeta, &job_key);
                        if app.store().room_scoped_revision(room)? != source {
                            return upgrade_pending();
                        }
                        batch.settle_counters()?;
                        app.store()
                            .commit_room_scoped_index_deferred(&batch.rows.into_delta(app))?;
                        if let Ok(account) = app.scoped_room_runtime.local_account_id(app.store()) {
                            let _ = app.publish_state_invalidation(
                                account,
                                [crate::StateInvalidationScope::Space { room_id: room }],
                            );
                        }
                        return Ok(true);
                    }
                }
            }
        }
        _ => unreachable!("decoded upgrade phase"),
    }
    batch.rows.put(Table::IndexMeta, &job_key, job.encode());
    if app.store().room_scoped_revision(room)? != source {
        return upgrade_pending();
    }
    batch.settle_counters()?;
    app.store()
        .commit_room_scoped_index_deferred(&batch.rows.into_delta(app))?;
    Ok(false)
}

/// One create's resolved view (design section 7): its own operation, the operation whose object
/// carries its current text -- itself, or its winning edit's -- when it shows, and whether an
/// effective tombstone names it.
pub(super) struct ResolvedMessage {
    pub(super) create: SignedRoomScopedOperation,
    /// `None` while the current revision does not show yet: held by its chain's current
    /// profile, or on an epoch not announced yet. Render as pending; more evidence may still
    /// resolve it.
    pub(super) current: Option<SignedRoomScopedOperation>,
    pub(super) deleted: bool,
    /// 6e E3: whether its author was a newcomer on probation when it signed
    /// the create ([`IndexBatch::newcomer_at`]).
    pub(super) newcomer: bool,
    /// #37: when this device first stored it.
    pub(super) received_at_ms: Option<u64>,
    /// ADR 0066: the "arrived after removal" note.
    pub(super) arrived_after_removal: bool,
}

impl ScopedRoomUseCases {
    /// [`ResolvedMessage`] for the create `create_operation_id` in `channel_id`: `None` when this
    /// device does not store a create with that id there at all, or stores it without effect.
    /// Reuses [`IndexBatch::listing`]'s exact shown/deleted computation, adding only which
    /// operation's object is the create's current revision.
    pub(super) fn resolve_message(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<Option<ResolvedMessage>, ScopedRoomError> {
        self.resolve_message_in_state(room_id, channel_id, create_operation_id, None)
    }

    pub(super) fn resolve_message_in_state(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        state: Option<Arc<GovernanceState>>,
    ) -> Result<Option<ResolvedMessage>, ScopedRoomError> {
        let mut batch = IndexBatch {
            state,
            ..IndexBatch::new(&self.app, room_id)
        };
        let Some(create_row) = batch.content(create_operation_id)? else {
            return Ok(None);
        };
        if create_row.kind != ContentKind::Create || create_row.chain.lane.channel_id != channel_id
        {
            return Ok(None);
        }
        if matches!(
            create_row.standing,
            ContentStanding::NoEffect(_) | ContentStanding::NotDue
        ) {
            return Ok(None);
        }
        let create = batch
            .operation(create_row.chain.lane_scope, create_operation_id)?
            .ok_or_else(corrupt)?;
        let listed = batch.listing(create_operation_id, &create_row)?;
        // P-MODERATION-SCALE: a create a moderation rule covers has no
        // effect, as one the judge gave none.
        if listed.moderated {
            return Ok(None);
        }
        let newcomer = batch.newcomer_at(&create_row)?;
        if !listed.shown {
            return Ok(Some(ResolvedMessage {
                create,
                current: None,
                deleted: listed.deleted,
                newcomer,
                received_at_ms: listed.received_at_ms,
                arrived_after_removal: listed.arrived_after_removal,
            }));
        }
        let message = batch.message(create_operation_id, &create_row)?;
        // Space flood #1: an edit over its author's rate has no effect, as a
        // create over it has none.
        let current = match message.edit {
            Some((_, edit_id)) if !batch.edit_paced(edit_id)? => {
                batch.operation(create_row.chain.lane_scope, edit_id)?
            }
            _ => Some(create.clone()),
        };
        Ok(Some(ResolvedMessage {
            create,
            current,
            deleted: listed.deleted,
            newcomer,
            received_at_ms: listed.received_at_ms,
            arrived_after_removal: listed.arrived_after_removal,
        }))
    }

    /// Design section 7 ("Page (S29)" and "Search"): `channel_id`'s listed creates (`Effective`
    /// or `EpochUnknown`, whatever a chain's current profile holds), scanned newest first from
    /// `before_position` (exclusive, `None` for the newest), floored to what `history` shows,
    /// until `limit` are collected or none older remain locally. Returns them **oldest first**
    /// -- ready for a caller that opens each in G9 order -- with the resume position to page
    /// strictly before, `None` once nothing older remains. Cost: one bounded reverse range read.
    pub(super) fn timeline_scan(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        history: ScopedChannelHistory,
        before_position: Option<(u64, RoomOperationId)>,
        limit: usize,
    ) -> Result<TimelineWindow, ScopedRoomError> {
        let topic = channel_topic(room_id, channel_id)?;
        let floor = match history {
            ScopedChannelHistory::AllRetained => {
                timeline_key(topic, 0, RoomOperationId::from_bytes(ZERO_ID))
            }
            ScopedChannelHistory::FromAnchor(anchor) => timeline_key(
                topic,
                anchor.floor_ms(),
                RoomOperationId::from_bytes(ZERO_ID),
            ),
        };
        let ceiling = match before_position {
            Some((created_at_ms, operation_id)) => {
                before(&timeline_key(topic, created_at_ms, operation_id))
            }
            None => timeline_key(topic, u64::MAX, RoomOperationId::from_bytes(MAX_ID)).to_vec(),
        };
        if ceiling.as_slice() < floor.as_slice() {
            return Ok((Vec::new(), None));
        }
        let rows = self.app.store().room_scoped_index_range_reverse(
            Table::Timeline,
            &floor,
            &ceiling,
            limit.saturating_add(1),
        )?;
        let mut positions: Vec<(u64, RoomOperationId)> = rows
            .iter()
            .map(|(key, _)| timeline_position(key))
            .collect::<Result<_, _>>()?;
        let has_more = positions.len() > limit;
        positions.truncate(limit);
        let next_before = if has_more {
            positions.last().copied()
        } else {
            None
        };
        positions.reverse();
        Ok((positions, next_before))
    }

    /// The forward counterpart of [`Self::timeline_scan`] (test round 1, T20): up to `limit` of
    /// `channel_id`'s listed creates strictly newer than `after_position`, oldest first -- what a
    /// page around one message needs of the messages above it. Cost: one bounded range read.
    pub(super) fn timeline_scan_newer(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        after_position: (u64, RoomOperationId),
        limit: usize,
    ) -> Result<Vec<(u64, RoomOperationId)>, ScopedRoomError> {
        let topic = channel_topic(room_id, channel_id)?;
        let (created_at_ms, operation_id) = after_position;
        let floor = after(&timeline_key(topic, created_at_ms, operation_id));
        let ceiling = timeline_key(topic, u64::MAX, RoomOperationId::from_bytes(MAX_ID));
        let rows =
            self.app
                .store()
                .room_scoped_index_range(Table::Timeline, &floor, &ceiling, limit)?;
        rows.iter().map(|(key, _)| timeline_position(key)).collect()
    }

    /// Design section 7 ("Unread badge") and 3.7 (M8), P2.1: `local_account_id`'s unread count
    /// for `channel_id` -- shown creates of other accounts newer than its local read marker and
    /// within `history` -- read off the channel's counter row while it counts from that marker
    /// and history (see `index`'s module doc's "Unread counters"), else counted from the
    /// timeline, at most [`super::projection::MAX_SCOPED_CHANNEL_UNREAD_COUNT`] counted among
    /// [`UNREAD_BADGE_SCAN_ROWS`] rows; plus every late arrival this device recorded for the
    /// channel that still shows (design section 3.7: each sorts at or before the marker, so the
    /// two never overlap), saturating at the same cap.
    pub(super) fn unread_badge(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        local_account_id: AccountId,
        history: ScopedChannelHistory,
    ) -> Result<u32, ScopedRoomError> {
        let store = self.app.store();
        if permission_scope_dirty(store, room_id, channel_id)? {
            return Err(ScopedRoomError::Pending { missing: 0 });
        }
        let marker = store.room_scoped_read_marker(local_account_id, room_id, channel_id)?;
        let topic = channel_topic(room_id, channel_id)?;
        let basis = CounterBasis::of(marker, history);
        let mut batch = IndexBatch::new(&self.app, room_id);
        let counted = match batch.held_counter(local_account_id, topic, &basis)? {
            Some(count) => count,
            None => batch.count_unread(topic, local_account_id, &basis)?,
        };
        let late = late_unread_count(
            &mut batch,
            store,
            local_account_id,
            room_id,
            channel_id,
            history,
        )?;
        let cap = projection::MAX_SCOPED_CHANNEL_UNREAD_COUNT;
        Ok(counted.saturating_add(late).min(cap))
    }

    /// Whether `operation_id`'s create in `channel_id` mentions the reader, from the same
    /// `Mentions` row the dashboard's `mention_count` counts. Kept for a locked page, whose
    /// content the reader cannot see: a plain `@name` must still count as a mention.
    pub fn message_mentions_reader(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        created_at_ms: u64,
        operation_id: RoomOperationId,
    ) -> Result<bool, ScopedRoomError> {
        let topic = channel_topic(room_id, channel_id)?;
        let key = mentions_key(topic, created_at_ms, operation_id);
        Ok(self
            .app
            .store()
            .room_scoped_index_get(Table::Mentions, &key)?
            .is_some())
    }

    /// P2.1 (ADR 0057 D10): how many of `channel_id`'s unread messages mention
    /// `local_account_id`, as this device's decrypt worker found them once
    /// (`super::derived`): those newer than the read marker and within
    /// `history`, and the late arrivals, that still show undeleted, at most
    /// [`super::projection::MAX_SCOPED_CHANNEL_UNREAD_COUNT`]; and whether the
    /// count may fall short -- it reached the cap, or content of the room
    /// still waits for the worker.
    pub(super) fn unread_mentions(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        local_account_id: AccountId,
        history: ScopedChannelHistory,
    ) -> Result<(u32, bool), ScopedRoomError> {
        let store = self.app.store();
        let marker = store.room_scoped_read_marker(local_account_id, room_id, channel_id)?;
        let topic = channel_topic(room_id, channel_id)?;
        let basis = CounterBasis::of(marker, history);
        let cap = projection::MAX_SCOPED_CHANNEL_UNREAD_COUNT;
        let limit = cap as usize;
        // A mention's key has a timeline key's layout.
        let rows = store.room_scoped_index_range(
            Table::Mentions,
            &basis.floor_key(topic),
            &timeline_key(topic, u64::MAX, RoomOperationId::from_bytes(MAX_ID)),
            limit,
        )?;
        let mut batch = IndexBatch::new(&self.app, room_id);
        let mut counted: u32 = 0;
        for (key, _) in &rows {
            let (_, operation_id) = timeline_position(key)?;
            if batch.shows_undeleted(operation_id)? {
                counted += 1;
            }
        }
        let (start, end) = late_unread_range(local_account_id, room_id, channel_id);
        let late_rows = store.room_scoped_index_range(
            Table::LateUnread,
            &start,
            &end,
            MAX_LATE_UNREAD_PER_CHANNEL,
        )?;
        for (_, value) in &late_rows {
            let bytes: [u8; 32] = value.as_slice().try_into().map_err(|_| corrupt())?;
            let operation_id = RoomOperationId::from_bytes(bytes);
            let Some(row) = batch.content(operation_id)? else {
                continue;
            };
            let mention = mentions_key(topic, row.created_at_ms, operation_id);
            if history.shows(row.created_at_ms)
                && store
                    .room_scoped_index_get(Table::Mentions, &mention)?
                    .is_some()
                && batch.shows_undeleted(operation_id)?
            {
                counted += 1;
            }
        }
        let partial = rows.len() == limit
            || late_rows.len() == MAX_LATE_UNREAD_PER_CHANNEL
            || counted >= cap
            || others_content_waits(&self.app, room_id, local_account_id)?;
        Ok((counted.min(cap), partial))
    }
}

/// How many waiting operations [`others_content_waits`] looks at before it
/// answers that some may be another account's.
const WAITING_LOOK: usize = 64;

/// Whether content of another account than `local_account_id` waits for this
/// device's worker in `room_id`, so a count read off derived rows -- its
/// mentions, a thread's unread -- may fall short. The local account's own
/// messages, which the worker opens too (docs/design/threads.md), never
/// mention it nor count as unread, so they never make a count partial.
pub(super) fn others_content_waits(
    app: &HubApp,
    room_id: RoomId,
    local_account_id: AccountId,
) -> Result<bool, ScopedRoomError> {
    let waiting = derived::waiting_operations(app.store(), room_id, WAITING_LOOK + 1)?;
    if waiting.len() > WAITING_LOOK {
        return Ok(true);
    }
    let batch = IndexBatch::new(app, room_id);
    for operation_id in waiting {
        match batch.content(operation_id)? {
            Some(row) if row.chain.lane.account_id == local_account_id => {}
            _ => return Ok(true),
        }
    }
    Ok(false)
}

impl IndexBatch<'_> {
    /// Whether the create `operation_id` shows undeleted.
    fn shows_undeleted(&mut self, operation_id: RoomOperationId) -> Result<bool, ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(false);
        };
        let listed = self.listing(operation_id, &row)?;
        Ok(listed.shown && !listed.deleted)
    }
}

/// How many of a channel's timeline rows newer than the read marker
/// [`ScopedRoomUseCases::unread_badge`] scans at most (design section 7): the design's own
/// "1,024 scanned" bound.
const UNREAD_BADGE_SCAN_ROWS: usize = 1_024;

/// The position a `RoomScopedIndexTable::Timeline` key names: its `created_at_ms` and operation
/// id, after the leading topic.
/// T4/P2: the change counter's key, one row per channel in `IndexMeta`. 0x77 is the moderation
/// deletion cursor and 0x78/0x79 the activity rows, so the counter takes 0x7a.
const CHANNEL_CHANGE_TAG: u8 = 0x7a;

fn channel_change_key(room_id: RoomId, channel_id: RoomChannelId) -> Vec<u8> {
    let mut key = room_id.as_bytes().to_vec();
    key.push(CHANNEL_CHANGE_TAG);
    key.extend(channel_id.as_bytes());
    key
}

/// P2: the channel's change counter: one for every edit, delete, reaction or late create since
/// this index began, never for a normal append. An after-read cursor carries it.
pub(super) fn channel_change_counter(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<u64, ScopedRoomError> {
    Ok(store
        .room_scoped_index_get(
            RoomScopedIndexTable::IndexMeta,
            &channel_change_key(room_id, channel_id),
        )?
        .and_then(|raw| <[u8; 8]>::try_from(raw.as_slice()).ok())
        .map(u64::from_be_bytes)
        .unwrap_or(0))
}

/// The created time and operation a timeline key names.
fn timeline_position(key: &[u8]) -> Result<(u64, RoomOperationId), ScopedRoomError> {
    let mut input = RowReader(key);
    input.take(32)?;
    let created_at_ms = input.u64()?;
    let operation_id = RoomOperationId::from_bytes(input.id()?);
    input.finish()?;
    Ok((created_at_ms, operation_id))
}

/// The newest listed row at or before `at_or_before_ms`, or `None` for an empty range.
/// One bounded reverse range read, including for a catch-up's historical cutoff.
pub(super) fn newest_listed(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
    at_or_before_ms: u64,
) -> Result<Option<(u64, RoomOperationId)>, ScopedRoomError> {
    if permission_scope_dirty(store, room_id, channel_id)? {
        return Err(ScopedRoomError::Pending { missing: 0 });
    }
    let topic = channel_topic(room_id, channel_id)?;
    let (start, end) = (
        timeline_key(topic, 0, RoomOperationId::from_bytes(ZERO_ID)),
        timeline_key(topic, at_or_before_ms, RoomOperationId::from_bytes(MAX_ID)),
    );
    let rows = store.room_scoped_index_range_reverse(Table::Timeline, &start, &end, 1)?;
    rows.first()
        .map(|(key, _)| timeline_position(key))
        .transpose()
}

/// #51: `channel_id`'s newest `limit` listed creates in `room_id`, newest first. One bounded
/// reverse range read.
pub(super) fn newest_creates(
    store: &Store,
    room_id: RoomId,
    channel_id: RoomChannelId,
    limit: usize,
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    if permission_scope_dirty(store, room_id, channel_id)? {
        return Err(ScopedRoomError::Pending { missing: 0 });
    }
    let topic = channel_topic(room_id, channel_id)?;
    let (start, end) = (
        timeline_key(topic, 0, RoomOperationId::from_bytes(ZERO_ID)),
        timeline_key(topic, u64::MAX, RoomOperationId::from_bytes(MAX_ID)),
    );
    store
        .room_scoped_index_range_reverse(Table::Timeline, &start, &end, limit)?
        .iter()
        .map(|(key, _)| timeline_position(key).map(|(_, operation_id)| operation_id))
        .collect()
}

/// #37: the time a new message in `channel_id` is signed with, written at the local time
/// `now_ms`: after the channel's newest listed message ([`crate::MessageClock::stamp`]), its
/// replies included. A channel whose newest row cannot be read is stamped by the clock alone.
/// The author's own lane floor (`lane_time`, OR-4) applies after this one and is not capped:
/// a message the device once signed far ahead still lifts its later stamps to that time, as
/// a lane's times may never go back.
pub(super) fn message_stamp(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> u64 {
    // A modified client signs whatever time it likes, as `lane_time` lets it (AS-7, OR-4):
    // the tests of late and backdated content author it so.
    #[cfg(test)]
    if super::pacing::MODIFIED_CLIENT.with(std::cell::Cell::get)
        || app.scoped_room_runtime.index_knobs().paces_freely()
    {
        return now_ms;
    }
    let newest =
        newest_listed(app.store(), room_id, channel_id, u64::MAX).unwrap_or_else(|error| {
            tracing::debug!(
                ?error,
                "scoped send: the newest message is unreadable; stamped by the clock"
            );
            None
        });
    app.message_clock()
        .stamp(now_ms, newest.map(|(created_at_ms, _)| created_at_ms))
}

/// Design section 3.7 (M8): how many of the late-unread rows this device holds for
/// `account_id`'s `channel_id` still show (review round 1: a late arrival is never re-checked
/// once recorded, so one whose create has since been deleted or lost effect must be skipped
/// here instead -- the same [`IndexBatch::listing`] test [`ScopedRoomUseCases::unread_badge`]'s
/// own scan applies) -- among at most [`MAX_LATE_UNREAD_PER_CHANNEL`] rows read.
fn late_unread_count(
    batch: &mut IndexBatch<'_>,
    store: &Store,
    account_id: AccountId,
    room_id: RoomId,
    channel_id: RoomChannelId,
    history: ScopedChannelHistory,
) -> Result<u32, ScopedRoomError> {
    let (start, end) = late_unread_range(account_id, room_id, channel_id);
    let rows = store.room_scoped_index_range(
        Table::LateUnread,
        &start,
        &end,
        MAX_LATE_UNREAD_PER_CHANNEL,
    )?;
    let mut count: u32 = 0;
    for (_, value) in &rows {
        let bytes: [u8; 32] = value.as_slice().try_into().map_err(|_| corrupt())?;
        let operation_id = RoomOperationId::from_bytes(bytes);
        let Some(create_row) = batch.content(operation_id)? else {
            continue;
        };
        let listed = batch.listing(operation_id, &create_row)?;
        let in_thread = store
            .room_scoped_index_get(Table::ThreadOf, &hub_store::thread_of_key(operation_id))?
            .is_some();
        if create_row.chain.lane.account_id != account_id
            && !in_thread
            && history.shows(create_row.created_at_ms)
            && listed.shown
            && !listed.deleted
        {
            count = count.saturating_add(1);
        }
    }
    Ok(count)
}

/// Test-only: the rows one admission's commit wrote (PERF1's cost guard):
/// its operations, its channel objects, and its index rows by table. The
/// store adds its own heads, chain tip, revision and admission-log rows.
#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AdmissionRows {
    pub(super) operations: usize,
    pub(super) objects: usize,
    pub(super) index: BTreeMap<RoomScopedIndexTable, usize>,
}

#[cfg(test)]
impl AdmissionRows {
    /// Every row counted: operations, objects and index rows.
    pub(super) fn total(&self) -> usize {
        self.operations + self.objects + self.index.values().sum::<usize>()
    }
}

/// Test-only knobs of the index writer: lowered fallout budgets, so a few
/// operations reach them, and a drain that stops after a number of
/// transactions, as a crash would. Each is unset while zero.
#[cfg(test)]
#[derive(Default)]
pub(super) struct IndexTestKnobs {
    upgrade_work: std::sync::atomic::AtomicUsize,
    permission_pairs: std::sync::atomic::AtomicUsize,
    permission_chains: std::sync::atomic::AtomicUsize,
    permission_recomputes: std::sync::atomic::AtomicUsize,
    permission_rows: std::sync::atomic::AtomicUsize,
    /// Touch rows the index batches read (BE-09).
    touch_rows: std::sync::atomic::AtomicUsize,
    /// Lane rows the index batches read (ADR 0066).
    lane_rows: std::sync::atomic::AtomicUsize,
    /// Recounts an incremental aggregate move queued instead (BE-09).
    recounts: std::sync::atomic::AtomicUsize,
    /// Actual ChainPositions row results read for fork capacity/verdicts,
    /// including one overflow sentinel. No production atomic overhead.
    fork_scan_rows: std::sync::atomic::AtomicUsize,
    fork_scan_max: std::sync::atomic::AtomicUsize,
    first_chunk_rows: std::sync::atomic::AtomicUsize,
    drain_chunk_rows: std::sync::atomic::AtomicUsize,
    /// One more than the drain transactions a drain runs.
    drain_transactions: std::sync::atomic::AtomicUsize,
    store_bound: std::sync::atomic::AtomicUsize,
    lane_fork_heads: std::sync::atomic::AtomicUsize,
    governance_heads: std::sync::atomic::AtomicUsize,
    /// The most rows one drain transaction wrote, and how many drain
    /// transactions wrote any, since the last [`Self::take_drains`].
    drain_rows: std::sync::atomic::AtomicUsize,
    drains: std::sync::atomic::AtomicUsize,
    /// The items one decrypt worker transaction derives
    /// (`super::derived`), and the most one derived and how many derived
    /// any since the last [`Self::take_derives`].
    derive_chunk_items: std::sync::atomic::AtomicUsize,
    derive_items: std::sync::atomic::AtomicUsize,
    derives: std::sync::atomic::AtomicUsize,
    /// The rows the last admission's commit wrote (PERF1).
    admission_rows: std::sync::Mutex<Option<AdmissionRows>>,
    /// P-MODERATION-SCALE: this app neither paces its sends nor judges
    /// content by the rate limit, lane times, slow mode or the new-member
    /// wait, for a test about something else that sends in bursts.
    pace_freely: std::sync::atomic::AtomicBool,
    /// SP-5: how many authored commits still to come have a step after
    /// their commit fail, as a drain or own-read error there would.
    post_commit_failures: std::sync::atomic::AtomicUsize,
    /// The channels each `derived::publish_channels` call published, in
    /// order, since the last [`Self::take_published_channels`].
    published_channels: std::sync::Mutex<Vec<BTreeSet<RoomChannelId>>>,
    /// S5: every decrypt fold fails once its rows are planned, as a read
    /// error there would.
    fold_failures: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl IndexTestKnobs {
    pub(super) fn pace_freely(&self) {
        self.pace_freely
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    pub(super) fn paces_freely(&self) -> bool {
        self.pace_freely.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn note_upgrade_work(&self, records: usize) {
        self.upgrade_work
            .fetch_add(records, std::sync::atomic::Ordering::Relaxed);
    }
    pub(super) fn take_upgrade_work(&self) -> usize {
        self.upgrade_work
            .swap(0, std::sync::atomic::Ordering::Relaxed)
    }
    pub(super) fn take_lane_rows(&self) -> usize {
        self.lane_rows.swap(0, std::sync::atomic::Ordering::Relaxed)
    }
    pub(super) fn take_touch_rows(&self) -> usize {
        self.touch_rows
            .swap(0, std::sync::atomic::Ordering::Relaxed)
    }
    pub(super) fn take_permission_rows(&self) -> usize {
        self.permission_rows
            .swap(0, std::sync::atomic::Ordering::Relaxed)
    }
    pub(super) fn take_permission_chains(&self) -> usize {
        self.permission_chains
            .swap(0, std::sync::atomic::Ordering::Relaxed)
    }
    fn note_permission_chains(&self, count: usize) {
        self.permission_chains
            .fetch_add(count, std::sync::atomic::Ordering::Relaxed);
    }
    fn note_permission_recompute(&self) {
        self.permission_recomputes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub(super) fn take_permission_recomputes(&self) -> usize {
        self.permission_recomputes
            .swap(0, std::sync::atomic::Ordering::Relaxed)
    }
    pub(super) fn take_permission_pairs(&self) -> usize {
        self.permission_pairs
            .swap(0, std::sync::atomic::Ordering::Relaxed)
    }
    fn note_permission_pairs(&self, pairs: usize) {
        self.permission_pairs
            .fetch_add(pairs, std::sync::atomic::Ordering::Relaxed);
    }
    fn note_fork_scan(&self, rows: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        self.fork_scan_rows.fetch_add(rows, Relaxed);
        self.fork_scan_max.fetch_max(rows, Relaxed);
    }
    pub(super) fn reset_fork_scan_work(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        self.fork_scan_rows.store(0, Relaxed);
        self.fork_scan_max.store(0, Relaxed);
    }
    pub(super) fn fork_scan_work(&self) -> (usize, usize) {
        use std::sync::atomic::Ordering::Relaxed;
        (
            self.fork_scan_rows.load(Relaxed),
            self.fork_scan_max.load(Relaxed),
        )
    }
    fn read(value: &std::sync::atomic::AtomicUsize) -> Option<usize> {
        match value.load(std::sync::atomic::Ordering::Relaxed) {
            0 => None,
            value => Some(value),
        }
    }

    fn first_chunk_rows(&self) -> Option<usize> {
        Self::read(&self.first_chunk_rows)
    }

    fn drain_chunk_rows(&self) -> Option<usize> {
        Self::read(&self.drain_chunk_rows)
    }

    fn drain_transactions(&self) -> Option<usize> {
        Self::read(&self.drain_transactions).map(|limit| limit - 1)
    }

    fn store_bound(&self) -> Option<u64> {
        Self::read(&self.store_bound).map(|bound| bound as u64)
    }

    fn lane_fork_heads(&self) -> Option<usize> {
        Self::read(&self.lane_fork_heads)
    }

    fn governance_heads(&self) -> Option<usize> {
        Self::read(&self.governance_heads)
    }

    /// H2: lowers [`governance_head_bound`].
    pub(super) fn lower_governance_heads(&self, bound: usize) {
        self.governance_heads
            .store(bound, std::sync::atomic::Ordering::Relaxed);
    }

    /// H2: lowers [`MAX_LANE_FORK_HEADS`].
    pub(super) fn lower_lane_fork_heads(&self, bound: usize) {
        self.lane_fork_heads
            .store(bound, std::sync::atomic::Ordering::Relaxed);
    }

    fn note_drain(&self, rows: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        if rows > 0 {
            self.drain_rows.fetch_max(rows, Relaxed);
            self.drains.fetch_add(1, Relaxed);
        }
    }

    /// The most rows one drain transaction wrote and how many drain
    /// transactions wrote any, starting the count afresh.
    pub(super) fn take_drains(&self) -> (usize, usize) {
        use std::sync::atomic::Ordering::Relaxed;
        (
            self.drain_rows.swap(0, Relaxed),
            self.drains.swap(0, Relaxed),
        )
    }

    /// Lowers the store bound a lane chain keeps above its store floor.
    pub(super) fn lower_store_bound(&self, bound: usize) {
        self.store_bound
            .store(bound, std::sync::atomic::Ordering::Relaxed);
    }

    /// Lowers the rows an admission's transaction and a drain transaction
    /// write of fallout.
    pub(super) fn lower_budgets(&self, first_chunk_rows: usize, drain_chunk_rows: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        self.first_chunk_rows.store(first_chunk_rows, Relaxed);
        self.drain_chunk_rows.store(drain_chunk_rows, Relaxed);
    }

    pub(super) fn derive_chunk_items(&self) -> Option<usize> {
        Self::read(&self.derive_chunk_items)
    }

    pub(super) fn note_derive(&self, items: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        if items > 0 {
            self.derive_items.fetch_max(items, Relaxed);
            self.derives.fetch_add(1, Relaxed);
        }
    }

    /// The most items one decrypt worker transaction derived and how many
    /// worker transactions derived any, starting the count afresh.
    pub(super) fn take_derives(&self) -> (usize, usize) {
        use std::sync::atomic::Ordering::Relaxed;
        (
            self.derive_items.swap(0, Relaxed),
            self.derives.swap(0, Relaxed),
        )
    }

    /// Records the rows one admission's commit writes (PERF1): `operations`
    /// operations, `objects` channel objects and `index`.
    pub(super) fn note_admission(
        &self,
        operations: usize,
        objects: usize,
        index: &RoomScopedIndexDelta,
    ) {
        let mut tables = BTreeMap::new();
        for (table, _, _) in index.writes() {
            *tables.entry(table).or_insert(0) += 1;
        }
        let rows = AdmissionRows {
            operations,
            objects,
            index: tables,
        };
        *self
            .admission_rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rows);
    }

    /// The rows the last admission's commit wrote, if one committed since
    /// the last call.
    pub(super) fn take_admission_rows(&self) -> Option<AdmissionRows> {
        self.admission_rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// Records the channels one `derived::publish_channels` call published.
    pub(super) fn note_published_channels(&self, channels: &BTreeSet<RoomChannelId>) {
        self.published_channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(channels.clone());
    }

    /// The channels each `derived::publish_channels` call published since
    /// the last call, in order.
    pub(super) fn take_published_channels(&self) -> Vec<BTreeSet<RoomChannelId>> {
        std::mem::take(
            &mut *self
                .published_channels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Has every decrypt fold fail, or not, once its rows are planned.
    pub(super) fn fail_folds(&self, fail: bool) {
        self.fold_failures
            .store(fail, std::sync::atomic::Ordering::Relaxed);
    }

    fn fold_fails(&self) -> bool {
        self.fold_failures
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Lowers the items one decrypt worker transaction derives.
    pub(super) fn lower_derive_chunk(&self, items: usize) {
        self.derive_chunk_items
            .store(items, std::sync::atomic::Ordering::Relaxed);
    }

    /// Stops every drain after `transactions` transactions, or never for
    /// `None`.
    pub(super) fn stop_drains_after(&self, transactions: Option<usize>) {
        let value = transactions.map_or(0, |transactions| transactions + 1);
        self.drain_transactions
            .store(value, std::sync::atomic::Ordering::Relaxed);
    }

    /// SP-5: the next authored commit has a step after its commit fail.
    pub(super) fn fail_next_post_commit(&self) {
        self.post_commit_failures
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether this commit's steps after it fail, spending one failure.
    pub(super) fn post_commit_fails(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        self.post_commit_failures
            .fetch_update(Relaxed, Relaxed, |left| left.checked_sub(1))
            .is_ok()
    }
}

/// Test-only (review round 1, M2): overwrites `room_id`'s index meta row
/// with [`IndexMeta::stale`], preserving its current fallout counter --
/// simulating a room whose on-disk meta row predates a version bump, or
/// this slice entirely, without needing one actually stored in that old
/// format. The next call to [`ensure_index_ready`] then rebuilds it for
/// real, exactly as it would for a genuinely stale room.
#[cfg(test)]
pub(super) fn force_stale_for_test(store: &Store, room_id: RoomId) -> Result<(), ScopedRoomError> {
    let fallout_seqno = read_index_meta(store, room_id).map_or(0, |meta| meta.fallout_seqno);
    let mut delta = RoomScopedIndexDelta::for_room(room_id);
    delta.put(
        Table::IndexMeta,
        &index_meta_key(room_id),
        &IndexMeta::stale(fallout_seqno).encode(),
    );
    store.commit_room_scoped_index(&delta)?;
    Ok(())
}

/// Test-only (M6): an index built before the `AnchorTimes` table, as a data
/// dir from the previous build has it: no anchor-time rows, and the previous
/// version in its meta row.
#[cfg(test)]
pub(super) fn simulate_pre_anchor_times_index_for_test(
    store: &Store,
    room_id: RoomId,
) -> Result<(), ScopedRoomError> {
    let mut delta = RoomScopedIndexDelta::for_room(room_id);
    for (key, _) in
        store.room_scoped_index_range(Table::AnchorTimes, &[], &[u8::MAX; 256], usize::MAX)?
    {
        delta.delete(Table::AnchorTimes, &key);
    }
    let fallout_seqno = read_index_meta(store, room_id).map_or(0, |meta| meta.fallout_seqno);
    delta.put(
        Table::IndexMeta,
        &index_meta_key(room_id),
        &IndexMeta {
            version: INDEX_VERSION - 1,
            body_rules: hub_core::channel_message_payload::BODY_RULES_VERSION,
            fallout_seqno,
        }
        .encode(),
    );
    store.commit_room_scoped_index(&delta)?;
    Ok(())
}

/// Test-only: how many `AnchorTimes` rows the store holds.
#[cfg(test)]
pub(super) fn anchor_times_rows_for_test(store: &Store) -> Result<usize, ScopedRoomError> {
    Ok(store
        .room_scoped_index_range(Table::AnchorTimes, &[], &[u8::MAX; 256], usize::MAX)?
        .len())
}

/// The tables a rebuild from the stored operations fills: every shared
/// content table, not the fallout queue, the index meta or this device's
/// own snapshots and refusals.
#[cfg(test)]
pub(super) const REBUILT_TABLES: [RoomScopedIndexTable; 19] = [
    Table::ChainPositions,
    Table::ChainTimes,
    Table::LaneAnchors,
    Table::AnchorTimes,
    Table::Content,
    Table::Chains,
    Table::Lanes,
    Table::Timeline,
    Table::Messages,
    Table::Touches,
    Table::ChainTouches,
    Table::MessageIds,
    Table::EpochContent,
    Table::KeyGrants,
    Table::SealRecipients,
    Table::KeyHistoryGrants,
    Table::SealHolders,
    Table::Fingerprints,
    Table::ObjectReferences,
];

/// A [`MessageRow`] value without its trailing receive time.
#[cfg(test)]
fn message_value_without_received_time(value: &[u8]) -> Vec<u8> {
    let mut input = RowReader(value);
    let mut fields = || -> Result<(), ScopedRoomError> {
        input.id()?;
        input.id()?;
        input.u32()?;
        input.u64()?;
        input.id()?;
        input.u64()?;
        input.optional_id()?;
        ContentStanding::read(&mut input)?;
        input.u32()?;
        input.optional_u64()?;
        input.optional_id()?;
        Ok(())
    };
    match fields() {
        Ok(()) => value[..value.len() - input.0.len()].to_vec(),
        Err(_) => value.to_vec(),
    }
}

/// Every row `store` holds of [`REBUILT_TABLES`].
#[cfg(test)]
pub(super) fn index_rows(store: &Store) -> Result<IndexRowSnapshot, ScopedRoomError> {
    let mut rows = BTreeMap::new();
    for table in REBUILT_TABLES {
        for (key, value) in
            store.room_scoped_index_range(table, &[], &[u8::MAX; 256], usize::MAX)?
        {
            // A rebuild cannot know when this device first stored a message.
            let value = if table == Table::Messages {
                message_value_without_received_time(&value)
            } else {
                value
            };
            rows.insert((table, key), value);
        }
    }
    Ok(rows)
}

/// The rows of [`REBUILT_TABLES`] a rebuild of `room_id`'s content index
/// from its stored writer-lane operations and governance alone gives
/// (design section 8.1, I7): every operation judged afresh, in an order
/// that stores each after what it rests on, then every fallout that
/// storing them queued applied.
#[cfg(test)]
pub(super) fn rebuild(app: &HubApp, room_id: RoomId) -> Result<IndexRowSnapshot, ScopedRoomError> {
    let store = app.store();
    let mut batch = IndexBatch {
        rows: Rows::rebuilding(store, room_id),
        judging: Judging::Rebuild,
        ..IndexBatch::new(app, room_id)
    };
    let mut waiting = Vec::new();
    for scope in store.room_scoped_known_scopes(room_id)? {
        if scope.kind == RoomScopeKind::WRITER_LANE {
            waiting.extend(authoring::fetch_scope_operations(store, scope)?);
        }
    }
    waiting.sort_by_key(|operation| {
        (
            operation.unsigned.id_body.author_seq,
            operation.unsigned.operation_id,
        )
    });
    loop {
        let before = waiting.len();
        let mut next = Vec::new();
        for operation in waiting {
            match batch.judge(&operation)? {
                ContentJudgment::Store(row) => batch.store(&operation, row)?,
                _ => next.push(operation),
            }
        }
        if next.is_empty() || next.len() == before {
            break;
        }
        waiting = next;
    }
    // A queued recount (`IndexBatch::run_aggregate_task`) runs a chunk per call.
    while !batch.run_fallout(usize::MAX)? {}
    Ok(batch
        .rows
        .writes
        .into_iter()
        .filter(|((table, _), _)| REBUILT_TABLES.contains(table))
        .filter_map(|(row, value)| Some((row, value?)))
        .collect())
}

/// `operation_id`'s standing as its stored content row holds it, `None`
/// when none is stored.
#[cfg(test)]
pub(super) fn stored_standing(
    store: &Store,
    operation_id: RoomOperationId,
) -> Result<Option<ContentStanding>, ScopedRoomError> {
    store
        .room_scoped_index_get(Table::Content, &content_key(operation_id))?
        .map(|raw| ContentRow::decode(&raw).map(|row| row.standing))
        .transpose()
}

/// The winning edit and the tombstone count the message row of the create
/// `create_operation_id` holds, `None` when none is stored (BE-09).
#[cfg(test)]
pub(super) fn stored_aggregate(
    store: &Store,
    create_operation_id: RoomOperationId,
) -> Result<Option<(Option<RoomOperationId>, u32)>, ScopedRoomError> {
    let Some(create) = store
        .room_scoped_index_get(Table::Content, &content_key(create_operation_id))?
        .map(|raw| ContentRow::decode(&raw))
        .transpose()?
    else {
        return Ok(None);
    };
    let Some(raw) =
        store.room_scoped_index_get(Table::Messages, &messages_key(create_operation_id))?
    else {
        return Ok(None);
    };
    let message = MessageRow::decode(&raw, &create)?;
    Ok(Some((
        message.edit.map(|(_, edit)| edit),
        message.tombstones,
    )))
}

/// The standing a content row's value holds.
#[cfg(test)]
pub(super) fn content_standing(value: &[u8]) -> Result<ContentStanding, ScopedRoomError> {
    Ok(ContentRow::decode(value)?.standing)
}

/// `operation_id`'s standing re-judged now against its chain's current
/// state and governance -- what a reader overlays on a row a pending
/// fallout range still covers (design section 5.8) -- `None` when none is
/// stored.
#[cfg(test)]
pub(super) fn current_standing(
    app: &HubApp,
    room_id: RoomId,
    operation_id: RoomOperationId,
) -> Result<Option<ContentStanding>, ScopedRoomError> {
    let mut batch = IndexBatch::new(app, room_id);
    let Some(row) = batch.content(operation_id)? else {
        return Ok(None);
    };
    let state = batch.state()?;
    let chain_state = batch.chain_state(row.chain, &state)?;
    let standing = batch.standing(
        &state,
        row.chain,
        &chain_state,
        row.seq,
        operation_id,
        row.kind,
        row.epoch,
        row.created_at_ms,
        None,
    )?;
    Ok(Some(standing))
}

/// Whether `room_id`'s fallout queue is empty.
#[cfg(test)]
pub(super) fn fallout_empty(store: &Store, room_id: RoomId) -> Result<bool, ScopedRoomError> {
    let (start, end) = (
        fallout_key(room_id, RoomScopeId::from_bytes(ZERO_ID), 0),
        fallout_key(room_id, RoomScopeId::from_bytes(MAX_ID), u64::MAX),
    );
    Ok(store
        .room_scoped_index_range(Table::Fallout, &start, &end, 1)?
        .is_empty())
}

#[cfg(test)]
mod anchor_overlay_tests {
    use super::*;
    #[test]
    fn reverse_anchor_point_read_respects_batch_puts_and_deleted_top() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let room = RoomId::from_bytes([0x61; 32]);
        let mut delta = RoomScopedIndexDelta::for_room(room);
        for key in [vec![1], vec![2], vec![3]] {
            delta.put(Table::LaneAnchors, &key, &key);
        }
        store.commit_room_scoped_index(&delta).unwrap();
        let mut rows = Rows::new(&store, room);
        rows.delete(Table::LaneAnchors, &[3]);
        assert_eq!(
            rows.last(Table::LaneAnchors, &[0], &[255]).unwrap(),
            Some((vec![2], vec![2]))
        );
        rows.put(Table::LaneAnchors, &[4], vec![9]);
        assert_eq!(
            rows.last(Table::LaneAnchors, &[0], &[255]).unwrap(),
            Some((vec![4], vec![9]))
        );
        rows.delete(Table::LaneAnchors, &[4]);
        rows.delete(Table::LaneAnchors, &[2]);
        assert_eq!(
            rows.last(Table::LaneAnchors, &[0], &[255]).unwrap(),
            Some((vec![1], vec![1]))
        );
        assert!(rows.last(Table::LaneAnchors, &[5], &[4]).unwrap().is_none());
    }
}

/// After-tag rule: the persisted reason and overlay codes never change; a
/// new reason or overlay takes the next free code.
#[cfg(test)]
mod code_table_tests {
    use super::*;

    #[test]
    fn stored_reason_codes_never_change() {
        let pinned = [
            (ScopedRejectReason::IneffectiveReference, 1),
            (ScopedRejectReason::AfterDenialCutoff, 2),
            (ScopedRejectReason::PermissionRevoked, 3),
            (ScopedRejectReason::ChannelAccessRevoked, 4),
            (ScopedRejectReason::ChannelAccessDenied, 5),
            (ScopedRejectReason::SendMessagePermissionDenied, 6),
            (ScopedRejectReason::ChannelReadOnly, 7),
            (ScopedRejectReason::ReactionPermissionDenied, 8),
            (ScopedRejectReason::MessageDeletePermissionDenied, 9),
            (ScopedRejectReason::VoiceChannelContent, 10),
            (ScopedRejectReason::ChannelKeyEpochMismatch, 11),
            (ScopedRejectReason::Equivocation, 12),
            (ScopedRejectReason::AnchorBehindEpoch, 13),
            (ScopedRejectReason::AttachPermissionDenied, 14),
            (ScopedRejectReason::GroupStructureFixed, 15),
            (ScopedRejectReason::GroupRolesFixed, 16),
            (ScopedRejectReason::GroupSettingsInvalid, 17),
            (ScopedRejectReason::GroupInviteRequired, 18),
            (ScopedRejectReason::GroupApprovalRequired, 19),
            (ScopedRejectReason::Unanchored, 20),
        ];
        assert!(REASONS.len() >= pinned.len(), "a stored reason was removed");
        for (reason, code) in pinned {
            assert_eq!(reason_code(reason), code, "{reason:?} changed its code");
            assert_eq!(reason_of(code), reason, "code {code} reads another reason");
        }
        assert_eq!(reason_code(ScopedRejectReason::InvalidPayload), 0);
        assert_eq!(reason_of(0), ScopedRejectReason::InvalidPayload);
    }
}
