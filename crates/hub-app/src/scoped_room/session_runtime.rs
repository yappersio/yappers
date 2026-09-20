//! ADR 0055 plan slice S11c: production wiring and scheduling for scoped
//! room sessions -- the piece that actually calls [`super::scoped_session_initiate`]/
//! [`super::scoped_session_accept`]/[`super::spawn_scoped_sync`]/
//! [`super::establish_and_join_scoped_session`] on its own, outside a test.
//! Nothing in `session.rs`/`sync.rs`/`join.rs` starts anything by itself --
//! this module is the scheduler that does.
//!
//! [`ScopedRoomSessionRuntime`] is one per local account (spawned and
//! stopped alongside the other per-account background runtimes; see
//! `crate::account_network_runtime`). It keeps at most one live
//! [`super::ScopedSyncHandle`] per `(room, peer account)` pair the local
//! account currently shares a Space with, driven by a single reconciliation
//! loop:
//!
//! - **On start**, and again every [`RECONCILE_TICK`], it lists every Space
//!   this store knows about ([`hub_store::Store::room_scoped_known_rooms`])
//!   that the local account is a current member of, and every *other*
//!   current member of each ([`super::authoring::space_member_accounts`] --
//!   `ScopedSpaceState` folds membership internally but exposes lookup only
//!   by exact account id, never enumeration, exactly the gap that helper's
//!   own doc comment records). A room authored or joined after this runtime
//!   already started is picked up on the very next tick, with no separate
//!   "new room" event needed; the same is true of a peer whose endpoint
//!   only just became resolvable.
//! - For every such pair with **no active session, no attempt already in
//!   flight, and no still-cooling-down retry**, it starts exactly one
//!   outbound attempt (dial, S11a handshake, then
//!   [`super::spawn_scoped_sync`] -- never the join exchange: this side is
//!   necessarily already a member, by construction of the target list
//!   above, so [`super::session::scoped_session_initiate`]'s own visibility
//!   self-classification always resolves `Member`).
//! - **Inbound** links (handed to this runtime from whatever registered the
//!   production ALPN -- see the module doc on `crate::account_protocol_server`
//!   for exactly how) are accepted continuously and independently:
//!   [`super::scoped_session_accept`] classifies the peer, and
//!   [`super::establish_and_join_scoped_session`] (passing no invite ticket:
//!   irrelevant for the responder role, see that function's own doc) drives
//!   either the join exchange or the ordinary sync loop as appropriate --
//!   this runtime never has to branch on that itself.
//! - A session whose handle reports finished (checked once per reconcile
//!   pass -- cheap, and bounds "notice a dead session" to one
//!   [`RECONCILE_TICK`], never tighter than the poll cadence this whole
//!   loop already runs at) is removed and its pair's retry clock starts.
//!
//! ## Endpoint resolution
//!
//! [`super::ScopedRoomUseCases::peer_active_endpoint_ids`] resolves a peer's
//! dialable identity from whatever accepted authority this device already
//! holds for that account -- durably, from a completed S11a handshake for
//! *any* room, or from a contact/friend relationship that already populated
//! the same peer-governance/manifest stores (see that method's own doc for
//! why this sidesteps the legacy room lifecycle directory entirely). A
//! member this device cannot yet resolve any endpoint for is simply left
//! out of this pass's targets and revisited on the next tick -- "record
//! that and do not spin" is exactly what letting the ordinary reconcile
//! cadence retry, instead of a dedicated failure path, already gives for
//! free.
//!
//! ## Backoff and the outbound budget
//!
//! Every dial is gated by the room's own [`crate::sync::RoomRecoveryBudget`]
//! (`registry::ScopedRoomRuntime::recovery_budget`, the exact instance
//! [`super::sync`]'s inbound gate already shares) via `try_acquire_outbound`
//! -- one outbound *establishment* in flight per room at a time, released
//! the moment the S11a handshake finishes (success or failure), never held
//! for the long-lived sync session that follows: a room with several peers
//! keeps one session alive per peer concurrently, it just never dials more
//! than one of them at once (and, if two peers of the same room both need a
//! fresh attempt on the same reconcile pass, only the first to actually
//! acquire the permit dials this round -- the other gets a local `Busy`,
//! indistinguishable here from any other retryable failure, and simply
//! tries again on a later tick). The whole dial + handshake attempt is
//! additionally bounded by [`crate::sync::RECOVERY_TOTAL_DEADLINE`] (125 s),
//! the same ceiling the legacy recovery flow's own outbound attempts use.
//!
//! A pair that fails to connect -- busy, no endpoint, a dial error, a
//! handshake error, or a session that connected and then immediately ended
//! (a `BUSY` close from the peer's own inbound gate looks exactly like this
//! from here: the S11a handshake already succeeded, so [`super::spawn_scoped_sync`]
//! already returned a handle, and that handle's task simply finishes almost
//! immediately once the peer's second-stream admission refuses it) -- gets
//! its next attempt scheduled through [`crate::sync::RoomRecoveryRetrySchedule`],
//! the exact jitter-then-cooldown policy `room_recovery_budget.rs` already
//! defines, rather than a bespoke backoff invented here.
//!
//! ## Same-pair double dial
//!
//! Both members of a pair run this exact reconciliation independently, so
//! nothing stops both from dialing each other at roughly the same moment
//! (each sees the other as a peer with no session yet). That produces two
//! independent links, each with one end on each side: this side's own
//! outbound session and, separately, an inbound session accepted from the
//! peer's own dial. [`install_session`] resolves that conflict the same way
//! on both ends -- see its own doc for exactly how and why a rule based on
//! local role alone can never agree with itself across both sides.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    ALPN_ROOM_SCOPED_SESSION,
    ids::{AccountId, RoomId},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    IrohEndpointAddr, ScopedDialer, ScopedLink, ScopedListener, endpoint_addr_from_device_route,
};
use hub_store::LocalIdentity;
use tokio::{
    sync::mpsc,
    task::{JoinHandle, JoinSet},
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    HubApp,
    sync::{RECOVERY_TOTAL_DEADLINE, RoomRecoveryRetrySchedule},
};

