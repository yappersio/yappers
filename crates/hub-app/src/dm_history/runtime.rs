//! Own-device history catch-up, coalesced without losing an in-flight mutation.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use hub_core::ids::DeviceId;
use hub_crypto::DeviceKeyBundle;
use hub_net::{IrohEndpoint, IrohEndpointAddr, endpoint_addr_from_device_route};
use hub_store::{DeviceRouteSelector, LocalIdentity};
use tokio::{
    sync::{broadcast, watch},
    task::{AbortHandle, JoinHandle, JoinSet},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{HubApp, StateInvalidationScope, backoff::capped_doubling};

use super::{DmHistoryError, DmHistorySessionConfig, DmHistorySyncReport, sync_dm_history_peer};

const MAX_ACTIVE: usize = 4;
const NUDGE_DELAY: Duration = Duration::from_millis(250);
/// New history for a peer whose last attempt failed retries it this long after that attempt
/// began, instead of waiting out the whole backoff: history written while a sibling is
/// unreachable dials it at most this often (P-SIBLING-SYNC).
const FAILED_NUDGE_SPACING: Duration = Duration::from_secs(5);
type PeerKey = (DeviceId, u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmHistoryPeerStatus {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub cursor: u64,
    pub head: u64,
    pub syncing: bool,
    /// A fixed diagnostic code, never a packet or decrypted message.
    pub error: Option<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmHistoryRuntimeSnapshot {
    pub peers: Vec<DmHistoryPeerStatus>,
    pub route_error: Option<&'static str>,
}

struct PeerState {
    destination: IrohEndpointAddr,
    revision: u64,
    pending: bool,
    due: Instant,
    failures: u8,
    ready_during_attempt: bool,
    /// When the last attempt began.
    last_attempt: Option<Instant>,
    /// The last failure was a confirmed refusal (D7): waited out whatever new history comes.
    blocked: bool,
    /// New history arrived while an attempt that may fail ran.
    nudged_during_attempt: bool,
    status: DmHistoryPeerStatus,
}

impl PeerState {
    fn new(key: PeerKey, destination: IrohEndpointAddr) -> Self {
        Self {
            destination,
            revision: 0,
            pending: true,
            due: Instant::now(),
            failures: 0,
            ready_during_attempt: false,
            last_attempt: None,
            blocked: false,
            nudged_during_attempt: false,
            status: DmHistoryPeerStatus {
                device_id: key.0,
                device_generation: key.1,
                cursor: 0,
                head: 0,
                syncing: false,
                error: None,
            },
        }
    }

    fn nudge(&mut self) {
        if self.failures == 0 {
            if !self.pending {
                self.pending = true;
                self.due = Instant::now() + NUDGE_DELAY;
            }
            return;
        }
        // New history is never left waiting for the whole backoff of an earlier failure.
        self.pending = true;
        if self.status.syncing {
            self.nudged_during_attempt = true;
        } else {
            self.bring_retry_forward();
        }
    }

    /// Moves a failed peer's retry up to [`FAILED_NUDGE_SPACING`] after its last attempt
    /// began, and at least [`NUDGE_DELAY`] from now, unless a confirmed refusal blocks it.
    fn bring_retry_forward(&mut self) {
        if self.blocked {
            return;
        }
        let now = Instant::now();
        let at = (now + NUDGE_DELAY).max(
            self.last_attempt
                .map_or(now, |started| started + FAILED_NUDGE_SPACING),
        );
        if at < self.due {
            self.due = at;
        }
    }

    fn fail(&mut self, code: &'static str) {
        self.fail_at(code, None);
    }

    /// Fails the attempt; `blocked` is how long a confirmed refusal of DM history by this
    /// device blocks dials of it (D7), waited out instead of the backoff. A later account
    /// exchange still asks again: a blocked dial is answered from memory at no cost.
    fn fail_at(&mut self, code: &'static str, blocked: Option<Duration>) {
        if self.ready_during_attempt {
            // A newer successful account exchange supersedes this older attempt's failure.
            self.ready_during_attempt = false;
            self.status.syncing = false;
            return;
        }
        self.failures = self.failures.saturating_add(1);
        self.pending = true;
        let nudged = std::mem::take(&mut self.nudged_during_attempt);
        if let Some(blocked) = blocked {
            self.blocked = true;
            self.due = Instant::now() + blocked;
            self.status.syncing = false;
            self.status.error = Some(code);
            return;
        }
        self.blocked = false;
        let base = retry_delay(self.failures);
        let sample = u32::from_le_bytes(
            self.status.device_id.as_bytes()[..4]
                .try_into()
                .expect("device id width"),
        );
        let jitter_ms = u64::from(sample.wrapping_add(u32::from(self.failures)))
            % (u64::try_from(base.as_millis()).unwrap_or(300_000) / 4 + 1);
        let delay = (base + Duration::from_millis(jitter_ms)).min(Duration::from_secs(300));
        self.due = Instant::now() + delay;
        self.status.syncing = false;
        self.status.error = Some(code);
        if nudged {
            self.bring_retry_forward();
        }
    }

    fn peer_ready(&mut self) {
        self.ready_during_attempt |= self.status.syncing;
        self.blocked = false;
        self.failures = 0;
        self.status.error = None;
        self.pending = true;
        self.due = Instant::now() + NUDGE_DELAY;
    }

    fn begin_attempt(&mut self) {
        self.ready_during_attempt = false;
        self.nudged_during_attempt = false;
        self.last_attempt = Some(Instant::now());
        self.pending = false;
        self.status.syncing = true;
    }

    fn complete(&mut self, report: DmHistorySyncReport) {
        let progressed = report.cursor > self.status.cursor || report.head != self.status.head;
        if report.converged || progressed {
            self.failures = 0;
            self.blocked = false;
            self.nudged_during_attempt = false;
        }
        self.status.cursor = report.cursor;
        self.status.head = report.head;
        self.status.syncing = false;
        self.status.error = None;
        // Never clear a nudge that landed after this attempt took its snapshot.
        if !report.converged {
            if progressed {
                self.nudge();
            } else {
                self.fail("history_metadata_pending");
            }
        }
    }

    fn budget_progress(&mut self, report: DmHistorySyncReport) {
        // The session emits this variant only for a durable incoming cursor or a peer's
        // acknowledged outgoing cursor advance. Queuing a page alone is never progress.
        self.failures = 0;
        self.blocked = false;
        self.nudged_during_attempt = false;
        self.status.cursor = report.cursor;
        self.status.head = report.head;
        self.status.syncing = false;
        self.status.error = None;
        self.pending = true;
        self.due = Instant::now() + NUDGE_DELAY;
    }
}

/// How long a confirmed refusal of DM history blocks dials of the device (D7).
fn refusal_block(error: &DmHistoryError) -> Option<Duration> {
    match error {
        DmHistoryError::Connect(error) => error.peer_lacks_protocol()?.retry_after(),
        _ => None,
    }
}

fn retry_delay(failures: u8) -> Duration {
    capped_doubling(
        u32::from(failures),
        Duration::from_secs(1),
        8,
        Duration::from_secs(300),
    )
}

fn failure_code(error: &DmHistoryError) -> &'static str {
    match error {
        DmHistoryError::Connect(error) if error.peer_lacks_protocol().is_some() => {
            "peer_needs_update"
        }
        DmHistoryError::Connect(_) => "peer_unavailable",
        DmHistoryError::Busy => "peer_busy",
        DmHistoryError::Cancelled => "session_cancelled",
        DmHistoryError::Identity | DmHistoryError::Authority(_) => "authority_changed",
        DmHistoryError::Timeout => "history_timeout",
        DmHistoryError::Budget => "history_session_budget",
        DmHistoryError::Store(_) => "history_store_error",
        DmHistoryError::ReactionArchiveUnavailable => "reaction_archive_unavailable",
        DmHistoryError::InvalidConfig => "history_config_error",
        _ => "history_session_failed",
    }
}

fn ready_peers(states: &BTreeMap<PeerKey, PeerState>, active: &BTreeSet<PeerKey>) -> Vec<PeerKey> {
    let mut ready: Vec<_> = states
        .iter()
        .filter(|(key, state)| {
            state.pending && !active.contains(key) && state.due <= Instant::now()
        })
        .map(|(key, state)| (state.due, *key))
        .collect();
    ready.sort_unstable();
    ready
        .into_iter()
        .take(MAX_ACTIVE.saturating_sub(active.len()))
        .map(|(_, key)| key)
        .collect()
}

fn next_deadline(
    states: &BTreeMap<PeerKey, PeerState>,
    active: &BTreeSet<PeerKey>,
) -> Option<Instant> {
    if active.len() >= MAX_ACTIVE {
        return None;
    }
    states
        .iter()
        .filter(|(key, state)| state.pending && !active.contains(key))
        .map(|(_, state)| state.due)
        .min()
}

fn current_routes(
    app: &HubApp,
    identity: LocalIdentity,
) -> Result<BTreeMap<PeerKey, IrohEndpointAddr>, ()> {
    if app.store().local_identity().map_err(|_| ())? != Some(identity) {
        return Err(());
    }
    let current = app
        .current_manifest_authority(identity.account_id())
        .map_err(|_| ())?;
    let manifest = current.manifest();
    if !manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == identity.device_id()
                && entry.device_generation == identity.device_generation()
                && entry.iroh_endpoint_id == identity.iroh_endpoint_id()
        })
    {
        return Err(());
    }
    let authority = current.governance().authority_snapshot().map_err(|_| ())?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ())?
        .as_millis();
    let now_ms = u64::try_from(now_ms).map_err(|_| ())?;
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .filter(|entry| {
            entry.device_id != identity.device_id()
                || entry.device_generation != identity.device_generation()
        })
        // #34: an inactive sibling is not dialed until it is seen again, which republishes the
        // account projection and so brings its route back.
        .filter(|entry| {
            !app.own_device_inactive(
                identity.account_id(),
                (entry.device_id, entry.device_generation),
                now_ms,
            )
        })
        .map(|entry| {
            // Own-account signed route rows are checked against the exact current authority.
            let route = app
                .store()
                .device_routes()
                .selected_for_dial(
                    &authority,
                    DeviceRouteSelector {
                        account_id: identity.account_id(),
                        device_id: entry.device_id,
                        device_generation: entry.device_generation,
                    },
                    now_ms,
                )
                .ok()
                .map(|selected| selected.route().clone());
            endpoint_addr_from_device_route(entry.iroh_endpoint_id, route.as_ref())
                .map(|address| ((entry.device_id, entry.device_generation), address))
                .map_err(|_| ())
        })
        .collect()
}

