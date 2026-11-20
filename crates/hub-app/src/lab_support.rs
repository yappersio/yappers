//! The scale lab's seam (`docs/design/proposals/P-SCALE-LAB.md`, step 2),
//! compiled only with the `scale-lab` feature, which no shipped crate
//! enables: the per-account scoped session runtime, crate-private
//! everywhere else, started over a caller's transport so
//! `crates/hub-scale-lab` can run many devices in one process over
//! `hub_net::MemoryNetwork`, as this crate's own `b1_measurement_tests` and
//! `g2_scale_tests` do.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_core::ids::{AccountId, RoomId, RoomOperationId, RoomScopeId};
use hub_crypto::DeviceKeyBundle;
use hub_net::{ScopedDialer, ScopedListener};
use hub_store::LocalIdentity;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{HubApp, scoped_room::ScopedRoomSessionRuntime};

/// Polls: reset the rendered-card store read counter.
pub fn poll_view_reads_reset() {
    crate::scoped_room::lab_poll_view_reads_reset();
}

/// Polls: how many store point reads the rendered-card path made since the reset.
pub fn poll_view_reads() -> usize {
    crate::scoped_room::lab_poll_view_reads()
}

/// The scale lab's first-screen history measurement: the page a peer would
/// receive for `pull` and the index work spent to build it, without a
/// session queue or the serving budget.
pub fn history_first_page(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
) -> Result<(hub_core::room_scoped_session::RoomScopedHistoryPage, usize), String> {
    crate::scoped_room::lab_history_page(app, room, peer, pull)
        .map_err(|error| format!("{error:?}"))
}

/// One account's scoped session runtime, as the account network runtime
/// starts it, but over `dialer` and `listener`.
pub struct LabSessionRuntime(ScopedRoomSessionRuntime);

/// Actual session counts, activated budget, and observable compatibility/capacity fallbacks.
#[derive(Clone, Debug)]
pub struct LabSessionBudgetSnapshot {
    pub budget_enforced: bool,
    pub fallback: &'static str,
    pub unread_signal_available: bool,
    pub requested_off_screen_limit: usize,
    pub off_screen_live: usize,
    pub on_screen_live: usize,
    pub observed_peak_off_screen: usize,
    pub in_flight: usize,
    pub indexed_rooms: usize,
    pub planned_persistent_rooms: usize,
    pub planned_persistent_slots: usize,
    pub uncatalogued_rooms: usize,
    pub catalog_pending_sessions: usize,
    pub catalog_capacity_sessions: usize,
    pub visits_live: usize,
    pub failed_visits: u64,
    pub completed_visits: u64,
    pub protected_rotating: bool,
    pub overdue_visits: usize,
    pub oldest_visit_overdue_ms: u64,
    pub maintenance_dirty_rooms: usize,
    pub maintenance_rounds: usize,
    pub visit_retries_pending: usize,
    pub empty_maintenance_rounds: u64,
}
/// Native inputs read from one room's event-updated priority cache.
#[derive(Clone, Debug)]
pub struct LabRoomSessionPriority {
    pub room_id: RoomId,
    pub pending_mention: bool,
    pub unread_mention: bool,
    pub unread_signal_available: bool,
    pub mirrored: bool,
    pub notification: &'static str,
    pub activity_observed: bool,
}
impl LabSessionRuntime {
    /// Starts the runtime on the current tokio runtime.
    #[must_use]
    pub fn spawn(
        app: Arc<HubApp>,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        dialer: Arc<dyn ScopedDialer>,
        listener: Arc<dyn ScopedListener>,
    ) -> Self {
        Self(ScopedRoomSessionRuntime::spawn(
            app, identity, device, dialer, listener,
        ))
    }

    /// The accounts this runtime holds a live session with in `room_id`.
    pub async fn connected_peers(&self, room_id: RoomId) -> Vec<AccountId> {
        self.0.connected_peers(room_id).await
    }