use super::{
    EstablishedScopedSession, ScopedSyncHandle, authoring, establish_and_join_scoped_session,
    scoped_session_accept, scoped_session_initiate, spawn_scoped_sync,
};

/// How often the reconciliation pass re-lists known rooms/members and
/// re-checks every tracked session's own `is_finished` state. Short enough
/// that a paused-clock test drives it with a couple of `wait_for` polls (see
/// `session_runtime_tests`), matching `joined_space_lifecycle_runtime`'s own
/// `RECONCILE_TICK` precedent value.
const RECONCILE_TICK: Duration = Duration::from_secs(1);
/// Bound on the inbound-link forwarding channel between [`spawn_accept_loop`]
/// and the main reconciliation loop. One slot is enough: the main loop only
/// ever does cheap work (spawn a task, loop back) before reading the next
/// one, exactly `super::sync::spawn_frame_reader`'s own one-slot precedent.
const INBOUND_LINK_CHANNEL_CAPACITY: usize = 1;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScopedRoomSessionRuntimeError {
    #[error("scoped room session runtime task panicked")]
    TaskPanicked,
}

/// One account's scheduler for scoped-room sessions (see the module doc).
/// Construct with [`Self::spawn`]; stop with [`Self::shutdown`]. Dropping
/// this without calling `shutdown` leaves the runtime's task running
/// detached, exactly like [`super::ScopedSyncHandle`]'s own documented
/// behaviour.
pub(crate) struct ScopedRoomSessionRuntime {
    cancel: CancellationToken,
    join: JoinHandle<()>,
}

impl ScopedRoomSessionRuntime {
    /// Starts the reconciliation loop for `identity`'s account.
    /// `dialer`/`listener` are the transport seam
    /// ([`hub_net::ScopedLink`]'s dialer/listener counterparts): production
    /// wires a real [`hub_net::IrohScopedDialer`] and an
    /// `AccountProtocolServer`-owned channel adapter; tests inject
    /// [`hub_net::MemoryNetwork`]'s own dialer/listener so the whole loop
    /// runs with no real network at all.
    #[must_use]
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        dialer: Arc<dyn ScopedDialer>,
        listener: Arc<dyn ScopedListener>,
    ) -> Self {
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let join = tokio::spawn(run(app, identity, device, dialer, listener, task_cancel));
        Self { cancel, join }
    }

    /// Signals the loop to stop, tears down every tracked session and
    /// in-flight attempt, and awaits the task's own clean exit.
    pub(crate) async fn shutdown(self) -> Result<(), ScopedRoomSessionRuntimeError> {
        self.cancel.cancel();
        self.join
            .await
            .map_err(|_join_error| ScopedRoomSessionRuntimeError::TaskPanicked)
    }
}

