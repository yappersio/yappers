//! The sweep (ADR 0055 plan slice S34d, owner decisions 29, 32 and 33): what
//! a device completes in a channel after admitting another device's batch
//! that changed who reads the channel or took something from someone there,
//! wherever that batch's author could not.
//!
//! A grant of channel access, a role assignment, an Admin appointment and a
//! loss each carry, in their own batch, the keys, records and rotations of
//! every channel their author reads ([`ScopedRoomUseCases::grant_channel_access`],
//! `super::roles`, `super::denial`). A channel its author does not read, or
//! whose keys its author cannot open, is left behind: a new reader there
//! holds no key, the subject of a loss keeps its content there waiting for a
//! record, and a reader that lost access still holds the current key. So a
//! device that admits such a batch from elsewhere sweeps the channels it
//! touches -- every channel for a Space-scope role, Admin or denial
//! operation, its own channel for a channel access grant or revoke
//! ([`sweep_trigger`]) -- a while later ([`DueSweep`]), and authors, from the
//! state it reads then, what a device with its standing may:
//!
//! 1. **Records**, with `manage_channels` and access: every loss that asked
//!    for the sweep, and the channel waits on, whose revocation's author
//!    neither reads the channel nor is the loss's own subject -- the only
//!    losses whose author's batch could not have carried the record
//!    ([`unreached_revocations`];
//!    [`ScopedRoomUseCases::complete_loss_records`]) -- and whose snapshot
//!    this device took as it first stored the loss was caught up on the
//!    channel (ADR 0055 plan slice S46d): the record states that snapshot.
//!    They are found from the channel's governance and the writer lanes
//!    the content index lists there
//!    ([`ScopedRoomUseCases::fetch_loss_state`]).
//! 2. **A rotation**, with `manage_channels` and access, when the channel's
//!    current epoch reached an account that no longer reads it
//!    ([`epoch_rotation::epoch_refresh`]).
//! 3. **A reseal**, with access and the current epoch's key: that epoch to
//!    every reader holding no key of it ([`epoch_rotation::unsealed_readers`]).
//! 4. **History**, with access and each epoch's key: every admitted epoch to
//!    every reader of the channel's whole history holding no key of it -- the
//!    owner, every Admin and, since ADR 0055 plan slice S35, every member
//!    whose history there is `ALL_RETAINED`
//!    ([`epoch_rotation::history_readers`],
//!    [`ScopedRoomUseCases::seal_retained_epochs`]).
//!
//! 5. **Devices** (ADR 0055 plan slice S37e): for every account whose
//!    devices the sweep checks -- one whose authority this device newly
//!    holds with another current manifest, or this device's own account --
//!    a rotation, with `manage_channels`, when the current epoch reached one
//!    of its revoked devices, then the keys its active devices lack
//!    ([`epoch_rotation::reached_revoked_device`],
//!    [`ScopedRoomUseCases::seal_account_devices`]; see `super::epoch_rotation`'s
//!    "Devices").
//!
//! A device loss arriving from elsewhere (ADR 0055 plan slice S37g, owner
//! decision 88) asks for a sweep of every channel too, so step 1 records it
//! in each channel its device's account no longer reads; the account's own
//! devices record it everywhere else, each once it caught up on the channel
//! (`super::denial`'s "Device losses"). So does an ownership transfer (plan
//! slice S38), its old owner's loss of the ownership: the old owner, who read
//! every channel, records its own loss in its batch as a leaver does, so step
//! 1 leaves it be, and step 4 seals every channel's history to the new owner
//! wherever the transfer's batch could not.
//!
//! A channel this device does not read is skipped: it holds no key there and
//! could state nothing of it in a record. So is a deleted channel, and every
//! channel of a deleted Space (ADR 0055 plan slice S41c): nothing is ever
//! written or read there again, so none of its keys or records is owed.
//!
//! # When
//!
//! A record states the subject's chains as its author had admitted them, and
//! concurrent records of one loss intersect, so a sweeper that lags behind
//! the loss's author would cut what the author's own record keeps (design
//! risk 1). Beside recording only what the author could not reach, a sweep
//! therefore waits: [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] -- by which time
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
//! was offline gets its keys too. A change of the own account's devices
//! also states, at once, the loss of each device it revoked once this
//! device has caught up on the room (ADR 0055 plan slice S37g,
//! [`ScopedRoomUseCases::complete_caught_up_device_losses`]).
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
    channel_epoch_key_grant::ChannelEpochKeyGrant,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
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

