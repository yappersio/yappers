use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::ids::{AccountId, DeliveryId};
use hub_net::{IrohEndpoint, wait_for_endpoint_addr_change};
use hub_store::{
    AcceptedIncomingRoomInviteTargetCursor, OutgoingRoomInviteTargetCursor,
    OutgoingRoomJoinGrantTargetCursor,
};
use tokio::{
    sync::{Mutex, broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::HubApp;

use super::{
    DeliveryRetryRoute, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError,
    DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot, DeliveryRetryTrigger,
    DeliveryRetryWake, MAX_DELIVERY_RETRY_ROUTES, RoomControlRetryDrivers, RuntimeCommand,
    room_invites, room_join_grants, room_join_requests,
};

const MAX_ROUTES_PER_TRIGGER: usize = 8;
const MAX_CANDIDATES_PER_CLASS_QUANTUM: usize = 1;
const MAX_PENDING_EXPLICIT_DELIVERIES: usize = 64;
type RetryRouteKey = (AccountId, AccountId);
type RetryCursorMap<C> = Arc<Mutex<BTreeMap<RetryRouteKey, Option<C>>>>;

#[derive(Clone)]
struct RoomControlRetryState {
    drivers: RoomControlRetryDrivers,
    invite_cursors: RetryCursorMap<OutgoingRoomInviteTargetCursor>,
    join_request_cursors: RetryCursorMap<AcceptedIncomingRoomInviteTargetCursor>,
    join_grant_cursors: RetryCursorMap<OutgoingRoomJoinGrantTargetCursor>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    initial_routes: Vec<DeliveryRetryRoute>,
    config: DeliveryRetryRuntimeConfig,
    wake_rx: broadcast::Receiver<DeliveryRetryWake>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    startup_reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
    room_control_drivers: RoomControlRetryDrivers,
) -> Result<JoinHandle<()>, DeliveryRetryRuntimeError> {
    let routes = initial_route_map(initial_routes)?;
    Ok(tokio::spawn(run_runtime(
        app,
        endpoint,
        RuntimeInputs {
            routes,
            config,
            wake_rx,
            command_rx,
            snapshots,
            startup_reply,
            room_control_drivers,
        },
    )))
}
fn initial_route_map(
    routes: Vec<DeliveryRetryRoute>,
) -> Result<BTreeMap<(AccountId, AccountId), DeliveryRetryRoute>, DeliveryRetryRuntimeError> {
    if routes.len() > MAX_DELIVERY_RETRY_ROUTES {
        return Err(DeliveryRetryRuntimeError::RouteCapacityExceeded);
    }
    let mut indexed = BTreeMap::new();
    for route in routes {
        if indexed.insert(route.key(), route).is_some() {
            return Err(DeliveryRetryRuntimeError::DuplicateInitialRoute);
        }
    }
    Ok(indexed)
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

struct ActiveBatch {
    remaining: BTreeSet<RetryRouteKey>,
    report: DeliveryRetryRuntimeReport,
    reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
}

struct PeerFlushCompletion {
    key: RetryRouteKey,
    trigger: DeliveryRetryTrigger,
    explicit_delivery: Option<DeliveryId>,
    cancelled: bool,
    report: DeliveryRetryRuntimeReport,
}

struct ExplicitRetryRequest {
    now_ms: u64,
    waiters: Vec<oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>>,
}

struct RuntimeInputs {
    routes: BTreeMap<(AccountId, AccountId), DeliveryRetryRoute>,
    config: DeliveryRetryRuntimeConfig,
    wake_rx: broadcast::Receiver<DeliveryRetryWake>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    startup_reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
    room_control_drivers: RoomControlRetryDrivers,
}

async fn run_runtime(app: Arc<HubApp>, endpoint: IrohEndpoint, inputs: RuntimeInputs) {
    let RuntimeInputs {
        mut routes,
        config,
        mut wake_rx,
        mut command_rx,
        snapshots,
        startup_reply,
        room_control_drivers,
    } = inputs;
    let mut route_cursor = 0_usize;
    let room_control = RoomControlRetryState {
        drivers: room_control_drivers,
        invite_cursors: Arc::new(Mutex::new(
            routes.keys().copied().map(|key| (key, None)).collect(),
        )),
        join_request_cursors: Arc::new(Mutex::new(
            routes.keys().copied().map(|key| (key, None)).collect(),
        )),
        join_grant_cursors: Arc::new(Mutex::new(
            routes.keys().copied().map(|key| (key, None)).collect(),
        )),
    };
    let mut flushes = tokio::task::JoinSet::new();
    let mut owners = PeerOwnerQueue::default();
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
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + config.interval,
        config.interval,
    );
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    owners.queue(startup_keys, DeliveryRetryTrigger::Startup);
    spawn_available_peer_owners(
        &mut flushes,
        &mut owners,
        &app,
        &endpoint,
        &routes,
        &explicit_retries,
        &mut active_cancellations,
        config,
        room_control.clone(),
    );
    loop {
        tokio::select! {
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::Upsert { route, reply }) => {
                    let result = if !routes.contains_key(&route.key())
                        && routes.len() >= MAX_DELIVERY_RETRY_ROUTES
                    {
                        Err(DeliveryRetryRuntimeError::RouteCapacityExceeded)
                    } else {
                        let key = route.key();
                        let changed = routes
                            .get(&key)
                            .is_none_or(|existing| !existing.same_route_as(&route));
                        routes.insert(key, *route);
                        {
                            let mut invite_cursors = room_control.invite_cursors.lock().await;
                            ensure_cursor(&mut *invite_cursors, key);
                        }
                        {
                            let mut join_request_cursors =
                                room_control.join_request_cursors.lock().await;
                            ensure_cursor(&mut *join_request_cursors, key);
                        }
                        {
                            let mut join_grant_cursors =
                                room_control.join_grant_cursors.lock().await;
                            ensure_cursor(&mut *join_grant_cursors, key);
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
                        owners.remove(&key);
                        finish_batch_key(&mut active_batches, key, None);
                        fail_explicit_route(&mut explicit_retries, key);
                        {
                            let mut invite_cursors = room_control.invite_cursors.lock().await;
                            remove_cursor(&mut *invite_cursors, &key);
                        }
                        {
                            let mut join_request_cursors =
                                room_control.join_request_cursors.lock().await;
                            remove_cursor(&mut *join_request_cursors, &key);
                        }
                        {
                            let mut join_grant_cursors =
                                room_control.join_grant_cursors.lock().await;
                            remove_cursor(&mut *join_grant_cursors, &key);
                        }
                        if let Some(cancel) = active_cancellations.remove(&key) {
                            let _ = cancel.send(());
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
                        spawn_available_peer_owners_at(
                            &mut flushes,
                            &mut owners,
                            &app,
                            &endpoint,
                            &routes,
                            &explicit_retries,
                            &mut active_cancellations,
                            now_ms,
                            config,
                            room_control.clone(),
                        );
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
                            spawn_available_peer_owners(
                                &mut flushes,
                                &mut owners,
                                &app,
                                &endpoint,
                                &routes,
                                &explicit_retries,
                                &mut active_cancellations,
                                config,
                                room_control.clone(),
                            );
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
            wake = wake_rx.recv() => match wake {
                Ok(wake) => {
                    let key = (wake.local_account, wake.peer_account);
                    if routes.contains_key(&key) {
                        {
                            let mut invite_cursors = room_control.invite_cursors.lock().await;
                            reset_cursor(&mut *invite_cursors, &key);
                        }
                        {
                            let mut join_request_cursors =
                                room_control.join_request_cursors.lock().await;
                            reset_cursor(&mut *join_request_cursors, &key);
                        }
                        {
                            let mut join_grant_cursors =
                                room_control.join_grant_cursors.lock().await;
                            reset_cursor(&mut *join_grant_cursors, &key);
                        }
                        owners.queue([key], DeliveryRetryTrigger::RecoveryCoalesced);
                    }
                    spawn_available_peer_owners(
                        &mut flushes,
                        &mut owners,
                        &app,
                        &endpoint,
                        &routes,
                        &explicit_retries,
                        &mut active_cancellations,
                        config,
                        room_control.clone(),
                    );
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    owners.queue(
                        routes.keys().copied(),
                        DeliveryRetryTrigger::RecoveryCoalesced,
                    );
                    spawn_available_peer_owners(
                        &mut flushes,
                        &mut owners,
                        &app,
                        &endpoint,
                        &routes,
                        &explicit_retries,
                        &mut active_cancellations,
                        config,
                        room_control.clone(),
                    );
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
            changed = wait_for_endpoint_addr_change(&endpoint, observed_addr.clone()) => {
                let Some(changed) = changed else { return; };
                observed_addr = changed;
                owners.queue(
                    routes.keys().copied(),
                    DeliveryRetryTrigger::EndpointAddressChanged,
                );
                spawn_available_peer_owners(
                    &mut flushes,
                    &mut owners,
                    &app,
                    &endpoint,
                    &routes,
                    &explicit_retries,
                    &mut active_cancellations,
                    config,
                    room_control.clone(),
                );
            },
            _ = interval.tick() => {
                let selected = select_interval_routes(&routes, &mut route_cursor)
                    .into_iter()
                    .map(|route| route.key())
                    .collect::<Vec<_>>();
                if selected.is_empty() {
                    publish_snapshot(
                        &snapshots,
                        DeliveryRetryTrigger::Interval,
                        DeliveryRetryRuntimeReport::default(),
                    );
                } else {
                    owners.queue(selected, DeliveryRetryTrigger::Interval);
                    spawn_available_peer_owners(
                        &mut flushes,
                        &mut owners,
                        &app,
                        &endpoint,
                        &routes,
                        &explicit_retries,
                        &mut active_cancellations,
                        config,
                        room_control.clone(),
                    );
                }
            },
            Some(completed) = flushes.join_next(), if !flushes.is_empty() => {
                if let Ok(completed) = completed {
                    active_cancellations.remove(&completed.key);
                    owners.complete(completed.key);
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
                        publish_snapshot(&snapshots, completed.trigger, completed.report);
                    }
                    if let Some(waiters) = remove_waiters.remove(&completed.key) {
                        for waiter in waiters {
                            let _ = waiter.send(true);
                        }
                    }
                }
                spawn_available_peer_owners(
                    &mut flushes,
                    &mut owners,
                    &app,
                    &endpoint,
                    &routes,
                    &explicit_retries,
                    &mut active_cancellations,
                    config,
                    room_control.clone(),
                );
            },
        }
    }
}

fn ensure_cursor<K: Ord, V>(cursors: &mut BTreeMap<K, Option<V>>, key: K) {
    cursors.entry(key).or_insert(None);
}

fn remove_cursor<K: Ord, V>(cursors: &mut BTreeMap<K, Option<V>>, key: &K) {
    cursors.remove(key);
}

fn reset_cursor<K: Ord, V>(cursors: &mut BTreeMap<K, Option<V>>, key: &K) {
    if let Some(cursor) = cursors.get_mut(key) {
        *cursor = None;
    }
}

fn select_interval_routes(
    routes: &BTreeMap<RetryRouteKey, DeliveryRetryRoute>,
    cursor: &mut usize,
) -> Vec<DeliveryRetryRoute> {
    let candidates = routes.values().cloned().collect::<Vec<_>>();
    if candidates.is_empty() {
        *cursor = 0;
        return Vec::new();
    }
    let start = *cursor % candidates.len();
    let count = candidates.len().min(MAX_ROUTES_PER_TRIGGER);
    let selected = candidates
        .iter()
        .cycle()
        .skip(start)
        .take(count)
        .cloned()
        .collect();
    *cursor = (start + count) % candidates.len();
    selected
}

#[allow(clippy::too_many_arguments)]
fn spawn_available_peer_owners(
    flushes: &mut tokio::task::JoinSet<PeerFlushCompletion>,
    owners: &mut PeerOwnerQueue,
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    routes: &BTreeMap<RetryRouteKey, DeliveryRetryRoute>,
    explicit_retries: &BTreeMap<(RetryRouteKey, DeliveryId), ExplicitRetryRequest>,
    active_cancellations: &mut BTreeMap<RetryRouteKey, oneshot::Sender<()>>,
    config: DeliveryRetryRuntimeConfig,
    room_control: RoomControlRetryState,
) {
    spawn_available_peer_owners_at(
        flushes,
        owners,
        app,
        endpoint,
        routes,
        explicit_retries,
        active_cancellations,
        unix_time_ms(),
        config,
        room_control,
    );
}

#[allow(clippy::too_many_arguments)]
fn spawn_available_peer_owners_at(
    flushes: &mut tokio::task::JoinSet<PeerFlushCompletion>,
    owners: &mut PeerOwnerQueue,
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    routes: &BTreeMap<RetryRouteKey, DeliveryRetryRoute>,
    explicit_retries: &BTreeMap<(RetryRouteKey, DeliveryId), ExplicitRetryRequest>,
    active_cancellations: &mut BTreeMap<RetryRouteKey, oneshot::Sender<()>>,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
    room_control: RoomControlRetryState,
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
        let app = Arc::clone(app);
        let endpoint = endpoint.clone();
        let room_control = room_control.clone();
        let (cancel, cancelled) = oneshot::channel();
        let previous = active_cancellations.insert(key, cancel);
        debug_assert!(previous.is_none());
        flushes.spawn(async move {
            let work = async move {
                match explicit {
                    Some((delivery_id, explicit_now_ms)) => {
                        flush_explicit_delivery(
                            app,
                            endpoint,
                            route,
                            delivery_id,
                            explicit_now_ms,
                            config,
                        )
                        .await
                    }
                    None => {
                        flush_routes(
                            app,
                            endpoint,
                            vec![route],
                            now_ms,
                            config,
                            trigger.resets_backoff(),
                            room_control,
                        )
                        .await
                    }
                }
            };
            let (report, was_cancelled) = run_cancellable_peer_work(work, cancelled).await;
            PeerFlushCompletion {
                key,
                trigger,
                explicit_delivery: explicit.map(|(delivery_id, _)| delivery_id),
                cancelled: was_cancelled,
                report,
            }
        });
    }
}

async fn run_cancellable_peer_work<F>(
    work: F,
    mut cancelled: oneshot::Receiver<()>,
) -> (DeliveryRetryRuntimeReport, bool)
where
    F: std::future::Future<Output = DeliveryRetryRuntimeReport>,
{
    tokio::select! {
        report = work => (report, false),
        _ = &mut cancelled => (DeliveryRetryRuntimeReport::default(), true),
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

async fn flush_explicit_delivery(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    route: DeliveryRetryRoute,
    delivery_id: DeliveryId,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
) -> DeliveryRetryRuntimeReport {
    let retry = app.delivery_retry().with_policy(config.policy);
    let mut report = DeliveryRetryRuntimeReport {
        routes_considered: 1,
        ..DeliveryRetryRuntimeReport::default()
    };
    match route
        .flush_delivery(&retry, &endpoint, delivery_id, now_ms)
        .await
    {
        Ok(delivery) => merge_generic_delivery_report(&mut report, delivery),
        Err(_) => report.failed_routes = 1,
    }
    report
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
    total.failed_routes = total.failed_routes.saturating_add(report.failed_routes);
    total.room_invites_planned = total
        .room_invites_planned
        .saturating_add(report.room_invites_planned);
    total.room_invites_ready = total
        .room_invites_ready
        .saturating_add(report.room_invites_ready);
    total.room_invites_terminal = total
        .room_invites_terminal
        .saturating_add(report.room_invites_terminal);
    total.room_invites_deferred = total
        .room_invites_deferred
        .saturating_add(report.room_invites_deferred);
    total.room_invites_attempted = total
        .room_invites_attempted
        .saturating_add(report.room_invites_attempted);
    total.room_invites_delivered = total
        .room_invites_delivered
        .saturating_add(report.room_invites_delivered);
    total.room_invites_failed = total
        .room_invites_failed
        .saturating_add(report.room_invites_failed);
    total.room_invites_mailbox_acknowledged = total
        .room_invites_mailbox_acknowledged
        .saturating_add(report.room_invites_mailbox_acknowledged);
    total.room_invites_mailbox_failed = total
        .room_invites_mailbox_failed
        .saturating_add(report.room_invites_mailbox_failed);
    total.room_join_requests_planned = total
        .room_join_requests_planned
        .saturating_add(report.room_join_requests_planned);
    total.room_join_requests_ready = total
        .room_join_requests_ready
        .saturating_add(report.room_join_requests_ready);
    total.room_join_requests_terminal = total
        .room_join_requests_terminal
        .saturating_add(report.room_join_requests_terminal);
    total.room_join_requests_deferred = total
        .room_join_requests_deferred
        .saturating_add(report.room_join_requests_deferred);
    total.room_join_requests_attempted = total
        .room_join_requests_attempted
        .saturating_add(report.room_join_requests_attempted);
    total.room_join_requests_delivered = total
        .room_join_requests_delivered
        .saturating_add(report.room_join_requests_delivered);
    total.room_join_requests_failed = total
        .room_join_requests_failed
        .saturating_add(report.room_join_requests_failed);
    total.room_join_requests_mailbox_acknowledged = total
        .room_join_requests_mailbox_acknowledged
        .saturating_add(report.room_join_requests_mailbox_acknowledged);
    total.room_join_requests_mailbox_failed = total
        .room_join_requests_mailbox_failed
        .saturating_add(report.room_join_requests_mailbox_failed);
    total.room_join_grants_planned = total
        .room_join_grants_planned
        .saturating_add(report.room_join_grants_planned);
    total.room_join_grants_ready = total
        .room_join_grants_ready
        .saturating_add(report.room_join_grants_ready);
    total.room_join_grants_terminal = total
        .room_join_grants_terminal
        .saturating_add(report.room_join_grants_terminal);
    total.room_join_grants_deferred = total
        .room_join_grants_deferred
        .saturating_add(report.room_join_grants_deferred);
    total.room_join_grants_attempted = total
        .room_join_grants_attempted
        .saturating_add(report.room_join_grants_attempted);
    total.room_join_grants_delivered = total
        .room_join_grants_delivered
        .saturating_add(report.room_join_grants_delivered);
    total.room_join_grants_failed = total
        .room_join_grants_failed
        .saturating_add(report.room_join_grants_failed);
    total.room_join_grants_mailbox_acknowledged = total
        .room_join_grants_mailbox_acknowledged
        .saturating_add(report.room_join_grants_mailbox_acknowledged);
    total.room_join_grants_mailbox_failed = total
        .room_join_grants_mailbox_failed
        .saturating_add(report.room_join_grants_mailbox_failed);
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
    total.exact.absorb_report(report);
}

async fn flush_routes(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    routes: Vec<DeliveryRetryRoute>,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
    reset_backoff: bool,
    room_control: RoomControlRetryState,
) -> DeliveryRetryRuntimeReport {
    let class_limit = config.batch_limit.min(MAX_CANDIDATES_PER_CLASS_QUANTUM);
    let mut report = DeliveryRetryRuntimeReport {
        routes_considered: u32::try_from(routes.len()).unwrap_or(u32::MAX),
        ..DeliveryRetryRuntimeReport::default()
    };
    let mut attempts = tokio::task::JoinSet::new();
    for route in routes {
        let app = Arc::clone(&app);
        let endpoint = endpoint.clone();
        let room_control = room_control.clone();
        attempts.spawn(async move {
            let route_key = route.key();
            let invite_after = {
                let cursors = room_control.invite_cursors.lock().await;
                cursors.get(&route_key).copied().flatten()
            };
            let join_request_after = {
                let cursors = room_control.join_request_cursors.lock().await;
                cursors.get(&route_key).copied().flatten()
            };
            let join_grant_after = {
                let cursors = room_control.join_grant_cursors.lock().await;
                cursors.get(&route_key).copied().flatten()
            };
            let retry = app.delivery_retry().with_policy(config.policy);
            let generic = route
                .flush(&retry, &endpoint, now_ms, class_limit, reset_backoff)
                .await;
            let room_invites = room_invites::supervise_route(
                app.as_ref(),
                &endpoint,
                &route,
                room_control.drivers.room_invite(),
                invite_after,
                now_ms,
                class_limit,
                reset_backoff,
            )
            .await;
            if let Ok(result) = &room_invites {
                if let Some(cursor) = room_control.invite_cursors.lock().await.get_mut(&route_key) {
                    *cursor = result.next_cursor;
                }
            }
            let room_join_requests = room_join_requests::supervise_route(
                app.as_ref(),
                &endpoint,
                &route,
                room_control.drivers.room_join_request(),
                join_request_after,
                now_ms,
                class_limit,
                reset_backoff,
            )
            .await;
            if let Ok(result) = &room_join_requests {
                if let Some(cursor) = room_control
                    .join_request_cursors
                    .lock()
                    .await
                    .get_mut(&route_key)
                {
                    *cursor = result.next_cursor;
                }
            }
            let room_join_grants = room_join_grants::supervise_route(
                app.as_ref(),
                &endpoint,
                &route,
                room_control.drivers.room_join_grant(),
                join_grant_after,
                now_ms,
                class_limit,
                reset_backoff,
            )
            .await;
            if let Ok(result) = &room_join_grants {
                if let Some(cursor) = room_control
                    .join_grant_cursors
                    .lock()
                    .await
                    .get_mut(&route_key)
                {
                    *cursor = result.next_cursor;
                }
            } else if room_join_grants
                .as_ref()
                .is_err_and(join_grant_cursor_should_reset)
            {
                if let Some(cursor) = room_control
                    .join_grant_cursors
                    .lock()
                    .await
                    .get_mut(&route_key)
                {
                    *cursor = None;
                }
            }
            (generic, room_invites, room_join_requests, room_join_grants)
        });
    }
    while let Some(result) = attempts.join_next().await {
        match result {
            Ok((generic, room_invites, room_join_requests, room_join_grants)) => {
                let route_failed = generic.is_err()
                    || room_invites.is_err()
                    || room_join_requests.is_err()
                    || room_join_grants.is_err();
                match generic {
                    Ok(route_report) => {
                        report.attempted = report.attempted.saturating_add(route_report.attempted);
                        report.delivered = report.delivered.saturating_add(route_report.delivered);
                        report.deferred = report.deferred.saturating_add(route_report.deferred);
                        report.unsupported =
                            report.unsupported.saturating_add(route_report.unsupported);
                        report.mailbox_acknowledged = report
                            .mailbox_acknowledged
                            .saturating_add(route_report.mailbox_acknowledged);
                        report.mailbox_failed = report
                            .mailbox_failed
                            .saturating_add(route_report.mailbox_failed);
                        report.exact.absorb_report(route_report);
                    }
                    Err(_) => {}
                }
                match room_invites {
                    Ok(room_result) => merge_room_invite_report(&mut report, room_result.report),
                    Err(_) => {
                        report.room_invites_failed = report.room_invites_failed.saturating_add(1);
                    }
                }
                match room_join_requests {
                    Ok(room_result) => {
                        merge_room_join_request_report(&mut report, room_result.report)
                    }
                    Err(_) => {
                        report.room_join_requests_failed =
                            report.room_join_requests_failed.saturating_add(1);
                    }
                }
                match room_join_grants {
                    Ok(room_result) => {
                        merge_room_join_grant_report(&mut report, room_result.report)
                    }
                    Err(_) => {
                        report.room_join_grants_failed =
                            report.room_join_grants_failed.saturating_add(1);
                    }
                }
                if route_failed {
                    report.failed_routes = report.failed_routes.saturating_add(1);
                }
            }
            Err(_) => {
                report.failed_routes = report.failed_routes.saturating_add(1);
            }
        }
    }
    report
}

fn merge_room_invite_report(
    total: &mut DeliveryRetryRuntimeReport,
    report: room_invites::RoomInviteSupervisorReport,
) {
    total.attempted = total.attempted.saturating_add(report.attempted);
    total.delivered = total.delivered.saturating_add(report.delivered);
    total.deferred = total.deferred.saturating_add(report.deferred);
    total.room_invites_planned = total.room_invites_planned.saturating_add(report.planned);
    total.room_invites_ready = total.room_invites_ready.saturating_add(report.ready);
    total.room_invites_terminal = total.room_invites_terminal.saturating_add(report.terminal);
    total.room_invites_deferred = total.room_invites_deferred.saturating_add(report.deferred);
    total.room_invites_attempted = total
        .room_invites_attempted
        .saturating_add(report.attempted);
    total.room_invites_delivered = total
        .room_invites_delivered
        .saturating_add(report.delivered);
    total.room_invites_failed = total.room_invites_failed.saturating_add(report.failed);
    total.mailbox_acknowledged = total
        .mailbox_acknowledged
        .saturating_add(report.mailbox_acknowledged);
    total.mailbox_failed = total.mailbox_failed.saturating_add(report.mailbox_failed);
    total.room_invites_mailbox_acknowledged = total
        .room_invites_mailbox_acknowledged
        .saturating_add(report.mailbox_acknowledged);
    total.room_invites_mailbox_failed = total
        .room_invites_mailbox_failed
        .saturating_add(report.mailbox_failed);
    total.exact.merge(report.exact);
}

fn merge_room_join_request_report(
    total: &mut DeliveryRetryRuntimeReport,
    report: room_join_requests::RoomJoinRequestSupervisorReport,
) {
    total.attempted = total.attempted.saturating_add(report.attempted);
    total.delivered = total.delivered.saturating_add(report.delivered);
    total.deferred = total.deferred.saturating_add(report.deferred);
    total.room_join_requests_planned = total
        .room_join_requests_planned
        .saturating_add(report.planned);
    total.room_join_requests_ready = total.room_join_requests_ready.saturating_add(report.ready);
    total.room_join_requests_terminal = total
        .room_join_requests_terminal
        .saturating_add(report.terminal);
    total.room_join_requests_deferred = total
        .room_join_requests_deferred
        .saturating_add(report.deferred);
    total.room_join_requests_attempted = total
        .room_join_requests_attempted
        .saturating_add(report.attempted);
    total.room_join_requests_delivered = total
        .room_join_requests_delivered
        .saturating_add(report.delivered);
    total.room_join_requests_failed = total
        .room_join_requests_failed
        .saturating_add(report.failed);
    total.mailbox_acknowledged = total
        .mailbox_acknowledged
        .saturating_add(report.mailbox_acknowledged);
    total.mailbox_failed = total.mailbox_failed.saturating_add(report.mailbox_failed);
    total.room_join_requests_mailbox_acknowledged = total
        .room_join_requests_mailbox_acknowledged
        .saturating_add(report.mailbox_acknowledged);
    total.room_join_requests_mailbox_failed = total
        .room_join_requests_mailbox_failed
        .saturating_add(report.mailbox_failed);
    total.exact.merge(report.exact);
}

fn merge_room_join_grant_report(
    total: &mut DeliveryRetryRuntimeReport,
    report: room_join_grants::RoomJoinGrantSupervisorReport,
) {
    total.attempted = total.attempted.saturating_add(report.attempted);
    total.delivered = total.delivered.saturating_add(report.delivered);
    total.deferred = total.deferred.saturating_add(report.deferred);
    total.room_join_grants_planned = total
        .room_join_grants_planned
        .saturating_add(report.planned);
    total.room_join_grants_ready = total.room_join_grants_ready.saturating_add(report.ready);
    total.room_join_grants_terminal = total
        .room_join_grants_terminal
        .saturating_add(report.terminal);
    total.room_join_grants_deferred = total
        .room_join_grants_deferred
        .saturating_add(report.deferred);
    total.room_join_grants_attempted = total
        .room_join_grants_attempted
        .saturating_add(report.attempted);
    total.room_join_grants_delivered = total
        .room_join_grants_delivered
        .saturating_add(report.delivered);
    total.room_join_grants_failed = total.room_join_grants_failed.saturating_add(report.failed);
    total.mailbox_acknowledged = total
        .mailbox_acknowledged
        .saturating_add(report.mailbox_acknowledged);
    total.mailbox_failed = total.mailbox_failed.saturating_add(report.mailbox_failed);
    total.room_join_grants_mailbox_acknowledged = total
        .room_join_grants_mailbox_acknowledged
        .saturating_add(report.mailbox_acknowledged);
    total.room_join_grants_mailbox_failed = total
        .room_join_grants_mailbox_failed
        .saturating_add(report.mailbox_failed);
    total.exact.merge(report.exact);
}

fn join_grant_cursor_should_reset(error: &crate::rooms::RoomJoinGrantPlanningError) -> bool {
    matches!(
        error,
        crate::rooms::RoomJoinGrantPlanningError::Store(
            hub_store::RoomJoinGrantStoreError::StaleCursor
                | hub_store::RoomJoinGrantStoreError::InvalidCursor
        )
    )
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

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests;
