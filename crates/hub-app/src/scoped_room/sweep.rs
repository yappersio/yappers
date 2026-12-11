//! The sweep (ADR 0055 plan slice S34d, owner decisions 29, 32 and 33): what
//! a device completes in a channel after admitting another device's batch
//! that changed who reads the channel or took something from someone there,
//! wherever that batch's author could not.
//!
//! A grant of channel access, a role assignment, an Admin appointment and a
//! loss each carry, in their own batch, the keys of every channel their
//! author reads ([`ScopedRoomUseCases::grant_channel_access`],
//! `super::roles`, `super::denial`). A loss states nothing in any channel
//! (ADR 0066): its signed time is the whole boundary. It also rotates the
//! channels it leaves exposed when its line epoch is old enough; otherwise
//! the send path and this sweep rotate them, the sweep also for the loss's
//! own author ([`sweep_trigger`]). A channel its author does not read, or
//! whose keys its author cannot open, is left behind: a new reader there
//! holds no key, and a reader that lost access still holds the current key.
//! So a device that admits such a batch from elsewhere sweeps the channels
//! it touches -- every channel for a Space-scope role, Admin or denial
//! operation, its own channel for a channel access grant or revoke
//! ([`sweep_trigger`]) -- a while later ([`DueSweep`]), and authors, from the
//! state it reads then, what a device with its standing may:
//!
//! 1. **A rotation**, with `manage_channels` and access, when the channel's
//!    current epoch reached an account that no longer reads it
//!    ([`epoch_rotation::epoch_refresh`]).
//! 2. **A reseal**, with access and the current epoch's key: that epoch to
//!    every reader holding no key of it ([`epoch_rotation::unsealed_readers`]).
//! 3. **History**, with access and each epoch's key: every admitted epoch to
//!    every reader of the channel's whole history holding no key of it -- the
//!    owner, every Admin and, since ADR 0055 plan slice S35, every member
//!    whose history there is `ALL_RETAINED`
//!    ([`epoch_rotation::history_readers`],
//!    [`ScopedRoomUseCases::seal_retained_epochs`]).
//!
//! 4. **Devices** (ADR 0055 plan slice S37e): for every account whose
//!    devices the sweep checks -- one whose authority this device newly
//!    holds with another current manifest, or this device's own account --
//!    a rotation, with `manage_channels`, when the current epoch reached one
//!    of its revoked devices, then the keys its active devices lack
//!    ([`epoch_rotation::reached_revoked_device`],
//!    [`ScopedRoomUseCases::seal_account_devices`]; see `super::epoch_rotation`'s
//!    "Devices"). Audit 2026-12-10 HIGH-1: any reader seals another
//!    account's devices, `manage_channels` or not, ranked behind the
//!    `manage_channels` holders (see "Who acts").
//!
//! An ownership transfer (plan slice S38) asks for a sweep of every channel
//! too, so step 3 seals every channel's history to the new owner wherever
//! the transfer's batch could not.
//!
//! A channel this device does not read is skipped: it holds no key there.
//! So is a deleted channel, and every channel of a deleted Space (ADR 0055
//! plan slice S41c): nothing is ever written or read there again, so none
//! of its keys is owed.
//!
//! # When
//!
//! SEC-1: the watcher also pays the local owed rotations a loss
//! batch recorded when it skipped its in-batch rotation -- when a row falls
//! due, and in its first pass after a start for the rows already due -- so
//! the wait before a pass is the smaller of the sweep's own and the room's
//! earliest owed row. A sweep waits: [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] -- by which time
//! every session of this device has run a heads round since the trigger and
//! pulled what its peer held, the originating batch's records, keys and
//! rotations included -- plus a jitter of one to five seconds, so the devices
//! that admitted the same batch at once spread out and each sees what the
//! first ones authored. Whatever else triggers the room's watcher meanwhile
//! joins that sweep rather than pushing it back. The whole sweep holds the
//! room lock, so a record is never authored from a state an admission has
//! since overtaken; each channel reads the room's governance once under it,
//! and again only after a step committed something, so a sweep that finds
//! everything done authors nothing and costs one read of the governance per
//! channel, plus the channel's lane rows in a sweep a loss asked for.
//!
//! # Many sweepers
//!
//! Every device that admitted the batch may sweep, and all of them doing it
//! at once stays correct: records of one loss intersect, and each records
//! only what the loss's author could not; concurrent rotations resolve to
//! one current epoch by decision 29 (the higher number, then the first one
//! canonical order admits), and each sealed its own epoch to every reader it
//! saw; a key sealed twice to one device counts once.
//!
//! # Who acts (P-SPACE-SCALE SS6)
//!
//! Correct is not cheap: a hundred readers online would each seal the same
//! gap. So the rotation, the reseal, the history and the seals of other
//! accounts' devices (steps 2 to 5; the ranked steps) are ranked. Every
//! device ranks the devices eligible for a step the same way
//! ([`sweep_rank`]): the current epoch's holders by the sealed keys that
//! count, only the `manage_channels` holders among them for a rotation,
//! ordered by `BLAKE3("hub.sweep-rank.v1" || trigger || channel || device)`,
//! where the trigger is the smallest id among the operations that asked for
//! the sweep. Rank 0 acts in the sweep itself; rank r defers the step by
//! `min(r, 40) x 15 s` ([`RANK_STEP`], [`MAX_RANK_WAIT`]) and then acts only
//! once it had an equal digest exchange on the channel with another account
//! since it deferred ([`super::registry::ScopedRoomRuntime::equal_exchanges`]),
//! from the state it reads then: a gap an earlier rank filled authors
//! nothing. Fifteen seconds is far more than a seal takes to arrive, so the
//! first online device in rank order acts alone; one whose view of the
//! eligible devices differs costs a duplicate, never a missed seal, since
//! every eligible device acts by rank 40. Ranks read ids only, delays the
//! monotonic clock. The records (step 1) and the local account's own devices
//! are not ranked, and the send path never waits.
//!
//! Step 5's seals of another account's devices are open to every reader
//! (audit 2026-12-10 HIGH-1): the eligible devices are then every device the
//! current epoch's counted keys reach, and a device without
//! `manage_channels` takes its rank there plus one, so a `manage_channels`
//! holder's rank 0 acts first and a member's never in a trigger's first
//! pass. A member takes any reader's seal of a device for held
//! ([`epoch_rotation::EpochDeviceHolders::claimed`]), so after one member's
//! seal arrives the members ranked behind it author nothing; a
//! `manage_channels` holder still counts only its own kind's seals (review
//! finding 2) and seals such a device once more.
//!
//! # The watcher
//!
//! The session runtime watches every room it holds or dials a session in
//! ([`ScopedSweeps::watch`]): one task per room reads the room's admission
//! broadcast, the one the gossip driver fans out from, for its whole life.
//! What this device authored itself never triggers a sweep -- its own batch
//! already did what it could -- and a watcher that falls behind the
//! broadcast sweeps every channel, since it cannot tell what it missed.
//!
//! Each watcher also reads the authority-change broadcast (ADR 0055 plan
//! slice S37e, `registry::ScopedRoomRuntime::authority_changes`): an account
//! of the room's members whose devices changed asks for step 5 for that
//! account alone in every channel, and a watcher that falls behind it checks
//! every member's devices. A watcher's first sweep, as it starts, checks
//! this device's own account's devices: a sibling paired while this device
//! was offline gets its keys too. So does a key that reaches this device's
//! account only later, sealed in a batch from elsewhere after that first
//! sweep (an old epoch's seal a slow history pull brought): its channels'
//! keys are sealed to the account's other devices a few seconds later, the
//! own account's devices alone, and seals arriving meanwhile join that pass
//! ([`own_seal_channels`], [`ScopedRoomUseCases::seal_own_devices`]).
//!
//! # Expired invites
//!
//! Each watcher also cancels, with a signed `TARGET_INVITE_CANCELLED`, the
//! open targeted invites its own device issued in the room once they
//! expired by more than the allowed clock skew
//! ([`ScopedRoomUseCases::cancel_expired_own_invites`]): first a while after
//! it starts, then when the earliest invite ahead is due, at least every
//! [`INVITE_EXPIRY_RECHECK`]. An acceptance only claims its own signing
//! time, so one that had seen the cancellation has no effect whatever time
//! it claims. Only the issuing device cancels, so an invite is cancelled
//! once, not by every sibling, and the skew margin keeps a fast clock from
//! cancelling an invite its invitee may still accept in time. Only the
//! account's own invites are looked at, the open ones alone, never the
//! members.
//!
//! # Who seals a changed account's devices
//!
//! Every reader that learns of a changed account could seal its new devices
//! or rotate away from a revoked one, each authoring its own operations, so
//! at five hundred members a pairing would cost a channel hundreds of them.
//! The account's own devices go first: a change of the local account's
//! devices is swept like any trigger, and a new sibling gets every epoch
//! from it. Another account's change is two sweeps: a rotation away from a
//! revoked device of it, by a `manage_channels` holder, as soon as any
//! trigger's -- a revoked device must stop reading new epochs soon -- and
//! the keys its devices lack much later ([`OTHER_DEVICES_SWEEP_DELAY`], plus
//! up to [`OTHER_DEVICES_SWEEP_SPAN_MS`] drawn at random), in a slot of its
//! own no other trigger brings forward ([`SweepTarget::seal_others`]). Each
//! authors only what is still missing when it runs: once one sealer's
//! operations arrive, a device holding a key is sealed nothing more, and a
//! current epoch no longer reaching a revoked device rotates no more. The
//! spread keeps the readers that seal before any other's seal arrives few;
//! see `same_account_tests.rs` for the count at five hundred members. The
//! rotations of several holders learning of one revocation at once are not
//! spread.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::{Arc, PoisonError},
    time::Duration,
};

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomOwnershipOfferClosedAction, RoomScopedControlAction,
        decode_room_scoped_control_action,
    },
    room_scoped_writer::decode_room_scoped_writer_keys_sealed,
    wire::Ed25519Signature,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState};