fn reconcile(
    states: &mut BTreeMap<PeerKey, PeerState>,
    routes: BTreeMap<PeerKey, IrohEndpointAddr>,
    handles: &BTreeMap<PeerKey, AbortHandle>,
) {
    let removed: Vec<_> = states
        .keys()
        .filter(|key| !routes.contains_key(key))
        .copied()
        .collect();
    for key in removed {
        states.remove(&key);
        if let Some(handle) = handles.get(&key) {
            handle.abort();
        }
    }
    for (key, destination) in routes {
        match states.get_mut(&key) {
            Some(state) if state.destination != destination => {
                state.destination = destination;
                state.revision = state.revision.wrapping_add(1);
                state.pending = true;
                state.due = Instant::now();
                state.failures = 0;
                state.blocked = false;
                state.status.error = None;
                if let Some(handle) = handles.get(&key) {
                    handle.abort();
                }
            }
            Some(_) => {}
            None => {
                states.insert(key, PeerState::new(key, destination));
            }
        }
    }
}

fn publish(
    states: &BTreeMap<PeerKey, PeerState>,
    route_error: Option<&'static str>,
    snapshots: &watch::Sender<DmHistoryRuntimeSnapshot>,
) {
    let snapshot = DmHistoryRuntimeSnapshot {
        peers: states.values().map(|state| state.status.clone()).collect(),
        route_error,
    };
    if *snapshots.borrow() != snapshot {
        snapshots.send_replace(snapshot);
    }
}

