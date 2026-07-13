use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Weak},
};

use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{HubConnectionEvent, IrohEndpoint};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
};

use crate::HubApp;

use super::{
    MAX_MANIFEST_REFRESH_RETRY_ROUTES, ManifestRefreshRetryReport, ManifestRefreshRetryRoute,
    ManifestRefreshRetryRuntimeConfig, ManifestRefreshRetryRuntimeError,
    ManifestRefreshRetrySnapshot, ManifestRefreshRetryTrigger, RouteKey, RuntimeCommand,
};

const MAX_ROUTES_PER_TRIGGER: usize = 4;

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    local_device: Arc<DeviceKeyBundle>,
    initial_routes: Vec<ManifestRefreshRetryRoute>,
    config: ManifestRefreshRetryRuntimeConfig,
    connection_rx: broadcast::Receiver<HubConnectionEvent>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<ManifestRefreshRetrySnapshot>>,
    startup_reply: oneshot::Sender<
        Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError>,
    >,
) -> Result<JoinHandle<()>, ManifestRefreshRetryRuntimeError> {
    let routes = initial_route_map(initial_routes)?;
    Ok(tokio::spawn(run_runtime(
        Arc::downgrade(&app),
        endpoint,
        local_device,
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
    routes: Vec<ManifestRefreshRetryRoute>,
) -> Result<BTreeMap<RouteKey, ManifestRefreshRetryRoute>, ManifestRefreshRetryRuntimeError> {
    if routes.len() > MAX_MANIFEST_REFRESH_RETRY_ROUTES {
        return Err(ManifestRefreshRetryRuntimeError::RouteCapacityExceeded);
    }
    let mut indexed = BTreeMap::new();
    for route in routes {
        if indexed.insert(route.key(), route).is_some() {
            return Err(ManifestRefreshRetryRuntimeError::DuplicateInitialRoute);
        }
    }
    Ok(indexed)
}

#[derive(Default)]
struct PendingTriggers {
    recovery: VecDeque<RouteKey>,
    membership: BTreeSet<RouteKey>,
    interval: bool,
}

impl PendingTriggers {
    fn queue_recovery(&mut self, keys: impl IntoIterator<Item = RouteKey>) {
        for key in keys {
            if self.membership.insert(key) {
                self.recovery.push_back(key);
            }
        }
    }

    fn take_recovery(
        &mut self,
        routes: &BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    ) -> Vec<ManifestRefreshRetryRoute> {
        let mut selected = Vec::with_capacity(MAX_ROUTES_PER_TRIGGER);
        while selected.len() < MAX_ROUTES_PER_TRIGGER {
            let Some(key) = self.recovery.pop_front() else {
                break;
            };
            self.membership.remove(&key);
            if let Some(route) = routes.get(&key) {
                selected.push(route.clone());
            }
        }
        selected
    }
}

struct RuntimeInputs {
    routes: BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    config: ManifestRefreshRetryRuntimeConfig,
    connection_rx: broadcast::Receiver<HubConnectionEvent>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<ManifestRefreshRetrySnapshot>>,
    startup_reply:
        oneshot::Sender<Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError>>,
}

async fn run_runtime(
    app: Weak<HubApp>,
    endpoint: IrohEndpoint,
    local_device: Arc<DeviceKeyBundle>,
    inputs: RuntimeInputs,
) {
    let RuntimeInputs {
        mut routes,
        config,
        mut connection_rx,
        mut command_rx,
        snapshots,
        startup_reply,
    } = inputs;
    let mut account_revisions = routes
        .values()
        .map(|route| (route.account_id, 1_u64))
        .collect::<BTreeMap<_, _>>();
    let mut cursor = 0_usize;
    let mut refreshes = JoinSet::<RefreshCompletion>::new();
    let mut active_accounts = BTreeSet::new();
    let mut pending = PendingTriggers::default();
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + config.interval,
        config.interval,
    );
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    spawn_refresh(
        &mut refreshes,
        &mut active_accounts,
        app.clone(),
        endpoint.clone(),
        Arc::clone(&local_device),
        select_routes(&routes, &mut cursor),
        &account_revisions,
        ManifestRefreshRetryTrigger::Startup,
        Some(startup_reply),
    );

    loop {
        tokio::select! {
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::Upsert { route, reply }) => {
                    let result = if !routes.contains_key(&route.key())
                        && routes.len() >= MAX_MANIFEST_REFRESH_RETRY_ROUTES
                    {
                        Err(ManifestRefreshRetryRuntimeError::RouteCapacityExceeded)
                    } else {
                        account_revisions
                            .get(&route.account_id)
                            .copied()
                            .unwrap_or(0)
                            .checked_add(1)
                            .ok_or(ManifestRefreshRetryRuntimeError::RouteRevisionExhausted)
                            .map(|revision| {
                                account_revisions.insert(route.account_id, revision);
                                routes.insert(route.key(), *route);
                            })
                    };
                    let _ = reply.send(result);
                }
                Some(RuntimeCommand::Remove { key, reply }) => {
                    let removed = routes.remove(&key).is_some();
                    if removed
                        && !active_accounts.contains(&key.0)
                        && !routes.keys().any(|(account_id, _, _)| *account_id == key.0)
                    {
                        account_revisions.remove(&key.0);
                    }
                    let _ = reply.send(removed);
                }
                Some(RuntimeCommand::RefreshNow { reply }) => {
                    if refreshes.is_empty() {
                        spawn_refresh(
                            &mut refreshes,
                            &mut active_accounts,
                            app.clone(),
                            endpoint.clone(),
                            Arc::clone(&local_device),
                            select_routes(&routes, &mut cursor),
                            &account_revisions,
                            ManifestRefreshRetryTrigger::Manual,
                            Some(reply),
                        );
                    } else {
                        let _ = reply.send(Err(ManifestRefreshRetryRuntimeError::RuntimeBusy));
                    }
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    while let Some(completion) = refreshes.join_next().await {
                        if let Ok(completion) = completion {
                            finish_completion(
                                &mut routes,
                                &mut account_revisions,
                                &snapshots,
                                completion,
                            );
                        }
                    }
                    active_accounts.clear();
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
                        &mut refreshes,
                        &mut active_accounts,
                        &app,
                        &endpoint,
                        &local_device,
                        &routes,
                        &account_revisions,
                        &mut cursor,
                        &mut pending,
                        ManifestRefreshRetryTrigger::ConnectionEstablished,
                    );
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    pending.queue_recovery(routes.keys().copied());
                    spawn_pending_if_idle(
                        &mut refreshes,
                        &mut active_accounts,
                        &app,
                        &endpoint,
                        &local_device,
                        &routes,
                        &account_revisions,
                        &mut cursor,
                        &mut pending,
                        ManifestRefreshRetryTrigger::ConnectionEventsLagged,
                    );
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = interval.tick() => {
                pending.interval = true;
                spawn_pending_if_idle(
                    &mut refreshes,
                    &mut active_accounts,
                    &app,
                    &endpoint,
                    &local_device,
                    &routes,
                    &account_revisions,
                    &mut cursor,
                    &mut pending,
                    ManifestRefreshRetryTrigger::RecoveryCoalesced,
                );
            },
            completion = refreshes.join_next(), if !refreshes.is_empty() => {
                active_accounts.clear();
                if let Some(Ok(completion)) = completion {
                    finish_completion(
                        &mut routes,
                        &mut account_revisions,
                        &snapshots,
                        completion,
                    );
                }
                spawn_pending_if_idle(
                    &mut refreshes,
                    &mut active_accounts,
                    &app,
                    &endpoint,
                    &local_device,
                    &routes,
                    &account_revisions,
                    &mut cursor,
                    &mut pending,
                    ManifestRefreshRetryTrigger::RecoveryCoalesced,
                );
            },
        }
    }
}

fn select_routes(
    routes: &BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    cursor: &mut usize,
) -> Vec<ManifestRefreshRetryRoute> {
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
    refreshes: &mut JoinSet<RefreshCompletion>,
    active_accounts: &mut BTreeSet<hub_core::ids::AccountId>,
    app: &Weak<HubApp>,
    endpoint: &IrohEndpoint,
    local_device: &Arc<DeviceKeyBundle>,
    routes: &BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    account_revisions: &BTreeMap<hub_core::ids::AccountId, u64>,
    cursor: &mut usize,
    pending: &mut PendingTriggers,
    recovery_trigger: ManifestRefreshRetryTrigger,
) {
    if !refreshes.is_empty() {
        return;
    }
    let recovery = pending.take_recovery(routes);
    if !recovery.is_empty() {
        spawn_refresh(
            refreshes,
            active_accounts,
            app.clone(),
            endpoint.clone(),
            Arc::clone(local_device),
            recovery,
            account_revisions,
            recovery_trigger,
            None,
        );
    } else if std::mem::take(&mut pending.interval) {
        let interval_routes = select_routes(routes, cursor);
        if !interval_routes.is_empty() {
            spawn_refresh(
                refreshes,
                active_accounts,
                app.clone(),
                endpoint.clone(),
                Arc::clone(local_device),
                interval_routes,
                account_revisions,
                ManifestRefreshRetryTrigger::Interval,
                None,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_refresh(
    refreshes: &mut JoinSet<RefreshCompletion>,
    active_accounts: &mut BTreeSet<hub_core::ids::AccountId>,
    app: Weak<HubApp>,
    endpoint: IrohEndpoint,
    local_device: Arc<DeviceKeyBundle>,
    routes: Vec<ManifestRefreshRetryRoute>,
    account_revisions: &BTreeMap<hub_core::ids::AccountId, u64>,
    trigger: ManifestRefreshRetryTrigger,
    reply: Option<
        oneshot::Sender<Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError>>,
    >,
) {
    debug_assert!(routes.len() <= MAX_ROUTES_PER_TRIGGER);
    active_accounts.clear();
    active_accounts.extend(routes.iter().map(|route| route.account_id));
    let observed_revisions = routes
        .iter()
        .filter_map(|route| {
            account_revisions
                .get(&route.account_id)
                .map(|revision| (route.account_id, *revision))
        })
        .collect::<BTreeMap<_, _>>();
    refreshes.spawn(async move {
        let (report, successful_account) =
            refresh_routes(app, endpoint, local_device, routes).await;
        RefreshCompletion {
            trigger,
            report,
            successful_account: successful_account.and_then(|account_id| {
                observed_revisions
                    .get(&account_id)
                    .map(|revision| (account_id, *revision))
            }),
            reply,
        }
    });
}

struct RefreshCompletion {
    trigger: ManifestRefreshRetryTrigger,
    report: ManifestRefreshRetryReport,
    successful_account: Option<(hub_core::ids::AccountId, u64)>,
    reply: Option<
        oneshot::Sender<Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError>>,
    >,
}

fn finish_completion(
    routes: &mut BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    account_revisions: &mut BTreeMap<hub_core::ids::AccountId, u64>,
    snapshots: &watch::Sender<Option<ManifestRefreshRetrySnapshot>>,
    completion: RefreshCompletion,
) {
    if let Some((account_id, observed_revision)) = completion.successful_account
        && account_revisions.get(&account_id) == Some(&observed_revision)
    {
        routes.retain(|(route_account, _, _), _| *route_account != account_id);
    }
    account_revisions.retain(|account_id, _| {
        routes
            .keys()
            .any(|(route_account, _, _)| route_account == account_id)
    });
    snapshots.send_replace(Some(ManifestRefreshRetrySnapshot {
        trigger: completion.trigger,
        report: completion.report,
    }));
    if let Some(reply) = completion.reply {
        let _ = reply.send(Ok(completion.report));
    }
}

async fn refresh_routes(
    app: Weak<HubApp>,
    endpoint: IrohEndpoint,
    local_device: Arc<DeviceKeyBundle>,
    routes: Vec<ManifestRefreshRetryRoute>,
) -> (ManifestRefreshRetryReport, Option<hub_core::ids::AccountId>) {
    let mut report = ManifestRefreshRetryReport::default();
    let Some(app) = app.upgrade() else {
        report.routes_considered = u32::try_from(routes.len()).unwrap_or(u32::MAX);
        report.failed = report.routes_considered;
        return (report, None);
    };
    let mut successful_account = None;
    for route in routes {
        report.routes_considered = report.routes_considered.saturating_add(1);
        let mut entropy = OsEntropy;
        match app
            .manifest_refresh()
            .refresh_same_account(
                &endpoint,
                route.destination,
                route.account_id,
                &local_device,
                route.responder_device_id,
                route.responder_device_generation,
                &mut entropy,
            )
            .await
        {
            Ok(refreshed) => {
                report.succeeded = 1;
                report.manifest_id = Some(refreshed.durable.manifest_id);
                successful_account = Some(route.account_id);
                break;
            }
            Err(_) => report.failed = report.failed.saturating_add(1),
        }
    }
    drop(app);
    (report, successful_account)
}

#[cfg(test)]
mod tests;