use hub_store::Store;
use tokio::{
    sync::broadcast::error::RecvError,
    task::{AbortHandle, JoinSet},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{HubApp, StateInvalidationScope};

use super::{
    SCOPED_SYNC_ANTI_ENTROPY_INTERVAL, ScopedRoomError, ScopedRoomUseCases,
    authoring::{self, SealedEpochKey},
    epoch_rotation::{self, EpochRefresh},
    governance, index, projection,
    registry::{ScopedAdmissionPath, ScopedLiveAdmission},
    session_runtime::current_time_ms,
};

/// The shortest jitter a sweep waits beyond
/// [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] (see the module doc's "When").
const SWEEP_JITTER_MIN: Duration = Duration::from_secs(1);
/// How far past [`SWEEP_JITTER_MIN`] the jitter spreads, in milliseconds.
const SWEEP_JITTER_SPAN_MS: u64 = 4_000;
/// ADR 0055 plan slice S37e: the least a sweep of another account's devices
/// waits beyond [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`], so the account's own
/// devices seal first (see the module doc's "Who seals a changed account's
/// devices").
const OTHER_DEVICES_SWEEP_DELAY: Duration = Duration::from_secs(30);
/// How far past [`OTHER_DEVICES_SWEEP_DELAY`] that wait spreads, in
/// milliseconds.
const OTHER_DEVICES_SWEEP_SPAN_MS: u64 = 270_000;
/// Security hunt 2026-11-12, #10: the longest a watcher waits before it
/// looks again for its account's expired targeted invites (see the module
/// doc's "Expired invites"), so one issued since the last look is
/// cancelled within about this long of its expiry.
const INVITE_EXPIRY_RECHECK: Duration = Duration::from_secs(60 * 60);
/// P-SPACE-SCALE SS6: how much longer each rank waits than the one before
/// it (see the module doc's "Who acts").
const RANK_STEP: Duration = Duration::from_secs(15);
/// The highest rank that waits longer than the one before it: every
/// eligible device acts by then.
const MAX_RANK_WAIT: u32 = 40;
/// The context of [`sweep_rank`]'s hash.
const SWEEP_RANK_CONTEXT: &str = "hub.sweep-rank.v1";
/// The context of [`rank_wait`]'s spread past [`MAX_RANK_WAIT`].
const SWEEP_SPREAD_CONTEXT: &str = "hub.sweep-spread.v1";
/// SEC-1: how far an inbound owed rotation's due time spreads past
/// [`super::denial::OWED_ROTATION_DELAY_MS`], so the manager devices that
/// admit one loss do not all rotate in the same second (see
/// [`owed_rotation_spread_ms`]).
const OWED_ROTATION_SPREAD_MS: u64 = 30_000;
/// The context of [`owed_rotation_spread_ms`]'s hash.
const OWED_ROTATION_SPREAD_CONTEXT: &str = "hub.owed-rotation-spread.v1";

/// The ranked steps of one channel (see the module doc's "Who acts").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RankedSteps(u8);

impl RankedSteps {
    /// Step 2, and step 5's rotation away from a revoked device.
    pub(super) const ROTATE: Self = Self(1);
    /// Step 3.
    pub(super) const RESEAL: Self = Self(2);
    /// Step 4.
    pub(super) const HISTORY: Self = Self(4);
    /// Step 5's seals of other accounts' devices.
    pub(super) const DEVICES: Self = Self(8);

    pub(super) const fn contains(self, step: Self) -> bool {
        self.0 & step.0 == step.0
    }

    const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// How one pass of a sweep treats the ranked steps (see the module doc's
/// "Who acts").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SweepPass {
    /// Every step acts whatever this device's rank.
    #[cfg(test)]
    Every,
    /// A trigger's sweep: a ranked step acts at rank 0 and is deferred at
    /// any other; `trigger` is the smallest id among the operations that
    /// asked for it.
    First { trigger: [u8; 32] },
    /// A deferred pass: the ranked steps in `steps` act whatever the rank;
    /// nothing else runs.
    Deferred { steps: RankedSteps },
}

/// Ranked steps of one channel a [`SweepPass::First`] deferred, by this
/// device's rank for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeferredSteps {
    pub(super) channel_id: RoomChannelId,
    pub(super) steps: RankedSteps,
    pub(super) rank: u32,
}

/// How long a step deferred at `rank` waits after the sweep that deferred it:
/// [`RANK_STEP`] per rank, up to rank [`MAX_RANK_WAIT`]. Past that rank each
/// device waits as long again at most, by a hash of `spread` (its own id),
/// so the devices ranked past it do not all act at once (security review
/// 2026-11-12, verified-6 H3).
pub(super) fn rank_wait(rank: u32, spread: &[u8]) -> Duration {
    let ranked = RANK_STEP * rank.min(MAX_RANK_WAIT);
    if rank <= MAX_RANK_WAIT {
        return ranked;
    }
    let window = u64::try_from((RANK_STEP * MAX_RANK_WAIT).as_millis()).unwrap_or(u64::MAX);
    let hash = blake3::Hasher::new_derive_key(SWEEP_SPREAD_CONTEXT)
        .update(spread)
        .finalize();
    let mut first = [0; 8];
    first.copy_from_slice(&hash.as_bytes()[..8]);
    ranked + Duration::from_millis(u64::from_be_bytes(first) % window.max(1))
}

/// `device_id`'s rank among `eligible` for one sweep step of `channel_id`
/// asked for by `trigger` (see the module doc's "Who acts"): how many of
/// them hash lower. Every device computes the same rank for a device from
/// the same ids, its own presence in `eligible` or not.
pub(super) fn sweep_rank(
    trigger: &[u8; 32],
    channel_id: RoomChannelId,
    device_id: DeviceId,
    eligible: impl IntoIterator<Item = DeviceId>,
) -> u32 {
    let own = rank_hash(trigger, channel_id, device_id);
    let lower = eligible
        .into_iter()
        .collect::<BTreeSet<DeviceId>>()
        .into_iter()
        .filter(|other| *other != device_id && rank_hash(trigger, channel_id, *other) < own)
        .count();
    u32::try_from(lower).unwrap_or(u32::MAX)
}

fn rank_hash(trigger: &[u8; 32], channel_id: RoomChannelId, device_id: DeviceId) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(SWEEP_RANK_CONTEXT);
    hasher.update(trigger);
    hasher.update(channel_id.as_bytes());
    hasher.update(device_id.as_bytes());
    *hasher.finalize().as_bytes()
}

/// One channel's ranked steps during a sweep pass: which act now, and which
/// a first pass defers by rank.
struct StepGate {
    pass: SweepPass,
    channel_id: RoomChannelId,
    device_id: DeviceId,
    deferred: BTreeMap<u32, RankedSteps>,
}

impl StepGate {
    fn new(pass: SweepPass, channel_id: RoomChannelId, device_id: DeviceId) -> Self {
        Self {
            pass,
            channel_id,
            device_id,
            deferred: BTreeMap::new(),
        }
    }

    /// Whether the unranked steps -- the records and the local account's own
    /// devices -- run in this pass.
    fn unranked(&self) -> bool {
        !matches!(self.pass, SweepPass::Deferred { .. })
    }

    /// Whether `step`, which has work to do, acts now; a first pass ranks
    /// this device among `eligible` and defers it at any rank but 0.
    fn acts(
        &mut self,
        step: RankedSteps,
        eligible: impl FnOnce() -> Result<Vec<DeviceId>, ScopedRoomError>,
    ) -> Result<bool, ScopedRoomError> {
        self.acts_behind(step, 0, eligible)
    }

    /// [`Self::acts`] with this device's rank pushed back by `behind`: a
    /// device that holds no `manage_channels` ranks behind those that do
    /// (audit 2026-12-10 HIGH-1), so it never acts in a trigger's first pass.
    fn acts_behind(
        &mut self,
        step: RankedSteps,
        behind: u32,
        eligible: impl FnOnce() -> Result<Vec<DeviceId>, ScopedRoomError>,
    ) -> Result<bool, ScopedRoomError> {
        match self.pass {
            #[cfg(test)]
            SweepPass::Every => Ok(true),
            SweepPass::Deferred { steps } => Ok(steps.contains(step)),
            SweepPass::First { trigger } => {
                let rank = sweep_rank(&trigger, self.channel_id, self.device_id, eligible()?)
                    .saturating_add(behind);
                if rank == 0 {
                    return Ok(true);
                }
                let waits = self.deferred.entry(rank).or_default();
                *waits = waits.union(step);
                Ok(false)
            }
        }
    }

    fn into_deferred(self) -> impl Iterator<Item = DeferredSteps> {
        let channel_id = self.channel_id;
        self.deferred
            .into_iter()
            .map(move |(rank, steps)| DeferredSteps {
                channel_id,
                steps,
                rank,
            })
    }
}

/// The devices eligible for a ranked step of `channel_id` (see the module
/// doc's "Who acts"): every device the current epoch's keys that count
/// reach, only those of `manage_channels` holders for a rotation. None for a
/// channel with no epoch.
fn eligible_devices(
    store: &Store,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    managers_only: bool,
) -> Result<Vec<DeviceId>, ScopedRoomError> {
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return Ok(Vec::new());
    };
    Ok(index::counted_key_holders(store, state, current.epoch_id)?
        .into_iter()
        .filter(|(account_id, _, _)| {
            !managers_only || super::epoch_rotation::may_rotate(state, *account_id)
        })
        .map(|(_, device_id, _)| device_id)
        .collect())
}

/// The channels of one room a sweep visits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SweptChannels {
    /// Every channel this device knows: a Space-scope operation can change
    /// who reads any of them.
    Every,
    /// These channels alone: a channel access grant or revoke touches only
    /// its own.
    Only(BTreeSet<RoomChannelId>),
}

impl SweptChannels {
    /// Every channel either of `self` and `other` names.
    fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Only(mut ours), Self::Only(theirs)) => {
                ours.extend(theirs);
                Self::Only(ours)
            }
            _ => Self::Every,
        }
    }
}

/// What one sweep visits: its channels, the losses whose records it
/// completes there, and the accounts whose devices it checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SweepTarget {
    pub(super) channels: SweptChannels,
    /// The revocations that asked for the sweep, or `None` -- every loss --
    /// for a watcher that fell behind the broadcast and cannot tell which.
    pub(super) losses: Option<BTreeSet<RoomOperationId>>,
    /// ADR 0055 plan slice S37e: the accounts whose devices the sweep checks
    /// (step 5), or `None` -- every member's -- for a watcher that fell
    /// behind the authority-change broadcast.
    pub(super) accounts: Option<BTreeSet<AccountId>>,
    /// ADR 0055 plan slice S37e: whether step 5 also seals another account's
    /// devices the keys they lack -- a deferred sweep's work -- or only
    /// rotates away from its revoked devices, which is urgent (see the
    /// module doc's "Who seals a changed account's devices"). The local
    /// account's own devices are sealed either way.
    pub(super) seal_others: bool,
}

impl SweepTarget {
    /// Every channel, loss and account either of `self` and `other` names.
    fn union(self, other: Self) -> Self {
        Self {
            channels: self.channels.union(other.channels),
            losses: union_of(self.losses, other.losses),
            accounts: union_of(self.accounts, other.accounts),
            seal_others: self.seal_others || other.seal_others,
        }
    }

    /// ADR 0055 plan slice S37e: the devices of `accounts` in every channel,
    /// no loss, sealing other accounts' devices when `seal_others`.
    fn devices_of(accounts: Option<BTreeSet<AccountId>>, seal_others: bool) -> Self {
        Self {
            channels: SweptChannels::Every,
            losses: Some(BTreeSet::new()),
            accounts,
            seal_others,
        }
    }
}

/// Everything either of `ours` and `theirs` names, `None` standing for
/// everything.
fn union_of<T: Ord>(ours: Option<BTreeSet<T>>, theirs: Option<BTreeSet<T>>) -> Option<BTreeSet<T>> {
    match (ours, theirs) {
        (Some(mut ours), Some(theirs)) => {
            ours.extend(theirs);
            Some(ours)
        }
        _ => None,
    }
}

