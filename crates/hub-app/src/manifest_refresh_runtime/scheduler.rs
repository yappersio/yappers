use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
    time::Duration,
};

use hub_core::{ids::ManifestId, wire::ContactState};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::IrohEndpoint;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
};

use crate::{HubApp, runtime_actor::LocalRecoveryGate};

use super::{
    MAX_MANIFEST_REFRESH_RETRY_ROUTES, ManifestRefreshRetryReport, ManifestRefreshRetryRoute,
    ManifestRefreshRetryRuntimeConfig, ManifestRefreshRetryRuntimeError,
    ManifestRefreshRetrySnapshot, ManifestRefreshRetryTrigger, RouteKey, RuntimeCommand,
};

const MAX_ROUTES_PER_TRIGGER: usize = 4;

/// Failed refreshes of one account in a row before its routes are dropped: the end state,
/// left by the next route change (an upsert arms the account again).
const MAX_REFRESH_ATTEMPTS: u8 = 12;
const REFRESH_RETRY_CAP: Duration = Duration::from_secs(300);

#[derive(Default)]
struct AccountBackoffs(BTreeMap<hub_core::ids::AccountId, (u8, tokio::time::Instant)>);

impl AccountBackoffs {
    /// Records a failed refresh of `account`; says whether it has used up its attempts.
    fn failed(&mut self, account: hub_core::ids::AccountId, base: Duration) -> bool {
        let attempts = self
            .0
            .get(&account)
            .map_or(1, |(attempts, _)| attempts.saturating_add(1));
        let delay = crate::backoff::jittered(
            base.max(Duration::from_secs(1)),
            REFRESH_RETRY_CAP,
            u32::from(attempts),
        );
        self.0
            .insert(account, (attempts, tokio::time::Instant::now() + delay));
        attempts >= MAX_REFRESH_ATTEMPTS
    }

    fn ready(&self, account: hub_core::ids::AccountId) -> bool {
        self.0
            .get(&account)
            .is_none_or(|(_, deadline)| *deadline <= tokio::time::Instant::now())
    }
}

/// Exhaustion is retained separately from successful/terminal retirement.
#[derive(Default)]
struct Recovery {
    exhausted: BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    probe_only: BTreeSet<RouteKey>,
    pending: bool,
    last: Option<RouteKey>,
}
impl Recovery {
    fn rearm(&mut self, routes: &mut BTreeMap<RouteKey, ManifestRefreshRetryRoute>) -> bool {
        self.pending = false;
        let eligible = || {
            self.exhausted
                .iter()
                .filter(|(_, route)| !route.is_contact() || route.require_ticket)
        };
        let key = eligible()
            .find(|(key, _)| self.last.is_none_or(|last| **key > last))
            .or_else(|| eligible().next())
            .map(|(key, _)| *key);
        let Some(key) = key else {
            return false;
        };
        routes.insert(key, self.exhausted.remove(&key).unwrap());
        self.probe_only.insert(key);
        self.last = Some(key);
        true
    }
    fn park(&mut self, routes: &mut BTreeMap<RouteKey, ManifestRefreshRetryRoute>, key: RouteKey) {
        self.probe_only.remove(&key);
        if let Some(route) = routes.remove(&key) {
            // Ticket acquisition also resumes on real foreground/connectivity recovery.
            if !route.is_contact() || route.require_ticket {
                self.exhausted.insert(key, route);
            }
        }
    }
    fn forget_account(&mut self, account: hub_core::ids::AccountId) {
        self.exhausted.retain(|key, _| key.0 != account);
        self.probe_only.retain(|key| key.0 != account);
    }
}

/// The routes of one account, found by range rather than a scan of every route.
fn account_routes(
    routes: &BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    account: hub_core::ids::AccountId,
) -> impl Iterator<Item = RouteKey> + '_ {
    use hub_core::ids::DeviceId;
    routes
        .range(
            (account, DeviceId::from_bytes([0; 32]), 0)
                ..=(account, DeviceId::from_bytes([0xff; 32]), u32::MAX),
        )
        .map(|(key, _)| *key)
}