    /// Exact handle counts; the parked activation is never represented as a cap.
    pub async fn session_budget_snapshot(&self) -> LabSessionBudgetSnapshot {
        let snapshot: crate::scoped_room::SessionBudgetSnapshot =
            self.0.session_budget_snapshot(None).await;
        LabSessionBudgetSnapshot {
            budget_enforced: snapshot.budget_enforced,
            fallback: snapshot.fallback.name(),
            unread_signal_available: snapshot.unread_signal_available,
            requested_off_screen_limit: snapshot.requested_off_screen_limit,
            off_screen_live: snapshot.off_screen_live,
            on_screen_live: snapshot.on_screen_live,
            observed_peak_off_screen: snapshot.observed_peak_off_screen,
            in_flight: snapshot.in_flight,
            indexed_rooms: snapshot.indexed_rooms,
            planned_persistent_rooms: snapshot.planned_persistent_rooms,
            planned_persistent_slots: snapshot.planned_persistent_slots,
            uncatalogued_rooms: snapshot.uncatalogued_rooms,
            catalog_pending_sessions: snapshot.catalog_pending_sessions,
            catalog_capacity_sessions: snapshot.catalog_capacity_sessions,
            visits_live: snapshot.visits_live,
            failed_visits: snapshot.failed_visits,
            completed_visits: snapshot.completed_visits,
            protected_rotating: snapshot.protected_rotating,
            overdue_visits: snapshot.overdue_visits,
            oldest_visit_overdue_ms: snapshot.oldest_visit_overdue_ms,
            maintenance_dirty_rooms: snapshot.maintenance_dirty_rooms,
            maintenance_rounds: snapshot.maintenance_rounds,
            visit_retries_pending: snapshot.visit_retries_pending,
            empty_maintenance_rounds: snapshot.empty_maintenance_rounds,
        }
    }
    pub async fn room_session_priority(&self, room: RoomId) -> Option<LabRoomSessionPriority> {
        let snapshot = self.0.session_budget_snapshot(Some(room)).await;
        snapshot.room_priority.map(|input| LabRoomSessionPriority {
            room_id: input.room_id,
            pending_mention: input.pending_mention,
            unread_mention: input.unread_mention,
            unread_signal_available: snapshot.unread_signal_available,
            mirrored: input.mirrored,
            notification: input.notification.name(),
            activity_observed: input.last_activity.is_some(),
        })
    }
    /// The actual last successful visit timestamp for a room, in the runtime's
    /// tokio clock. Observes completion accounting without changing its floor.
    pub async fn room_visit_completion_at(&self, room: RoomId) -> Option<tokio::time::Instant> {
        self.0
            .session_budget_snapshot(Some(room))
            .await
            .room_last_completed_visit_at
    }
    /// Distinct event/audit work measured by this runtime.
    pub async fn reconcile_work(&self, reset: bool) -> (u64, u64) {
        self.0.reconcile_work(reset).await
    }
    /// Internal designation seam for future mirror workers and laboratory scenarios.
    pub async fn set_mirror_priority(&self, room: RoomId, mirrored: bool) {
        self.0.set_mirror_priority(room, mirrored).await
    }
    /// Stops the runtime; whether its tasks ended cleanly.
    pub async fn shutdown(self) -> bool {
        self.0.shutdown().await.is_ok()
    }
}

/// How each operation one room newly admits on one device came to it, as
/// it is admitted (`crate::scoped_room::lab_admission_paths`): what tells a
/// delivery's path apart in a run.
pub struct LabAdmissionPaths(UnboundedReceiver<(RoomOperationId, &'static str, Instant)>);

impl LabAdmissionPaths {
    /// Starts watching `room_id` on `app`, on the current tokio runtime.
    #[must_use]
    pub fn watch(app: &HubApp, room_id: RoomId) -> Self {
        Self(crate::scoped_room::lab_admission_paths(app, room_id))
    }

    /// Every session event the process counted so far, as `name=count`
    /// pairs: why sessions were dialed and ended and what the live path shed.
    #[must_use]
    pub fn session_events() -> String {
        crate::scoped_room::lab_session_events()
    }

    /// Why `operation_id` last waited in `app`'s pending buffer, as its
    /// pending reason reads, with the operations it was missing; `None`
    /// when it never waited there.
    #[must_use]
    pub fn pending_reason(
        app: &HubApp,
        operation_id: RoomOperationId,
    ) -> Option<(String, Vec<RoomOperationId>)> {
        crate::scoped_room::lab_pending_reason(app, operation_id)
    }

    /// Every admission seen since the last call, in order: each operation,
    /// its path and the watcher observation time (not producer admission time).
    pub fn drain(&mut self) -> Vec<(RoomOperationId, &'static str, Instant)> {
        let mut seen = Vec::new();
        while let Ok(admitted) = self.0.try_recv() {
            seen.push(admitted);
        }
        seen
    }
}

/// How one repair ask's wait ended, as the liveness-tail report prints it;
/// the strings are the report's contract, so scripts may match on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabRepairAnswer {
    /// Something the ask named landed, the wanted operation among it.
    IdsReturned,
    /// An answer came back without the operation the ask wanted.
    Empty,
    /// The peer holds the asked chain only from a floor above the ask.
    NotHeldFloor,
    /// No answer within the ask's session timeout.
    Timeout,
}

impl LabRepairAnswer {
    /// The report's stable name for this class.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::IdsReturned => "ids-returned",
            Self::Empty => "empty",
            Self::NotHeldFloor => "not-held-floor",
            Self::Timeout => "timeout",
        }
    }
}