/// What `admission`, a batch this device just admitted, asks it to sweep,
/// with the greatest `created_at_ms` among the operations that ask it -- the
/// floor of every operation the sweep authors, which follows them -- and the
/// smallest of their ids, the trigger its ranks hash (see the module doc's
/// "Who acts"), or `None` when it asks nothing (see the module doc). A batch
/// this device authored asks only for the losses it carries, whose rotations
/// the sweep owes; a batch that arrived from elsewhere also asks for its
/// grants: a Space-scope denial, role assignment,
/// unassignment, update or deletion, Admin appointment or removal, device
/// loss (ADR 0055 plan slice S37g) or ownership transfer (plan slice S38)
/// asks for every channel, a channel access grant or revoke for its own
/// channel; each of them that is a loss -- a denial, an unassignment, an
/// update, a deletion, an Admin removal, a device loss, a transfer, a
/// revoke -- also names its loss.
pub(super) fn sweep_trigger(
    admission: &ScopedLiveAdmission,
) -> Option<(SweepTarget, u64, [u8; 32])> {
    let mut swept: Option<SweptChannels> = None;
    let mut losses = BTreeSet::new();
    let mut every_loss = false;
    let mut floor_ms = 0;
    let mut trigger: Option<RoomOperationId> = None;
    for live in &admission.operations {
        let body = &live.operation.unsigned.id_body;
        if body.operation_kind != RoomOperationKind::GOVERNANCE {
            continue;
        }
        let Ok(action) = decode_room_scoped_control_action(&live.operation) else {
            continue;
        };
        let (channels, loss, all) = match (action, body.scope.channel_id) {
            (
                DecodedRoomScopedControlAction::RoleAssigned(_)
                | DecodedRoomScopedControlAction::AdminAppointed(_),
                None,
            ) => (SweptChannels::Every, false, false),
            (
                DecodedRoomScopedControlAction::Denial(_)
                | DecodedRoomScopedControlAction::RoleUnassigned(_)
                | DecodedRoomScopedControlAction::RoleUpdated(_)
                | DecodedRoomScopedControlAction::RoleDeleted(_)
                | DecodedRoomScopedControlAction::AdminRemoved(_)
                | DecodedRoomScopedControlAction::OwnershipAccepted(_),
                None,
            ) => (SweptChannels::Every, true, false),
            (DecodedRoomScopedControlAction::ChannelAccessGranted(_), Some(channel_id)) => (
                SweptChannels::Only(BTreeSet::from([channel_id])),
                false,
                false,
            ),
            (DecodedRoomScopedControlAction::ChannelAccessRevoked(_), Some(channel_id)) => (
                SweptChannels::Only(BTreeSet::from([channel_id])),
                true,
                false,
            ),
            // ADR 0061: a channel override reduction is a loss in its own
            // channel; a category reduction reaches every channel following it.
            (DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_), Some(channel_id)) => {
                (
                    SweptChannels::Only(BTreeSet::from([channel_id])),
                    true,
                    false,
                )
            }
            (DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_), None) => {
                (SweptChannels::Every, true, false)
            }
            // A sync applies the category's (or its own) layer, whose loss ids
            // this batch does not name: let the sweep record every unrecorded
            // loss in the channel.
            (DecodedRoomScopedControlAction::ChannelPermissionSyncSet(_), Some(channel_id)) => (
                SweptChannels::Only(BTreeSet::from([channel_id])),
                true,
                true,
            ),
            _ => continue,
        };
        every_loss |= all;
        // A batch authored here carried its own keys and records; only its
        // losses still owe a rotation, which the ranked sweep makes.
        if live.path == ScopedAdmissionPath::Broadcast && !loss {
            continue;
        }
        swept = Some(match swept {
            Some(earlier) => earlier.union(channels),
            None => channels,
        });
        let operation_id = live.operation.unsigned.operation_id;
        if loss {
            losses.insert(operation_id);
        }
        floor_ms = floor_ms.max(body.created_at_ms);
        trigger = Some(trigger.map_or(operation_id, |earlier| earlier.min(operation_id)));
    }
    let target = SweepTarget {
        channels: swept?,
        losses: if every_loss { None } else { Some(losses) },
        accounts: Some(BTreeSet::new()),
        seal_others: true,
    };
    Some((target, floor_ms, trigger?.into_bytes()))
}

/// R2-C-01: the channels where `admission`, a batch this device just admitted,
/// brought from elsewhere a key sealed to a device of `own`, this device's
/// account (see the module doc's "The watcher"). What this device authored
/// itself never counts.
pub(super) fn own_seal_channels(
    admission: &ScopedLiveAdmission,
    own: AccountId,
) -> BTreeSet<RoomChannelId> {
    let mut channels = BTreeSet::new();
    for live in &admission.operations {
        let body = &live.operation.unsigned.id_body;
        if live.path == ScopedAdmissionPath::Broadcast
            || body.operation_kind != RoomOperationKind::WRITER_LANE_CONTROL
        {
            continue;
        }
        let Some(channel_id) = body.scope.channel_id else {
            continue;
        };
        let Ok(sealed) = decode_room_scoped_writer_keys_sealed(&live.operation) else {
            continue;
        };
        if sealed
            .groups
            .as_slice()
            .iter()
            .any(|group| group.target_account_id == own)
        {
            channels.insert(channel_id);
        }
    }
    channels
}

/// R2-C-01: the channels whose keys a watcher seals to its own account's other
/// devices, and when: a few seconds after the first seal that asked, so the
/// seals one history pull brings are one pass.
struct OwnSeals {
    at: Instant,
    channels: BTreeSet<RoomChannelId>,
}

/// One room's sweep waiting to run: when, what, the floor of the
/// `created_at_ms` it authors at, and the trigger its ranks hash (see
/// [`sweep_trigger`]).
struct DueSweep {
    at: Instant,
    target: SweepTarget,
    floor_ms: u64,
    trigger: [u8; 32],
}

impl DueSweep {
    /// A sweep of `target` due [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] plus a
    /// jitter from now (see the module doc's "When").
    fn new(target: SweepTarget, floor_ms: u64, trigger: [u8; 32]) -> Self {
        Self {
            at: Instant::now() + SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + sweep_jitter(),
            target,
            floor_ms,
            trigger,
        }
    }

    /// ADR 0055 plan slice S37e: a sweep of `target`, other accounts'
    /// devices, due much later (see the module doc's "Who seals a changed
    /// account's devices").
    fn deferred(target: SweepTarget, trigger: [u8; 32]) -> Self {
        let spread = Duration::from_millis(random_below(OTHER_DEVICES_SWEEP_SPAN_MS));
        let wait = SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + OTHER_DEVICES_SWEEP_DELAY + spread;
        Self {
            at: Instant::now() + wait,
            target,
            floor_ms: 0,
            trigger,
        }
    }

    /// This sweep, still due when it was, joined by a later trigger's
    /// `target`, `floor_ms` and `trigger`: it keeps the smaller trigger.
    fn joined(self, target: SweepTarget, floor_ms: u64, trigger: [u8; 32]) -> Self {
        Self {
            at: self.at,
            target: self.target.union(target),
            floor_ms: self.floor_ms.max(floor_ms),
            trigger: self.trigger.min(trigger),
        }
    }
}

/// `due`, a watcher's slot, joined by `target`, or a new sweep of it.
fn join_due(
    due: Option<DueSweep>,
    target: SweepTarget,
    floor_ms: u64,
    trigger: [u8; 32],
) -> DueSweep {
    match due {
        Some(earlier) => earlier.joined(target, floor_ms, trigger),
        None => DueSweep::new(target, floor_ms, trigger),
    }
}

/// P-SPACE-SCALE SS6: one channel's ranked steps a sweep deferred (see the
/// module doc's "Who acts"): when they are due, which, for which accounts'
/// devices, and the channel's equal-exchange count when they were deferred.
#[derive(Clone)]
pub(super) struct RankedSweep {
    pub(super) at: Instant,
    steps: RankedSteps,
    accounts: Option<BTreeSet<AccountId>>,
    floor_ms: u64,
    exchanges: u64,
}

impl RankedSweep {
    /// `steps` deferred by their rank from now, with `accounts`' devices for
    /// step 5, `exchanges` equal exchanges on the channel so far.
    pub(super) fn new(
        steps: &DeferredSteps,
        accounts: Option<BTreeSet<AccountId>>,
        floor_ms: u64,
        exchanges: u64,
        device_id: DeviceId,
    ) -> Self {
        Self {
            at: Instant::now() + rank_wait(steps.rank, device_id.as_bytes()),
            steps: steps.steps,
            accounts,
            floor_ms,
            exchanges,
        }
    }

    /// This deferral joined by a later one of the same channel: the earlier
    /// due time, every step and account, and the later exchange count, so
    /// it still waits for a digest the later deferral did not see.
    fn joined(self, other: Self) -> Self {
        Self {
            at: self.at.min(other.at),
            steps: self.steps.union(other.steps),
            accounts: union_of(self.accounts, other.accounts),
            floor_ms: self.floor_ms.max(other.floor_ms),
            exchanges: self.exchanges.max(other.exchanges),
        }
    }
}

/// A uniformly random jitter from [`SWEEP_JITTER_MIN`] up to
/// [`SWEEP_JITTER_SPAN_MS`] past it. A `fill` failure (practically
/// unreachable) falls back to the minimum, as the session runtime's own
/// jitter does.
fn sweep_jitter() -> Duration {
    SWEEP_JITTER_MIN + Duration::from_millis(random_below(SWEEP_JITTER_SPAN_MS))
}

/// SEC-1: when this watcher next pays `room_id`'s owed rotations, and the
/// due time it passes then: the room's earliest row, or `None` when it owes
/// none. A row still due after a pass waits for the watcher's ordinary sweep
/// interval rather than retrying in a loop of its own (`after_pay`), and
/// `current`, a wake already set, is never pulled earlier for a row that is
/// already due. CLK-3: a row due later than any this device writes now (one
/// written while the clock was far ahead, set right since) is due now, so the
/// fallback rotation does not wait for the clock to reach that date.
fn next_owed_wake(
    app: &Arc<HubApp>,
    room_id: RoomId,
    after_pay: bool,
    current: Option<Instant>,
) -> (Option<Instant>, u64) {
    let due_at_ms = match app.store().room_scoped_owed_rotation_earliest(room_id) {
        Ok(Some(due_at_ms)) => due_at_ms,
        Ok(None) => return (None, 0),
        Err(error) => {
            tracing::warn!(room = ?room_id, ?error, "scoped sweep: reading owed rotations failed");
            return (None, 0);
        }
    };
    let Some(now_ms) = current_time_ms() else {
        return (None, due_at_ms);
    };
    let latest_due_ms = now_ms
        .saturating_add(super::denial::OWED_ROTATION_DELAY_MS)
        .saturating_add(OWED_ROTATION_SPREAD_MS);
    let mut wait_ms = if due_at_ms > latest_due_ms {
        0
    } else {
        due_at_ms.saturating_sub(now_ms)
    };
    if after_pay && wait_ms == 0 {
        wait_ms = u64::try_from((SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + sweep_jitter()).as_millis())
            .unwrap_or(u64::MAX);
    }
    let candidate = Instant::now() + Duration::from_millis(wait_ms);
    let at = if after_pay {
        Some(candidate)
    } else if wait_ms == 0 {
        current.or(Some(candidate))
    } else {
        Some(current.map_or(candidate, |current| current.min(candidate)))
    };
    (at, due_at_ms)
}