/// When the next refresh is due by itself: now while an account with routes waits for no
/// backoff, else the earliest backoff; never while there are no routes (code review P1 #11).
fn next_due(
    routes: &BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    backoffs: &AccountBackoffs,
) -> Option<tokio::time::Instant> {
    let mut earliest = None::<tokio::time::Instant>;
    let mut last_account = None;
    for (account, _, _) in routes.keys() {
        if last_account == Some(*account) {
            continue;
        }
        last_account = Some(*account);
        let at = match backoffs.0.get(account) {
            Some((_, deadline)) => *deadline,
            None => return Some(tokio::time::Instant::now()),
        };
        earliest = Some(earliest.map_or(at, |earliest| earliest.min(at)));
    }
    earliest
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    local_device: Arc<DeviceKeyBundle>,
    initial_routes: Vec<ManifestRefreshRetryRoute>,
    config: ManifestRefreshRetryRuntimeConfig,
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
            hints: app.contact_device_hints(),
            routes,
            config,
            command_rx,
            snapshots,
            startup_reply,
        },
    )))
}

fn initial_route_map(
    routes: Vec<ManifestRefreshRetryRoute>,
) -> Result<BTreeMap<RouteKey, ManifestRefreshRetryRoute>, ManifestRefreshRetryRuntimeError> {
    Ok(crate::runtime_actor::index_routes(
        routes,
        MAX_MANIFEST_REFRESH_RETRY_ROUTES,
        ManifestRefreshRetryRoute::key,
    )?)
}

struct RuntimeInputs {
    hints: Arc<super::ContactDeviceHints>,
    routes: BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    config: ManifestRefreshRetryRuntimeConfig,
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
        hints,
        mut routes,
        config,
        mut command_rx,
        snapshots,
        startup_reply,
    } = inputs;
    let mut account_revisions = routes
        .values()
        .map(|route| (route.account_id, 1_u64))
        .collect::<BTreeMap<_, _>>();
    let mut cursor = 0_usize;
    let mut backoffs = AccountBackoffs::default();
    let mut recovery = Recovery::default();
    let mut local_recovery = LocalRecoveryGate::default();
    let mut refreshes = JoinSet::<RefreshCompletion>::new();
    let mut active_accounts = BTreeSet::new();
    let mut hinted = HintedRoutes::default();
    let mut interval_pending = false;
    // Every turn starts the due refreshes with the same state.
    macro_rules! spawn_pending {
        () => {
            spawn_pending_if_idle(
                &mut refreshes,
                &mut active_accounts,
                &app,
                &endpoint,
                &local_device,
                &routes,
                &account_revisions,
                &backoffs,
                &mut cursor,
                &mut interval_pending,
            )
        };
    }
    spawn_refresh(
        &mut refreshes,
        &mut active_accounts,
        app.clone(),
        endpoint.clone(),
        Arc::clone(&local_device),
        select_due_routes(&routes, &mut cursor, &backoffs),
        &account_revisions,
        ManifestRefreshRetryTrigger::Startup,
        Some(startup_reply),
    );

    loop {
        let due = next_due(&routes, &backoffs);
        tokio::select! {
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::ReprobeExhausted { reply }) => {
                    local_recovery.signal();
                    let _ = reply.send(());
                }
                Some(RuntimeCommand::Upsert { route, reply }) => {
                    // A reconcile route for a hinted device makes it an ordinary route.
                    hinted.claim(route.key());
                    let result = upsert(
                        &mut routes,
                        &mut account_revisions,
                        &mut backoffs,
                        &mut recovery,
                        *route,
                    );
                    // Test round #13/#14: a new or changed route (a contact's new device seen
                    // in a packet, say) is refreshed now, not at the next interval tick.
                    let start_now = matches!(result, Ok(true));
                    let _ = reply.send(result.map(|_| ()));
                    if start_now {
                        interval_pending = true;
                        spawn_pending!();
                    }
                }
                Some(RuntimeCommand::Remove { key, reply }) => {
                    hinted.claim(key);
                    let removed = routes.remove(&key).is_some() | recovery.exhausted.remove(&key).is_some();
                    recovery.probe_only.remove(&key);
                    if removed
                        && !active_accounts.contains(&key.0)
                        && account_routes(&routes, key.0).next().is_none()
                        && account_routes(&recovery.exhausted, key.0).next().is_none()
                    {
                        account_revisions.remove(&key.0);
                        backoffs.0.remove(&key.0);
                    }
                    let _ = reply.send(removed);
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    for completion in cancel_refreshes(&mut refreshes).await {
                        finish_completion(
                            &mut routes,
                            &mut account_revisions,
                            &mut backoffs,
                            config.interval,
                            &snapshots,
                            &mut recovery,
                            completion,
                        );
                    }
                    active_accounts.clear();
                    let _ = reply.send(());
                    return;
                }
                None => return,
            },
            // #181: a friend's device this one does not hold reached it: pull from it now.
            () = hints.wake.notified() => {
                let mut start_now = false;
                for hint in hints.take() {
                    let Ok(destination) = hub_net::endpoint_addr_from_id(hint.endpoint) else {
                        continue;
                    };
                    let route = ManifestRefreshRetryRoute::new_for_contact(
                        hint.local,
                        hint.peer,
                        hint.device_id,
                        hint.device_generation,
                        destination,
                    );
                    match hinted.arm(&mut routes, &mut account_revisions, &mut backoffs, &mut recovery, route) {
                        Ok(changed) => start_now |= changed,
                        Err(error) => tracing::debug!(?error, "manifest refresh: a device hint did not fit"),
                    }
                }
                if start_now {
                    interval_pending = true;
                    spawn_pending!();
                }
            },
            () = local_recovery.ready() => {
                recovery.pending = true;
                if refreshes.is_empty() {
                    interval_pending |= recovery.rearm(&mut routes);
                    spawn_pending!();
                }
            },
            () = async {
                match due {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            }, if refreshes.is_empty() => {
                interval_pending = true;
                spawn_pending!();
            },
            completion = refreshes.join_next(), if !refreshes.is_empty() => {
                active_accounts.clear();
                if let Some(Ok(mut completion)) = completion {
                    let ended = hinted.take_ended(&mut completion, &routes);
                    finish_completion(
                        &mut routes,
                        &mut account_revisions,
                        &mut backoffs,
                        config.interval,
                        &snapshots,
                        &mut recovery,
                        completion,
                    );
                    drop_ended_hints(
                        ended,
                        &mut routes,
                        &mut account_revisions,
                        &mut backoffs,
                        &mut recovery,
                    );
                }
                if recovery.pending { interval_pending |= recovery.rearm(&mut routes); }
                spawn_pending!();
            },
        }
    }
}

