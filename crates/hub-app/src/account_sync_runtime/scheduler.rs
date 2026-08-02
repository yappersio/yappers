use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    future::Future,
    sync::{Arc, Weak},
    time::Duration,
};

use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{HubConnectionEvent, HubProtocol, IrohEndpoint};
use hub_store::LocalIdentity;
use tokio::{
    sync::{broadcast, mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use crate::{HubApp, LocalDeviceNode, StateInvalidation, StateInvalidationScope};

use super::{
    AccountSyncFailureClass, AccountSyncRoute, AccountSyncRuntimeConfig, AccountSyncRuntimeError,
    AccountSyncRuntimeReport, AccountSyncRuntimeSnapshot, AccountSyncTrigger,
    MAX_ACCOUNT_SYNC_ROUTES, RouteKey, RuntimeCommand,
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
    state_rx: broadcast::Receiver<StateInvalidation>,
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
            state_rx,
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
    state_rx: broadcast::Receiver<StateInvalidation>,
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
        mut state_rx,
        mut command_rx,
        snapshots,
    } = inputs;
    let mut syncs = JoinSet::<SyncCompletion>::new();
    let mut pending = PendingRoutes::default();
    let mut active_routes = BTreeSet::new();
    let mut last_attempt = BTreeMap::<RouteKey, Instant>::new();
    let mut active_trigger = AccountSyncTrigger::Startup;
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
        &mut active_trigger,
        config.attempt_timeout,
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
                            &mut active_trigger,
                            config.attempt_timeout,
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
                        &mut active_trigger,
                        config.attempt_timeout,
                        AccountSyncTrigger::ConnectionEstablished,
                    );
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            invalidation = state_rx.recv() => match invalidation {
                Ok(invalidation)
                    if invalidation.account_id == identity.account_id()
                        && invalidation.scopes.as_slice().iter().any(|scope| {
                            matches!(scope, StateInvalidationScope::AccountProjection)
                        }) =>
                {
                    // Keep one coalesced rerun queued even when this route is currently
                    // syncing. Otherwise an account mutation that lands in-flight is lost
                    // when the active attempt completes from its older snapshot.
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
                        &mut active_trigger,
                        config.attempt_timeout,
                        AccountSyncTrigger::AccountMutation,
                    );
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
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
                        &mut active_trigger,
                        config.attempt_timeout,
                        AccountSyncTrigger::AccountMutation,
                    );
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = interval.tick() => {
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
                    &mut active_trigger,
                    config.attempt_timeout,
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
                    Some(Err(_)) => {
                        let report = runtime_task_failure_report(active_routes.len());
                        active_routes.clear();
                        snapshots.send_replace(Some(AccountSyncRuntimeSnapshot {
                            trigger: active_trigger,
                            report,
                        }));
                    }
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
                    &mut active_trigger,
                    config.attempt_timeout,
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
    active_trigger: &mut AccountSyncTrigger,
    attempt_timeout: Duration,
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
    *active_trigger = trigger;
    let app = app.clone();
    let endpoint = endpoint.clone();
    let local_device = Arc::clone(local_device);
    syncs.spawn(async move {
        let report = sync_routes(
            app,
            endpoint,
            identity,
            local_device,
            selected,
            attempt_timeout,
        )
        .await;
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
    attempt_timeout: Duration,
) -> AccountSyncRuntimeReport {
    let mut report = AccountSyncRuntimeReport::default();
    let Some(app) = app.upgrade() else {
        report.routes_considered = u32::try_from(routes.len()).unwrap_or(u32::MAX);
        report.record_failures(
            AccountSyncFailureClass::RuntimeTask,
            report.routes_considered,
        );
        return report;
    };
    let node = LocalDeviceNode::from_runtime_parts(identity, local_device, endpoint);
    for route in routes {
        report.routes_considered = report.routes_considered.saturating_add(1);
        let mut entropy = OsEntropy;
        match run_with_attempt_timeout(
            attempt_timeout,
            app.account_sync().sync_peer_background(
                &node,
                route.destination,
                route.peer_device_id,
                route.peer_device_generation,
                &mut entropy,
            ),
        )
        .await
        {
            Some(Ok(sync)) => {
                report.documents_processed = report
                    .documents_processed
                    .saturating_add(u32::try_from(sync.documents.len()).unwrap_or(u32::MAX));
                if let Some(core) = sync.documents.first() {
                    report.account_core_applied_changes = report
                        .account_core_applied_changes
                        .saturating_add(core.sync.applied_changes);
                    report.account_core_sent_bytes = report
                        .account_core_sent_bytes
                        .saturating_add(core.sync.sent_bytes);
                    report.account_core_received_bytes = report
                        .account_core_received_bytes
                        .saturating_add(core.sync.received_bytes);
                }
                if sync.disposition == crate::AccountSyncDisposition::Converged {
                    report.succeeded = report.succeeded.saturating_add(1);
                } else {
                    report.deferred = report.deferred.saturating_add(1);
                }
            }
            Some(Err(error)) => {
                if let crate::AccountSyncError::Catalog(catalog) = &error {
                    report.last_catalog_failure = Some(classify_catalog_failure(catalog));
                }
                if let crate::AccountSyncError::DeviceSync(device_sync) = &error {
                    report.last_device_sync_failure =
                        Some(classify_device_sync_failure(device_sync));
                }
                report.record_failure(classify_sync_failure(&error));
            }
            None => report.record_failure(AccountSyncFailureClass::AttemptTimeout),
        }
    }
    report
}

fn classify_catalog_failure(error: &crate::DeviceCatalogError) -> &'static str {
    use crate::DeviceCatalogError;
    use hub_net::DeviceCatalogClientError;

    match error {
        DeviceCatalogError::Network(DeviceCatalogClientError::Connect(_)) => "network_connect",
        DeviceCatalogError::Network(DeviceCatalogClientError::Stream(_)) => "network_stream",
        DeviceCatalogError::Network(DeviceCatalogClientError::Frame(_)) => "network_frame",
        DeviceCatalogError::Network(DeviceCatalogClientError::Resource(_)) => "network_resource",
        DeviceCatalogError::Network(DeviceCatalogClientError::Body(_)) => "network_body",
        DeviceCatalogError::Network(DeviceCatalogClientError::InvalidAuthority) => {
            "network_invalid_authority"
        }
        DeviceCatalogError::Network(DeviceCatalogClientError::Timeout) => "network_timeout",
        DeviceCatalogError::Network(DeviceCatalogClientError::InvalidPagination) => {
            "network_invalid_pagination"
        }
        DeviceCatalogError::AuthorityChanged => "authority_changed",
        DeviceCatalogError::Unauthorized => "unauthorized",
        DeviceCatalogError::InvalidPagination => "invalid_pagination",
        DeviceCatalogError::InvalidPeerGovernanceTarget => "invalid_peer_governance_target",
        DeviceCatalogError::InvalidAccountCore => "invalid_account_core",
        DeviceCatalogError::Store(_) => "document_store",
        DeviceCatalogError::AccountView(_) => "account_view",
        DeviceCatalogError::AccountViewCheckpoint(_) => "account_view_checkpoint",
        DeviceCatalogError::GovernanceStore(_) => "governance_store",
        DeviceCatalogError::TransportBinding(_) => "transport_binding",
        DeviceCatalogError::PairingCatchUp(_) => "pairing_catch_up",
        DeviceCatalogError::ManifestStore(_) => "manifest_store",
        DeviceCatalogError::PeerGovernanceStore(_) => "peer_governance_store",
        DeviceCatalogError::ManifestAuthority(_)
        | DeviceCatalogError::Canonical(_)
        | DeviceCatalogError::FriendIngress(_)
        | DeviceCatalogError::Crypto(_)
        | DeviceCatalogError::Limit(_)
        | DeviceCatalogError::Shape(_)
        | DeviceCatalogError::Descriptor(_)
        | DeviceCatalogError::Entropy(_)
        | DeviceCatalogError::ManifestCatalog(_)
        | DeviceCatalogError::Rebuild(_)
        | DeviceCatalogError::RebuildAccountView(_)
        | DeviceCatalogError::CompleteGovernance(_)
        | DeviceCatalogError::GovernanceManifest(_)
        | DeviceCatalogError::ManifestEvidenceLimit
        | DeviceCatalogError::HubCardEvidenceLimit
        | DeviceCatalogError::HubCardStore(_) => "local_validation",
    }
}

async fn run_with_attempt_timeout<F>(attempt_timeout: Duration, attempt: F) -> Option<F::Output>
where
    F: Future,
{
    tokio::time::timeout(attempt_timeout, attempt).await.ok()
}

fn classify_device_sync_failure(
    error: &crate::sync::DeviceSyncNetworkError,
) -> super::AccountDeviceSyncFailure {
    use super::AccountDeviceSyncFailure;
    use crate::sync::DeviceSyncNetworkError;
    use hub_core::wire::DeviceSyncErrorCode;

    match error {
        DeviceSyncNetworkError::Connect(_) => AccountDeviceSyncFailure::Connect,
        DeviceSyncNetworkError::Stream(_) => AccountDeviceSyncFailure::Stream,
        DeviceSyncNetworkError::Frame(_) => AccountDeviceSyncFailure::Frame,
        DeviceSyncNetworkError::Wire(_) => AccountDeviceSyncFailure::Wire,
        DeviceSyncNetworkError::Document(_) => AccountDeviceSyncFailure::Document,
        DeviceSyncNetworkError::Authority(_) => AccountDeviceSyncFailure::Authority,
        DeviceSyncNetworkError::CatchUp(_) => AccountDeviceSyncFailure::CatchUp,
        DeviceSyncNetworkError::Session(_) => AccountDeviceSyncFailure::Session,
        DeviceSyncNetworkError::RelationshipSession(error) => {
            AccountDeviceSyncFailure::RelationshipSession(
                crate::sync::DeviceSyncErrorDetail::from_relationship_session(error),
            )
        }
        DeviceSyncNetworkError::RelationshipRegistry(_) => {
            AccountDeviceSyncFailure::RelationshipRegistry
        }
        DeviceSyncNetworkError::Store(_) => AccountDeviceSyncFailure::Store,
        DeviceSyncNetworkError::AccountViewCheckpoint(_) => {
            AccountDeviceSyncFailure::AccountViewCheckpoint
        }
        DeviceSyncNetworkError::Rebuild(_) => AccountDeviceSyncFailure::Rebuild,
        DeviceSyncNetworkError::UnexpectedDocument => AccountDeviceSyncFailure::UnexpectedDocument,
        DeviceSyncNetworkError::InvalidTarget => AccountDeviceSyncFailure::InvalidTarget,
        DeviceSyncNetworkError::AuthenticatedEndpointChanged => {
            AccountDeviceSyncFailure::AuthenticatedEndpointChanged
        }
        DeviceSyncNetworkError::UnexpectedRecordKind(_) => {
            AccountDeviceSyncFailure::UnexpectedRecordKind
        }
        DeviceSyncNetworkError::RemoteError { code, .. }
            if *code == DeviceSyncErrorCode::INVALID_OPEN =>
        {
            AccountDeviceSyncFailure::RemoteInvalidOpen
        }
        DeviceSyncNetworkError::RemoteError { code, .. }
            if *code == DeviceSyncErrorCode::UNAUTHORIZED =>
        {
            AccountDeviceSyncFailure::RemoteUnauthorized
        }
        DeviceSyncNetworkError::RemoteError { code, .. }
            if *code == DeviceSyncErrorCode::LIMIT_EXCEEDED =>
        {
            AccountDeviceSyncFailure::RemoteLimitExceeded
        }
        DeviceSyncNetworkError::RemoteError { code, detail }
            if *code == DeviceSyncErrorCode::PROTOCOL =>
        {
            AccountDeviceSyncFailure::RemoteProtocol(*detail)
        }
        DeviceSyncNetworkError::RemoteError { code, .. }
            if *code == DeviceSyncErrorCode::CONFLICT =>
        {
            AccountDeviceSyncFailure::RemoteConflict
        }
        DeviceSyncNetworkError::RemoteError { .. } => AccountDeviceSyncFailure::RemoteInternal,
        DeviceSyncNetworkError::ConnectionTimeout => AccountDeviceSyncFailure::ConnectionTimeout,
    }
}

fn runtime_task_failure_report(active_routes: usize) -> AccountSyncRuntimeReport {
    let mut report = AccountSyncRuntimeReport::default();
    report.routes_considered = u32::try_from(active_routes).unwrap_or(u32::MAX);
    report.record_failures(
        AccountSyncFailureClass::RuntimeTask,
        report.routes_considered,
    );
    report
}

fn classify_sync_failure(error: &crate::AccountSyncError) -> AccountSyncFailureClass {
    use crate::AccountSyncError;

    match error {
        AccountSyncError::AccountNotInitialized
        | AccountSyncError::LocalIdentityMismatch
        | AccountSyncError::ReportOverflow
        | AccountSyncError::ActivityRetentionUnavailable
        | AccountSyncError::Activation(_)
        | AccountSyncError::GovernanceSnapshot(_)
        | AccountSyncError::Governance(_)
        | AccountSyncError::Manifest(_)
        | AccountSyncError::Store(_)
        | AccountSyncError::Document(_)
        | AccountSyncError::TransportBinding(_)
        | AccountSyncError::Limit(_)
        | AccountSyncError::PairingRuntime(_)
        | AccountSyncError::ManifestAuthority(_)
        | AccountSyncError::Rebuild(_)
        | AccountSyncError::RebuildView(_)
        | AccountSyncError::ActivityRetention(_) => AccountSyncFailureClass::LocalState,
        AccountSyncError::PeerBindingUnavailable | AccountSyncError::EndpointHint(_) => {
            AccountSyncFailureClass::RouteUnavailable
        }
        AccountSyncError::PeerNotActive => AccountSyncFailureClass::PeerAuthority,
        AccountSyncError::CatalogDescriptorConflict
        | AccountSyncError::InvalidCatalogEntry
        | AccountSyncError::AccountCoreMissing
        | AccountSyncError::Catalog(_) => AccountSyncFailureClass::Catalog,
        AccountSyncError::PeerGovernanceTargetUnavailable
        | AccountSyncError::PeerGovernanceTargetMismatch
        | AccountSyncError::PeerGovernance(_) => AccountSyncFailureClass::PeerGovernance,
        AccountSyncError::DeviceSync(_) => AccountSyncFailureClass::DeviceSync,
        AccountSyncError::ManifestRefresh(_) => AccountSyncFailureClass::ManifestRefresh,
    }
}

#[cfg(test)]
mod tests;