/// A uniformly random number below `bound`, from OS entropy; zero should
/// that fail.
fn random_below(bound: u64) -> u64 {
    let mut bytes = [0_u8; 8];
    match OsEntropy.fill(&mut bytes) {
        Ok(()) => u64::from_le_bytes(bytes) % bound.max(1),
        Err(_) => 0,
    }
}

/// The session runtime's sweep watchers, one per room (see the module doc's
/// "The watcher"), ended with the runtime's own cancellation.
pub(super) struct ScopedSweeps {
    cancel: CancellationToken,
    watched: BTreeMap<RoomId, AbortHandle>,
    watchers: JoinSet<()>,
}

impl ScopedSweeps {
    /// No watcher yet; every one started later ends once `cancel` fires.
    pub(super) fn new(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            watched: BTreeMap::new(),
            watchers: JoinSet::new(),
        }
    }

    /// Starts a watcher for each of `room_ids` that has none yet, sweeping
    /// as `device`. A room keeps its watcher for the runtime's life, unless
    /// the account's directory hides it ([`Self::unwatch`]): a sweep in a
    /// room this device's account no longer reads anything of finds nothing
    /// to do.
    pub(super) fn watch(
        &mut self,
        app: &Arc<HubApp>,
        device: &Arc<DeviceKeyBundle>,
        room_ids: impl IntoIterator<Item = RoomId>,
    ) {
        // Watchers `unwatch` ended are reaped here.
        while self.watchers.try_join_next().is_some() {}
        // Multi-account Seeder: every sweep step authors (records, rotations, seals, checkpoints,
        // attestations, past fixes, invite expiries), so a serving-only app runs none. It only
        // records what a loss it admits owes (local rows, no signed record), so the next full
        // open pays it ([`record_owed_room`]).
        let serving_only = app.serving_only();
        for room_id in room_ids {
            if let btree_map::Entry::Vacant(entry) = self.watched.entry(room_id) {
                let app = Arc::clone(app);
                let device = Arc::clone(device);
                let cancel = self.cancel.clone();
                entry.insert(if serving_only {
                    self.watchers
                        .spawn(record_owed_room(app, device, room_id, cancel))
                } else {
                    self.watchers
                        .spawn(watch_room(app, device, room_id, cancel))
                });
            }
        }
    }

    /// ADR 0055 plan slice S37c: ends the watcher of each of `room_ids`, a
    /// Space the account's directory hides, whatever sweep it had due: this
    /// device authors nothing there any more. One started again later
    /// checks the room afresh.
    pub(super) fn unwatch(&mut self, room_ids: impl IntoIterator<Item = RoomId>) {
        for room_id in room_ids {
            if let Some(watcher) = self.watched.remove(&room_id) {
                watcher.abort();
            }
        }
    }

    /// Waits for every watcher to end, once the runtime's cancellation has
    /// fired.
    pub(super) async fn shutdown(mut self) {
        self.watchers.shutdown().await;
    }
}

/// A serving-only app's watcher of one room (multi-account Seeder, review HIGH-2): on the same
/// arms as [`watch_room`] it records the room's durable owed rotation for a reader loss this
/// manager device admits, and a non-manager's first sight of each exposed channel. Both are
/// local rows; it signs nothing, sweeps nothing and pays nothing, so the slot's next full open
/// (whose watcher pays owed rows at once) rotates the key the removed member held.
async fn record_owed_room(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    room_id: RoomId,
    cancel: CancellationToken,
) {
    let mut admissions = app.scoped_room_runtime.subscribe_live(room_id);
    let mut authority_changes = app.scoped_room_runtime.authority_changes().subscribe();
    let mut authority_changes_closed = false;
    let own = app.scoped_rooms().local_account_id().ok();
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            changed = authority_changes.recv(), if !authority_changes_closed => match changed {
                Ok(account_id) if Some(account_id) == own || room_member(&app, room_id, account_id) => {
                    owe_room_rotation(&app, &device, room_id);
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {
                    owe_room_rotation(&app, &device, room_id);
                }
                Err(RecvError::Closed) => authority_changes_closed = true,
            },
            received = admissions.recv() => match received {
                Ok(admission) => {
                    let inbound = admission
                        .operations
                        .iter()
                        .any(|live| live.path != ScopedAdmissionPath::Broadcast);
                    let loss = sweep_trigger(&admission).and_then(|(target, _, _)| {
                        target
                            .losses
                            .as_ref()
                            .is_some_and(|losses| !losses.is_empty())
                            .then_some(target)
                    });
                    if inbound && let Some(target) = loss {
                        owe_room_rotation(&app, &device, room_id);
                        note_exposures(&app, room_id, &target).await;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    owe_room_rotation(&app, &device, room_id);
                }
                Err(RecvError::Closed) => return,
            },
        }
    }
}

