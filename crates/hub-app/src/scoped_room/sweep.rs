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
//!    [`ScopedRoomUseCases::complete_loss_records`]). They are found in the
//!    channel's loss fold, which holds the writer lanes there of those
//!    losses' subjects ([`ScopedRoomUseCases::fetch_loss_state`]).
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
//! since overtaken; each channel is folded once under it, and again only
//! after a step committed something, so a sweep that finds everything done
//! authors nothing and costs one fold per channel, plus the loss fold in a
//! sweep a loss asked for.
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

use std::{
    collections::{BTreeMap, BTreeSet},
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
use hub_room::{AcceptedRoomAccountAuthority, ScopedSpaceState};
use hub_store::Store;
use tokio::{sync::broadcast::error::RecvError, task::JoinSet, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

use super::{
    SCOPED_SYNC_ANTI_ENTROPY_INTERVAL, ScopedRoomError, ScopedRoomUseCases, authoring,
    epoch_rotation::{self, EpochRefresh},
    projection,
    registry::{ScopedAdmissionPath, ScopedLiveAdmission},
    session_runtime::current_time_ms,
};

/// The shortest jitter a sweep waits beyond
/// [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] (see the module doc's "When").
const SWEEP_JITTER_MIN: Duration = Duration::from_secs(1);
/// How far past [`SWEEP_JITTER_MIN`] the jitter spreads, in milliseconds.
const SWEEP_JITTER_SPAN_MS: u64 = 4_000;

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

/// What one sweep visits: its channels, and the losses whose records it
/// completes there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SweepTarget {
    pub(super) channels: SweptChannels,
    /// The revocations that asked for the sweep, or `None` -- every loss --
    /// for a watcher that fell behind the broadcast and cannot tell which.
    pub(super) losses: Option<BTreeSet<RoomOperationId>>,
}

impl SweepTarget {
    /// Every channel and loss either of `self` and `other` names.
    fn union(self, other: Self) -> Self {
        let losses = match (self.losses, other.losses) {
            (Some(mut ours), Some(theirs)) => {
                ours.extend(theirs);
                Some(ours)
            }
            _ => None,
        };
        Self {
            channels: self.channels.union(other.channels),
            losses,
        }
    }
}

/// What `admission`, a batch this device just admitted, asks it to sweep,
/// with the greatest `created_at_ms` among the operations that ask it -- the
/// floor of every operation the sweep authors, which follows them -- or
/// `None` when it asks nothing (see the module doc). Only an operation that
/// arrived from elsewhere asks: a Space-scope denial, role assignment,
/// unassignment, update or deletion, or Admin appointment or removal asks
/// for every channel, a channel access grant or revoke for its own channel;
/// each of them that is a loss -- a denial, an unassignment, an update, a
/// deletion, an Admin removal, a revoke -- also names its loss.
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
                | DecodedRoomScopedControlAction::AdminRemoved(_),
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
    let mut bytes = [0_u8; 8];
    let random = match OsEntropy.fill(&mut bytes) {
        Ok(()) => u64::from_le_bytes(bytes),
        Err(_) => 0,
    };
    SWEEP_JITTER_MIN + Duration::from_millis(random % SWEEP_JITTER_SPAN_MS)
}

/// The session runtime's sweep watchers, one per room (see the module doc's
/// "The watcher"), ended with the runtime's own cancellation.
pub(super) struct ScopedSweeps {
    cancel: CancellationToken,
    watched: BTreeSet<RoomId>,
    watchers: JoinSet<()>,
}