/// #181: the routes a device hint armed (`super::ContactDeviceHints`). A hint pull is one-shot:
/// after its single attempt, success or failure, its route is dropped, so a device that never
/// becomes listed -- a removed one still dialing in, a bogus device id -- leaves no route, no
/// backoff and no parked entry behind. A hint never touches a route reconcile owns, and a
/// reconcile upsert of a hinted key claims it as an ordinary route.
#[derive(Default)]
struct HintedRoutes(BTreeSet<RouteKey>);

impl HintedRoutes {
    /// Arms `route` for one attempt unless its device already has a route (reconcile's, or an
    /// earlier hint's); whether it starts a refresh now.
    fn arm(
        &mut self,
        routes: &mut BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
        account_revisions: &mut BTreeMap<hub_core::ids::AccountId, u64>,
        backoffs: &mut AccountBackoffs,
        recovery: &mut Recovery,
        route: ManifestRefreshRetryRoute,
    ) -> Result<bool, ManifestRefreshRetryRuntimeError> {
        let key = route.key();
        if routes.contains_key(&key) || recovery.exhausted.contains_key(&key) {
            return Ok(false);
        }
        let changed = upsert(routes, account_revisions, backoffs, recovery, route)?;
        self.0.insert(key);
        Ok(changed)
    }

    /// Reconcile armed or removed `key`: it is no hint's any more.
    fn claim(&mut self, key: RouteKey) {
        self.0.remove(&key);
    }

