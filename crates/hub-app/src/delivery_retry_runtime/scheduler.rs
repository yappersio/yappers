use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::ids::{AccountId, DeliveryId};
use hub_net::{IrohEndpoint, wait_for_endpoint_addr_change};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::HubApp;

use super::{
    DeliveryRetryRoute, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError,
    DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot, DeliveryRetryTrigger,
    DeliveryRetryWake, MAX_DELIVERY_RETRY_ROUTES, RuntimeCommand,
};

use super::mailbox_recovery::MailboxRecoveryAttachment;

const MAX_ROUTES_PER_TRIGGER: usize = 8;
const MAX_CANDIDATES_PER_CLASS_QUANTUM: usize = 1;
const MAX_PENDING_EXPLICIT_DELIVERIES: usize = 64;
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
    initial_routes: Vec<DeliveryRetryRoute>,
    config: DeliveryRetryRuntimeConfig,
    wake_rx: broadcast::Receiver<DeliveryRetryWake>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    startup_reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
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
}

async fn run_runtime(app: Arc<HubApp>, endpoint: IrohEndpoint, inputs: RuntimeInputs) {
    let RuntimeInputs {
        mut routes,
        config,
        mut wake_rx,
        mut command_rx,
        snapshots,
        startup_reply,
    } = inputs;
    let mut mailbox_recovery: Option<MailboxRecoveryAttachment> = None;
    let mut selector = PendingRouteSelector::default();
    for key in routes.keys().copied() {
        selector.add(key);
    }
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
    );
    loop {
        tokio::select! {
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::AttachMailboxRecovery { registration,reply }) => {
                    // The receiver itself is tied to this actor's current poller, not the app's global wake bus.
                    mailbox_recovery=Some(MailboxRecoveryAttachment::new(registration));
                    let _=reply.send(());
                }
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
                        if routes.insert(key, *route).is_none() {
                            selector.add(key);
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
                        selector.remove(key);
                        owners.remove(&key);
                        finish_batch_key(&mut active_batches, key, None);
                        fail_explicit_route(&mut explicit_retries, key);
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
            completion = async { mailbox_recovery.as_mut().expect("mailbox receiver branch guarded").registration.completions.recv().await }, if mailbox_recovery.is_some() => {
                match completion {
                    Ok(snapshot) => {
                        let attachment=mailbox_recovery.as_mut().expect("mailbox receiver is present");
                        if attachment.state.observe(snapshot) {
                            let local=attachment.registration.local_account;
                            selector.recover_local(local, DeliveryRetryTrigger::RecoveryCoalesced);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => mailbox_recovery.as_mut().expect("receiver is present").state.lost_events(),
                    Err(broadcast::error::RecvError::Closed) => mailbox_recovery=None,
                }
            }
            wake = wake_rx.recv() => match wake {
                Ok(wake) => {
                    let key = (wake.local_account, wake.peer_account);
                    if routes.contains_key(&key) {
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
                    );
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    selector.recover_all(DeliveryRetryTrigger::RecoveryCoalesced);
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
            changed = wait_for_endpoint_addr_change(&endpoint, observed_addr.clone()) => {
                let Some(changed) = changed else { return; };
                observed_addr = changed;
                selector.recover_all(DeliveryRetryTrigger::EndpointAddressChanged);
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
                spawn_available_peer_owners(
                    &mut flushes,
                    &mut owners,
                    &app,
                    &endpoint,
                    &routes,
                    &explicit_retries,
                    &mut active_cancellations,
                    config,
                );
            },
            _ = interval.tick() => {
                let selected = match selector.due(&app, unix_time_ms()) {
                    Ok(keys) => keys.into_iter().filter(|key| routes.contains_key(key)).collect::<Vec<_>>(),
                    Err(error) => {
                        tracing::warn!(?error, "delivery retry: due route selection failed");
                        Vec::new()
                    }
                };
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
                    );
                }
            },
            Some(completed) = flushes.join_next(), if !flushes.is_empty() => {
                if let Ok(completed) = completed {
                    if !completed.cancelled&&completed.report.failed_routes>0 {
                        app.signal_friend_recovery_probe(completed.key.0,completed.key.1);
                    }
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
                );
            },
        }
    }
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
        attempts.spawn(async move {
            let retry = app.delivery_retry().with_policy(config.policy);
            route
                .flush(&retry, &endpoint, now_ms, class_limit, reset_backoff)
                .await
        });
    }
    while let Some(result) = attempts.join_next().await {
        match result {
            Ok(Ok(route_report)) => merge_generic_delivery_report(&mut report, route_report),
            Ok(Err(_)) | Err(_) => {
                report.failed_routes = report.failed_routes.saturating_add(1);
            }
        }
    }
    report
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