pub struct DmHistoryRuntime {
    cancel: CancellationToken,
    join: JoinHandle<()>,
    parked: JoinHandle<()>,
    /// P-SIBLING-MAILBOX-CARRIER: carries this device's own DM changes to the siblings live sync
    /// did not reach, through the account's mailbox.
    carrier: JoinHandle<()>,
    snapshots: watch::Receiver<DmHistoryRuntimeSnapshot>,
}

impl DmHistoryRuntime {
    pub fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        config: DmHistorySessionConfig,
    ) -> Self {
        let cancel = CancellationToken::new();
        let cancellation = cancel.clone();
        let (snapshots, receiver) = watch::channel(DmHistoryRuntimeSnapshot::default());
        let parked = tokio::spawn(super::parked::run_owned(
            Arc::clone(&app),
            identity,
            Arc::clone(&device),
            cancel.clone(),
        ));
        let carrier = super::carrier::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
            cancel.clone(),
        );
        let join = tokio::spawn(run(
            app,
            endpoint,
            identity,
            device,
            config,
            cancellation,
            snapshots,
        ));
        Self {
            cancel,
            join,
            parked,
            carrier,
            snapshots: receiver,
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<DmHistoryRuntimeSnapshot> {
        self.snapshots.clone()
    }
    pub fn snapshot(&self) -> DmHistoryRuntimeSnapshot {
        self.snapshots.borrow().clone()
    }
    /// Stops the runtime; the carrier first spends at most its shutdown flush
    /// (`carrier::SHUTDOWN_FLUSH`) submitting what it still owes the siblings.
    pub async fn shutdown(self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        let history = self.join.await;
        let parked = self.parked.await;
        let carrier = self.carrier.await;
        history?;
        parked?;
        carrier
    }
}

