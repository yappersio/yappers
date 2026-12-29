use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use hub_core::ids::{AccountId, DeliveryId};
use hub_core::time::unix_now_ms_saturating;
use hub_net::{DialClass, IrohEndpoint, wait_for_endpoint_addr_change};
use tokio::{
    sync::{Semaphore, mpsc, oneshot, watch},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

use super::{
    DeliveryRetryRoute, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError,
    DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot, DeliveryRetryTrigger,
    MAX_DELIVERY_RETRY_ROUTES, RuntimeCommand, WakeInbox,
    mailbox::{MailboxResumeReport, MailboxTurn},
};

const MAX_ROUTES_PER_TRIGGER: usize = 8;
const MAX_CANDIDATES_PER_CLASS_QUANTUM: usize = 1;
/// Swarm spam run 3: how many due deliveries one flush leaves in the
/// mailbox of a peer known unreachable; a full batch is followed by the next
/// at once ([`DeliveryRetryTrigger::Continue`]).
const MAX_MAILBOX_DELIVERIES_PER_FLUSH: usize = 16;
/// Swarm spam run 3: the first wait before a peer whose devices no dial
/// reached is dialed again, and the most it grows to. One wait per peer, not
/// per delivery: meanwhile its deliveries go to its mailbox.
const PEER_DIRECT_RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(10);
const PEER_DIRECT_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(5 * 60);
const MAX_PENDING_EXPLICIT_DELIVERIES: usize = 64;
/// Report A: how many delivered fan-outs of one route may still finish (their grace, their
/// mailbox copy) while the route takes its next deliveries. A route with this many waits for
/// one to end before its next flush, so a long burst holds bounded work.
const MAX_DETACHED_TAILS_PER_ROUTE: usize = 16;
const MAX_PENDING_INDEX_ROWS_PER_TURN: usize = 128;
type RetryRouteKey = (AccountId, AccountId);

struct RecoveryScan {
    cursor: Option<hub_store::PendingRouteCursor>,
    trigger: DeliveryRetryTrigger,
    rerun: bool,
}

/// Sender membership and scan continuation change with route commands, never a periodic route clone.
#[derive(Default)]
struct PendingRouteSelector {
    locals: BTreeMap<AccountId, usize>,
    due_after: Option<AccountId>,
    due_cursors: BTreeMap<AccountId, hub_store::PendingRouteCursor>,
    recovery: BTreeMap<AccountId, RecoveryScan>,
    #[cfg(test)]
    examined_rows: usize,
}

impl PendingRouteSelector {
    fn add(&mut self, key: RetryRouteKey) {
        *self.locals.entry(key.0).or_default() += 1;
    }

    fn remove(&mut self, key: RetryRouteKey) {
        if let Some(count) = self.locals.get_mut(&key.0) {
            *count -= 1;
            if *count == 0 {
                self.locals.remove(&key.0);
                self.due_cursors.remove(&key.0);
                self.recovery.remove(&key.0);
            }
        }
    }

    fn recover_local(&mut self, local: AccountId, trigger: DeliveryRetryTrigger) {
        if self.locals.contains_key(&local) {
            match self.recovery.entry(local) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(RecoveryScan {
                        cursor: None,
                        trigger,
                        rerun: false,
                    });
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    let scan = entry.get_mut();
                    scan.rerun = true;
                    scan.trigger = trigger;
                }
            }
        }
    }

    fn recover_all(&mut self, trigger: DeliveryRetryTrigger) {
        let mut after = None;
        loop {
            use std::ops::Bound::{Excluded, Unbounded};
            let next = match after {
                Some(local) => self.locals.range((Excluded(local), Unbounded)).next(),
                None => self.locals.first_key_value(),
            }
            .map(|(local, _)| *local);
            let Some(local) = next else {
                break;
            };
            self.recover_local(local, trigger);
            after = Some(local);
        }
    }

    fn due(
        &mut self,
        app: &HubApp,
        now_ms: u64,
    ) -> Result<Vec<RetryRouteKey>, hub_store::OutboxStoreError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = crate::scoped_room::metrics::Timer::start(
            crate::scoped_room::metrics::Phase::DeliveryRetry,
        );
        use std::ops::Bound::{Excluded, Unbounded};
        let local = self
            .due_after
            .and_then(|after| {
                self.locals
                    .range((Excluded(after), Unbounded))
                    .next()
                    .map(|(local, _)| *local)
            })
            .or_else(|| self.locals.keys().next().copied());
        let Some(local) = local else {
            return Ok(Vec::new());
        };
        self.due_after = Some(local);
        let page = app.store().outbox().due_route_peers(
            local,
            now_ms,
            MAX_ROUTES_PER_TRIGGER,
            MAX_PENDING_INDEX_ROWS_PER_TURN,
            self.due_cursors.get(&local).copied(),
        )?;
        #[cfg(test)]
        {
            self.examined_rows += page.examined_rows;
        }
        match page.next_cursor {
            Some(cursor) => {
                self.due_cursors.insert(local, cursor);
            }
            None => {
                self.due_cursors.remove(&local);
            }
        }
        Ok(page.peers.into_iter().map(|peer| (local, peer)).collect())
    }

    fn recovery_page(
        &mut self,
        app: &HubApp,
    ) -> Result<(Vec<RetryRouteKey>, DeliveryRetryTrigger), hub_store::OutboxStoreError> {
        let (&local, scan) = self
            .recovery
            .first_key_value()
            .expect("recovery branch is guarded");
        let (cursor, trigger) = (scan.cursor, scan.trigger);
        let page = match app.store().outbox().pending_route_peers(
            local,
            MAX_ROUTES_PER_TRIGGER,
            MAX_PENDING_INDEX_ROWS_PER_TURN,
            cursor,
        ) {
            Ok(page) => page,
            Err(error) => {
                self.recovery.remove(&local);
                return Err(error);
            }
        };
        #[cfg(test)]
        {
            self.examined_rows += page.examined_rows;
        }
        match page.next_cursor {
            Some(cursor) => {
                self.recovery
                    .get_mut(&local)
                    .expect("selected scan exists")
                    .cursor = Some(cursor);
            }
            None => {
                let scan = self.recovery.get_mut(&local).expect("selected scan exists");
                if scan.rerun {
                    scan.cursor = None;
                    scan.rerun = false;
                } else {
                    self.recovery.remove(&local);
                }
            }
        }
        Ok((
            page.peers.into_iter().map(|peer| (local, peer)).collect(),
            trigger,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    request_owner: super::mailbox::MailboxRetryOwner,
    initial_routes: Vec<DeliveryRetryRoute>,
    config: DeliveryRetryRuntimeConfig,
    wakes: Arc<WakeInbox>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    startup_reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
) -> Result<JoinHandle<()>, DeliveryRetryRuntimeError> {
    let routes = initial_route_map(initial_routes)?;
    Ok(tokio::spawn(run_runtime(
        app,
        endpoint,
        RuntimeInputs {
            request_owner,
            routes,
            config,
            wakes,
            command_rx,
            snapshots,
            startup_reply,
        },
    )))
}
fn initial_route_map(
    routes: Vec<DeliveryRetryRoute>,
) -> Result<BTreeMap<(AccountId, AccountId), DeliveryRetryRoute>, DeliveryRetryRuntimeError> {
    Ok(crate::runtime_actor::index_routes(
        routes,
        MAX_DELIVERY_RETRY_ROUTES,
        DeliveryRetryRoute::key,
    )?)
}

/// The longest an idle runtime waits between two due sweeps.
const IDLE_SWEEP_CAP: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// When the next due sweep runs (code review P1 #9): at the earliest retry time a flush
/// left pending, else after an idle wait that starts at the configured interval and doubles
/// with each sweep that found nothing, up to [`IDLE_SWEEP_CAP`]. Work found starts it over.
/// New work and reachable peers come by wakes, never by this sweep.
struct SweepClock {
    base: std::time::Duration,
    idle: std::time::Duration,
    at: tokio::time::Instant,
}

impl SweepClock {
    fn new(base: std::time::Duration) -> Self {
        Self {
            base,
            idle: base,
            at: tokio::time::Instant::now() + base,
        }
    }

    fn swept(&mut self, found_work: bool) {
        self.idle = if found_work {
            self.base
        } else {
            self.idle
                .saturating_mul(2)
                .min(IDLE_SWEEP_CAP.max(self.base))
        };
        self.at = tokio::time::Instant::now() + self.idle;
    }

    fn flushed(&mut self, report: &DeliveryRetryRuntimeReport) {
        let now = tokio::time::Instant::now();
        if report.attempted > 0 || report.deferred > 0 || report.more_due {
            self.idle = self.base;
            self.at = self.at.min(now + self.base);
        }
        if let Some(retry_at_ms) = report.next_retry_at_ms {
            self.retry_at(retry_at_ms);
        }
    }

    /// Wakes no later than a pending delivery's retry time, never sooner than the interval.
    fn retry_at(&mut self, retry_at_ms: u64) {
        let wait = retry_at_ms.saturating_sub(unix_now_ms_saturating());
        self.at = self.at.min(
            tokio::time::Instant::now() + std::time::Duration::from_millis(wait).max(self.base),
        );
    }

    /// A persisted mailbox deadline is independent of the ordinary idle interval; never
    /// postpone due startup work. The short floor keeps a past deadline from spinning.
    fn mailbox_deadline(&mut self, delay: Option<std::time::Duration>) {
        if let Some(delay) = delay {
            self.at = self.at.min(
                tokio::time::Instant::now() + delay.max(std::time::Duration::from_millis(250)),
            );
        }
    }
}

/// Swarm spam run 3: a peer no dial reached lately, and when it is dialed
/// again ([`PEER_DIRECT_RETRY_FIRST`]). Until then its flushes only fill its
/// mailbox ([`crate::DeliveryRetryBatch::with_skip_direct`]). Seeing the peer
/// reachable -- a wake from its own contact, a delivered packet, a changed
/// route or local address -- ends it.
#[derive(Clone, Copy, Debug)]
struct PeerDirectBackoff {
    failures: u32,
    retry_at: tokio::time::Instant,
}

type PeerDirectBackoffs = BTreeMap<RetryRouteKey, PeerDirectBackoff>;

fn skips_direct(peer_backoff: &PeerDirectBackoffs, key: &RetryRouteKey) -> bool {
    peer_backoff
        .get(key)
        .is_some_and(|backoff| tokio::time::Instant::now() < backoff.retry_at)
}

/// Whether a finished flush is the failed delivery that has the peer's restore locator looked
/// up (`crate::account_restore::friends`): the route failed, or its devices did not answer
/// directly. Real-network rank 35: a restored friend's old device never answers again, while
/// the mailbox copy keeps the delivery from failing, so an unanswered direct send is the one
/// sign a friend that never restarts gets. The lookups keep their own per-friend pacing.
fn asks_friend_recovery(report: &DeliveryRetryRuntimeReport) -> bool {
    report.failed_routes > 0 || report.direct_unreachable > 0
}

/// Takes what one finished flush of `key` showed of the peer's reachability
/// into `peer_backoff`, and says which flush follows at once, if any. A
/// delivered packet shows the peer reachable: the next flush takes its
/// pending deliveries whatever their own backoff, so those its mailbox holds
/// settle through the peer's receipts. While more deliveries are due than
/// the flush took, a peer that turned out unreachable, or a mailbox batch
/// that met no refusal, is followed by the next mailbox batch, and a direct
/// flush that reached the peer without a receipt is followed by the next due
/// delivery: the one it deferred is no longer due, so a packet the peer turns
/// down cannot hold the ones queued behind it until it is due again. Anything
/// else asks for nothing.
fn observe_peer_flush(
    peer_backoff: &mut PeerDirectBackoffs,
    key: RetryRouteKey,
    skip_direct: bool,
    report: &DeliveryRetryRuntimeReport,
) -> Option<DeliveryRetryTrigger> {
    if report.delivered > 0 {
        peer_backoff.remove(&key);
        return Some(DeliveryRetryTrigger::RecoveryCoalesced);
    }
    if report.direct_unreachable > 0 {
        let failures = peer_backoff
            .get(&key)
            .map_or(1, |backoff| backoff.failures.saturating_add(1));
        let delay = crate::backoff::jittered(
            PEER_DIRECT_RETRY_FIRST,
            PEER_DIRECT_RETRY_CAP,
            failures
                .saturating_sub(
                    crate::delivery_retry::unreachable_devices::DIRECT_RETRY_FLAT_ATTEMPTS - 1,
                )
                .max(1),
        );
        peer_backoff.insert(
            key,
            PeerDirectBackoff {
                failures,
                retry_at: tokio::time::Instant::now() + delay,
            },
        );
        return report.more_due.then_some(DeliveryRetryTrigger::Continue);
    }
    if skip_direct {
        return (report.more_due && report.mailbox_failed == 0 && report.failed_routes == 0)
            .then_some(DeliveryRetryTrigger::Continue);
    }
    (report.more_due && report.deferred > 0 && report.failed_routes == 0)
        .then_some(DeliveryRetryTrigger::Continue)
}

#[derive(Default)]
struct PeerOwnerQueue {
    queue: VecDeque<RetryRouteKey>,
    pending: BTreeMap<RetryRouteKey, DeliveryRetryTrigger>,
    active: BTreeSet<RetryRouteKey>,
}

impl PeerOwnerQueue {
    fn queue(
        &mut self,
        keys: impl IntoIterator<Item = RetryRouteKey>,
        trigger: DeliveryRetryTrigger,
    ) {
        for key in keys {
            if self.pending.len() >= MAX_DELIVERY_RETRY_ROUTES && !self.pending.contains_key(&key) {
                break;
            }
            match self.pending.entry(key) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(trigger);
                    self.queue.push_back(key);
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    if entry.get().resets_backoff() || !trigger.resets_backoff() {
                        continue;
                    }
                    entry.insert(trigger);
                }
            }
        }
    }

    fn remove(&mut self, key: &RetryRouteKey) {
        self.pending.remove(key);
        self.queue.retain(|queued| queued != key);
    }

    fn complete(&mut self, key: RetryRouteKey) {
        self.active.remove(&key);
    }

    fn take_available<T>(
        &mut self,
        max_active: usize,
        mut resolve: impl FnMut(&RetryRouteKey) -> Option<T>,
    ) -> Vec<(RetryRouteKey, DeliveryRetryTrigger, T)> {
        let available = max_active.saturating_sub(self.active.len());
        let mut selected = Vec::with_capacity(available);
        let mut remaining_scans = self.queue.len();
        while selected.len() < available && remaining_scans > 0 {
            remaining_scans -= 1;
            let Some(key) = self.queue.pop_front() else {
                break;
            };
            if self.active.contains(&key) {
                self.queue.push_back(key);
                continue;
            }
            let Some(trigger) = self.pending.remove(&key) else {
                continue;
            };
            if let Some(value) = resolve(&key) {
                self.active.insert(key);
                selected.push((key, trigger, value));
            }
        }
        selected
    }
}

