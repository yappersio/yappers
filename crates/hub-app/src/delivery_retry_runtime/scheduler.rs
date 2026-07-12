use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::ids::AccountId;
use hub_net::{HubConnectionEvent, IrohEndpoint, wait_for_endpoint_addr_change};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::HubApp;

use super::{
    DeliveryRetryRoute, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError,
    DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot, DeliveryRetryTrigger,
    MAX_DELIVERY_RETRY_ROUTES, RuntimeCommand,
};

const MAX_ROUTES_PER_TRIGGER: usize = 8;
type RetryRouteKey = (AccountId, AccountId);

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    initial_routes: Vec<DeliveryRetryRoute>,
    config: DeliveryRetryRuntimeConfig,
    connection_rx: broadcast::Receiver<HubConnectionEvent>,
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
            connection_rx,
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
struct PendingTriggers {
    recovery_queue: VecDeque<RetryRouteKey>,
    recovery_membership: BTreeSet<RetryRouteKey>,
    interval: bool,
}

impl PendingTriggers {
    fn queue_recovery(&mut self, keys: impl IntoIterator<Item = RetryRouteKey>) {
        for key in keys {
            if self.recovery_membership.insert(key) {
                self.recovery_queue.push_back(key);
            }
        }
    }

    fn queue_interval(&mut self) {
        self.interval = true;
    }

    fn take_recovery_batch<T>(
        &mut self,
        limit: usize,
        mut resolve: impl FnMut(&RetryRouteKey) -> Option<T>,
    ) -> Vec<T> {
        let mut selected = Vec::with_capacity(limit);
        while selected.len() < limit {
            let Some(key) = self.recovery_queue.pop_front() else {
                break;
            };
            self.recovery_membership.remove(&key);
            if let Some(value) = resolve(&key) {
                selected.push(value);
            }
        }
        selected
    }

    fn take_interval(&mut self) -> bool {
        std::mem::take(&mut self.interval)
    }
}

struct RuntimeInputs {
    routes: BTreeMap<(AccountId, AccountId), DeliveryRetryRoute>,
    config: DeliveryRetryRuntimeConfig,
    connection_rx: tokio::sync::broadcast::Receiver<HubConnectionEvent>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    startup_reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
}