/// Which side ended a session the rotation counter sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabRotationSide {
    /// This device stopped it.
    Local,
    /// It ended from the peer's direction: the peer's close, refusal, a
    /// protocol violation or the link.
    Peer,
}

impl LabRotationSide {
    /// The report's stable name for this side.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Peer => "peer",
        }
    }
}

/// Why a session ended, as the rotation counter attributes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabRotationReason {
    /// The session runtime's own rotation closed it (`rotate_sessions` in
    /// `scoped_room/session_runtime`).
    RotateSessions,
    /// This device closed it as excess now its Space left the screen.
    Idle,
    /// The peer closed it cleanly, its own rotation from this side's view.
    EndedByPeer,
    /// Every other end: policy stops, double dials, revoked or inactive
    /// devices, protocol violations and link failures.
    Other,
}

impl LabRotationReason {
    /// The report's stable name for this reason.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::RotateSessions => "rotate_sessions",
            Self::Idle => "idle",
            Self::EndedByPeer => "ended_by_peer",
            Self::Other => "other",
        }
    }
}

/// One liveness-tail counter record (`docs/design/proposals/P-SCALE-LAB.md`,
/// "Liveness tail investigation", 2026-10-06), written at the exact decision
/// point that decided it and drained by the lab once per measured window.
/// Every record carries the device's account, since a lab run's devices
/// share one process, and an [`Instant`] off the tokio clock the runtimes run
/// on -- for latency only: nothing outside the lab reads these, and no
/// decision anywhere reads the clock because they exist.
#[derive(Clone, Debug)]
pub enum LabCounterEvent {
    /// A graft naming `operation` went out to `to` on `topic`
    /// (`gossip`'s `GossipDriver::perform` and `send_deferred_grafts`).
    GraftSent {
        device: AccountId,
        to: AccountId,
        topic: RoomScopeId,
        operation: RoomOperationId,
        at: Instant,
    },
    /// One graft answer attempt: unique operations and frames accepted by at
    /// least one writer queue, never a claim that the socket wrote them.
    /// Zero-action attempts are recorded too.
    GraftAnswered {
        device: AccountId,
        to: AccountId,
        topic: RoomScopeId,
        operations: u32,
        frames: u32,
        operation: Option<RoomOperationId>,
        skipped_no_scope: u32,
        /// Lookup failed without proof of a locally held operation outside cached scopes.
        skipped_lookup_miss: u32,
        skipped_object: u32,
        refused: u32,
        at: Instant,
    },
    GraftLost {
        device: AccountId,
        from: AccountId,
        operation: Option<RoomOperationId>,
        reason: &'static str,
        at: Instant,
    },
    ForwardHeldBack {
        device: AccountId,
        operation: RoomOperationId,
        kind: u16,
        at: Instant,
    },
    RepairServed {
        device: AccountId,
        asker: AccountId,
        asked: Vec<RoomOperationId>,
        held: Vec<RoomOperationId>,
        sent: Vec<RoomOperationId>,
        not_held: u32,
        at: Instant,
    },
    /// The asker folded the operation a graft asked for, `latency` after the
    /// graft went out (`gossip`'s `GossipDriver::admitted`, the `Pushed`
    /// path).
    GraftAnswerAdmitted {
        device: AccountId,
        from: AccountId,
        operation: RoomOperationId,
        latency: Duration,
        admitted: u32,
        dropped: u32,
        drop_reason: Option<&'static str>,
        at: Instant,
    },
    /// A repair's request went out naming `operation`, a lane range
    /// (`from`, `to`) when it is one (`repair`'s `RepairState::dispatch`).
    RepairAsked {
        device: AccountId,
        room: RoomId,
        peer: AccountId,
        operation: RoomOperationId,
        from: u64,
        to: u64,
        at: Instant,
    },
    /// A repair ask's wait ended as `class` (`repair`'s `expire`, `not_held`,
    /// `admitted` and `arrived`), `ids` operations landing with it.
    RepairAnswered {
        device: AccountId,
        room: RoomId,
        peer: AccountId,
        operation: RoomOperationId,
        class: LabRepairAnswer,
        ids: u32,
        at: Instant,
    },
    /// Decoded on an authenticated session, before triage or admission queue;
    /// signature verification is reported separately by OperationCommitted.
    OperationIngress {
        device: AccountId,
        from: AccountId,
        operation: RoomOperationId,
        previous: Option<RoomOperationId>,
        subtype: &'static str,
        previous_held: Option<bool>,
        frame: &'static str,
        at: Instant,
    },
    PendingBuffered {
        device: AccountId,
        operation: RoomOperationId,
        missing: Vec<RoomOperationId>,
        at: Instant,
    },
    OperationCommitted {
        device: AccountId,
        operation: RoomOperationId,
        path: &'static str,
        at: Instant,
    },
    /// One session close in a live room, with whether the room had admitted
    /// anything in the last [`ROTATION_LIVE_TRAFFIC_WINDOW`] on this device.
    Rotation {
        device: AccountId,
        peer: Option<AccountId>,
        side: LabRotationSide,
        reason: LabRotationReason,
        room: RoomId,
        carried_live_traffic: bool,
        at: Instant,
    },
}