/// Report A: what lets a route's delivered fan-outs finish after its flush handed the route
/// on: their bound ([`MAX_DETACHED_TAILS_PER_ROUTE`]), and their cancellation when the route
/// goes. They run in the runtime's flush tasks, so its shutdown ends them too.
#[derive(Clone)]
struct RouteTails {
    slots: Arc<Semaphore>,
    cancel: CancellationToken,
}

impl RouteTails {
    fn new() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(MAX_DETACHED_TAILS_PER_ROUTE)),
            cancel: CancellationToken::new(),
        }
    }
}

type RouteTailBook = BTreeMap<RetryRouteKey, RouteTails>;

fn replace_active_route(
    key: RetryRouteKey,
    cancellations: &mut BTreeMap<RetryRouteKey, oneshot::Sender<()>>,
    owners: &mut PeerOwnerQueue,
) {
    if let Some(cancel) = cancellations.remove(&key) {
        // The old owner keeps its slot until its future drops. Its replacement
        // then resolves the new route, rather than parking new work behind a
        // stale manifest/card snapshot.
        owners.queue([key], DeliveryRetryTrigger::NewWork);
        let _ = cancel.send(());
    }
}

struct ActiveBatch {
    remaining: BTreeSet<RetryRouteKey>,
    report: DeliveryRetryRuntimeReport,
    reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
}