    /// Takes the hinted routes whose attempt `completion` ended out of it before it is applied,
    /// so their failures put no backoff on the account; and every hinted route of an account it
    /// refreshed. Returns their keys, to drop after the completion.
    fn take_ended(
        &mut self,
        completion: &mut RefreshCompletion,
        routes: &BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    ) -> Vec<RouteKey> {
        let mut ended = Vec::new();
        for list in [
            &mut completion.failed_routes,
            &mut completion.terminal_routes,
        ] {
            list.retain(|route| {
                let key = route.key();
                let hint = self.0.contains(&key) && routes.get(&key) == Some(route);
                if hint {
                    ended.push(key);
                }
                !hint
            });
        }
        if let Some((account, _)) = completion.successful_account {
            ended.extend(self.0.iter().filter(|key| key.0 == account).copied());
        }
        for key in &ended {
            self.0.remove(key);
        }
        ended
    }
}

/// Drops the routes of hints whose one attempt ended, and the account's revision and backoff
/// with its last route.
fn drop_ended_hints(
    ended: Vec<RouteKey>,
    routes: &mut BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    account_revisions: &mut BTreeMap<hub_core::ids::AccountId, u64>,
    backoffs: &mut AccountBackoffs,
    recovery: &mut Recovery,
) {
    for key in ended {
        routes.remove(&key);
        recovery.exhausted.remove(&key);
        recovery.probe_only.remove(&key);
        if account_routes(routes, key.0).next().is_none()
            && account_routes(&recovery.exhausted, key.0).next().is_none()
        {
            account_revisions.remove(&key.0);
            backoffs.0.remove(&key.0);
        }
    }
}

/// Arms `route`, replacing the one of its device; whether it is new or changed, which starts
/// a refresh now. One parked as exhausted and unchanged stays parked.
fn upsert(
    routes: &mut BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    account_revisions: &mut BTreeMap<hub_core::ids::AccountId, u64>,
    backoffs: &mut AccountBackoffs,
    recovery: &mut Recovery,
    route: ManifestRefreshRetryRoute,
) -> Result<bool, ManifestRefreshRetryRuntimeError> {
    let prior = routes
        .get(&route.key())
        .or_else(|| recovery.exhausted.get(&route.key()));
    let changed = prior != Some(&route);
    if !changed && recovery.exhausted.contains_key(&route.key()) {
        return Ok(false);
    }
    if prior.is_none()
        && routes.len() + recovery.exhausted.len() >= MAX_MANIFEST_REFRESH_RETRY_ROUTES
    {
        return Err(ManifestRefreshRetryRuntimeError::RouteCapacityExceeded);
    }
    if changed {
        recovery.exhausted.remove(&route.key());
        recovery.probe_only.remove(&route.key());
        backoffs.0.remove(&route.account_id);
    }
    let revision = account_revisions
        .get(&route.account_id)
        .copied()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(ManifestRefreshRetryRuntimeError::RouteRevisionExhausted)?;
    account_revisions.insert(route.account_id, revision);
    routes.insert(route.key(), route);
    Ok(changed)
}