#[derive(Clone, Copy)]
struct RetryState {
    consecutive_retries: u32,
    next_attempt_at: Instant,
}

/// A tracked, currently-installed session, tagged with the direction it was
/// established in -- needed only to resolve the same-pair double-dial
/// conflict; see [`install_session`].
struct SessionEntry {
    handle: ScopedSyncHandle,
    outbound: bool,
}

struct InboundEstablished {
    room_id: RoomId,
    peer_account_id: AccountId,
    handle: ScopedSyncHandle,
}

async fn run(
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    dialer: Arc<dyn ScopedDialer>,
    listener: Arc<dyn ScopedListener>,
    cancel: CancellationToken,
) {
    let local_account_id = identity.account_id();
    let (mut accept_rx, accept_loop_task) = spawn_accept_loop(listener, cancel.clone());
    let mut listener_closed = false;

    let mut sessions: BTreeMap<(RoomId, AccountId), SessionEntry> = BTreeMap::new();
    // Keyed by the spawned task's own id (not the pair it targets) so a
    // panicked attempt -- whose `JoinError` never carries this module's own
    // result -- can still be traced back to the pair it was trying to
    // connect and release that pair for a future attempt, exactly
    // `room_live_session_runtime.rs`'s own `worker_tasks`/`jobs` pattern.
    let mut in_flight: HashMap<tokio::task::Id, (RoomId, AccountId)> = HashMap::new();
    let mut retries: BTreeMap<(RoomId, AccountId), RetryState> = BTreeMap::new();
    let mut outbound_attempts: JoinSet<Option<ScopedSyncHandle>> = JoinSet::new();
    let mut inbound_accepts: JoinSet<Option<InboundEstablished>> = JoinSet::new();

    // Run the first reconciliation pass immediately, before any tick has
    // fired -- this codebase's own established convention for "act once
    // immediately, then periodically" (see `sync.rs`'s own note on
    // `send_all_heads`), never a consumed first `Interval` tick.
    let mut tick = tokio::time::interval_at(Instant::now() + RECONCILE_TICK, RECONCILE_TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut reconcile_needed = true;

    loop {
        if reconcile_needed {
            reconcile_needed = false;
            reap_finished_sessions(local_account_id, &mut sessions, &mut retries).await;
            let session_keys: BTreeSet<(RoomId, AccountId)> = sessions.keys().copied().collect();
            let in_flight_pairs: BTreeSet<(RoomId, AccountId)> =
                in_flight.values().copied().collect();
            let targets = reconcile_targets(
                &app,
                local_account_id,
                &session_keys,
                &in_flight_pairs,
                &retries,
                Instant::now(),
            );
            for key in targets {
                let abort_handle = outbound_attempts.spawn(run_outbound_attempt(
                    Arc::clone(&app),
                    Arc::clone(&dialer),
                    Arc::clone(&device),
                    local_account_id,
                    key.0,
                    key.1,
                ));
                in_flight.insert(abort_handle.id(), key);
            }
        }

        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            maybe_link = accept_rx.recv(), if !listener_closed => {
                match maybe_link {
                    Some(link) => {
                        inbound_accepts.spawn(run_inbound_accept(
                            Arc::clone(&app),
                            Arc::clone(&device),
                            local_account_id,
                            link,
                        ));
                    }
                    None => listener_closed = true,
                }
            }
            completed = outbound_attempts.join_next_with_id(), if !outbound_attempts.is_empty() => {
                if let Some(outcome) = completed {
                    let (task_id, handle) = match outcome {
                        Ok((task_id, handle)) => (task_id, handle),
                        Err(join_error) => (join_error.id(), None),
                    };
                    if let Some(key) = in_flight.remove(&task_id) {
                        match handle {
                            Some(handle) => {
                                install_session(&mut sessions, local_account_id, key, handle, true)
                                    .await;
                                retries.remove(&key);
                            }
                            None => schedule_retry(&mut retries, key, Instant::now()),
                        }
                    }
                }
            }
            completed = inbound_accepts.join_next(), if !inbound_accepts.is_empty() => {
                if let Some(Ok(Some(established))) = completed {
                    let key = (established.room_id, established.peer_account_id);
                    retries.remove(&key);
                    install_session(&mut sessions, local_account_id, key, established.handle, false)
                        .await;
                }
            }
            _ = tick.tick() => {
                reconcile_needed = true;
            }
        }
    }

    let mut shutdowns: JoinSet<()> = JoinSet::new();
    for (_, entry) in sessions {
        shutdowns.spawn(async move {
            let _ = entry.handle.stop().await;
        });
    }
    while shutdowns.join_next().await.is_some() {}
    outbound_attempts.shutdown().await;
    inbound_accepts.shutdown().await;
    let _ = accept_loop_task.await;
}