impl ScopedSweeps {
    /// No watcher yet; every one started later ends once `cancel` fires.
    pub(super) fn new(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            watched: BTreeSet::new(),
            watchers: JoinSet::new(),
        }
    }

    /// Starts a watcher for each of `room_ids` that has none yet, sweeping
    /// as `device`. A room keeps its watcher for the runtime's life: a
    /// sweep in a room this device's account no longer reads anything of
    /// finds nothing to do.
    pub(super) fn watch(
        &mut self,
        app: &Arc<HubApp>,
        device: &Arc<DeviceKeyBundle>,
        room_ids: impl IntoIterator<Item = RoomId>,
    ) {
        for room_id in room_ids {
            if self.watched.insert(room_id) {
                self.watchers.spawn(watch_room(
                    Arc::clone(app),
                    Arc::clone(device),
                    room_id,
                    self.cancel.clone(),
                ));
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
    let mut due: Option<DueSweep> = None;
    loop {
        let wake = due.as_ref().map(|due| due.at);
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
            received = admissions.recv() => {
                let trigger = match received {
                    Ok(admission) => sweep_trigger(&admission),
                    // What fell out of the broadcast is unknown, so every
                    // channel and every loss is swept.
                    Err(RecvError::Lagged(_)) => {
                        let target = SweepTarget {
                            channels: SweptChannels::Every,
                            losses: None,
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
    /// doc's four steps), channel by channel, under the room lock, from the
    /// state it reads now, authoring each step in its own batch.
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
        for channel_id in channel_ids {
            self.sweep_channel(device, &author, channel_id, losses, now_ms)?;
        }
        Ok(())
    }

    /// [`Self::sweep_channels`] for one channel as `author`, this device's
    /// own account, recording `losses` (every loss for `None`): nothing
    /// unless it reads the channel and neither the channel nor its Space is
    /// deleted (ADR 0055 plan slice S41c), then each step the module doc lists that
    /// its standing allows, each against the state the step before left. The
    /// channel is folded once, and again only after a step committed
    /// something, so a sweep that finds nothing to do costs the room lock
    /// one fold per channel -- beside the loss fold, which only a sweep a
    /// loss asked for reads, and which holds more than the channel's two
    /// scopes only where a subject of those losses holds a lane.
    fn sweep_channel(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        channel_id: RoomChannelId,
        losses: Option<&BTreeSet<RoomOperationId>>,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = author.room_id();
        let scopes = [
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ];
        let local_account_id = author.account_id();
        let mut state = authoring::fetch_state(&self.app, room_id, &scopes)?;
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
                let (_, loss_state) = self.fetch_loss_state(room_id, channel_id, losses, &[])?;
                unreached_revocations(self.app.store(), &loss_state, channel_id, &scopes, losses)?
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
                state = authoring::fetch_state(&self.app, room_id, &scopes)?;
            }
            // A rotation always commits: at least its announcement.
            if epoch_rotation::epoch_refresh(&state, channel_id) == EpochRefresh::Rotate {
                self.rotate_channel_epoch(device, &state, channel_id, now_ms)?;
                state = authoring::fetch_state(&self.app, room_id, &scopes)?;
            }
        }
        let unsealed = epoch_rotation::unsealed_readers(&state, channel_id);
        if !unsealed.is_empty() {
            let grants = self.seal_current_epoch(device, author, &state, channel_id, &unsealed)?;
            if self.commit_seals(device, author, channel_id, grants, now_ms)? {
                state = authoring::fetch_state(&self.app, room_id, &scopes)?;
            }
        }
        let recipients = epoch_rotation::history_readers(&state, channel_id);
        let grants = self.seal_retained_epochs(device, author, &state, channel_id, &recipients)?;
        self.commit_seals(device, author, channel_id, grants, now_ms)?;
        Ok(())
    }

    /// Commits `grants` -- the sweep's reseal of `channel_id`'s current epoch
    /// ([`Self::seal_current_epoch`]) or its retained history for every
    /// reader of all of it ([`Self::seal_retained_epochs`]) -- as `author`'s
    /// `device`'s `CHANNEL_KEY_EPOCH_SEALED` operations, in one batch of
    /// their own. Returns whether it committed any: none when there are no
    /// grants, as when this device cannot open the epoch.
    fn commit_seals(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        channel_id: RoomChannelId,
        grants: Vec<ChannelEpochKeyGrant>,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        if grants.is_empty() {
            return Ok(false);
        }
        let room_id = author.room_id();
        let sealed = authoring::author_channel_key_epoch_sealed_operations(
            &self.app,
            device,
            room_id,
            channel_id,
            author.account_id(),
            author.current_manifest().manifest_id,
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

/// Every revocation among `losses` (every one for `None`) of a loss
/// `channel_id` waits on in `state`, its loss fold, whose author could not
/// record it there (see the module doc): one whose author neither reads the
/// channel now nor is the loss's own subject, since a leaver records its own
/// chains. `scopes` are the Space and channel authority scopes the
/// revocations live in; one this store does not hold, which the fold could
/// not have reported, is left out.
fn unreached_revocations(
    store: &Store,
    state: &ScopedSpaceState,
    channel_id: RoomChannelId,
    scopes: &[RoomScopeIdBody],
    losses: Option<&BTreeSet<RoomOperationId>>,
) -> Result<BTreeSet<RoomOperationId>, ScopedRoomError> {
    let mut unreached = BTreeSet::new();
    for (revocation_id, subject_account_id) in state.unrecorded_losses(channel_id) {
        if losses.is_some_and(|losses| !losses.contains(&revocation_id)) {
            continue;
        }
        let Some(author_account_id) = revocation_author(store, scopes, revocation_id)? else {
            continue;
        };
        let reached = author_account_id == subject_account_id
            || state
                .channel_access(author_account_id, channel_id)
                .is_some();
        if !reached {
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