async fn run_runtime(app: Arc<HubApp>, endpoint: IrohEndpoint, inputs: RuntimeInputs) {
    let RuntimeInputs {
        mut routes,
        config,
        mut connection_rx,
        mut command_rx,
        snapshots,
        startup_reply,
    } = inputs;
    let mut route_cursor = 0_usize;
    let mut flushes = tokio::task::JoinSet::new();
    let mut pending = PendingTriggers::default();
    let mut observed_addr = endpoint.addr();
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + config.interval,
        config.interval,
    );
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    spawn_batched_flush(
        &mut flushes,
        Arc::clone(&app),
        endpoint.clone(),
        routes.values().cloned().collect(),
        unix_time_ms(),
        config,
        snapshots.clone(),
        DeliveryRetryTrigger::Startup,
        Some(startup_reply),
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
                        routes.insert(route.key(), *route);
                        Ok(())
                    };
                    let _ = reply.send(result);
                }
                Some(RuntimeCommand::Remove { key, reply }) => {
                    let _ = reply.send(routes.remove(&key).is_some());
                }
                Some(RuntimeCommand::FlushAll { now_ms, reply }) => {
                    if flushes.is_empty() {
                        spawn_batched_flush(
                            &mut flushes,
                            Arc::clone(&app),
                            endpoint.clone(),
                            routes.values().cloned().collect(),
                            now_ms,
                            config,
                            snapshots.clone(),
                            DeliveryRetryTrigger::Manual,
                            Some(reply),
                        );
                    } else {
                        let _ = reply.send(Err(DeliveryRetryRuntimeError::RuntimeBusy));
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
            event = connection_rx.recv() => match event {
                Ok(HubConnectionEvent::ConnectionEstablished { remote_id, .. }) => {
                    pending.queue_recovery(routes.iter().filter_map(|(key, route)| {
                        (route.destination.id == remote_id).then_some(*key)
                    }));
                    spawn_pending_if_idle(
                        &mut flushes,
                        &app,
                        &endpoint,
                        &routes,
                        &mut route_cursor,
                        &mut pending,
                        config,
                        &snapshots,
                        DeliveryRetryTrigger::ConnectionEstablished,
                    );
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    pending.queue_recovery(routes.keys().copied());
                    spawn_pending_if_idle(
                        &mut flushes,
                        &app,
                        &endpoint,
                        &routes,
                        &mut route_cursor,
                        &mut pending,
                        config,
                        &snapshots,
                        DeliveryRetryTrigger::ConnectionEventsLagged,
                    );
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
            changed = wait_for_endpoint_addr_change(&endpoint, observed_addr.clone()) => {
                let Some(changed) = changed else { return; };
                observed_addr = changed;
                pending.queue_recovery(routes.keys().copied());
                spawn_pending_if_idle(
                    &mut flushes,
                    &app,
                    &endpoint,
                    &routes,
                    &mut route_cursor,
                    &mut pending,
                    config,
                    &snapshots,
                    DeliveryRetryTrigger::EndpointAddressChanged,
                );
            },
            _ = interval.tick() => {
                pending.queue_interval();
                spawn_pending_if_idle(
                    &mut flushes,
                    &app,
                    &endpoint,
                    &routes,
                    &mut route_cursor,
                    &mut pending,
                    config,
                    &snapshots,
                    DeliveryRetryTrigger::RecoveryCoalesced,
                );
            },
            Some(_) = flushes.join_next(), if !flushes.is_empty() => {
                spawn_pending_if_idle(
                    &mut flushes,
                    &app,
                    &endpoint,
                    &routes,
                    &mut route_cursor,
                    &mut pending,
                    config,
                    &snapshots,
                    DeliveryRetryTrigger::RecoveryCoalesced,
                );
            },
        }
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
fn spawn_pending_if_idle(
    flushes: &mut tokio::task::JoinSet<()>,
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    routes: &BTreeMap<RetryRouteKey, DeliveryRetryRoute>,
    route_cursor: &mut usize,
    pending: &mut PendingTriggers,
    config: DeliveryRetryRuntimeConfig,
    snapshots: &watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    recovery_trigger: DeliveryRetryTrigger,
) {
    if !flushes.is_empty() {
        return;
    }
    let recovery_routes =
        pending.take_recovery_batch(MAX_ROUTES_PER_TRIGGER, |key| routes.get(key).cloned());
    if !recovery_routes.is_empty() {
        spawn_flush(
            flushes,
            Arc::clone(app),
            endpoint.clone(),
            recovery_routes,
            unix_time_ms(),
            config,
            snapshots.clone(),
            recovery_trigger,
            None,
        );
    } else if pending.take_interval() {
        spawn_flush(
            flushes,
            Arc::clone(app),
            endpoint.clone(),
            select_interval_routes(routes, route_cursor),
            unix_time_ms(),
            config,
            snapshots.clone(),
            DeliveryRetryTrigger::Interval,
            None,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_batched_flush(
    flushes: &mut tokio::task::JoinSet<()>,
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    routes: Vec<DeliveryRetryRoute>,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
    snapshots: watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    trigger: DeliveryRetryTrigger,
    reply: Option<oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>>,
) {
    flushes.spawn(async move {
        let mut report = DeliveryRetryRuntimeReport::default();
        for batch in routes.chunks(MAX_ROUTES_PER_TRIGGER) {
            let batch_report = flush_routes(
                Arc::clone(&app),
                endpoint.clone(),
                batch.to_vec(),
                now_ms,
                config,
                trigger.resets_backoff(),
            )
            .await;
            merge_report(&mut report, batch_report);
        }
        publish_snapshot(&snapshots, trigger, report);
        if let Some(reply) = reply {
            let _ = reply.send(Ok(report));
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_flush(
    flushes: &mut tokio::task::JoinSet<()>,
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    routes: Vec<DeliveryRetryRoute>,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
    snapshots: watch::Sender<Option<DeliveryRetryRuntimeSnapshot>>,
    trigger: DeliveryRetryTrigger,
    reply: Option<oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>>,
) {
    debug_assert!(routes.len() <= MAX_ROUTES_PER_TRIGGER);
    flushes.spawn(async move {
        let report = flush_routes(
            app,
            endpoint,
            routes,
            now_ms,
            config,
            trigger.resets_backoff(),
        )
        .await;
        publish_snapshot(&snapshots, trigger, report);
        if let Some(reply) = reply {
            let _ = reply.send(Ok(report));
        }
    });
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
}

async fn flush_routes(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    routes: Vec<DeliveryRetryRoute>,
    now_ms: u64,
    config: DeliveryRetryRuntimeConfig,
    reset_backoff: bool,
) -> DeliveryRetryRuntimeReport {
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
            if reset_backoff {
                retry
                    .flush_route_after_recovery(
                        &endpoint,
                        route.retry_target(),
                        now_ms,
                        config.batch_limit,
                    )
                    .await
            } else {
                retry
                    .flush_route(&endpoint, route.retry_target(), now_ms, config.batch_limit)
                    .await
            }
        });
    }
    while let Some(result) = attempts.join_next().await {
        match result {
            Ok(Ok(route_report)) => {
                report.attempted = report.attempted.saturating_add(route_report.attempted);
                report.delivered = report.delivered.saturating_add(route_report.delivered);
                report.deferred = report.deferred.saturating_add(route_report.deferred);
                report.unsupported = report.unsupported.saturating_add(route_report.unsupported);
                report.mailbox_acknowledged = report
                    .mailbox_acknowledged
                    .saturating_add(route_report.mailbox_acknowledged);
                report.mailbox_failed = report
                    .mailbox_failed
                    .saturating_add(route_report.mailbox_failed);
            }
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
    snapshots.send_replace(Some(DeliveryRetryRuntimeSnapshot { trigger, report }));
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