/// Installs `handle` as the session for `key`, resolving a same-tick
/// conflict with an already-active session of the *other* direction (both
/// members of a pair dialed each other at roughly the same moment; see the
/// module doc's "Same-pair double dial") by keeping whichever direction the
/// *smaller* of the two account ids initiated: this side's own outbound
/// dial was initiated by `local_account_id`, the inbound one by `key.1`
/// (the peer), so the two ends of a pair always compare the very same two
/// ids -- just from each side's own "local vs peer" view -- and always
/// agree on the one link that survives. A rule based on local role alone
/// (initiator vs responder) can never do this: it is the mirror image on
/// each side, so both sides would each keep a *different* one of the two
/// redundant links, and stopping the other cascades a clean `DONE` close
/// across to the peer's own kept link, tearing both down and restarting the
/// race forever. A same-direction arrival (a fresh reconnect superseding a
/// session that already ended) always just replaces the old one -- there is
/// no conflict to resolve.
async fn install_session(
    sessions: &mut BTreeMap<(RoomId, AccountId), SessionEntry>,
    local_account_id: AccountId,
    key: (RoomId, AccountId),
    handle: ScopedSyncHandle,
    outbound: bool,
) {
    if let Some(existing) = sessions.get(&key)
        && !existing.handle.is_finished()
        && existing.outbound != outbound
    {
        let smaller_id_is_outbound = local_account_id < key.1;
        let keep_new = outbound == smaller_id_is_outbound;
        tracing::debug!(
            account = ?local_account_id,
            room = ?key.0,
            peer = ?key.1,
            existing_outbound = existing.outbound,
            new_outbound = outbound,
            keep_new,
            "scoped session runtime: resolving a same-pair double dial"
        );
        if !keep_new {
            let _ = handle.stop().await;
            return;
        }
    }
    if let Some(previous) = sessions.insert(key, SessionEntry { handle, outbound }) {
        let _ = previous.handle.stop().await;
    }
}

/// Removes every tracked session whose handle already reports finished,
/// scheduling a retry for each. Awaiting `stop()` here never actually waits
/// on live work: the handle already finished on its own, so this only
/// drains its already-computed result (see [`super::ScopedSyncHandle::stop`]'s
/// own doc for why cancelling an already-finished task is a harmless no-op).
async fn reap_finished_sessions(
    local_account_id: AccountId,
    sessions: &mut BTreeMap<(RoomId, AccountId), SessionEntry>,
    retries: &mut BTreeMap<(RoomId, AccountId), RetryState>,
) {
    let ended: Vec<(RoomId, AccountId)> = sessions
        .iter()
        .filter(|(_, entry)| entry.handle.is_finished())
        .map(|(key, _)| *key)
        .collect();
    for key in ended {
        if let Some(entry) = sessions.remove(&key) {
            tracing::debug!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                outbound = entry.outbound,
                "scoped session runtime: session ended; scheduling a retry"
            );
            let _ = entry.handle.stop().await;
            schedule_retry(retries, key, Instant::now());
        }
    }
}