use crate::HubApp;

use super::{
    SCOPED_SYNC_ANTI_ENTROPY_INTERVAL, ScopedRoomError, ScopedRoomUseCases, authoring,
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
/// floor of every operation the sweep authors, which follows them -- or
/// `None` when it asks nothing (see the module doc). Only an operation that
/// arrived from elsewhere asks: a Space-scope denial, role assignment,
/// unassignment, update or deletion, Admin appointment or removal, device
/// loss (ADR 0055 plan slice S37g) or ownership transfer (plan slice S38)
/// asks for every channel, a channel access grant or revoke for its own
/// channel; each of them that is a loss -- a denial, an unassignment, an
/// update, a deletion, an Admin removal, a device loss, a transfer, a
/// revoke -- also names its loss.
pub(super) fn sweep_trigger(admission: &ScopedLiveAdmission) -> Option<(SweepTarget, u64)> {
    let mut swept: Option<SweptChannels> = None;
    let mut losses = BTreeSet::new();
    let mut floor_ms = 0;
    for live in &admission.operations {
        let body = &live.operation.unsigned.id_body;
        if live.path == ScopedAdmissionPath::Broadcast
            || body.operation_kind != RoomOperationKind::GOVERNANCE
        {
            continue;
        }
        let Ok(action) = decode_room_scoped_control_action(&live.operation) else {
            continue;
        };
        let (channels, loss) = match (action, body.scope.channel_id) {
            (
                DecodedRoomScopedControlAction::RoleAssigned(_)
                | DecodedRoomScopedControlAction::AdminAppointed(_),
                None,
            ) => (SweptChannels::Every, false),
            (
                DecodedRoomScopedControlAction::Denial(_)
                | DecodedRoomScopedControlAction::RoleUnassigned(_)
                | DecodedRoomScopedControlAction::RoleUpdated(_)
                | DecodedRoomScopedControlAction::RoleDeleted(_)
                | DecodedRoomScopedControlAction::AdminRemoved(_)
                | DecodedRoomScopedControlAction::DeviceRevoked(_)
                | DecodedRoomScopedControlAction::OwnershipTransferred(_),
                None,
            ) => (SweptChannels::Every, true),
            (DecodedRoomScopedControlAction::ChannelAccessGranted(_), Some(channel_id)) => {
                (SweptChannels::Only(BTreeSet::from([channel_id])), false)
            }
            (DecodedRoomScopedControlAction::ChannelAccessRevoked(_), Some(channel_id)) => {
                (SweptChannels::Only(BTreeSet::from([channel_id])), true)
            }
            _ => continue,
        };
        swept = Some(match swept {
            Some(earlier) => earlier.union(channels),
            None => channels,
        });
        if loss {
            losses.insert(live.operation.unsigned.operation_id);
        }
        floor_ms = floor_ms.max(body.created_at_ms);
    }
    let target = SweepTarget {
        channels: swept?,
        losses: Some(losses),
        accounts: Some(BTreeSet::new()),
        seal_others: true,
    };
    Some((target, floor_ms))
}

/// One room's sweep waiting to run: when, what, and the floor of the
/// `created_at_ms` it authors at (see [`sweep_trigger`]).
struct DueSweep {
    at: Instant,
    target: SweepTarget,
    floor_ms: u64,
}

impl DueSweep {
    /// A sweep of `target` due [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] plus a
    /// jitter from now (see the module doc's "When").
    fn new(target: SweepTarget, floor_ms: u64) -> Self {
        Self {
            at: Instant::now() + SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + sweep_jitter(),
            target,
            floor_ms,
        }
    }

    /// ADR 0055 plan slice S37e: a sweep of `target`, other accounts'
    /// devices, due much later (see the module doc's "Who seals a changed
    /// account's devices").
    fn deferred(target: SweepTarget) -> Self {
        let spread = Duration::from_millis(random_below(OTHER_DEVICES_SWEEP_SPAN_MS));
        let wait = SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + OTHER_DEVICES_SWEEP_DELAY + spread;
        Self {
            at: Instant::now() + wait,
            target,
            floor_ms: 0,
        }
    }

    /// This sweep, still due when it was, joined by a later trigger's
    /// `target` and `floor_ms`.
    fn joined(self, target: SweepTarget, floor_ms: u64) -> Self {
        Self {
            at: self.at,
            target: self.target.union(target),
            floor_ms: self.floor_ms.max(floor_ms),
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
        for room_id in room_ids {
            if let btree_map::Entry::Vacant(entry) = self.watched.entry(room_id) {
                entry.insert(self.watchers.spawn(watch_room(
                    Arc::clone(app),
                    Arc::clone(device),
                    room_id,
                    self.cancel.clone(),
                )));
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
    let own = app.scoped_rooms().local_account_id().ok();
    let mut due = own.map(|account_id| {
        let own_devices = SweepTarget::devices_of(Some(BTreeSet::from([account_id])), true);
        DueSweep::new(own_devices, 0)
    });
    // Other accounts' devices, in a slot of their own (see the module doc's
    // "Who seals a changed account's devices").
    let mut deferred: Option<DueSweep> = None;
    loop {
        let wake = due.as_ref().map(|due| due.at);
        let deferred_wake = deferred.as_ref().map(|deferred| deferred.at);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            // Ahead of the broadcast, so steady traffic never holds a due
            // sweep back.
            () = tokio::time::sleep_until(wake.unwrap_or_else(Instant::now)), if wake.is_some() => {
                if let Some(sweep) = due.take() {
                    run_sweep(&app, &device, room_id, sweep);
                }
            }
            () = tokio::time::sleep_until(deferred_wake.unwrap_or_else(Instant::now)),
                if deferred_wake.is_some() =>
            {
                if let Some(sweep) = deferred.take() {
                    run_sweep(&app, &device, room_id, sweep);
                }
            }
            changed = authority_changes.recv(), if !authority_changes_closed => {
                match changed {
                    Ok(account_id) if Some(account_id) == own => {
                        complete_device_losses(&app, &device, room_id);
                        let accounts = Some(BTreeSet::from([account_id]));
                        let target = SweepTarget::devices_of(accounts, true);
                        due = Some(match due.take() {
                            Some(earlier) => earlier.joined(target, 0),
                            None => DueSweep::new(target, 0),
                        });
                    }
                    // Plan slice S37e: only the room's members' devices are
                    // this watcher's to check: a rotation away from a revoked
                    // one at once, the keys the others lack later.
                    Ok(account_id) => {
                        if room_member(&app, room_id, account_id) {
                            let accounts = Some(BTreeSet::from([account_id]));
                            (due, deferred) = schedule_devices(due, deferred, accounts);
                        }
                    }
                    // What fell out of the broadcast is unknown, so every
                    // member's devices are checked.
                    Err(RecvError::Lagged(_)) => {
                        (due, deferred) = schedule_devices(due, deferred, None);
                    }
                    // The registry keeps the sender for the app's life; a
                    // closed one only disables this arm, which would
                    // otherwise be ready on every pass.
                    Err(RecvError::Closed) => authority_changes_closed = true,
                }
            }
            received = admissions.recv() => {
                let trigger = match received {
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
                        Some((target, 0))
                    }
                    // The registry keeps every room's sender for the app's
                    // life, so this is the app going away.
                    Err(RecvError::Closed) => return,
                };
                if let Some((target, floor_ms)) = trigger {
                    due = Some(match due.take() {
                        Some(earlier) => earlier.joined(target, floor_ms),
                        None => DueSweep::new(target, floor_ms),
                    });
                }
            }
        }
    }
}

/// ADR 0055 plan slice S37g: states what the own account's revoked devices
/// owe `room_id` as `device`, should it have caught up on the room already
/// ([`ScopedRoomUseCases::complete_caught_up_device_losses`]); else the
/// next equal digest from a peer of another account does. A failure is
/// logged: that digest retries it.
fn complete_device_losses(app: &Arc<HubApp>, device: &DeviceKeyBundle, room_id: RoomId) {
    let Some(now_ms) = current_time_ms() else {
        tracing::warn!(room = ?room_id, "scoped sweep: the local clock is unavailable");
        return;
    };
    if let Err(error) = app
        .scoped_rooms()
        .complete_caught_up_device_losses(device, room_id, now_ms)
    {
        tracing::warn!(room = ?room_id, ?error, "scoped sweep: stating the device losses failed");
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
) -> (Option<DueSweep>, Option<DueSweep>) {
    let rotations = SweepTarget::devices_of(accounts.clone(), false);
    let seals = SweepTarget::devices_of(accounts, true);
    let due = match due {
        Some(earlier) => earlier.joined(rotations, 0),
        None => DueSweep::new(rotations, 0),
    };
    let deferred = match deferred {
        Some(earlier) => earlier.joined(seals, 0),
        None => DueSweep::deferred(seals),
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

/// Runs one due sweep of `room_id` as `device`, at the wall clock floored at
/// the triggering operations' own `created_at_ms`. A sweep that fails is
/// logged and dropped: the next trigger, or a `manage_channels` holder's
/// send path, completes the channel instead.
fn run_sweep(app: &Arc<HubApp>, device: &DeviceKeyBundle, room_id: RoomId, sweep: DueSweep) {
    let Some(now_ms) = current_time_ms() else {
        tracing::warn!(room = ?room_id, "scoped sweep: the local clock is unavailable");
        return;
    };
    let now_ms = now_ms.max(sweep.floor_ms);
    if let Err(error) = app
        .scoped_rooms()
        .sweep_channels(device, room_id, &sweep.target, now_ms)
    {
        tracing::warn!(room = ?room_id, ?error, "scoped sweep: completing the channels failed");
    }
}

impl ScopedRoomUseCases {
    /// Sweeps `target`'s channels of `room_id` as `device` (see the module
    /// doc's steps), channel by channel, under the room lock, from the state
    /// it reads now, authoring each step in its own batch.
    pub(super) fn sweep_channels(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        target: &SweepTarget,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let author = self.local_account_authority(room_id)?;
        let channel_ids = match &target.channels {
            SweptChannels::Every => projection::known_channel_ids(self.app.store(), room_id)?,
            SweptChannels::Only(channel_ids) => channel_ids.iter().copied().collect(),
        };
        let losses = target.losses.as_ref();
        // ADR 0055 plan slice S37e: each checked account's authority is
        // resolved once, for every channel; `None` checks every member's.
        let devices = match &target.accounts {
            Some(accounts) => Some(self.device_authorities(room_id, accounts.iter().copied())?),
            None => None,
        };
        for channel_id in channel_ids {
            self.sweep_channel(
                device,
                &author,
                channel_id,
                losses,
                devices.as_deref(),
                target.seal_others,
                now_ms,
            )?;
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

    /// [`Self::sweep_channels`] for one channel as `author`, this device's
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
    /// only when `seal_others`.
    #[allow(clippy::too_many_arguments)]
    fn sweep_channel(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        channel_id: RoomChannelId,
        losses: Option<&BTreeSet<RoomOperationId>>,
        devices: Option<&[Arc<AcceptedRoomAccountAuthority>]>,
        seal_others: bool,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = author.room_id();
        let scopes = [
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ];
        let local_account_id = author.account_id();
        let mut state = governance::state(&self.app, room_id)?;
        let reads = state
            .channel_lane_basis(channel_id, local_account_id)
            .is_some();
        if !reads || state.is_archived() || state.is_channel_archived(channel_id) {
            return Ok(());
        }
        let manages_channels = state
            .permission_of(local_account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        if manages_channels {
            let unreached = if losses.is_none_or(|losses| !losses.is_empty()) {
                let (loss_state, lanes) = self.fetch_loss_state(room_id, channel_id)?;
                let unrecorded = loss_state.unrecorded_losses_among(channel_id, &lanes);
                unreached_revocations(
                    self.app.store(),
                    &loss_state,
                    &unrecorded,
                    channel_id,
                    &scopes,
                    losses,
                )?
            } else {
                BTreeSet::new()
            };
            if !unreached.is_empty()
                && self.complete_loss_records(
                    device,
                    room_id,
                    channel_id,
                    Some(&unreached),
                    now_ms,
                )?
            {
                state = governance::state(&self.app, room_id)?;
            }
            // A rotation always commits: at least its announcement.
            if epoch_rotation::epoch_refresh(self.app.store(), &state, channel_id)?
                == EpochRefresh::Rotate
            {
                self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
                state = governance::state(&self.app, room_id)?;
            }
        }
        let unsealed = epoch_rotation::unsealed_readers(self.app.store(), &state, channel_id)?;
        if !unsealed.is_empty() {
            let grants = self.seal_current_epoch(device, author, &state, channel_id, &unsealed)?;
            if self.commit_seals(device, author, &state, channel_id, grants, now_ms)? {
                state = governance::state(&self.app, room_id)?;
            }
        }
        let recipients = epoch_rotation::history_readers(&state, channel_id);
        let grants = self.seal_retained_epochs(device, author, &state, channel_id, &recipients)?;
        if self.commit_seals(device, author, &state, channel_id, grants, now_ms)? {
            state = governance::state(&self.app, room_id)?;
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
            now_ms,
        )
    }

    /// Step 5 (ADR 0055 plan slice S37e) for `channel_id`, from `state`, the
    /// room's governance after steps 1 to 4: with `manage_channels`, a rotation when the
    /// current epoch reached a revoked device of one of `accounts`, then one
    /// batch of every key their active devices lack there -- for another
    /// account's devices only when `seal_others`.
    #[allow(clippy::too_many_arguments)]
    fn sweep_account_devices(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        mut state: Arc<GovernanceState>,
        channel_id: RoomChannelId,
        accounts: &[Arc<AcceptedRoomAccountAuthority>],
        seal_others: bool,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        if accounts.is_empty() {
            return Ok(());
        }
        let room_id = author.room_id();
        let manages_channels = state
            .permission_of(author.account_id())
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        let mut holders =
            epoch_rotation::EpochDeviceHolders::of(self.app.store(), &state, channel_id)?;
        let revoked = accounts.iter().any(|account| {
            let devices = epoch_rotation::AccountDevices::of(account);
            let account_id = account.account_id();
            epoch_rotation::reached_revoked_device(
                &state, channel_id, account_id, &devices, &holders,
            )
        });
        if manages_channels && revoked {
            self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
            state = governance::state(&self.app, room_id)?;
            holders = epoch_rotation::EpochDeviceHolders::of(self.app.store(), &state, channel_id)?;
        }
        let mut grants = Vec::new();
        for account in accounts {
            if !seal_others && account.account_id() != author.account_id() {
                continue;
            }
            grants.extend(
                self.seal_account_devices(device, author, &state, channel_id, account, &holders)?,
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
        grants: Vec<ChannelEpochKeyGrant>,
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

/// Every revocation among `losses` (every one for `None`) of a loss in
/// `unrecorded` -- those `channel_id` waits on, from `state`, its loss state
/// (`super::ScopedRoomUseCases::fetch_loss_state`) -- whose author could not
/// record it there (see the module doc): one whose author neither reads the
/// channel now nor is the loss's own subject, since a leaver records its own
/// chains -- but a device loss's (ADR 0055 plan slice S37g) whenever its
/// author's account, the one whose device it revoked, does not read the
/// channel. `scopes` are the Space and channel authority scopes the
/// revocations live in; one this store does not hold, which the governance
/// could not have reported, is left out. So is one whose snapshot this device took
/// of the loss in the channel, as it first stored the loss, was not caught
/// up there (ADR 0055 plan slice S46d, design section 5.9, T19): a sweep
/// states a loss only from what a caught-up device held.
fn unreached_revocations(
    store: &Store,
    state: &GovernanceState,
    unrecorded: &BTreeSet<(RoomOperationId, AccountId)>,
    channel_id: RoomChannelId,
    scopes: &[RoomScopeIdBody],
    losses: Option<&BTreeSet<RoomOperationId>>,
) -> Result<BTreeSet<RoomOperationId>, ScopedRoomError> {
    let mut unreached = BTreeSet::new();
    for &(revocation_id, subject_account_id) in unrecorded {
        if losses.is_some_and(|losses| !losses.contains(&revocation_id)) {
            continue;
        }
        let Some(author_account_id) = revocation_author(store, scopes, revocation_id)? else {
            continue;
        };
        let own_chains =
            author_account_id == subject_account_id && state.device_loss(revocation_id).is_none();
        let reached = own_chains
            || state
                .channel_access(author_account_id, channel_id)
                .is_some();
        let caught_up = index::snapshot_caught_up(
            store,
            state.room_id(),
            revocation_id,
            channel_id,
            subject_account_id,
        )?;
        if !reached && caught_up {
            unreached.insert(revocation_id);
        }
    }
    Ok(unreached)
}

/// The author of `revocation_id`, looked up in whichever of `scopes` holds
/// it: the Space scope for a denial, a role or an Admin loss, the channel's
/// authority scope for a channel access revoke.
fn revocation_author(
    store: &Store,
    scopes: &[RoomScopeIdBody],
    revocation_id: RoomOperationId,
) -> Result<Option<AccountId>, ScopedRoomError> {
    for scope in scopes {
        let scope_id = derive_room_scope_id(scope)?;
        if let Some(revocation) = store.room_scoped_durable_operation(scope_id, revocation_id)? {
            return Ok(Some(revocation.unsigned.id_body.author_account_id));
        }
    }
    Ok(None)
}