/// One room's watcher (see the module doc's "The watcher"): reads the room's
/// admission broadcast until `cancel` fires, and runs each sweep once it is
/// due.
async fn watch_room(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    room_id: RoomId,
    cancel: CancellationToken,
) {
    let mut admissions = app.scoped_room_runtime.subscribe_live(room_id);
    // ADR 0055 plan slice S37e: accounts whose devices changed, and first of
    // all this device's own account's (see the module doc's "The watcher").
    let mut authority_changes = app.scoped_room_runtime.authority_changes().subscribe();
    let mut authority_changes_closed = false;
    // KB4 bundle source capture: a bounded member-authority pass that only a
    // bundle epoch's exposure reads. It runs once bundle rotations are on;
    // until then no epoch is a bundle and a member change costs no pass.
    let mut source_jobs = super::key_bundle_sources::JobQueue::default();
    let mut source_due = super::key_bundle::BUNDLE_ROTATIONS_ENABLED.then(Instant::now);
    let mut source_retry = true;
    let source_wake = app.scoped_room_runtime.bundle_sources().wake(room_id);
    let own = app.scoped_rooms().local_account_id().ok();
    let mut due = own.map(|account_id| {
        let own_devices = SweepTarget::devices_of(Some(BTreeSet::from([account_id])), true);
        DueSweep::new(own_devices, 0, account_id.into_bytes())
    });
    // Other accounts' devices, in a slot of their own (see the module doc's
    // "Who seals a changed account's devices").
    let mut deferred: Option<DueSweep> = None;
    // P-SPACE-SCALE SS6: ranked steps waiting for their rank, by channel
    // (see the module doc's "Who acts").
    let mut ranked: BTreeMap<RoomChannelId, RankedSweep> = BTreeMap::new();
    // P-SPACE-CHECKPOINTS SC4: when this device writes the Space's due
    // checkpoint, once its rank's wait ends (`super::checkpoint`).
    let mut checkpoint_at: Option<Instant> = None;
    // R2-C-01: keys that reached this device's account late, for its siblings.
    let mut own_seals: Option<OwnSeals> = None;
    // Security hunt 2026-11-12, #10: the next look for this account's
    // expired invites, once a first catch-up had time to land.
    let mut invites_at =
        own.map(|_| Instant::now() + SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + sweep_jitter());
    // SEC-1: the room's owed rotations. The first pass runs at once, before
    // any of the ordinary sweep's wait, and pays the rows a restart left due
    // -- or clears them on a device that no longer holds `manage_channels`.
    let mut owed_at = Some(Instant::now());
    let mut owed_due_ms = current_time_ms().unwrap_or(0);
    // SEC-1: the first pass also records this non-manager device's first sight
    // of every exposed channel, so the notice survives a restart; later loss
    // sweeps record the channels they visit. `notice_at` is when the earliest
    // such sight turns the notice on, and its invalidation is published once.
    let mut first_sweep = true;
    let mut notice_at: Option<Instant> = None;
    loop {
        let wake = due.as_ref().map(|due| due.at);
        let own_seals_wake = own_seals.as_ref().map(|own_seals| own_seals.at);
        let deferred_wake = deferred.as_ref().map(|deferred| deferred.at);
        let ranked_wake = ranked.values().map(|ranked| ranked.at).min();
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            () = tokio::time::sleep_until(owed_at.unwrap_or_else(Instant::now)),
                if owed_at.is_some() =>
            {
                let paid = tokio::task::spawn_blocking({
                    let app = Arc::clone(&app);
                    let device = Arc::clone(&device);
                    move || app.scoped_rooms().pay_owed_rotations(&device, room_id, owed_due_ms)
                })
                .await;
                match paid {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(room = ?room_id, ?error, "scoped sweep: paying owed rotations failed");
                    }
                    Err(error) => {
                        tracing::warn!(?error, "scoped sweep: an owed rotation task failed");
                    }
                }
                (owed_at, owed_due_ms) = next_owed_wake(&app, room_id, true, owed_at);
            }
            () = tokio::time::sleep_until(notice_at.unwrap_or_else(Instant::now)),
                if notice_at.is_some() =>
            {
                notice_at = None;
                publish_space_invalidation(&app, room_id, own);
                if let Some(now_ms) = current_time_ms() {
                    let after_ms =
                        now_ms.saturating_sub(epoch_rotation::REMOVED_MEMBER_NOTICE_AFTER_MS);
                    notice_at = app
                        .scoped_room_runtime
                        .next_exposure_first_seen(room_id, after_ms)
                        .map(|first_seen_ms| {
                            let wait_ms = epoch_rotation::notice_wait_ms(first_seen_ms, now_ms);
                            Instant::now() + Duration::from_millis(wait_ms)
                        });
                }
            }
            _ = source_wake.notified() => source_retry = true,
            () = tokio::time::sleep_until(source_due.unwrap_or_else(Instant::now)),
                if source_due.is_some() =>
            {
                source_due = None;
                if let Some(job) = source_jobs.take() {
                    // Metadata reads and governance locks: off the async
                    // runtime like the sweep steps beside it.
                    let kept = job.clone();
                    let ran = tokio::task::spawn_blocking({
                        let app = Arc::clone(&app);
                        move || app.scoped_room_runtime.bundle_sources().run(&app, job)
                    })
                    .await
                    .unwrap_or_else(|error| {
                        tracing::warn!(?error, "scoped sweep: a source capture task failed");
                        app.scoped_room_runtime.bundle_sources().abandon(&kept);
                        Ok(Vec::new())
                    });
                    match ran {
                        Ok(accounts) => {
                            if !accounts.is_empty() {
                                let accounts = Some(accounts.into_iter().collect());
                                (due, deferred) =
                                    schedule_devices(due, deferred, accounts, [0; 32]);
                            }
                        }
                        Err(error) => {
                            source_retry = false;
                            tracing::warn!(
                                room = ?room_id,
                                ?error,
                                "bundle source capture waits for an event"
                            );
                        }
                    }
                }
            }
            // Ahead of the broadcast, so steady traffic never holds a due
            // sweep back.
            () = tokio::time::sleep_until(wake.unwrap_or_else(Instant::now)), if wake.is_some() => {
                if let Some(sweep) = due.take() {
                    // SEC-1: a first pass, or a sweep a loss asked for, records
                    // the exposure this device's notice is timed from.
                    let scan_exposures = std::mem::take(&mut first_sweep)
                        || sweep
                            .target
                            .losses
                            .as_ref()
                            .is_none_or(|losses| !losses.is_empty());
                    if scan_exposures
                        && let Some(first_seen_ms) =
                            note_exposures(&app, room_id, &sweep.target).await
                    {
                        let wait_ms = current_time_ms().map_or(0, |now_ms| {
                            epoch_rotation::notice_wait_ms(first_seen_ms, now_ms)
                        });
                        let at = Instant::now() + Duration::from_millis(wait_ms);
                        notice_at = Some(notice_at.map_or(at, |earlier| earlier.min(at)));
                    }
                    ranked = off_runtime(&app, &device, ranked, move |app, device, ranked| {
                        run_sweep(app, device, room_id, sweep, ranked);
                    })
                    .await;
                }
            }
            () = tokio::time::sleep_until(own_seals_wake.unwrap_or_else(Instant::now)),
                if own_seals_wake.is_some() =>
            {
                if let Some(OwnSeals { channels, .. }) = own_seals.take() {
                    ranked = off_runtime(&app, &device, ranked, move |app, device, _| {
                        seal_own_devices(app, device, room_id, &channels);
                    })
                    .await;
                }
            }
            () = tokio::time::sleep_until(deferred_wake.unwrap_or_else(Instant::now)),
                if deferred_wake.is_some() =>
            {
                if let Some(sweep) = deferred.take() {
                    ranked = off_runtime(&app, &device, ranked, move |app, device, ranked| {
                        run_sweep(app, device, room_id, sweep, ranked);
                    })
                    .await;
                }
            }
            () = tokio::time::sleep_until(ranked_wake.unwrap_or_else(Instant::now)),
                if ranked_wake.is_some() =>
            {
                ranked = off_runtime(&app, &device, ranked, move |app, device, ranked| {
                    run_ranked(app, device, room_id, ranked);
                })
                .await;
            }
            () = tokio::time::sleep_until(invites_at.unwrap_or_else(Instant::now)),
                if invites_at.is_some() =>
            {
                invites_at = Some(cancel_expired_invites(&app, &device, room_id).await);
            }
            () = tokio::time::sleep_until(checkpoint_at.unwrap_or_else(Instant::now)),
                if checkpoint_at.is_some() =>
            {
                checkpoint_at = None;
                // Authoring reads and locks governance; keep it off the async
                // runtime's thread like the sweeps beside it (B6).
                ranked = off_runtime(&app, &device, ranked, move |app, device, _| {
                    write_checkpoint(app, device, room_id);
                })
                .await;
            }
            changed = authority_changes.recv(), if !authority_changes_closed => {
                source_retry = true;
                let mut owes = false;
                match changed {
                    Ok(account_id) if Some(account_id) == own => {
                        fix_device_pasts(&app, &device, room_id);
                        let accounts = Some(BTreeSet::from([account_id]));
                        let target = SweepTarget::devices_of(accounts, true);
                        due = Some(join_due(due.take(), target, 0, account_id.into_bytes()));
                        owes = owe_room_rotation(&app, &device, room_id);
                    }
                    // Plan slice S37e: only the room's members' devices are
                    // this watcher's to check: a rotation away from a revoked
                    // one at once, the keys the others lack later.
                    Ok(account_id) => {
                        if room_member(&app, room_id, account_id) {
                            let accounts = Some(BTreeSet::from([account_id]));
                            let trigger = account_id.into_bytes();
                            (due, deferred) = schedule_devices(due, deferred, accounts, trigger);
                            // SEC-1: a device removal is a reader loss too; it
                            // gets the room's durable owed rotation here, on
                            // every manager device that learns of it.
                            owes = owe_room_rotation(&app, &device, room_id);
                        }
                    }
                    // What fell out of the broadcast is unknown, so every
                    // member's devices are checked.
                    Err(RecvError::Lagged(_)) => {
                        (due, deferred) = schedule_devices(due, deferred, None, [0; 32]);
                        owes = owe_room_rotation(&app, &device, room_id);
                    }
                    // The registry keeps the sender for the app's life; a
                    // closed one only disables this arm, which would
                    // otherwise be ready on every pass.
                    Err(RecvError::Closed) => authority_changes_closed = true,
                }
                if owes {
                    (owed_at, owed_due_ms) =
                        next_owed_wake(&app, room_id, false, owed_at);
                }
            }
            received = admissions.recv() => {
                source_retry = true;
                let authored = matches!(
                    &received,
                    Ok(admission)
                        if admission.operations.iter().any(|live| {
                            live.path == ScopedAdmissionPath::Broadcast
                        })
                );
                let lagged = matches!(received, Err(RecvError::Lagged(_)));
                let mut owes = false;
                if let Ok(admission) = &received {
                    attest_checkpoints(&app, &device, room_id, admission);
                    let sealed = own.map_or_else(BTreeSet::new, |own| {
                        own_seal_channels(admission, own)
                    });
                    if !sealed.is_empty() && has_sibling(&app, room_id) {
                        let pending = own_seals.get_or_insert_with(|| OwnSeals {
                            at: Instant::now() + sweep_jitter(),
                            channels: BTreeSet::new(),
                        });
                        pending.channels.extend(sealed);
                    }
                    // SEC-1: a new epoch covers an exposure this device was
                    // told about; the line goes as soon as the rotation is
                    // admitted.
                    if forget_admitted_exposures(&app, room_id, admission) {
                        publish_space_invalidation(&app, room_id, own);
                    }
                    // SEC-1: every loss that removes a reader gets a durable
                    // owed rotation on every manager device that admits it, not
                    // only on its author's.
                    let inbound_loss = admission
                        .operations
                        .iter()
                        .any(|live| live.path != ScopedAdmissionPath::Broadcast)
                        && sweep_trigger(admission).is_some_and(|(target, _, _)| {
                            target
                                .losses
                                .as_ref()
                                .is_some_and(|losses| !losses.is_empty())
                        });
                    owes = inbound_loss && owe_room_rotation(&app, &device, room_id);
                }
                // SEC-1: a loss hidden in the lag gets this manager device's
                // durable row too, as the authority-change arm already does.
                owes |= lagged && owe_room_rotation(&app, &device, room_id);
                if checkpoint_at.is_none() && !matches!(received, Err(RecvError::Closed)) {
                    checkpoint_at =
                        checkpoint_wait(&app, room_id).map(|wait| Instant::now() + wait);
                }
                let asked = match received {
                    Ok(admission) => sweep_trigger(&admission),
                    // What fell out of the broadcast is unknown, so every
                    // channel, every loss and every member's devices are
                    // swept.
                    Err(RecvError::Lagged(_)) => {
                        let target = SweepTarget {
                            channels: SweptChannels::Every,
                            losses: None,
                            accounts: None,
                            seal_others: true,
                        };
                        Some((target, 0, [0; 32]))
                    }
                    // The registry keeps every room's sender for the app's
                    // life, so this is the app going away.
                    Err(RecvError::Closed) => return,
                };
                if let Some((target, floor_ms, trigger)) = asked {
                    due = Some(join_due(due.take(), target, floor_ms, trigger));
                }
                // SEC-1: this device's own batch may have recorded a rotation
                // it skipped; a manager device that admitted another's loss has
                // just done so here. A chat message does neither and must not
                // re-read the table. A lagged broadcast may have hidden one.
                if authored || lagged || owes {
                    (owed_at, owed_due_ms) =
                        next_owed_wake(&app, room_id, false, owed_at);
                }
            }
        }
        if super::key_bundle::BUNDLE_ROTATIONS_ENABLED && source_retry {
            let sources = app.scoped_room_runtime.bundle_sources();
            match sources.prepare(&app, room_id) {
                Ok(Some(job)) => {
                    // The queue owns the actual job before its cursor advances.
                    if source_jobs.enqueue(sources, job) {
                        source_due = Some(Instant::now());
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    source_retry = false;
                    tracing::warn!(
                        room = ?room_id,
                        ?error,
                        "bundle source discovery waits for an event"
                    );
                }
            }
        }
    }
}

/// Runs one sweep step on a blocking thread, off the async runtime it would
/// otherwise hold for as long as it seals (review finding 4), and hands the
/// ranked steps back. A step that panicked leaves them as they were.
async fn off_runtime(
    app: &Arc<HubApp>,
    device: &Arc<DeviceKeyBundle>,
    ranked: BTreeMap<RoomChannelId, RankedSweep>,
    step: impl FnOnce(&Arc<HubApp>, &DeviceKeyBundle, &mut BTreeMap<RoomChannelId, RankedSweep>)
    + Send
    + 'static,
) -> BTreeMap<RoomChannelId, RankedSweep> {
    let (app, device) = (Arc::clone(app), Arc::clone(device));
    let kept = ranked.clone();
    match tokio::task::spawn_blocking(move || {
        let mut ranked = ranked;
        step(&app, &device, &mut ranked);
        ranked
    })
    .await
    {
        Ok(ranked) => ranked,
        Err(error) => {
            tracing::warn!(?error, "scoped sweep: a sweep task failed");
            kept
        }
    }
}

/// Security hunt 2026-11-12, #10: cancels, as `device` and off the async
/// runtime, the expired open invites `device` issued in `room_id`, and
/// returns when to look again: when the earliest invite still ahead is due,
/// at most [`INVITE_EXPIRY_RECHECK`] from now. A failure is logged and looked
/// at again then.
async fn cancel_expired_invites(
    app: &Arc<HubApp>,
    device: &Arc<DeviceKeyBundle>,
    room_id: RoomId,
) -> Instant {
    let (app, device) = (Arc::clone(app), Arc::clone(device));
    let ahead_ms = tokio::task::spawn_blocking(move || {
        let now_ms = current_time_ms()?;
        match app
            .scoped_rooms()
            .cancel_expired_own_invites(&device, room_id, now_ms)
        {
            Ok(next) => next.map(|due_ms| due_ms.saturating_sub(now_ms)),
            Err(error) => {
                tracing::warn!(room = ?room_id, ?error, "scoped sweep: the invite expiry look failed");
                None
            }
        }
    })
    .await
    .ok()
    .flatten();
    let wait = ahead_ms.map_or(INVITE_EXPIRY_RECHECK, |ahead_ms| {
        Duration::from_millis(ahead_ms).min(INVITE_EXPIRY_RECHECK)
    });
    Instant::now() + wait + sweep_jitter()
}

/// P-SPACE-CHECKPOINTS SC4: how long this device waits before writing
/// `room_id`'s due checkpoint, `None` when none is due; a failure to tell is
/// logged and waits for the next admission.
fn checkpoint_wait(app: &Arc<HubApp>, room_id: RoomId) -> Option<Duration> {
    match app.scoped_rooms().checkpoint_wait(room_id) {
        Ok(wait) => wait,
        Err(error) => {
            tracing::warn!(room = ?room_id, ?error, "scoped checkpoint: the due check failed");
            None
        }
    }
}

