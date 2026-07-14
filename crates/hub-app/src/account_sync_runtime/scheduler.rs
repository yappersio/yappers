use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Weak},
};

use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{HubConnectionEvent, HubProtocol, IrohEndpoint};
use hub_store::LocalIdentity;
use tokio::{
    sync::{broadcast, mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use crate::{HubApp, LocalDeviceNode};

use super::{
    AccountSyncRoute, AccountSyncRuntimeConfig, AccountSyncRuntimeError, AccountSyncRuntimeReport,
    AccountSyncRuntimeSnapshot, AccountSyncTrigger, MAX_ACCOUNT_SYNC_ROUTES, RouteKey,
    RuntimeCommand,
};

const MAX_ROUTES_PER_BATCH: usize = 4;

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    local_device: Arc<DeviceKeyBundle>,
    initial_routes: Vec<AccountSyncRoute>,
    config: AccountSyncRuntimeConfig,
    connection_rx: broadcast::Receiver<HubConnectionEvent>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<AccountSyncRuntimeSnapshot>>,
) -> Result<JoinHandle<()>, AccountSyncRuntimeError> {
    let routes = initial_route_map(initial_routes)?;
    Ok(tokio::spawn(run_runtime(
        Arc::downgrade(&app),
        endpoint,
        identity,
        local_device,
        RuntimeInputs {
            routes,
            config,
            connection_rx,
            command_rx,
            snapshots,
        },
    )))
}

fn initial_route_map(
    routes: Vec<AccountSyncRoute>,
) -> Result<BTreeMap<RouteKey, AccountSyncRoute>, AccountSyncRuntimeError> {
    if routes.len() > MAX_ACCOUNT_SYNC_ROUTES {
        return Err(AccountSyncRuntimeError::RouteCapacityExceeded);
    }
    let mut indexed = BTreeMap::new();
    for route in routes {
        if indexed.insert(route.key(), route).is_some() {
            return Err(AccountSyncRuntimeError::DuplicateInitialRoute);
        }
    }
    Ok(indexed)
}

#[derive(Default)]
struct PendingRoutes {
    queue: VecDeque<RouteKey>,
    membership: BTreeSet<RouteKey>,
}

impl PendingRoutes {
    fn queue(&mut self, keys: impl IntoIterator<Item = RouteKey>) {
        for key in keys {
            if self.membership.insert(key) {
                self.queue.push_back(key);
            }
        }
    }

    fn remove(&mut self, key: RouteKey) {
        self.membership.remove(&key);
    }

    fn take(&mut self, routes: &BTreeMap<RouteKey, AccountSyncRoute>) -> Vec<AccountSyncRoute> {
        let mut selected = Vec::with_capacity(MAX_ROUTES_PER_BATCH);
        while selected.len() < MAX_ROUTES_PER_BATCH {
            let Some(key) = self.queue.pop_front() else {
                break;
            };
            if !self.membership.remove(&key) {
                continue;
            }
            if let Some(route) = routes.get(&key) {
                selected.push(route.clone());
            }
        }
        selected
    }
}

struct RuntimeInputs {
    routes: BTreeMap<RouteKey, AccountSyncRoute>,
    config: AccountSyncRuntimeConfig,
    connection_rx: broadcast::Receiver<HubConnectionEvent>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<AccountSyncRuntimeSnapshot>>,
}

async fn run_runtime(
    app: Weak<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    local_device: Arc<DeviceKeyBundle>,
    inputs: RuntimeInputs,
) {
    let RuntimeInputs {
        mut routes,
        config,
        mut connection_rx,
        mut command_rx,
        snapshots,
    } = inputs;
    let mut syncs = JoinSet::<SyncCompletion>::new();
    let mut pending = PendingRoutes::default();
    let mut active_routes = BTreeSet::new();
    let mut last_attempt = BTreeMap::<RouteKey, Instant>::new();
    let mut interval = tokio::time::interval_at(Instant::now() + config.interval, config.interval);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    pending.queue(routes.keys().copied());
    spawn_pending_if_idle(
        &mut syncs,
        &app,
        &endpoint,
        identity,
        &local_device,
        &routes,
        &mut pending,
        &mut active_routes,
        &mut last_attempt,
        AccountSyncTrigger::Startup,
    );

    loop {
        tokio::select! {
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::Upsert { route, reply }) => {
                    let key = route.key();
                    let result = if !routes.contains_key(&key) && routes.len() >= MAX_ACCOUNT_SYNC_ROUTES {
                        Err(AccountSyncRuntimeError::RouteCapacityExceeded)
                    } else {
                        routes.insert(key, *route);
                        // Reconcile doubles as the local-mutation nudge. A no-op sync emits no
                        // account-state notification, so the reciprocal reconciliation stops.
                        pending.queue([key]);
                        spawn_pending_if_idle(
                            &mut syncs,
                            &app,
                            &endpoint,
                            identity,
                            &local_device,
                            &routes,
                            &mut pending,
                            &mut active_routes,
                            &mut last_attempt,
                            AccountSyncTrigger::RouteUpsert,
                        );
                        Ok(())
                    };
                    let _ = reply.send(result);
                }
                Some(RuntimeCommand::Remove { key, reply }) => {
                    pending.remove(key);
                    last_attempt.remove(&key);
                    let _ = reply.send(routes.remove(&key).is_some());
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    syncs.abort_all();
                    while syncs.join_next().await.is_some() {}
                    let _ = reply.send(());
                    return;
                }
                None => return,
            },
            event = connection_rx.recv() => match event {
                Ok(HubConnectionEvent::ConnectionEstablished { remote_id, protocol })
                    if connection_triggers_account_sync(protocol) => {
                    let now = Instant::now();
                    pending.queue(routes.iter().filter_map(|(key, route)| {
                        let cooled_down = last_attempt
                            .get(key)
                            .is_none_or(|attempt| now.duration_since(*attempt) >= config.connection_cooldown);
                        (route.destination.id == remote_id
                            && !active_routes.contains(key)
                            && cooled_down)
                            .then_some(*key)
                    }));
                    spawn_pending_if_idle(
                        &mut syncs,
                        &app,
                        &endpoint,
                        identity,
                        &local_device,
                        &routes,
                        &mut pending,
                        &mut active_routes,
                        &mut last_attempt,
                        AccountSyncTrigger::ConnectionEstablished,
                    );
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = interval.tick() => {
                pending.queue(
                    routes
                        .keys()
                        .filter(|key| !active_routes.contains(key))
                        .copied(),
                );
                spawn_pending_if_idle(
                    &mut syncs,
                    &app,
                    &endpoint,
                    identity,
                    &local_device,
                    &routes,
                    &mut pending,
                    &mut active_routes,
                    &mut last_attempt,
                    AccountSyncTrigger::Interval,
                );
            },
            completion = syncs.join_next(), if !syncs.is_empty() => {
                match completion {
                    Some(Ok(completion)) => {
                        let completed_at = Instant::now();
                        for key in completion.route_keys {
                            active_routes.remove(&key);
                            last_attempt.insert(key, completed_at);
                        }
                        snapshots.send_replace(Some(AccountSyncRuntimeSnapshot {
                            trigger: completion.trigger,
                            report: completion.report,
                        }));
                    }
                    Some(Err(_)) => active_routes.clear(),
                    None => {}
                }
                spawn_pending_if_idle(
                    &mut syncs,
                    &app,
                    &endpoint,
                    identity,
                    &local_device,
                    &routes,
                    &mut pending,
                    &mut active_routes,
                    &mut last_attempt,
                    AccountSyncTrigger::RecoveryCoalesced,
                );
            },
        }
    }
}

const fn connection_triggers_account_sync(protocol: HubProtocol) -> bool {
    matches!(protocol, HubProtocol::ManifestRefresh)
}

#[allow(clippy::too_many_arguments)]
fn spawn_pending_if_idle(
    syncs: &mut JoinSet<SyncCompletion>,
    app: &Weak<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    local_device: &Arc<DeviceKeyBundle>,
    routes: &BTreeMap<RouteKey, AccountSyncRoute>,
    pending: &mut PendingRoutes,
    active_routes: &mut BTreeSet<RouteKey>,
    last_attempt: &mut BTreeMap<RouteKey, Instant>,
    trigger: AccountSyncTrigger,
) {
    if !syncs.is_empty() {
        return;
    }
    let selected = pending.take(routes);
    if selected.is_empty() {
        return;
    }
    let now = Instant::now();
    let route_keys = selected
        .iter()
        .map(AccountSyncRoute::key)
        .collect::<Vec<_>>();
    for route in &selected {
        let key = route.key();
        active_routes.insert(key);
        last_attempt.insert(key, now);
    }
    let app = app.clone();
    let endpoint = endpoint.clone();
    let local_device = Arc::clone(local_device);
    syncs.spawn(async move {
        let report = sync_routes(app, endpoint, identity, local_device, selected).await;
        SyncCompletion {
            trigger,
            report,
            route_keys,
        }
    });
}

struct SyncCompletion {
    trigger: AccountSyncTrigger,
    report: AccountSyncRuntimeReport,
    route_keys: Vec<RouteKey>,
}

async fn sync_routes(
    app: Weak<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    local_device: Arc<DeviceKeyBundle>,
    routes: Vec<AccountSyncRoute>,
) -> AccountSyncRuntimeReport {
    let mut report = AccountSyncRuntimeReport::default();
    let Some(app) = app.upgrade() else {
        report.routes_considered = u32::try_from(routes.len()).unwrap_or(u32::MAX);
        report.failed = report.routes_considered;
        return report;
    };
    let node = LocalDeviceNode::from_runtime_parts(identity, local_device, endpoint);
    for route in routes {
        report.routes_considered = report.routes_considered.saturating_add(1);
        let mut entropy = OsEntropy;
        match app
            .account_sync()
            .sync_peer(
                &node,
                route.destination,
                route.peer_device_id,
                route.peer_device_generation,
                &mut entropy,
            )
            .await
        {
            Ok(_) => report.succeeded = report.succeeded.saturating_add(1),
            Err(_) => report.failed = report.failed.saturating_add(1),
        }
    }
    report
}

#[cfg(test)]
mod tests;