struct PeerFlushCompletion {
    key: RetryRouteKey,
    trigger: DeliveryRetryTrigger,
    skip_direct: bool,
    explicit_delivery: Option<DeliveryId>,
    cancelled: bool,
    report: DeliveryRetryRuntimeReport,
}

struct ExplicitRetryRequest {
    now_ms: u64,
    waiters: Vec<oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>>,
}

struct RuntimeInputs {
    request_owner: super::mailbox::MailboxRetryOwner,
    routes: BTreeMap<(AccountId, AccountId), DeliveryRetryRoute>,
    config: DeliveryRetryRuntimeConfig,
    wakes: Arc<WakeInbox>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    startup_reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
}

/// Which mailbox turn the scheduler still owes: a normal cycle before cleanup pages.
#[derive(Default)]
struct MailboxSchedule {
    request_pending: bool,
    maintenance_pending: bool,
}

impl MailboxSchedule {
    fn request(&mut self) {
        self.request_pending = true;
    }

    fn pending(&self) -> bool {
        self.request_pending || self.maintenance_pending
    }

    fn next(&mut self) -> Option<MailboxTurn> {
        if self.request_pending {
            self.request_pending = false;
            Some(MailboxTurn::Cycle)
        } else if self.maintenance_pending {
            self.maintenance_pending = false;
            Some(MailboxTurn::Cleanup)
        } else {
            None
        }
    }