/// P-SPACE-CHECKPOINTS SC4: writes `room_id`'s checkpoint as `device`, if it
/// is still due; a failure is logged, and the next admission tries again.
fn write_checkpoint(app: &Arc<HubApp>, device: &DeviceKeyBundle, room_id: RoomId) {
    let Some(now_ms) = current_time_ms() else {
        tracing::warn!(room = ?room_id, "scoped checkpoint: the local clock is unavailable");
        return;
    };
    if let Err(error) = app
        .scoped_rooms()
        .author_checkpoints(device, room_id, now_ms)
    {
        tracing::warn!(room = ?room_id, ?error, "scoped checkpoint: writing it failed");
    }
}

/// P-SPACE-CHECKPOINTS SC4: attests, as `device`, every Space checkpoint of
/// another device's that `admission` brought and that has effect here.
fn attest_checkpoints(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    admission: &ScopedLiveAdmission,
) {
    for live in &admission.operations {
        let body = &live.operation.unsigned.id_body;
        if live.path == ScopedAdmissionPath::Broadcast
            || body.operation_kind != RoomOperationKind::GOVERNANCE
            || body.scope.channel_id.is_some()
        {
            continue;
        }
        if !matches!(
            decode_room_scoped_control_action(&live.operation),
            Ok(DecodedRoomScopedControlAction::GovernanceCheckpoint(_))
        ) {
            continue;
        }
        let checkpoint = live.operation.unsigned.operation_id;
        if let Err(error) = app
            .scoped_rooms()
            .attest_checkpoint(device, room_id, checkpoint)
        {
            tracing::warn!(room = ?room_id, ?error, "scoped checkpoint: attesting it failed");
        }
    }
}

/// ADR 0062 R3: fixes, as `device`, the pasts of its account's removed
/// devices in `room_id` once caught up there
/// ([`ScopedRoomUseCases::complete_device_past_fixes`]); else the next equal
/// digest from a peer of another account does. A failure is logged.
pub(super) fn fix_device_pasts(app: &Arc<HubApp>, device: &DeviceKeyBundle, room_id: RoomId) {
    // Multi-account Seeder: a fix is authored; it waits for the account to be open again.
    if app.serving_only() {
        return;
    }
    let Some(now_ms) = current_time_ms() else {
        return;
    };
    if let Err(error) = app
        .scoped_rooms()
        .complete_device_past_fixes(device, room_id, now_ms)
    {
        tracing::warn!(room = ?room_id, ?error, "scoped sweep: fixing a removed device's past failed");
    }
}

/// R2-C-01: whether this device's account has another active device in
/// `room_id`, by the authority this device holds for it: an account with one
/// device never schedules a seal of its own devices. One it cannot tell counts
/// as having one, so no seal is lost.
fn has_sibling(app: &Arc<HubApp>, room_id: RoomId) -> bool {
    match app.scoped_rooms().local_account_authority(room_id) {
        Ok(author) => epoch_rotation::AccountDevices::of(&author).active.len() > 1,
        Err(_) => true,
    }
}

/// R2-C-01: seals `channel_ids`' keys this device holds to its own account's
/// other devices ([`ScopedRoomUseCases::seal_own_devices`]); a failure is
/// logged, and the next seal that reaches the account tries again.
fn seal_own_devices(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_ids: &BTreeSet<RoomChannelId>,
) {
    let Some(now_ms) = current_time_ms() else {
        tracing::warn!(room = ?room_id, "scoped sweep: the local clock is unavailable");
        return;
    };
    if let Err(error) = app
        .scoped_rooms()
        .seal_own_devices(device, room_id, channel_ids, now_ms)
    {
        tracing::warn!(room = ?room_id, ?error, "scoped sweep: sealing the own devices failed");
    }
}

/// ADR 0055 plan slice S37e: `due` and `deferred`, a watcher's two sweep
/// slots, joined by a check of `accounts`' devices (every member's for
/// `None`): its rotations in the ordinary slot, its seals in the deferred
/// one (see the module doc's "Who seals a changed account's devices").
fn schedule_devices(
    due: Option<DueSweep>,
    deferred: Option<DueSweep>,
    accounts: Option<BTreeSet<AccountId>>,
    trigger: [u8; 32],
) -> (Option<DueSweep>, Option<DueSweep>) {
    let rotations = SweepTarget::devices_of(accounts.clone(), false);
    let seals = SweepTarget::devices_of(accounts, true);
    let due = join_due(due, rotations, 0, trigger);
    let deferred = match deferred {
        Some(earlier) => earlier.joined(seals, 0, trigger),
        None => DueSweep::deferred(seals, trigger),
    };
    (Some(due), Some(deferred))
}

/// Whether `account_id` is a current member of `room_id` by this device's
/// state; a state it cannot read counts it one, so no check is lost.
fn room_member(app: &Arc<HubApp>, room_id: RoomId, account_id: AccountId) -> bool {
    match governance::state(app, room_id) {
        Ok(state) => state.is_member(account_id),
        Err(_) => true,
    }
}

/// SEC-1: records, on a `manage_channels` device, that `room_id` owes a
/// rotation at the next due time, coalesced into the room's one Space-line
/// row. A device that does not manage channels writes nothing. An inbound
/// row waits [`super::denial::OWED_ROTATION_DELAY_MS`] plus
/// [`owed_rotation_spread_ms`], so the managers that admit one loss do not
/// all rotate together; a row already present is left as it is, so a raid
/// costs one write, unless it is due later than this one (CLK-3: written
/// while the clock was far ahead), which the write brings back. Returns
/// whether the room has a row, so the watcher can arm for it.
pub(super) fn owe_room_rotation(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
) -> bool {
    let Some(now_ms) = current_time_ms() else {
        return false;
    };
    let Ok(local_account_id) = app.scoped_rooms().local_account_id() else {
        return false;
    };
    let Ok(state) = governance::state(app, room_id) else {
        return false;
    };
    if state.is_archived() || !super::epoch_rotation::may_rotate(&state, local_account_id) {
        return false;
    }
    let line = state.space_line();
    let due_at_ms = now_ms
        .saturating_add(super::denial::OWED_ROTATION_DELAY_MS)
        .saturating_add(owed_rotation_spread_ms(device.device_id(), room_id));
    // Read first: with the stable spread a present row is never later than
    // the one this batch would write on the same clock, so only an absent row,
    // or one a clock far ahead dated later, needs a write.
    let recorded: Result<bool, hub_store::StoreError> = crate::run_store_work(|| {
        if app
            .store()
            .room_scoped_owed_rotation(room_id, line)?
            .is_some_and(|row| row.due_at_ms <= due_at_ms)
        {
            return Ok(true);
        }
        app.store()
            .record_room_scoped_owed_rotation(room_id, line, due_at_ms)?;
        Ok(true)
    });
    match recorded {
        Ok(has_row) => has_row,
        Err(error) => {
            tracing::warn!(room = ?room_id, ?error, "scoped sweep: recording an owed rotation failed");
            false
        }
    }
}

/// SEC-1: the stable wait an inbound owed rotation adds past
/// [`super::denial::OWED_ROTATION_DELAY_MS`], derived from `device_id` and
/// `room_id` alone: a restart keeps the same due time, and two manager
/// devices of one room usually differ.
pub(super) fn owed_rotation_spread_ms(device_id: DeviceId, room_id: RoomId) -> u64 {
    let mut hasher = blake3::Hasher::new_derive_key(OWED_ROTATION_SPREAD_CONTEXT);
    hasher.update(device_id.as_bytes());
    hasher.update(room_id.as_bytes());
    let mut first = [0; 8];
    first.copy_from_slice(&hasher.finalize().as_bytes()[..8]);
    u64::from_be_bytes(first) % OWED_ROTATION_SPREAD_MS
}

/// SEC-1: wakes the Space's reads after a notice appears or goes: the channel
/// read now shows a different line. Nothing else about the Space changed, and
/// a rotation publishes no invalidation of its own (slice S18).
fn publish_space_invalidation(app: &Arc<HubApp>, room_id: RoomId, own: Option<AccountId>) {
    let Some(account_id) = own else {
        return;
    };
    if let Err(error) =
        app.publish_state_invalidation(account_id, [StateInvalidationScope::Space { room_id }])
    {
        tracing::warn!(room = ?room_id, ?error, "scoped notice: publishing its invalidation failed");
    }
}

/// SEC-1: forgets the notice's first sight of every channel `admission`
/// carries a channel key epoch for, and returns whether any entry went. A
/// rotation of a channel this device is told about ends its exposure here.
fn forget_admitted_exposures(
    app: &Arc<HubApp>,
    room_id: RoomId,
    admission: &ScopedLiveAdmission,
) -> bool {
    let mut forgotten = false;
    for live in &admission.operations {
        let Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action)) =
            decode_room_scoped_control_action(&live.operation)
        else {
            continue;
        };
        let went = app
            .scoped_room_runtime
            .forget_exposure(room_id, action.epoch.channel_id);
        forgotten |= went;
    }
    forgotten
}

/// SEC-1: records, off the async runtime, this non-manager device's first
/// sight of every exposed channel `target` visits and forgets the ones no
/// longer exposed. Returns the earliest first-seen time a notice falls due
/// from. A manager's device keeps no notice and scans nothing; a read that
/// fails is logged and waits for the next scan.
async fn note_exposures(app: &Arc<HubApp>, room_id: RoomId, target: &SweepTarget) -> Option<u64> {
    let app = Arc::clone(app);
    let target = target.clone();
    tokio::task::spawn_blocking(move || {
        let now_ms = current_time_ms()?;
        let local_account_id = app.scoped_rooms().local_account_id().ok()?;
        let state = governance::state(&app, room_id).ok()?;
        if super::epoch_rotation::may_rotate(&state, local_account_id) {
            return None;
        }
        let channels = match &target.channels {
            SweptChannels::Every => projection::known_channel_ids(&app, room_id).ok()?,
            SweptChannels::Only(channels) => channels.iter().copied().collect(),
        };
        epoch_rotation::note_exposures(&app, &state, channels, now_ms)
    })
    .await
    .ok()
    .flatten()
}

/// Runs one due sweep of `room_id` as `device`, at the wall clock floored at
/// the triggering operations' own `created_at_ms`, and adds the ranked steps
/// it deferred to `ranked` (see the module doc's "Who acts"). A sweep that
/// fails is logged and dropped: the next trigger, or a `manage_channels`
/// holder's send path, completes the channel instead.
fn run_sweep(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    sweep: DueSweep,
    ranked: &mut BTreeMap<RoomChannelId, RankedSweep>,
) {
    let Some(now_ms) = current_time_ms() else {
        tracing::warn!(room = ?room_id, "scoped sweep: the local clock is unavailable");
        return;
    };
    let now_ms = now_ms.max(sweep.floor_ms);
    let pass = SweepPass::First {
        trigger: sweep.trigger,
    };
    let deferred = match app.scoped_rooms().sweep_channels_in(
        device,
        room_id,
        &sweep.target,
        pass,
        now_ms,
    ) {
        Ok(deferred) => deferred,
        Err(error) => {
            tracing::warn!(room = ?room_id, ?error, "scoped sweep: completing the channels failed");
            return;
        }
    };
    let runtime = &app.scoped_room_runtime;
    for steps in deferred {
        let Ok(topic) = index::channel_topic(room_id, steps.channel_id) else {
            continue;
        };
        let exchanges = runtime.equal_exchanges(room_id, topic);
        let accounts = sweep.target.accounts.clone();
        let later = RankedSweep::new(
            &steps,
            accounts,
            sweep.floor_ms,
            exchanges,
            device.device_id(),
        );
        let joined = match ranked.remove(&steps.channel_id) {
            Some(earlier) => earlier.joined(later),
            None => later,
        };
        ranked.insert(steps.channel_id, joined);
    }
}