/// Every `(room, peer)` pair that should start a fresh outbound attempt
/// this pass: a current member pairing with no active session, no attempt
/// already in flight, and no still-cooling-down retry. See the module doc's
/// own reasoning for why this alone already covers "on startup", "after a
/// new room/channel is authored" and "when a peer's endpoint becomes known".
fn reconcile_targets(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    sessions: &BTreeSet<(RoomId, AccountId)>,
    in_flight: &BTreeSet<(RoomId, AccountId)>,
    retries: &BTreeMap<(RoomId, AccountId), RetryState>,
    now: Instant,
) -> Vec<(RoomId, AccountId)> {
    let store = app.store();
    let room_ids = match store.room_scoped_known_rooms() {
        Ok(room_ids) => room_ids,
        Err(error) => {
            tracing::warn!(
                account = ?local_account_id,
                ?error,
                "scoped session runtime: listing known scoped rooms failed; dialing nothing this pass"
            );
            return Vec::new();
        }
    };
    let mut targets = Vec::new();
    for room_id in room_ids {
        let space_scope = authoring::space_scope(room_id);
        let state = match authoring::fetch_state(store, room_id, &[space_scope]) {
            Ok(state) => state,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading space state failed; skipping this room"
                );
                continue;
            }
        };
        if !state.is_member(local_account_id) {
            continue;
        }
        let members = match authoring::space_member_accounts(store, room_id) {
            Ok(members) => members,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading space members failed; skipping this room"
                );
                continue;
            }
        };
        for peer_account_id in members {
            if peer_account_id == local_account_id {
                continue;
            }
            let key = (room_id, peer_account_id);
            if sessions.contains(&key) || in_flight.contains(&key) {
                continue;
            }
            if retries
                .get(&key)
                .is_some_and(|retry| retry.next_attempt_at > now)
            {
                continue;
            }
            targets.push(key);
        }
    }
    targets
}

/// Records `key`'s next attempt time via [`RoomRecoveryRetrySchedule`],
/// drawing jitter from OS entropy (production's own convention for this
/// schedule -- see that type's doc comment -- rather than a deterministic
/// test seed: every test here asserts a *bound* on the resulting delay,
/// never an exact value).
fn schedule_retry(
    retries: &mut BTreeMap<(RoomId, AccountId), RetryState>,
    key: (RoomId, AccountId),
    now: Instant,
) {
    let schedule = RoomRecoveryRetrySchedule;
    let consecutive_retries = retries
        .get(&key)
        .map_or(0, |retry| retry.consecutive_retries);
    let mut jitter = |max_ms: u64| -> u64 {
        if max_ms == 0 {
            return 0;
        }
        let mut entropy = OsEntropy;
        let mut bytes = [0_u8; 8];
        if entropy.fill(&mut bytes).is_err() {
            return 0;
        }
        u64::from_le_bytes(bytes) % (max_ms + 1)
    };
    let (delay, next_consecutive_retries) = schedule.next_delay(consecutive_retries, &mut jitter);
    retries.insert(
        key,
        RetryState {
            consecutive_retries: next_consecutive_retries,
            next_attempt_at: now + delay,
        },
    );
}

/// One outbound attempt: resolve an endpoint, acquire the room's one-at-a-time
/// outbound budget permit, dial and handshake (bounded by
/// [`RECOVERY_TOTAL_DEADLINE`]), then hand the established session to
/// [`spawn_scoped_sync`]. Returns `None` -- never an error the caller must
/// inspect further -- for every failure mode alike (no endpoint known yet,
/// busy, dial failure, handshake failure): every one of them is equally
/// "try again later", per the module doc's own reasoning.
async fn run_outbound_attempt(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> Option<ScopedSyncHandle> {
    let endpoint_ids = match app
        .scoped_rooms()
        .peer_active_endpoint_ids(room_id, peer_account_id)
    {
        Ok(endpoint_ids) => endpoint_ids,
        Err(error) => {
            tracing::warn!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                ?error,
                "scoped session runtime: reading a peer's endpoints failed"
            );
            return None;
        }
    };
    let Some(endpoint_id) = endpoint_ids.into_iter().next() else {
        tracing::debug!(
            account = ?local_account_id,
            room = ?room_id,
            peer = ?peer_account_id,
            "scoped session runtime: no endpoint known for the peer yet"
        );
        return None;
    };
    let remote = match endpoint_addr_from_device_route(endpoint_id, None) {
        Ok(remote) => remote,
        Err(error) => {
            tracing::warn!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                ?error,
                "scoped session runtime: a peer's endpoint route is unusable"
            );
            return None;
        }
    };

    let budget = app.scoped_room_runtime.recovery_budget(room_id);
    let permit = match budget.try_acquire_outbound() {
        Ok(permit) => permit,
        Err(_busy) => {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                "scoped session runtime: the room's outbound recovery budget is busy"
            );
            return None;
        }
    };
    let outcome = tokio::time::timeout(
        RECOVERY_TOTAL_DEADLINE,
        dial_and_handshake(&app, &dialer, &device, room_id, peer_account_id, remote),
    )
    .await;
    drop(permit);

    match outcome {
        Ok(Some((link, session))) => Some(spawn_scoped_sync(app, link, session)),
        Ok(None) => {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                "scoped session runtime: dial or handshake did not establish a session"
            );
            None
        }
        Err(_elapsed) => {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                "scoped session runtime: dial and handshake exceeded the recovery deadline"
            );
            None
        }
    }
}