/// Shutdown cancels the in-flight refresh instead of draining it: one refresh can dial
/// several unreachable devices in turn, and the endpoint closes only after this returns. A
/// cancelled refresh stops at an await point, exactly as its per-device timeout drops it.
/// Its store work runs in `spawn_blocking` jobs, which an abort does not stop: shutdown
/// waits those out, so no write lands after it replied. Refreshes that already finished
/// are still returned.
async fn cancel_refreshes(refreshes: &mut JoinSet<RefreshCompletion>) -> Vec<RefreshCompletion> {
    refreshes.abort_all();
    let mut finished = Vec::new();
    while let Some(completion) = refreshes.join_next().await {
        if let Ok(completion) = completion {
            finished.push(completion);
        }
    }
    crate::manifest_refresh::drain_manifest_refresh_blocking_jobs().await;
    finished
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

fn select_due_routes(
    routes: &BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    cursor: &mut usize,
    backoffs: &AccountBackoffs,
) -> Vec<ManifestRefreshRetryRoute> {
    let due = routes
        .iter()
        .filter(|(_, route)| backoffs.ready(route.account_id))
        .map(|(key, route)| (*key, route.clone()))
        .collect();
    select_routes(&due, cursor)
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
    backoffs: &AccountBackoffs,
    cursor: &mut usize,
    interval_pending: &mut bool,
) {
    if !refreshes.is_empty() {
        return;
    }
    if std::mem::take(interval_pending) {
        let interval_routes = select_due_routes(routes, cursor, backoffs);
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
        let (report, successful_account, failed_routes, terminal_routes, deferred_routes) =
            refresh_routes(app, endpoint, local_device, routes).await;
        RefreshCompletion {
            trigger,
            report,
            failed_routes,
            terminal_routes,
            deferred_routes,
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
    failed_routes: Vec<ManifestRefreshRetryRoute>,
    deferred_routes: Vec<ManifestRefreshRetryRoute>,
    /// Routes whose contact is gone: they end at once.
    terminal_routes: Vec<ManifestRefreshRetryRoute>,
    reply: Option<
        oneshot::Sender<Result<ManifestRefreshRetryReport, ManifestRefreshRetryRuntimeError>>,
    >,
}

fn finish_completion(
    routes: &mut BTreeMap<RouteKey, ManifestRefreshRetryRoute>,
    account_revisions: &mut BTreeMap<hub_core::ids::AccountId, u64>,
    backoffs: &mut AccountBackoffs,
    base: Duration,
    snapshots: &watch::Sender<Option<ManifestRefreshRetrySnapshot>>,
    recovery: &mut Recovery,
    completion: RefreshCompletion,
) {
    let mut touched = BTreeSet::new();
    for route in &completion.terminal_routes {
        if routes.get(&route.key()) == Some(route) {
            routes.remove(&route.key());
            recovery.exhausted.remove(&route.key());
            recovery.probe_only.remove(&route.key());
            touched.insert(route.account_id);
        }
    }
    for route in &completion.deferred_routes {
        if routes.get(&route.key()) == Some(route) {
            let now = tokio::time::Instant::now();
            let (_, until) = backoffs.0.entry(route.account_id).or_insert((0, now));
            *until = (*until).max(now + Duration::from_secs(1));
        }
    }
    let failed_accounts = completion
        .failed_routes
        .iter()
        .filter(|route| routes.get(&route.key()) == Some(*route))
        .map(|route| route.account_id)
        .collect::<BTreeSet<_>>();
    for account in failed_accounts {
        touched.insert(account);
        if backoffs.failed(account, base) {
            tracing::warn!(
                peer = ?account,
                attempts = MAX_REFRESH_ATTEMPTS,
                "manifest authority refresh: giving up until the contact's route changes"
            );
            for key in account_routes(routes, account).collect::<Vec<_>>() {
                recovery.park(routes, key);
            }
        }
    }
    for route in &completion.failed_routes {
        if recovery.probe_only.contains(&route.key()) && routes.get(&route.key()) == Some(route) {
            recovery.park(routes, route.key());
        }
    }
    if let Some((account, _)) = completion.successful_account {
        touched.insert(account);
        recovery.forget_account(account);
        backoffs.0.remove(&account);
    }
    if let Some((account_id, observed_revision)) = completion.successful_account
        && account_revisions.get(&account_id) == Some(&observed_revision)
    {
        for key in account_routes(routes, account_id).collect::<Vec<_>>() {
            routes.remove(&key);
        }
    }
    // Only the accounts this completion touched can have lost their last route.
    for account in touched {
        if account_routes(routes, account).next().is_none()
            && account_routes(&recovery.exhausted, account)
                .next()
                .is_none()
        {
            account_revisions.remove(&account);
            backoffs.0.remove(&account);
        }
    }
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
) -> (
    ManifestRefreshRetryReport,
    Option<hub_core::ids::AccountId>,
    Vec<ManifestRefreshRetryRoute>,
    Vec<ManifestRefreshRetryRoute>,
    Vec<ManifestRefreshRetryRoute>,
) {
    let mut report = ManifestRefreshRetryReport::default();
    let Some(app) = app.upgrade() else {
        report.routes_considered = u32::try_from(routes.len()).unwrap_or(u32::MAX);
        report.failed = report.routes_considered;
        return (report, None, routes, Vec::new(), Vec::new());
    };
    let mut successful_account = None;
    let mut failed_routes = Vec::new();
    let mut terminal_routes = Vec::new();
    let mut deferred_routes = Vec::new();
    for route in routes {
        report.routes_considered = report.routes_considered.saturating_add(1);
        let mut entropy = OsEntropy;
        match refresh_route(&app, &endpoint, &local_device, &route, &mut entropy).await {
            Ok((manifest_id, ticket_pending)) => {
                report.succeeded = 1;
                report.manifest_id = Some(manifest_id);
                if ticket_pending {
                    failed_routes.push(route);
                } else {
                    successful_account = Some(route.account_id);
                }
                break;
            }
            Err(RefreshRouteError::ContactUnavailable) => {
                tracing::info!(
                    peer = ?route.account_id,
                    "manifest authority refresh: the contact is gone; its route ends"
                );
                report.failed = report.failed.saturating_add(1);
                terminal_routes.push(route);
            }
            Err(RefreshRouteError::ManifestRefresh(error)) if error.concurrent_write() => {
                tracing::debug!(peer = ?route.account_id, "manifest refresh deferred during an account write");
                deferred_routes.push(route);
            }
            Err(error) => {
                tracing::warn!(peer = ?route.account_id, ?error, "manifest authority refresh failed");
                report.failed = report.failed.saturating_add(1);
                failed_routes.push(route);
            }
        }
    }
    drop(app);
    (
        report,
        successful_account,
        failed_routes,
        terminal_routes,
        deferred_routes,
    )
}

#[derive(Debug, thiserror::Error)]
enum RefreshRouteError {
    #[error(transparent)]
    ManifestRefresh(#[from] crate::ManifestRefreshNetworkError),
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    RebuildView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    InlineImport(#[from] crate::ImportHubCardError),
    #[error(transparent)]
    BootstrapImport(#[from] crate::HubCardBootstrapImportError),
    #[error("contact authority refresh no longer has a current contact route")]
    ContactUnavailable,
}

async fn refresh_route(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    local_device: &DeviceKeyBundle,
    route: &ManifestRefreshRetryRoute,
    entropy: &mut OsEntropy,
) -> Result<(ManifestId, bool), RefreshRouteError> {
    if route.local_account == route.account_id {
        return app
            .manifest_refresh()
            .refresh_same_account(
                endpoint,
                route.destination.clone(),
                route.account_id,
                local_device,
                route.responder_device_id,
                route.responder_device_generation,
                entropy,
            )
            .await
            .map(|refreshed| (refreshed.durable.manifest_id, false))
            .map_err(RefreshRouteError::from);
    }
    let view = app.current_view(route.local_account)?;
    let contact = view
        .contact(route.account_id)
        .ok_or(RefreshRouteError::ContactUnavailable)?;
    if contact.state == ContactState::ACCEPTED {
        let refreshed = app
            .manifest_refresh()
            .refresh_accepted_contact_any_device(
                endpoint,
                route.local_account,
                local_device,
                route.account_id,
                Some((
                    route.responder_device_id,
                    route.responder_device_generation,
                    route.destination.clone(),
                )),
                entropy,
            )
            .await
            .map(|refreshed| refreshed.durable.manifest_id())
            .map_err(RefreshRouteError::from)?;
        let repo = app.store().mailbox();
        let ticket_pending = route.require_ticket
            && repo
                .needs_ticket_refresh(route.local_account, route.account_id)
                .map_err(|_| RefreshRouteError::ContactUnavailable)?;
        return Ok((refreshed, ticket_pending));
    }
    if contact.state != ContactState::PENDING {
        return Err(RefreshRouteError::ContactUnavailable);
    }
    let snapshot = app
        .store()
        .hub_cards()
        .current(route.account_id)?
        .ok_or(RefreshRouteError::ContactUnavailable)?;
    let card = snapshot
        .cards()
        .iter()
        .find(|card| {
            card.unsigned.signer_device_id == route.responder_device_id
                && card.unsigned.signer_device_generation == route.responder_device_generation
        })
        .ok_or(RefreshRouteError::ContactUnavailable)?;
    let imported = if card.unsigned.inline_manifest_proof.is_some() {
        app.import_inline_contact_hub_card(route.local_account, card)?
    } else {
        app.import_hub_card_via_bootstrap(endpoint, card).await?
    };
    app.notify_network_route_peer_changed(route.local_account, route.account_id);
    Ok((imported.manifest().manifest_id, false))
}

#[cfg(test)]
mod tests;