/// Runs every ranked step in `ranked` that is due (see the module doc's
/// "Who acts"): once this device had an equal digest exchange on the
/// channel since it deferred them, from the state it reads now; else it
/// waits one more rank step. A failure is logged and dropped, as a sweep's.
pub(super) fn run_ranked(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    ranked: &mut BTreeMap<RoomChannelId, RankedSweep>,
) {
    let now = Instant::now();
    let due: Vec<RoomChannelId> = ranked
        .iter()
        .filter(|(_, waiting)| waiting.at <= now)
        .map(|(channel_id, _)| *channel_id)
        .collect();
    let runtime = &app.scoped_room_runtime;
    for channel_id in due {
        let Some(mut waiting) = ranked.remove(&channel_id) else {
            continue;
        };
        let Ok(topic) = index::channel_topic(room_id, channel_id) else {
            continue;
        };
        if runtime.equal_exchanges(room_id, topic) <= waiting.exchanges {
            waiting.at = now + RANK_STEP;
            ranked.insert(channel_id, waiting);
            continue;
        }
        let Some(now_ms) = current_time_ms() else {
            tracing::warn!(room = ?room_id, "scoped sweep: the local clock is unavailable");
            return;
        };
        let target = SweepTarget {
            channels: SweptChannels::Only(BTreeSet::from([channel_id])),
            losses: Some(BTreeSet::new()),
            accounts: waiting.accounts,
            seal_others: true,
        };
        let pass = SweepPass::Deferred {
            steps: waiting.steps,
        };
        let now_ms = now_ms.max(waiting.floor_ms);
        if let Err(error) = app
            .scoped_rooms()
            .sweep_channels_in(device, room_id, &target, pass, now_ms)
        {
            tracing::warn!(room = ?room_id, ?error, "scoped sweep: a ranked step failed");
        }
    }
}

impl ScopedRoomUseCases {
    /// [`Self::sweep_channels_in`] with every step acting whatever this
    /// device's rank.
    #[cfg(test)]
    pub(super) fn sweep_channels(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        target: &SweepTarget,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        self.sweep_channels_in(device, room_id, target, SweepPass::Every, now_ms)
            .map(drop)
    }

    /// ADR 0063, sweep rule: the owner's device closes its own open offer
    /// when the heir is no longer a member -- kicked, banned or gone. The
    /// close is a title record, so it needs the account root the app
    /// password has open; without one the sweep leaves the offer alone and
    /// the owner's next action closes it.
    fn close_offers_for_gone_heirs(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        author: &Arc<AcceptedRoomAccountAuthority>,
        state: &GovernanceState,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let offers: Vec<RoomOperationId> = state
            .ownership_offers()
            .iter()
            .filter(|offer| {
                offer.offering_account_id == author.account_id()
                    && !state.is_member(offer.heir_account_id)
            })
            .map(|offer| offer.operation_id)
            .collect();
        if offers.is_empty() {
            return Ok(());
        }
        let Ok(Some(root)) = self.app.app_password_open_root(author.account_id()) else {
            return Ok(());
        };
        let mut batch = Vec::with_capacity(offers.len());
        for offer_operation_id in offers {
            let control =
                RoomScopedControlAction::ownership_offer_closed(&RoomOwnershipOfferClosedAction {
                    version: hub_core::wire::WireVersion::new(),
                    offer_operation_id,
                    account_signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                })?;
            batch.push(governance::sign_title_record(
                &self.app,
                device,
                root.root(),
                author,
                &control,
                &batch,
                now_ms,
            )?);
        }
        let mut authorities = std::collections::BTreeMap::new();
        authorities.insert((room_id, author.account_id()), Arc::clone(author));
        self.commit_operations(room_id, batch, Vec::new(), &authorities, Vec::new())
    }