/// The most counter records kept at once, the oldest leaving first: the lab
/// drains once per window, so a store this full means a window went
/// unmeasured, and no run's memory grows with its events.
const COUNTER_CAPACITY: usize = 65_536;

/// Every counter record since the last [`drain_counters`], oldest first.
static COUNTERS: Mutex<VecDeque<LabCounterEvent>> = Mutex::new(VecDeque::new());

/// The round-2 deferral window: a room whose device admitted anything in the
/// last this long is taken to carry live traffic when a session in it ends.
pub const ROTATION_LIVE_TRAFFIC_WINDOW: Duration = Duration::from_secs(10);

/// When each room last admitted an operation on this device, as the gossip
/// drivers note ([`note_room_admission`]); the rotation counter's cheapest
/// admission timestamp.
static LIVE_ROOMS: Mutex<BTreeMap<(AccountId, RoomId), Instant>> = Mutex::new(BTreeMap::new());

/// Records one counter `event`. Never blocks its caller and never fails: one
/// process-wide locked deque, bounded at [`COUNTER_CAPACITY`].
pub fn record(event: LabCounterEvent) {
    let mut counters = COUNTERS.lock().unwrap_or_else(PoisonError::into_inner);
    if counters.len() >= COUNTER_CAPACITY {
        counters.pop_front();
    }
    counters.push_back(event);
}

/// Every counter record since the last call, oldest first: the lab's
/// batch-per-window drain. Calling it at all clears the store, so a call
/// that keeps nothing (a window's baseline) is fine.
pub fn drain_counters() -> Vec<LabCounterEvent> {
    let mut counters = COUNTERS.lock().unwrap_or_else(PoisonError::into_inner);
    counters.drain(..).collect()
}

/// Drains only one run's nodes; unrelated concurrent runs keep their records.
pub fn drain_counters_for(devices: &BTreeSet<AccountId>) -> Vec<LabCounterEvent> {
    let mut counters = COUNTERS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut selected = Vec::new();
    let mut kept = VecDeque::new();
    while let Some(event) = counters.pop_front() {
        let device = match &event {
            LabCounterEvent::GraftSent { device, .. }
            | LabCounterEvent::GraftAnswered { device, .. }
            | LabCounterEvent::GraftAnswerAdmitted { device, .. }
            | LabCounterEvent::RepairAsked { device, .. }
            | LabCounterEvent::RepairAnswered { device, .. }
            | LabCounterEvent::Rotation { device, .. }
            | LabCounterEvent::GraftLost { device, .. }
            | LabCounterEvent::ForwardHeldBack { device, .. }
            | LabCounterEvent::RepairServed { device, .. }
            | LabCounterEvent::OperationIngress { device, .. }
            | LabCounterEvent::PendingBuffered { device, .. }
            | LabCounterEvent::OperationCommitted { device, .. } => device,
        };
        if devices.contains(device) {
            selected.push(event);
        } else {
            kept.push_back(event);
        }
    }
    *counters = kept;
    selected
}

/// Notes that `room_id` admitted an operation at `at` on this device, the
/// rotation counter's live-traffic flag ([`record_rotation`]).
pub fn note_room_admission(device: AccountId, room_id: RoomId, at: Instant) {
    let mut live = LIVE_ROOMS.lock().unwrap_or_else(PoisonError::into_inner);
    live.insert((device, room_id), at);
}