async fn deadline(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn run(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    config: DmHistorySessionConfig,
    cancel: CancellationToken,
    snapshots: watch::Sender<DmHistoryRuntimeSnapshot>,
) {
    let mut events = app.subscribe_state_invalidations();
    let mut states = BTreeMap::<PeerKey, PeerState>::new();
    let mut active = BTreeSet::new();
    let mut handles = BTreeMap::new();
    let mut owners = BTreeMap::new();
    let mut tasks = JoinSet::new();
    let mut route_error = None;
    let mut route_retry = None;
    let mut observed_head = app.store().message_archive().history_log().ok();
    match current_routes(&app, identity) {
        Ok(routes) => reconcile(&mut states, routes, &handles),
        Err(()) => {
            route_error = Some("local_authority_unavailable");
            route_retry = Some(Instant::now() + Duration::from_secs(1));
        }
    }
    loop {
        for key in ready_peers(&states, &active) {
            let state = states.get_mut(&key).expect("selected history route exists");
            state.begin_attempt();
            let revision = state.revision;
            let destination = state.destination.clone();
            let app = Arc::clone(&app);
            let endpoint = endpoint.clone();
            let device = Arc::clone(&device);
            let handle = tasks.spawn(async move {
                let result = sync_dm_history_peer(
                    &app,
                    &endpoint,
                    identity,
                    device,
                    key.0,
                    key.1,
                    destination,
                    config,
                )
                .await;
                (key, revision, result)
            });
            owners.insert(handle.id(), (key, revision));
            handles.insert(key, handle);
            active.insert(key);
        }
        publish(&states, route_error, &snapshots);
        let next = next_deadline(&states, &active)
            .into_iter()
            .chain(route_retry)
            .min();
        tokio::select! {
            () = cancel.cancelled() => break,
            _ = deadline(next) => {
                if route_retry.is_some_and(|at| at <= Instant::now()) {
                    match current_routes(&app, identity) {
                        Ok(routes) => {
                            reconcile(&mut states, routes, &handles);
                            route_retry = None; route_error = None;
                        }
                        Err(()) => { route_retry = Some(Instant::now() + Duration::from_secs(30)); }
                    }
                }
            }
            event = events.recv() => {
                let mut nudge = false;
                let mut ready = Vec::new();
                let recheck = match event {
                    Ok(event) if event.account_id == identity.account_id() => {
                        let scopes = event.scopes.as_slice();
                        ready.extend(scopes.iter().filter_map(|scope| match scope {
                            StateInvalidationScope::DmHistoryPeerReady { device_id, device_generation } => {
                                Some((*device_id, *device_generation))
                            }
                            _ => None,
                        }));
                        nudge = scopes.iter().any(|scope| matches!(scope, StateInvalidationScope::DmHistory));
                        if scopes.iter().any(|scope| matches!(scope,
                            StateInvalidationScope::Conversation { .. } | StateInvalidationScope::Activity)) {
                            let head = app.store().message_archive().history_log().ok();
                            if head != observed_head { observed_head = head; nudge = true; }
                        }
                        nudge || !ready.is_empty() || scopes.iter().any(|scope| matches!(scope,
                            StateInvalidationScope::AccountProjection | StateInvalidationScope::NetworkRoutes))
                    }
                    Ok(_) => false,
                    Err(broadcast::error::RecvError::Lagged(_)) => { nudge = true; true }
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                if recheck {
                    match current_routes(&app, identity) {
                        Ok(routes) => { reconcile(&mut states, routes, &handles); route_error = None; route_retry = None; }
                        Err(()) => {
                            for handle in handles.values() { handle.abort(); }
                            states.clear(); route_error = Some("local_authority_unavailable");
                            route_retry = Some(Instant::now() + Duration::from_secs(30));
                        }
                    }
                    if nudge { for state in states.values_mut() { state.nudge(); } }
                    for key in ready {
                        if let Some(state) = states.get_mut(&key) { state.peer_ready(); }
                    }
                }
            }
            completed = tasks.join_next_with_id(), if !tasks.is_empty() => {
                match completed {
                    Some(Ok((id, (key, revision, result)))) => {
                        owners.remove(&id); handles.remove(&key); active.remove(&key);
                        if let Some(state) = states.get_mut(&key) {
                            if state.revision == revision {
                                match result {
                                    Ok(report) => state.complete(report),
                                    Err(DmHistoryError::BudgetExhausted(report)) => state.budget_progress(report),
                                    Err(error) => state.fail_at(failure_code(&error), refusal_block(&error)),
                                }
                            } else { state.status.syncing = false; }
                        }
                    }
                    Some(Err(error)) => {
                        if let Some((key, revision)) = owners.remove(&error.id()) {
                            handles.remove(&key); active.remove(&key);
                            if let Some(state) = states.get_mut(&key) {
                                if state.revision == revision { state.fail("session_task_failed"); }
                                else { state.status.syncing = false; }
                            }
                        }
                    }
                    None => {},
                }
            }
        }
    }
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(marker: u8) -> (PeerKey, PeerState) {
        let key = (DeviceId::from_bytes([marker; 32]), 1);
        let address = IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[marker; 32]).public());
        (key, PeerState::new(key, address))
    }

    #[tokio::test(start_paused = true)]
    async fn mutations_in_flight_keep_one_debounced_rerun_and_noop_completion_stops() {
        let (_, mut state) = state(11);
        state.pending = false;
        state.status.syncing = true;
        state.nudge();
        let due = state.due;
        tokio::time::advance(Duration::from_millis(100)).await;
        state.nudge();
        assert_eq!(state.due, due);
        state.complete(DmHistorySyncReport {
            converged: true,
            ..Default::default()
        });
        assert!(state.pending);
        tokio::time::advance(NUDGE_DELAY).await;
        state.pending = false;
        state.complete(DmHistorySyncReport {
            converged: true,
            ..Default::default()
        });
        assert!(!state.pending);
    }

    #[tokio::test(start_paused = true)]
    async fn only_four_routes_run_and_an_active_peer_is_never_selected_twice() {
        let states: BTreeMap<_, _> = (1..=8).map(state).collect();
        let selected = ready_peers(&states, &BTreeSet::new());
        assert_eq!(selected.len(), MAX_ACTIVE);
        let active: BTreeSet<_> = selected.into_iter().collect();
        assert!(ready_peers(&states, &active).is_empty());
        assert_eq!(next_deadline(&states, &active), None);
        let active: BTreeSet<_> = active.into_iter().take(3).collect();
        let next = ready_peers(&states, &active);
        assert_eq!(next.len(), 1);
        assert!(!active.contains(&next[0]));
    }

    #[tokio::test(start_paused = true)]
    async fn new_history_brings_a_failed_retry_forward_spaced_and_route_replacement_clears_it() {
        let (key, mut peer) = state(12);
        // A first failure retries sooner than the spacing: new history leaves it alone.
        peer.begin_attempt();
        peer.fail("unavailable");
        let due = peer.due;
        peer.nudge();
        assert_eq!(peer.due, due);
        for _ in 0..8 {
            tokio::time::advance(peer.due - Instant::now()).await;
            peer.begin_attempt();
            peer.fail("unavailable");
        }
        let started = Instant::now();
        assert!(peer.due >= started + Duration::from_secs(128));
        tokio::time::advance(Duration::from_secs(1)).await;
        for _ in 0..100 {
            peer.nudge();
        }
        assert_eq!(
            peer.due,
            started + FAILED_NUDGE_SPACING,
            "new history retries a long-failed peer once, spaced from its last attempt"
        );
        // History written during an attempt that then fails keeps the spaced retry.
        tokio::time::advance(peer.due - Instant::now()).await;
        let started = Instant::now();
        peer.begin_attempt();
        peer.nudge();
        peer.fail("unavailable");
        assert_eq!(peer.due, started + FAILED_NUDGE_SPACING);
        // A confirmed refusal is waited out whatever history comes.
        peer.begin_attempt();
        peer.fail_at("peer_needs_update", Some(Duration::from_secs(3600)));
        let blocked = peer.due;
        peer.nudge();
        assert_eq!(peer.due, blocked);
        let due = peer.due;
        let mut states = BTreeMap::from([(key, peer)]);
        assert!(ready_peers(&states, &BTreeSet::new()).is_empty());
        tokio::time::advance(due - Instant::now()).await;
        assert_eq!(ready_peers(&states, &BTreeSet::new()), vec![key]);
        let replacement = IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[13; 32]).public());
        reconcile(
            &mut states,
            BTreeMap::from([(key, replacement)]),
            &BTreeMap::new(),
        );
        assert_eq!(states[&key].failures, 0);
        assert!(states[&key].pending);
        assert!(retry_delay(u8::MAX) <= Duration::from_secs(300));
    }

    #[tokio::test(start_paused = true)]
    async fn proven_peer_ready_resets_only_its_backoff_without_overlapping_an_active_attempt() {
        let (first, mut a) = state(21);
        let (second, mut b) = state(22);
        a.fail("unavailable");
        b.fail("unavailable");
        let other_due = b.due;
        let mut states = BTreeMap::from([(first, a), (second, b)]);
        states.get_mut(&first).unwrap().peer_ready();
        assert_eq!(states[&first].failures, 0);
        assert_eq!(states[&second].due, other_due);
        tokio::time::advance(NUDGE_DELAY).await;
        assert_eq!(ready_peers(&states, &BTreeSet::new()), vec![first]);
        assert!(ready_peers(&states, &BTreeSet::from([first])).is_empty());
        assert!(states[&first].pending);
    }

    #[tokio::test(start_paused = true)]
    async fn deferred_metadata_without_cursor_progress_backs_off_instead_of_polling() {
        let (_, mut peer) = state(31);
        peer.pending = false;
        peer.complete(DmHistorySyncReport {
            cursor: 5,
            head: 10,
            converged: false,
            ..Default::default()
        });
        assert_eq!(peer.failures, 0);
        peer.pending = false;
        peer.complete(DmHistorySyncReport {
            cursor: 5,
            head: 10,
            converged: false,
            ..Default::default()
        });
        assert_eq!(peer.failures, 1);
        assert_eq!(peer.status.error, Some("history_metadata_pending"));
        assert!(peer.due >= Instant::now() + Duration::from_secs(1));
        peer.peer_ready();
        assert_eq!(peer.due, Instant::now() + NUDGE_DELAY);
    }

    #[tokio::test(start_paused = true)]
    async fn progressing_budget_batches_resume_after_debounce_without_failure_backoff() {
        let (key, mut peer) = state(41);
        peer.fail("unavailable");
        peer.pending = false;
        peer.budget_progress(DmHistorySyncReport {
            cursor: 64,
            head: 128,
            imported_entries: 64,
            converged: false,
            ..Default::default()
        });
        assert_eq!((peer.status.cursor, peer.status.head), (64, 128));
        assert_eq!(peer.failures, 0);
        assert_eq!(peer.status.error, None);
        assert!(peer.pending);
        let mut states = BTreeMap::from([(key, peer)]);
        assert!(ready_peers(&states, &BTreeSet::new()).is_empty());
        tokio::time::advance(NUDGE_DELAY).await;
        assert_eq!(ready_peers(&states, &BTreeSet::new()), vec![key]);
        assert!(ready_peers(&states, &BTreeSet::from([key])).is_empty());
        // Sending progress is attested by the next Want even when the pull cursor is unchanged.
        states
            .get_mut(&key)
            .unwrap()
            .budget_progress(DmHistorySyncReport {
                cursor: 64,
                head: 128,
                acknowledged_sent_pages: 1,
                converged: false,
                ..Default::default()
            });
        assert_eq!(states[&key].due, Instant::now() + NUDGE_DELAY);
        assert_eq!(states[&key].failures, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_budget_error_without_durable_or_acknowledged_progress_keeps_exponential_backoff() {
        let (_, mut peer) = state(42);
        peer.fail(failure_code(&DmHistoryError::Budget));
        assert_eq!(peer.failures, 1);
        assert_eq!(peer.status.error, Some("history_session_budget"));
        assert!(peer.due >= Instant::now() + Duration::from_secs(1));
        peer.fail(failure_code(&DmHistoryError::Budget));
        assert_eq!(peer.failures, 2);
        assert!(peer.due >= Instant::now() + Duration::from_secs(2));
    }

    #[tokio::test(start_paused = true)]
    async fn ready_hint_during_an_attempt_survives_its_older_failed_completion() {
        let (_, mut peer) = state(43);
        peer.begin_attempt();
        peer.peer_ready();
        let ready_deadline = peer.due;
        peer.fail("old_timeout");
        assert_eq!(peer.due, ready_deadline);
        assert_eq!(peer.failures, 0);
        assert_eq!(peer.status.error, None);
        assert!(peer.pending);
        assert!(!peer.status.syncing);
        peer.begin_attempt();
        peer.fail("fresh_timeout");
        assert_eq!(peer.failures, 1);
        assert!(peer.due >= Instant::now() + Duration::from_secs(1));
    }
}