    /// Sweeps `target`'s channels of `room_id` as `device` (see the module
    /// doc's steps), channel by channel, under the room lock, from the state
    /// it reads now, authoring each step in its own batch, its ranked steps
    /// as `pass` allows. Returns the ranked steps a first pass deferred.
    pub(super) fn sweep_channels_in(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        target: &SweepTarget,
        pass: SweepPass,
        now_ms: u64,
    ) -> Result<Vec<DeferredSteps>, ScopedRoomError> {
        let channel_ids: Vec<RoomChannelId> = match &target.channels {
            SweptChannels::Every => projection::known_channel_ids(&self.app, room_id)?,
            SweptChannels::Only(channel_ids) => channel_ids.iter().copied().collect(),
        };
        if let Err(error) = self.pay_sweep_rotations_before_lock(
            device,
            room_id,
            &channel_ids,
            target.accounts.as_ref(),
            pass,
            now_ms,
        ) {
            tracing::debug!(
                room = ?room_id,
                ?error,
                "scoped sweep: the unlocked rotations left them to the locked pass"
            );
        }
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let author = self.local_account_authority(room_id)?;
        // ADR 0055 plan slice S37e: each checked account's authority is
        // resolved once, for every channel; `None` checks every member's.
        // A sweep that checks every member's devices resolves them once, not
        // once per channel.
        let state = governance::state(&self.app, room_id)?;
        if let Err(error) =
            self.close_offers_for_gone_heirs(device, room_id, &author, &state, now_ms)
        {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped sweep: closing an offer to a gone heir failed"
            );
        }
        let manager = super::epoch_rotation::may_rotate(&state, author.account_id());
        let devices = if !manager {
            // A reader repairs its own devices and -- audit 2026-12-10
            // HIGH-1 -- in a sweep that seals other accounts, the devices of
            // the accounts it names, never every member's at once.
            let mut devices = target
                .accounts
                .as_ref()
                .is_none_or(|accounts| accounts.contains(&author.account_id()))
                .then(|| Arc::clone(&author))
                .into_iter()
                .collect::<Vec<_>>();
            if target.seal_others
                && let Some(accounts) = &target.accounts
            {
                devices.extend(
                    self.device_authorities(
                        room_id,
                        accounts
                            .iter()
                            .copied()
                            .filter(|account| *account != author.account_id()),
                    )?,
                );
            }
            Some(devices)
        } else {
            match &target.accounts {
                Some(accounts) => Some(self.device_authorities(room_id, accounts.iter().copied())?),
                None => Some(
                    self.device_authorities(room_id, state.members().map(|(account, _)| account))?,
                ),
            }
        };
        let mut deferred = Vec::new();
        for channel_id in channel_ids {
            let mut gate = StepGate::new(pass, channel_id, device.device_id());
            self.sweep_channel(
                device,
                &author,
                channel_id,
                devices.as_deref(),
                target.seal_others,
                &mut gate,
                now_ms,
            )?;
            deferred.extend(gate.into_deferred());
        }
        Ok(deferred)
    }

    /// Step 5's rotation reason: `channel_id`'s current epoch, under `state`,
    /// reached a revoked device of one of `accounts`, by the seals in
    /// `holders` or, on a bundle line, by the bundle's own exposure. Only a
    /// bundle epoch can reach a revoked recipient that never authored Room
    /// work (so has no Space device-loss Original), and only this targeted
    /// account set is inspected. An inline epoch, all of them while bundle
    /// rotations are off, asks no account: one ORIGINAL read.
    fn revoked_device_reached(
        &self,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        accounts: &[Arc<AcceptedRoomAccountAuthority>],
        holders: &epoch_rotation::EpochDeviceHolders,
    ) -> Result<bool, ScopedRoomError> {
        let bundle_line =
            super::key_bundle::current_sealing_epoch(state, channel_id).is_some_and(|epoch| {
                !matches!(
                    super::key_bundle::epoch_sealing(&self.app, state, epoch),
                    Ok(super::key_bundle::EpochSealing::Inline)
                )
            });
        if bundle_line {
            for account in accounts {
                if super::key_bundle::current_account_revocation_exposure(
                    &self.app, state, channel_id, account,
                )?
                .is_some()
                {
                    return Ok(true);
                }
            }
            if super::key_bundle::current_device_exposure(&self.app, state, channel_id)?.is_some() {
                return Ok(true);
            }
        }
        Ok(accounts.iter().any(|account| {
            let devices = epoch_rotation::AccountDevices::of(account);
            epoch_rotation::reached_revoked_device(
                state,
                channel_id,
                account.account_id(),
                &devices,
                holders,
            )
        }))
    }

    /// External review (perf #1): the sweep's rotations, before it takes the
    /// room lock. Each of `channel_ids` whose current epoch a manager's sweep
    /// would rotate -- reached by an account without access, or by a revoked
    /// device of one of the checked accounts (`devices`, every member's for
    /// `None`) -- and which `pass` lets this device rotate (the same ranking
    /// the locked pass uses), is sealed off the lock and committed only
    /// while the governance it was sealed against holds
    /// (`rotate_channel_epoch_off_lock`). The locked pass that follows reads
    /// the state again and finds such a channel rotated; anything this pass
    /// leaves -- moved governance, an error -- that pass decides as before.
    fn pay_sweep_rotations_before_lock(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_ids: &[RoomChannelId],
        devices: Option<&BTreeSet<AccountId>>,
        pass: SweepPass,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let mut state = governance::state(&self.app, room_id)?;
        let local_account_id = self.local_account_id()?;
        if state.is_archived() || !super::epoch_rotation::may_rotate(&state, local_account_id) {
            return Ok(());
        }
        let accounts = match devices {
            Some(accounts) => self.device_authorities(room_id, accounts.iter().copied())?,
            None => {
                self.device_authorities(room_id, state.members().map(|(account, _)| account))?
            }
        };
        let store = self.app.store();
        for channel_id in channel_ids.iter().copied() {
            if state
                .channel_lane_basis(channel_id, local_account_id)
                .is_none()
                || state.is_channel_archived(channel_id)
                || !super::denial::line_rotation_due_for(&state, channel_id, now_ms)
            {
                continue;
            }
            let owed = epoch_rotation::epoch_refresh_with_bundles(&self.app, &state, channel_id)?
                == EpochRefresh::Rotate
                || {
                    let holders =
                        epoch_rotation::EpochDeviceHolders::of(store, &state, channel_id)?;
                    self.revoked_device_reached(&state, channel_id, &accounts, &holders)?
                };
            let mut gate = StepGate::new(pass, channel_id, device.device_id());
            if owed
                && gate.acts(RankedSteps::ROTATE, || {
                    eligible_devices(store, &state, channel_id, true)
                })?
                && self.rotate_channel_epoch_off_lock(device, &state, channel_id, now_ms)?
            {
                state = governance::state(&self.app, room_id)?;
            }
        }
        Ok(())
    }

    /// R2-C-01: step 5 for this device's own account alone, in each of
    /// `channel_ids` of `room_id` it reads: every key of the channel this
    /// device holds, sealed to each active device of its account lacking it.
    /// Reads the own devices' grants only, never another account's, and
    /// nothing at all for an account with no other active device; authors
    /// nothing where the siblings lack nothing.
    pub(super) fn seal_own_devices(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_ids: &BTreeSet<RoomChannelId>,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let author = self.local_account_authority(room_id)?;
        if epoch_rotation::AccountDevices::of(&author).active.len() < 2 {
            return Ok(());
        }
        let store = self.app.store();
        // Seals of the own devices change no governance: one read serves every channel.
        let state = governance::state(&self.app, room_id)?;
        for &channel_id in channel_ids {
            let reads = state
                .channel_lane_basis(channel_id, author.account_id())
                .is_some();
            if !reads || state.is_archived() || state.is_channel_archived(channel_id) {
                continue;
            }
            let holders =
                epoch_rotation::EpochDeviceHolders::own(store, &state, channel_id, &author)?;
            let grants =
                self.seal_account_devices(device, &author, &state, channel_id, &author, &holders)?;
            self.commit_seals(device, &author, &state, channel_id, grants, now_ms)?;
        }
        Ok(())
    }

    /// ADR 0055 plan slice S37e: the authority this device holds for each of
    /// `accounts`, those it holds none for left out.
    fn device_authorities(
        &self,
        room_id: RoomId,
        accounts: impl IntoIterator<Item = AccountId>,
    ) -> Result<Vec<Arc<AcceptedRoomAccountAuthority>>, ScopedRoomError> {
        let mut authorities = Vec::new();
        for account_id in accounts {
            match self.resolve_authority(room_id, account_id) {
                Ok(authority) => authorities.push(authority),
                Err(ScopedRoomError::AuthorityUnavailable { .. }) => {}
                Err(other) => return Err(other),
            }
        }
        Ok(authorities)
    }

    /// [`Self::sweep_channels_in`] for one channel as `author`, this device's
    /// own account, recording `losses` (every loss for `None`): nothing
    /// unless it reads the channel and neither the channel nor its Space is
    /// deleted (ADR 0055 plan slice S41c), then each step the module doc lists that
    /// its standing allows, each against the state the step before left. The
    /// room's governance is read once, and again only after a step committed
    /// something -- beside the loss state, which only a sweep a loss asked
    /// for reads: that governance and one read of the channel's lane rows.
    ///
    /// Step 5 checks the devices of every account in `devices`, or of every
    /// member for `None` (ADR 0055 plan slice S37e), sealing other accounts'
    /// only when `seal_others`. `gate` decides the ranked steps (see the
    /// module doc's "Who acts").
    #[allow(clippy::too_many_arguments)]
    fn sweep_channel(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        channel_id: RoomChannelId,
        devices: Option<&[Arc<AcceptedRoomAccountAuthority>]>,
        seal_others: bool,
        gate: &mut StepGate,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = author.room_id();
        let local_account_id = author.account_id();
        let mut state = governance::state(&self.app, room_id)?;
        let reads = state
            .channel_lane_basis(channel_id, local_account_id)
            .is_some();
        if !reads || state.is_archived() || state.is_channel_archived(channel_id) {
            return Ok(());
        }
        let manages_channels = super::epoch_rotation::may_rotate(&state, local_account_id);
        let store = self.app.store();
        // A rotation always commits: at least its announcement.
        if manages_channels
            && epoch_rotation::epoch_refresh_with_bundles(&self.app, &state, channel_id)?
                == EpochRefresh::Rotate
            && super::denial::line_rotation_due_for(&state, channel_id, now_ms)
            && gate.acts(RankedSteps::ROTATE, || {
                eligible_devices(store, &state, channel_id, true)
            })?
        {
            self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
            state = governance::state(&self.app, room_id)?;
        }
        // P-SPACE-SCALE SS5: steps 3 and 4 have nothing to do in a channel found complete under
        // this governance and these seals.
        let complete = self
            .app
            .scoped_room_runtime
            .channel_keys_complete(room_id, channel_id, &state);
        let unsealed = if !manages_channels || complete {
            Vec::new()
        } else {
            epoch_rotation::unsealed_readers_with_bundles(&self.app, &state, channel_id)?
        };
        // Review finding 2: only a `manage_channels` holder's seal of another
        // account's device counts (`index::counted_key_holders`), so only one
        // seals for another account; a reader's would never count.
        if manages_channels
            && !unsealed.is_empty()
            && gate.acts(RankedSteps::RESEAL, || {
                eligible_devices(store, &state, channel_id, true)
            })?
        {
            let grants = self.seal_current_epoch(device, author, &state, channel_id, &unsealed)?;
            if self.commit_seals(device, author, &state, channel_id, grants, now_ms)? {
                state = governance::state(&self.app, room_id)?;
            }
        }
        let recipients = if manages_channels && !complete {
            epoch_rotation::history_readers(&self.app, &state, channel_id)?
        } else {
            Vec::new()
        };
        if manages_channels
            && !complete
            && epoch_rotation::history_lacking_with_bundles(
                &self.app,
                &state,
                channel_id,
                &recipients,
            )?
            && gate.acts(RankedSteps::HISTORY, || {
                eligible_devices(store, &state, channel_id, true)
            })?
        {
            let grants =
                self.seal_retained_epochs(device, author, &state, channel_id, &recipients)?;
            if self.commit_seals(device, author, &state, channel_id, grants, now_ms)? {
                state = governance::state(&self.app, room_id)?;
            }
        }
        let every_member;
        let accounts = match devices {
            Some(accounts) => accounts,
            None => {
                let members: Vec<AccountId> =
                    state.members().map(|(account_id, _)| account_id).collect();
                every_member = self.device_authorities(room_id, members)?;
                &every_member[..]
            }
        };
        self.sweep_account_devices(
            device,
            author,
            state,
            channel_id,
            accounts,
            seal_others,
            gate,
            now_ms,
        )
    }

    /// Step 5 (ADR 0055 plan slice S37e) for `channel_id`, from `state`, the
    /// room's governance after steps 1 to 4: with `manage_channels`, a rotation when the
    /// current epoch reached a revoked device of one of `accounts`, then one
    /// batch of every key their active devices lack there -- for another
    /// account's devices only when `seal_others`. The rotation and the other
    /// accounts' seals are ranked steps, as `gate` decides; the local
    /// account's own devices are not.
    ///
    /// Audit 2026-12-10 HIGH-1: a device without `manage_channels` seals
    /// other accounts' devices too -- a restored account in a Space no
    /// `manage_channels` holder reaches regains its keys -- taking every
    /// reader's seal for held ([`epoch_rotation::EpochDeviceHolders::claimed`])
    /// and ranked behind the `manage_channels` holders.
    #[allow(clippy::too_many_arguments)]
    fn sweep_account_devices(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        mut state: Arc<GovernanceState>,
        channel_id: RoomChannelId,
        accounts: &[Arc<AcceptedRoomAccountAuthority>],
        seal_others: bool,
        gate: &mut StepGate,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        if accounts.is_empty() {
            return Ok(());
        }
        let room_id = author.room_id();
        let manages_channels = super::epoch_rotation::may_rotate(&state, author.account_id());
        let others = seal_others
            && accounts
                .iter()
                .any(|account| account.account_id() != author.account_id());
        if !manages_channels && !gate.unranked() && !others {
            return Ok(());
        }
        let mut holders = if manages_channels {
            epoch_rotation::EpochDeviceHolders::of(self.app.store(), &state, channel_id)?
        } else {
            epoch_rotation::EpochDeviceHolders::own(self.app.store(), &state, channel_id, author)?
        };
        let revoked = manages_channels
            && self.revoked_device_reached(&state, channel_id, accounts, &holders)?;
        let store = self.app.store();
        if manages_channels
            && revoked
            && super::denial::line_rotation_due_for(&state, channel_id, now_ms)
            && gate.acts(RankedSteps::ROTATE, || {
                eligible_devices(store, &state, channel_id, true)
            })?
        {
            self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
            state = governance::state(&self.app, room_id)?;
            holders = epoch_rotation::EpochDeviceHolders::of(store, &state, channel_id)?;
        }
        // HIGH-1: a reader takes every reader's seal of another account for held.
        let claimed = if !manages_channels && others {
            Some(epoch_rotation::EpochDeviceHolders::claimed(
                store, &state, channel_id,
            )?)
        } else {
            None
        };
        let others_holders = claimed.as_ref().unwrap_or(&holders);
        let marks = governance::marks(&self.app, room_id)?;
        let others_lacking = others
            && accounts.iter().any(|account| {
                account.account_id() != author.account_id()
                    && governance::served_reader(&marks, &state, channel_id, account.account_id())
                    && !epoch_rotation::account_devices_lacking(
                        &state,
                        channel_id,
                        account,
                        false,
                        others_holders,
                    )
                    .is_empty()
            });
        let seals_others = others_lacking
            && if manages_channels {
                gate.acts(RankedSteps::DEVICES, || {
                    eligible_devices(store, &state, channel_id, true)
                })?
            } else {
                gate.acts_behind(RankedSteps::DEVICES, 1, || {
                    eligible_devices(store, &state, channel_id, false)
                })?
            };
        let mut grants = Vec::new();
        for account in accounts {
            let own = account.account_id() == author.account_id();
            if (own && !gate.unranked()) || (!own && !seals_others) {
                continue;
            }
            let holders = if own { &holders } else { others_holders };
            grants.extend(
                self.seal_account_devices(device, author, &state, channel_id, account, holders)?,
            );
        }
        self.commit_seals(device, author, &state, channel_id, grants, now_ms)?;
        Ok(())
    }

    /// Commits `grants` -- the sweep's reseal of `channel_id`'s current epoch
    /// ([`Self::seal_current_epoch`]) or its retained history for every
    /// reader of all of it ([`Self::seal_retained_epochs`]), sealed against
    /// `state` -- as `author`'s `device`'s `KEYS_SEALED` operations in its own
    /// lane of the channel, in one batch of their own. Returns whether it
    /// committed any: none when there are no grants, as when this device
    /// cannot open the epoch.
    fn commit_seals(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        grants: Vec<SealedEpochKey>,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        if grants.is_empty() {
            return Ok(false);
        }
        let room_id = author.room_id();
        let sealed = authoring::author_keys_sealed_operations(
            &self.app,
            device,
            author,
            state,
            channel_id,
            &[],
            grants,
            now_ms,
        )?;
        // `commit_operations` records the author's authority by value.
        let author = self.local_account_authority(room_id)?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), author);
        // A key sealed to a member shows nowhere by itself.
        self.commit_operations(room_id, sealed, Vec::new(), &authorities, Vec::new())?;
        Ok(true)
    }
}