/// Records one session close, filling its `carried_live_traffic` flag from
/// [`note_room_admission`]'s book: whether `room_id` admitted anything on
/// this device in the last [`ROTATION_LIVE_TRAFFIC_WINDOW`] before `at`.
pub fn record_rotation(
    device: AccountId,
    peer: Option<AccountId>,
    room: RoomId,
    side: LabRotationSide,
    reason: LabRotationReason,
    at: Instant,
) {
    let carried_live_traffic = LIVE_ROOMS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(device, room))
        .is_some_and(|admitted| {
            at.saturating_duration_since(*admitted) < ROTATION_LIVE_TRAFFIC_WINDOW
        });
    record(LabCounterEvent::Rotation {
        device,
        peer,
        side,
        reason,
        room,
        carried_live_traffic,
        at,
    });
}

/// Selects an actual connected/readable peer for a controlled nonempty graft fixture.
pub fn graft_probe_peers(
    app: &Arc<HubApp>,
    room: RoomId,
    topic: RoomScopeId,
) -> Result<Vec<AccountId>, crate::ScopedRoomError> {
    app.scoped_rooms().lab_graft_probe_peers(room, topic)
}

/// Confirm the actual live writer's admission before observing a probe verdict.
pub async fn request_graft_probe_confirmed(
    app: &Arc<HubApp>,
    room: RoomId,
    topic: RoomScopeId,
    peer: AccountId,
    operation: RoomOperationId,
) -> Result<bool, crate::ScopedRoomError> {
    app.scoped_rooms()
        .lab_request_graft_probe_confirmed(room, topic, peer, operation)
        .await
}

/// Metadata only; no ciphertext, plaintext, sealed keys or signature bytes kept.
pub fn record_operation_ingress<'a>(
    app: &HubApp,
    from: AccountId,
    frame: &'static str,
    operations: impl IntoIterator<Item = &'a hub_core::room_scoped_operation::SignedRoomScopedOperation>,
) {
    let Ok(Some(identity)) = app.store().local_identity() else {
        return;
    };
    let at = tokio::time::Instant::now().into_std();
    for operation in operations {
        let body = &operation.unsigned.id_body;
        let previous_held = body.previous_operation_id.and_then(|previous| {
            let scope = hub_core::room_scope::derive_room_scope_id(&body.scope).ok()?;
            app.store()
                .room_scoped_durable_operation(scope, previous)
                .ok()
                .map(|held| held.is_some())
        });
        let subtype = hub_core::room_scoped_writer::room_scoped_writer_action_kind(operation)
            .ok()
            .map_or("not-writer-control-or-undecoded", |kind| {
                match kind.code() {
                    1 => "OPENED",
                    2 => "ROLLED",
                    3 => "REPAIRED",
                    5 => "ANCHORED",
                    6 => "KEYS_SEALED_V2",
                    _ => "unknown",
                }
            });
        record(LabCounterEvent::OperationIngress {
            device: identity.account_id(),
            from,
            operation: operation.unsigned.operation_id,
            previous: body.previous_operation_id,
            subtype,
            previous_held,
            frame,
            at,
        });
    }
}

#[cfg(test)]
mod counter_tests {
    use super::*;
    #[test]
    fn rotation_live_traffic_and_drains_are_isolated_per_device_and_room() {
        let first = AccountId::from_bytes([0xc1; 32]);
        let second = AccountId::from_bytes([0xc2; 32]);
        let room = RoomId::from_bytes([0xc3; 32]);
        let other_room = RoomId::from_bytes([0xc4; 32]);
        let at = Instant::now();
        note_room_admission(first, room, at);
        record_rotation(
            first,
            None,
            room,
            LabRotationSide::Local,
            LabRotationReason::RotateSessions,
            at,
        );
        record_rotation(
            second,
            None,
            room,
            LabRotationSide::Peer,
            LabRotationReason::EndedByPeer,
            at,
        );
        record_rotation(
            first,
            None,
            other_room,
            LabRotationSide::Local,
            LabRotationReason::Idle,
            at,
        );
        let first_events = drain_counters_for(&BTreeSet::from([first]));
        let flags: Vec<_> = first_events
            .iter()
            .filter_map(|event| match event {
                LabCounterEvent::Rotation {
                    carried_live_traffic,
                    ..
                } => Some(*carried_live_traffic),
                _ => None,
            })
            .collect();
        assert_eq!(flags, vec![true, false]);
        let second_events = drain_counters_for(&BTreeSet::from([second]));
        assert!(matches!(
            second_events.as_slice(),
            [LabCounterEvent::Rotation {
                carried_live_traffic: false,
                ..
            }]
        ));
    }
}