    fn completed(&mut self, report: &MailboxResumeReport) {
        self.request_pending |= report.more;
        if let Some(more) = report.cleanup {
            self.maintenance_pending = more;
        }
    }
}

async fn run_runtime(app: Arc<HubApp>, endpoint: IrohEndpoint, inputs: RuntimeInputs) {
    let RuntimeInputs {
        request_owner,
        mut routes,
        config,
        wakes,
        mut command_rx,
        snapshots,
        startup_reply,
    } = inputs;
    let mut selector = PendingRouteSelector::default();
    for key in routes.keys().copied() {
        selector.add(key);
    }
    let mut flushes = tokio::task::JoinSet::new();
    // A flush reports here as soon as its own deliveries are done; its task may run on with
    // the tails of its delivered fan-outs (Report A).
    let (completion_tx, mut completion_rx) = mpsc::unbounded_channel::<PeerFlushCompletion>();
    let mut route_tails = RouteTailBook::new();
    let mut owners = PeerOwnerQueue::default();
    let mut peer_backoff = PeerDirectBackoffs::new();
    let mut active_cancellations = BTreeMap::new();
    let mut remove_waiters = BTreeMap::<RetryRouteKey, Vec<oneshot::Sender<bool>>>::new();
    let startup_keys = routes.keys().copied().collect::<BTreeSet<_>>();
    let mut active_batches = if startup_keys.is_empty() {
        let _ = startup_reply.send(Ok(DeliveryRetryRuntimeReport::default()));
        Vec::new()
    } else {
        vec![ActiveBatch {
            remaining: startup_keys.clone(),
            report: DeliveryRetryRuntimeReport::default(),
            reply: startup_reply,
        }]
    };
    let mut explicit_retries = BTreeMap::<(RetryRouteKey, DeliveryId), ExplicitRetryRequest>::new();
    let mut observed_addr = endpoint.addr();
    let mut sweeps = SweepClock::new(config.interval);
    let mut undelivered = crate::undelivered::UndeliveredSweep::default();
    let mut request_cursor = Some(super::mailbox::MailboxRetryCursor::default());
    let mut request_jobs = tokio::task::JoinSet::new();
    let mut mailbox = MailboxSchedule::default();
    mailbox.request();
    // Every turn hands the free peer owners their flushes with the same state.
    macro_rules! spawn_owners {
        () => {
            spawn_owners!(unix_now_ms_saturating())
        };
        ($now_ms:expr) => {
            spawn_available_peer_owners_at(
                &mut flushes,
                &completion_tx,
                &mut route_tails,
                &mut owners,
                &app,
                &endpoint,
                &routes,
                &explicit_retries,
                &mut active_cancellations,
                &peer_backoff,
                $now_ms,
                config,
            )
        };
    }
    owners.queue(startup_keys, DeliveryRetryTrigger::Startup);
    spawn_owners!();
    loop {
        tokio::select! {
            biased;
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::Upsert { route, reply }) => {
                    mailbox.request();
                    let result = if !routes.contains_key(&route.key())
                        && routes.len() >= MAX_DELIVERY_RETRY_ROUTES
                    {
                        Err(DeliveryRetryRuntimeError::RouteCapacityExceeded)
                    } else {
                        let key = route.key();
                        let changed = routes
                            .get(&key)
                            .is_none_or(|existing| !existing.same_route_as(&route));
                        if routes.insert(key, *route).is_none() {
                            selector.add(key);
                            wakes.set_route(key, true);
                        }
                        if changed {
                            peer_backoff.remove(&key);
                            replace_active_route(key, &mut active_cancellations, &mut owners);
                        }
                        Ok(changed)
                    };
                    let _ = reply.send(result);
                }
                Some(RuntimeCommand::Remove { key, reply }) => {
                    let removed = routes.remove(&key).is_some();
                    let mut reply = Some(reply);
                    let mut deferred_reply = None;
                    if removed {
                        wakes.set_route(key, false);
                        selector.remove(key);
                        owners.remove(&key);
                        peer_backoff.remove(&key);
                        finish_batch_key(&mut active_batches, key, None);
                        fail_explicit_route(&mut explicit_retries, key);
                        if let Some(cancel) = active_cancellations.remove(&key) {
                            let _ = cancel.send(());
                        }
                        if let Some(tails) = route_tails.remove(&key) {
                            tails.cancel.cancel();
                        }
                        // A route replacement may already have sent cancellation.
                        // Removal still joins that owner before acknowledging retirement.
                        if owners.active.contains(&key) {
                            deferred_reply = reply.take();
                        }
                    }
                    if let Some(reply) = deferred_reply {
                        remove_waiters.entry(key).or_default().push(reply);
                    } else if let Some(reply) = reply {
                        let _ = reply.send(removed);
                    }
                }
                Some(RuntimeCommand::FlushAll { now_ms, reply }) => {
                    let keys = routes.keys().copied().collect::<BTreeSet<_>>();
                    if keys.is_empty() {
                        let _ = reply.send(Ok(DeliveryRetryRuntimeReport::default()));
                    } else {
                        let pending_keys = keys
                            .iter()
                            .copied()
                            .filter(|key| {
                                !owners.active.contains(key)
                                    || explicit_retries
                                        .keys()
                                        .any(|(route_key, _)| route_key == key)
                            })
                            .collect::<Vec<_>>();
                        active_batches.push(ActiveBatch {
                            remaining: keys,
                            report: DeliveryRetryRuntimeReport::default(),
                            reply,
                        });
                        owners.queue(pending_keys, DeliveryRetryTrigger::Manual);
                        spawn_owners!(now_ms);
                    }
                }
                Some(RuntimeCommand::FlushDelivery {
                    key,
                    delivery_id,
                    now_ms,
                    reply,
                }) => {
                    if !routes.contains_key(&key) {
                        let _ = reply.send(Err(DeliveryRetryRuntimeError::PeerRouteUnavailable));
                    } else {
                        let explicit_key = (key, delivery_id);
                        let waiter_count = explicit_retries
                            .values()
                            .map(|request| request.waiters.len())
                            .sum::<usize>();
                        if waiter_count >= MAX_PENDING_EXPLICIT_DELIVERIES {
                            let _ = reply.send(Err(DeliveryRetryRuntimeError::RuntimeBusy));
                        } else if let Some(request) = explicit_retries.get_mut(&explicit_key) {
                            request.now_ms = request.now_ms.max(now_ms);
                            request.waiters.push(reply);
                        } else if explicit_retries.len() >= MAX_PENDING_EXPLICIT_DELIVERIES {
                            let _ = reply.send(Err(DeliveryRetryRuntimeError::RuntimeBusy));
                        } else {
                            explicit_retries.insert(
                                explicit_key,
                                ExplicitRetryRequest {
                                    now_ms,
                                    waiters: vec![reply],
                                },
                            );
                            owners.queue([key], DeliveryRetryTrigger::Manual);
                            spawn_owners!();
                        }
                    }
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    flushes.abort_all();
                    while flushes.join_next().await.is_some() {}
                    let _ = reply.send(());
                    return;
                }
                None => return,
            },
            () = wakes.notified() => {
                mailbox.request();
                for (key, peer_seen) in wakes.take() {
                    if !routes.contains_key(&key) {
                        continue;
                    }
                    if peer_seen {
                        peer_backoff.remove(&key);
                        owners.queue([key], DeliveryRetryTrigger::RecoveryCoalesced);
                    } else {
                        if tracing::enabled!(tracing::Level::DEBUG)
                            && owners.active.contains(&key)
                        {
                            tracing::debug!("delivery retry: new work waits for its route's flush");
                        }
                        owners.queue([key], DeliveryRetryTrigger::NewWork);
                    }
                }
                spawn_owners!();
            },
            changed = wait_for_endpoint_addr_change(&endpoint, observed_addr.clone()) => {
                let Some(changed) = changed else { return; };
                observed_addr = changed;
                app.recover_mailbox_setup(request_owner.account);
                mailbox.request();
                // This device's own network changed: every peer may be
                // reachable again.
                peer_backoff.clear();
                app.unreachable_devices.clear();
                crate::dm_attachment_retries::own_network_changed(&app);
                selector.recover_all(DeliveryRetryTrigger::EndpointAddressChanged);
            },
            Some(completed) = request_jobs.join_next(), if !request_jobs.is_empty() => {
                match completed {
                    Ok((cursor, report)) => {
                        request_cursor = Some(cursor);
                        mailbox.completed(&report);
                        sweeps.mailbox_deadline(report.retry_in);
                        if let Some(error) = report.issue {
                            tracing::debug!(?error, "request continuation remains pending");
                        }
                    }
                    Err(error) => {
                        request_cursor = Some(super::mailbox::MailboxRetryCursor::default());
                        tracing::warn!(?error, "request continuation worker ended");
                    }
                }
            },
            () = tokio::time::sleep_until(sweeps.at) => {
                mailbox.request();
                let selected = match selector.due(&app, unix_now_ms_saturating()) {
                    Ok(keys) => keys.into_iter().filter(|key| routes.contains_key(key)).collect::<Vec<_>>(),
                    Err(error) => {
                        tracing::warn!(?error, "delivery retry: due route selection failed");
                        Vec::new()
                    }
                };
                sweeps.swept(!selected.is_empty() || !selector.due_cursors.is_empty());
                // An idle wait ends at the earliest future retry the outbox holds (one index
                // row); a row already due that this sweep could not take keeps the idle backoff.
                let now_ms = unix_now_ms_saturating();
                for local in selector.locals.keys() {
                    // Never-brick R4: one bounded page of the 30-day give-up per sweep.
                    undelivered.step(&app, *local, now_ms, tokio::time::Instant::now());
                    match app.store().outbox().earliest_pending_retry_at(*local) {
                        Ok(Some(retry_at_ms)) if retry_at_ms > now_ms => sweeps.retry_at(retry_at_ms),
                        Ok(_) => {}
                        Err(error) => tracing::warn!(?error, "delivery retry: earliest retry read failed"),
                    }
                }
                if selected.is_empty() {
                    publish_snapshot(
                        &snapshots,
                        DeliveryRetryTrigger::Interval,
                        DeliveryRetryRuntimeReport::default(),
                    );
                } else {
                    owners.queue(selected, DeliveryRetryTrigger::Interval);
                    spawn_owners!();
                }
            },
            Some(completed) = completion_rx.recv() => {
                if !completed.cancelled && asks_friend_recovery(&completed.report) {
                    app.signal_friend_recovery_probe(completed.key.0, completed.key.1);
                }
                active_cancellations.remove(&completed.key);
                owners.complete(completed.key);
                let follow_up = if completed.cancelled {
                    None
                } else {
                    observe_peer_flush(
                        &mut peer_backoff,
                        completed.key,
                        completed.skip_direct,
                        &completed.report,
                    )
                };
                if let Some(trigger) = follow_up
                    && completed.explicit_delivery.is_none()
                    && routes.contains_key(&completed.key)
                {
                    owners.queue([completed.key], trigger);
                }
                if completed.cancelled {
                    finish_batch_key(&mut active_batches, completed.key, None);
                } else if let Some(delivery_id) = completed.explicit_delivery {
                    finish_explicit_retry(
                        &mut explicit_retries,
                        completed.key,
                        delivery_id,
                        completed.report,
                    );
                } else {
                    finish_batch_key(
                        &mut active_batches,
                        completed.key,
                        Some(completed.report),
                    );
                }
                if !completed.cancelled {
                    sweeps.flushed(&completed.report);
                    publish_snapshot(&snapshots, completed.trigger, completed.report);
                }
                if let Some(waiters) = remove_waiters.remove(&completed.key) {
                    for waiter in waiters {
                        let _ = waiter.send(true);
                    }
                }
                spawn_owners!();
            },
            () = tokio::task::yield_now(), if mailbox.pending() && request_cursor.is_some() && request_jobs.is_empty() => {
                if let Some(cursor) = request_cursor.take()
                    && let Some(turn) = mailbox.next()
                {
                    request_jobs.spawn(cursor.resume(
                        Arc::clone(&app), endpoint.clone(), request_owner.account,
                        Arc::clone(&request_owner.device), turn,
                    ));
                }
            },
            _ = tokio::task::yield_now(), if !selector.recovery.is_empty() => {
                match selector.recovery_page(&app) {
                    Ok((keys, trigger)) => {
                        let keys = keys.into_iter().filter(|key| routes.contains_key(key)).collect::<Vec<_>>();
                        if keys.is_empty() {
                            publish_snapshot(&snapshots, trigger, DeliveryRetryRuntimeReport::default());
                        } else {
                            owners.queue(keys, trigger);
                        }
                    }
                    Err(error) => tracing::warn!(?error, "delivery retry: pending recovery selection failed"),
                }
                spawn_owners!();
            },
            // A flush task that handed its route on may still run its tails; it ends here.
            Some(_) = flushes.join_next(), if !flushes.is_empty() => {},
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_available_peer_owners_at(
    flushes: &mut tokio::task::JoinSet<()>,
    completions: &mpsc::UnboundedSender<PeerFlushCompletion>,
    route_tails: &mut RouteTailBook,
    owners: &mut PeerOwnerQueue,
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    routes: &BTreeMap<RetryRouteKey, DeliveryRetryRoute>,
    explicit_retries: &BTreeMap<(RetryRouteKey, DeliveryId), ExplicitRetryRequest>,
    active_cancellations: &mut BTreeMap<RetryRouteKey, oneshot::Sender<()>>,
    peer_backoff: &PeerDirectBackoffs,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
) {
    for (key, trigger, route) in
        owners.take_available(MAX_ROUTES_PER_TRIGGER, |key| routes.get(key).cloned())
    {
        let explicit = explicit_retries
            .iter()
            .find_map(|((route_key, delivery_id), request)| {
                (*route_key == key).then_some((*delivery_id, request.now_ms))
            });
        if explicit.is_some() {
            owners.queue([key], trigger);
        }
        // A delivery the person retries by hand is dialed whatever the peer's
        // backoff.
        let skip_direct = explicit.is_none() && skips_direct(peer_backoff, &key);
        let app = Arc::clone(app);
        let endpoint = endpoint.clone();
        let completions = completions.clone();
        let tails = route_tails
            .entry(key)
            .or_insert_with(RouteTails::new)
            .clone();
        let (cancel, cancelled) = oneshot::channel();
        let previous = active_cancellations.insert(key, cancel);
        debug_assert!(previous.is_none());
        flushes.spawn(async move {
            let (report_tx, report_rx) = oneshot::channel();
            // Boxed: moved by value into the select below, this large flush is copied onto the
            // poll stack at each step.
            let work = Box::pin(async move {
                match explicit {
                    Some((delivery_id, explicit_now_ms)) => {
                        flush_explicit_delivery(
                            app,
                            endpoint,
                            route,
                            delivery_id,
                            explicit_now_ms,
                            config,
                            tails,
                            report_tx,
                        )
                        .await;
                    }
                    None => {
                        flush_route(
                            app,
                            endpoint,
                            route,
                            now_ms,
                            config,
                            trigger.resets_backoff(),
                            trigger.dial_class(),
                            skip_direct,
                            tails,
                            report_tx,
                        )
                        .await;
                    }
                }
            });
            let (report, was_cancelled, tails) =
                run_cancellable_peer_work(work, report_rx, cancelled).await;
            let _ = completions.send(PeerFlushCompletion {
                key,
                trigger,
                skip_direct,
                explicit_delivery: explicit.map(|(delivery_id, _)| delivery_id),
                cancelled: was_cancelled,
                report,
            });
            // The route has its next flush already; this task finishes what the delivered
            // fan-outs of this one still owe.
            if let Some(tails) = tails {
                tails.await;
            }
        });
    }
}

/// Runs a peer owner's `work` until it reports or its owner cancels it. A work that reported
/// comes back unfinished when it still runs the tails of its delivered fan-outs.
async fn run_cancellable_peer_work<F>(
    mut work: F,
    mut report: oneshot::Receiver<DeliveryRetryRuntimeReport>,
    mut cancelled: oneshot::Receiver<()>,
) -> (DeliveryRetryRuntimeReport, bool, Option<F>)
where
    F: std::future::Future<Output = ()> + Unpin,
{
    tokio::select! {
        reported = &mut report => (reported.unwrap_or_default(), false, Some(work)),
        () = &mut work => (report.try_recv().unwrap_or_default(), false, None),
        _ = &mut cancelled => (DeliveryRetryRuntimeReport::default(), true, None),
    }
}

fn finish_batch_key(
    active_batches: &mut Vec<ActiveBatch>,
    key: RetryRouteKey,
    report: Option<DeliveryRetryRuntimeReport>,
) {
    for batch in active_batches.iter_mut() {
        if batch.remaining.remove(&key)
            && let Some(report) = report
        {
            merge_report(&mut batch.report, report);
        }
    }
    let mut index = 0;
    while index < active_batches.len() {
        if !active_batches[index].remaining.is_empty() {
            index += 1;
            continue;
        }
        let batch = active_batches.remove(index);
        let _ = batch.reply.send(Ok(batch.report));
    }
}

fn finish_explicit_retry(
    explicit_retries: &mut BTreeMap<(RetryRouteKey, DeliveryId), ExplicitRetryRequest>,
    key: RetryRouteKey,
    delivery_id: DeliveryId,
    report: DeliveryRetryRuntimeReport,
) {
    if let Some(request) = explicit_retries.remove(&(key, delivery_id)) {
        for waiter in request.waiters {
            let _ = waiter.send(Ok(report));
        }
    }
}

fn fail_explicit_route(
    explicit_retries: &mut BTreeMap<(RetryRouteKey, DeliveryId), ExplicitRetryRequest>,
    key: RetryRouteKey,
) {
    let deliveries = explicit_retries
        .keys()
        .filter_map(|(route_key, delivery_id)| (*route_key == key).then_some(*delivery_id))
        .collect::<Vec<_>>();
    for delivery_id in deliveries {
        if let Some(request) = explicit_retries.remove(&(key, delivery_id)) {
            for waiter in request.waiters {
                let _ = waiter.send(Err(DeliveryRetryRuntimeError::PeerRouteUnavailable));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn flush_explicit_delivery(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    route: DeliveryRetryRoute,
    delivery_id: DeliveryId,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
    tails: RouteTails,
    report_tx: oneshot::Sender<DeliveryRetryRuntimeReport>,
) {
    let retry = app
        .delivery_retry()
        .with_policy(config.policy)
        .with_dial_class(DialClass::Interactive);
    let mut report = DeliveryRetryRuntimeReport {
        routes_considered: 1,
        ..DeliveryRetryRuntimeReport::default()
    };
    let (result, fan_out_tails) = route
        .flush_delivery(&retry, &endpoint, delivery_id, now_ms)
        .await;
    match result {
        Ok(delivery) => merge_generic_delivery_report(&mut report, delivery),
        Err(error) => {
            tracing::warn!(?error, "delivery retry: an exact delivery retry failed");
            report.failed_routes = 1;
        }
    }
    hand_route_on(report, report_tx, fan_out_tails, tails).await;
}

fn merge_report(total: &mut DeliveryRetryRuntimeReport, report: DeliveryRetryRuntimeReport) {
    total.routes_considered = total
        .routes_considered
        .saturating_add(report.routes_considered);
    total.attempted = total.attempted.saturating_add(report.attempted);
    total.delivered = total.delivered.saturating_add(report.delivered);
    total.deferred = total.deferred.saturating_add(report.deferred);
    total.unsupported = total.unsupported.saturating_add(report.unsupported);
    total.mailbox_acknowledged = total
        .mailbox_acknowledged
        .saturating_add(report.mailbox_acknowledged);
    total.mailbox_failed = total.mailbox_failed.saturating_add(report.mailbox_failed);
    total.direct_unreachable = total
        .direct_unreachable
        .saturating_add(report.direct_unreachable);
    total.more_due |= report.more_due;
    total.failed_routes = total.failed_routes.saturating_add(report.failed_routes);
    total.next_retry_at_ms = earliest_ms(total.next_retry_at_ms, report.next_retry_at_ms);
    total.exact.merge(report.exact);
}

fn merge_generic_delivery_report(
    total: &mut DeliveryRetryRuntimeReport,
    report: crate::DeliveryRetryReport,
) {
    total.attempted = total.attempted.saturating_add(report.attempted);
    total.delivered = total.delivered.saturating_add(report.delivered);
    total.deferred = total.deferred.saturating_add(report.deferred);
    total.unsupported = total.unsupported.saturating_add(report.unsupported);
    total.mailbox_acknowledged = total
        .mailbox_acknowledged
        .saturating_add(report.mailbox_acknowledged);
    total.mailbox_failed = total.mailbox_failed.saturating_add(report.mailbox_failed);
    total.direct_unreachable = total
        .direct_unreachable
        .saturating_add(report.direct_unreachable);
    total.more_due |= report.more_due;
    total.next_retry_at_ms = earliest_ms(total.next_retry_at_ms, report.next_retry_at_ms);
    total.exact.absorb_report(report);
}

#[allow(clippy::too_many_arguments)]
async fn flush_route(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    route: DeliveryRetryRoute,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
    reset_backoff: bool,
    dial_class: DialClass,
    skip_direct: bool,
    tails: RouteTails,
    report_tx: oneshot::Sender<DeliveryRetryRuntimeReport>,
) {
    // Swarm spam run 3: a peer known unreachable gets its due deliveries left
    // in its mailbox in batches, its pending ones dialed no more one by one.
    let (class_limit, reset_backoff) = if skip_direct {
        (
            config.batch_limit.min(MAX_MAILBOX_DELIVERIES_PER_FLUSH),
            false,
        )
    } else {
        (
            config.batch_limit.min(MAX_CANDIDATES_PER_CLASS_QUANTUM),
            reset_backoff,
        )
    };
    let mut report = DeliveryRetryRuntimeReport {
        routes_considered: 1,
        ..DeliveryRetryRuntimeReport::default()
    };
    let retry = app
        .delivery_retry()
        .with_policy(config.policy)
        .with_dial_class(dial_class);
    let (result, fan_out_tails) = route
        .flush(
            &retry,
            &endpoint,
            now_ms,
            class_limit,
            reset_backoff,
            skip_direct,
        )
        .await;
    match result {
        Ok(route_report) => merge_generic_delivery_report(&mut report, route_report),
        Err(error) => {
            tracing::warn!(?error, "delivery retry: a route flush failed");
            report.failed_routes = 1;
        }
    }
    hand_route_on(report, report_tx, fan_out_tails, tails).await;
}

/// Report A: reports a finished flush, so its route takes its next delivery at once, then
/// runs what the flush's delivered fan-outs still owe until it ends or the route goes. A route
/// already finishing [`MAX_DETACHED_TAILS_PER_ROUTE`] of them reports once one ends.
async fn hand_route_on(
    report: DeliveryRetryRuntimeReport,
    report_tx: oneshot::Sender<DeliveryRetryRuntimeReport>,
    fan_out_tails: crate::delivery_retry::FanOutTails<'_>,
    tails: RouteTails,
) {
    if fan_out_tails.is_empty() {
        let _ = report_tx.send(report);
        return;
    }
    let mut finish = std::pin::pin!(fan_out_tails.finish());
    let slot = tokio::select! {
        slot = Arc::clone(&tails.slots).acquire_owned() => slot,
        _ = &mut finish => {
            let _ = report_tx.send(report);
            return;
        }
    };
    let _ = report_tx.send(report);
    tokio::select! {
        _ = finish => {}
        () = tails.cancel.cancelled() => {}
    }
    drop(slot);
}

fn earliest_ms(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    left.into_iter().chain(right).min()
}

fn publish_snapshot(
    snapshots: &watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    trigger: DeliveryRetryTrigger,
    report: DeliveryRetryRuntimeReport,
) {
    let previous = snapshots
        .borrow()
        .as_ref()
        .and_then(|snapshot| snapshot.retained_exact_failure);
    // Historical bounded representative, not current health: newest sweep with
    // a failure replaces it; every failure-free sweep preserves it.
    let retained_exact_failure = report.exact.representative_failure.or(previous);
    snapshots.send_replace(Some(DeliveryRetryRuntimeSnapshot {
        trigger,
        report,
        retained_exact_failure,
    }));
}

#[cfg(test)]
mod tests;