async fn dial_and_handshake(
    app: &Arc<HubApp>,
    dialer: &Arc<dyn ScopedDialer>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    peer_account_id: AccountId,
    remote: IrohEndpointAddr,
) -> Option<(Arc<dyn ScopedLink>, EstablishedScopedSession)> {
    let link = dialer.dial(remote, ALPN_ROOM_SCOPED_SESSION).await.ok()?;
    let now_ms = current_time_ms()?;
    let session = scoped_session_initiate(app, Arc::clone(&link), room_id, device, now_ms)
        .await
        .ok()?;
    // Defensive: only ever trust a handshake that authenticated the exact
    // account this attempt targeted. `scoped_session_initiate` already
    // verifies the peer's proof against their own accepted authority; this
    // just refuses to file the result under the wrong key if it somehow
    // didn't.
    if session.peer_account_id != peer_account_id {
        return None;
    }
    Some((link, session))
}

async fn run_inbound_accept(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    link: Arc<dyn ScopedLink>,
) -> Option<InboundEstablished> {
    let Some(now_ms) = current_time_ms() else {
        return None;
    };
    let session = match scoped_session_accept(&app, Arc::clone(&link), &device, now_ms).await {
        Ok(session) => session,
        Err(error) => {
            tracing::debug!(
                account = ?local_account_id,
                ?error,
                "scoped session runtime: an inbound handshake was refused"
            );
            return None;
        }
    };
    let room_id = session.room_id;
    let peer_account_id = session.peer_account_id;
    let handle =
        match establish_and_join_scoped_session(app, link, session, &device, None, now_ms).await {
            Ok(handle) => handle,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    peer = ?peer_account_id,
                    ?error,
                    "scoped session runtime: establishing an accepted session failed"
                );
                return None;
            }
        };
    Some(InboundEstablished {
        room_id,
        peer_account_id,
        handle,
    })
}

/// Spawns the dedicated task that continuously drives `listener.accept()`
/// and forwards each accepted link through a channel, exactly
/// `super::sync::spawn_frame_reader`'s own reasoning for why this must be a
/// separate task rather than a bare future re-created on every `select!`
/// pass: `select!` needs a fresh, freely-droppable future each iteration,
/// and a plain `listener.accept()` call recreated every loop would either
/// lose an in-progress accept on a losing `select!` branch or (once the
/// listener is exhausted) spin hot re-polling an always-ready `None`. The
/// task also races the same `cancel` token this runtime's own main loop
/// does, so a listener with no pending inbound link still stops promptly on
/// shutdown instead of lingering until its next accept happens to resolve.
fn spawn_accept_loop(
    listener: Arc<dyn ScopedListener>,
    cancel: CancellationToken,
) -> (mpsc::Receiver<Arc<dyn ScopedLink>>, JoinHandle<()>) {
    let (tx, rx) = mpsc::channel(INBOUND_LINK_CHANNEL_CAPACITY);
    let task = tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            let Ok(link) = accepted else {
                return;
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                sent = tx.send(link) => {
                    if sent.is_err() {
                        return;
                    }
                }
            }
        }
    });
    (rx, task)
}

fn current_time_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .filter(|now_ms| *now_ms != 0)
}
