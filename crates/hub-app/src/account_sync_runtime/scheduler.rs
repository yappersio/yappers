//! When this device syncs its account with each sibling (P-SIBLING-SYNC,
//! `docs/design/proposals/P-SIBLING-SYNC.md`): event-driven wakes, a pull on every wake, and a
//! slow anti-entropy pass as the safety net.
//!
//! - A pass with a sibling is an exchange: whichever device starts it, both end with the
//!   union. So a change made here reaches an online sibling by this device starting a pass
//!   with it.
//! - **Wakes.** A change of the local account view (`AccountProjection`, whether authored
//!   here or brought by another sibling's pass) wakes every route; so does a sibling that
//!   showed it holds what this device can only take by pulling
//!   (`HubApp::wake_account_sync_from_sibling`: it asked under a manifest this device does
//!   not hold, or pushed a relationship lane this device holds no evidence for). A woken
//!   route starts [`WAKE_DEBOUNCE`] after the burst's first wake, whatever idle or failure
//!   delay it was waiting out; a woken route whose last pass failed waits until
//!   [`FAILED_ROUTE_WAKE_SPACING`] after that pass started, so changes made while a sibling
//!   is unreachable dial it at most that often; and a route woken by a sibling starts no
//!   sooner than [`SIBLING_WAKE_SPACING`] after its last pass started, so a peer repeating
//!   such requests cannot make this device pull more often. A wake is never lost: one that
//!   lands while its route runs queues a rerun.
//! - **Coalescing.** One pass per route runs at a time, and at most one rerun stays queued
//!   behind it, however many wakes land meanwhile: a burst of changes takes at most two
//!   passes per route.
//! - **Only failures back off**: [`FAILURE_RETRY_BASE`] doubled per consecutive failure up to
//!   [`FAILURE_RETRY_CAP`], with a per-route spread. A pass that did not fail clears it.
//! - **Anti-entropy.** A pass that found nothing to exchange leaves the route idle until the
//!   next anti-entropy pass ([`idle_resync_delay`]: ten intervals, at most five minutes, and
//!   never longer after more quiet passes). Wakes never wait for it; it only catches what no
//!   wake announced. An idle route costs one catalog exchange per that delay and no work per
//!   change ever made.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    future::Future,
    sync::{Arc, Weak},
    time::Duration,
};

use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::IrohEndpoint;
use hub_store::LocalIdentity;
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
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
/// The wait before the first retry of a failed pass; each further consecutive failure doubles
/// it, up to [`FAILURE_RETRY_CAP`].
const FAILURE_RETRY_BASE: Duration = Duration::from_secs(2);
const FAILURE_RETRY_CAP: Duration = Duration::from_secs(300);
/// How long after the first wake of a burst a woken route starts its pass, so the burst takes
/// one pass.
const WAKE_DEBOUNCE: Duration = Duration::from_millis(250);
/// The least time between the start of a route's failed pass and a pass a wake starts.
const FAILED_ROUTE_WAKE_SPACING: Duration = Duration::from_secs(5);
/// The least time between the starts of two passes siblings' wakes start on one route.
const SIBLING_WAKE_SPACING: Duration = Duration::from_secs(5);

static PASS_FAILURE_WARNINGS: crate::account_sync::WarnRateLimit<(
    AccountSyncFailureClass,
    &'static str,
)> = crate::account_sync::WarnRateLimit::new();

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    local_device: Arc<DeviceKeyBundle>,
    initial_routes: Vec<AccountSyncRoute>,
    config: AccountSyncRuntimeConfig,
    state_rx: broadcast::Receiver<StateInvalidation>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<AccountSyncRuntimeSnapshot>>,
    observation_actor: Arc<crate::device_connection_observations::ObservationActor>,
) -> Result<JoinHandle<()>, AccountSyncRuntimeError> {
    let routes = initial_route_map(initial_routes)?;
    let sibling_wakes = app.subscribe_account_sync_wakes();
    Ok(tokio::spawn(run_runtime(
        Arc::downgrade(&app),
        endpoint,
        identity,
        local_device,
        RuntimeInputs {
            routes,
            config,
            state_rx,
            sibling_wakes,
            command_rx,
            snapshots,
            observation_actor,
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

/// The anti-entropy delay of a route whose last pass found nothing to exchange: ten
/// intervals, at most five minutes, and never less than one interval. Fixed: quiet passes
/// never lengthen it.
fn idle_resync_delay(interval: Duration) -> Duration {
    interval
        .saturating_mul(10)
        .min(Duration::from_secs(300))
        .max(interval)
}

/// The wait before retrying a route after its `attempts`th consecutive failed pass, spread
/// per route by up to a quarter, so siblings that failed together do not retry in step.
fn failure_retry_delay(key: RouteKey, attempts: u8) -> Duration {
    let delay = crate::backoff::capped_doubling(
        u32::from(attempts),
        FAILURE_RETRY_BASE,
        8,
        FAILURE_RETRY_CAP,
    );
    let sample = u32::from_le_bytes(
        key.1.as_bytes()[..4]
            .try_into()
            .expect("device id is 32 bytes"),
    );
    let spread_ms = u64::try_from(delay.as_millis() / 4).unwrap_or(u64::MAX);
    let jitter_ms =
        u64::from(sample.wrapping_add(u32::from(attempts))) % spread_ms.saturating_add(1);
    delay
        .saturating_add(Duration::from_millis(jitter_ms))
        .min(FAILURE_RETRY_CAP)
}

/// A wake of a route: the earliest start of its pass, and what woke it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Wake {
    at: Instant,
    trigger: AccountSyncTrigger,
}

#[derive(Default)]
struct PendingRoutes {
    queue: VecDeque<RouteKey>,
    membership: BTreeSet<RouteKey>,
    /// Consecutive failed passes and the earliest retry.
    failures: BTreeMap<RouteKey, (u8, Instant)>,
    /// The next anti-entropy pass of a route whose last pass found nothing to exchange.
    idle_until: BTreeMap<RouteKey, Instant>,
    /// Woken routes: a wake's start replaces the idle and failure delays.
    woken: BTreeMap<RouteKey, Wake>,
    /// When each route's last pass started.
    last_started: BTreeMap<RouteKey, Instant>,
    /// When each route's last pass a sibling's wake started began.
    last_sibling_started: BTreeMap<RouteKey, Instant>,
    activity_generations: BTreeMap<RouteKey, u64>,
    /// #34: routes to inactive siblings (`own_devices`) whose pass failed: no retries and no
    /// wakes until the sibling is seen again or the network restarts.
    parked: BTreeSet<RouteKey>,
}

impl PendingRoutes {
    fn queue(&mut self, keys: impl IntoIterator<Item = RouteKey>) {
        for key in keys {
            if !self.parked.contains(&key) && self.membership.insert(key) {
                self.queue.push_back(key);
            }
        }
    }

    fn remove(&mut self, key: RouteKey) {
        self.parked.remove(&key);
        self.membership.remove(&key);
        self.failures.remove(&key);
        self.idle_until.remove(&key);
        self.woken.remove(&key);
        self.last_started.remove(&key);
        self.last_sibling_started.remove(&key);
        self.activity_generations.remove(&key);
    }

    /// The route's destination changed: nothing it waited for still applies.
    fn succeeded(&mut self, key: RouteKey) {
        self.failures.remove(&key);
        self.woken.remove(&key);
        self.reset_idle(key);
    }

    fn activity_generation(&self, key: RouteKey) -> u64 {
        self.activity_generations.get(&key).copied().unwrap_or(0)
    }

    fn reset_idle(&mut self, key: RouteKey) {
        self.idle_until.remove(&key);
        let generation = self.activity_generations.entry(key).or_default();
        *generation = generation.wrapping_add(1);
    }

    /// Wakes `key` and queues it: its pass starts [`WAKE_DEBOUNCE`] after `not_before` (or
    /// at an earlier wake of the same burst, which starts after it too), whatever idle or
    /// failure delay it waited out; but no sooner than [`FAILED_ROUTE_WAKE_SPACING`] after the
    /// start of its last pass when that pass failed, nor, when a sibling woke it,
    /// [`SIBLING_WAKE_SPACING`] after the start of the last pass a sibling's wake started. A
    /// sibling that pushed what this device must pull is pulled from at once after this
    /// device's own passes, yet cannot make it pull more often than that spacing.
    fn wake(&mut self, key: RouteKey, not_before: Instant, trigger: AccountSyncTrigger) {
        if self.parked.contains(&key) {
            return;
        }
        self.reset_idle(key);
        let mut at = not_before + WAKE_DEBOUNCE;
        if self.failures.contains_key(&key)
            && let Some(started) = self.last_started.get(&key)
        {
            at = at.max(*started + FAILED_ROUTE_WAKE_SPACING);
        }
        if trigger == AccountSyncTrigger::SiblingAhead
            && let Some(started) = self.last_sibling_started.get(&key)
        {
            at = at.max(*started + SIBLING_WAKE_SPACING);
        }
        self.woken
            .entry(key)
            .and_modify(|wake| {
                if at < wake.at {
                    *wake = Wake { at, trigger };
                }
            })
            .or_insert(Wake { at, trigger });
        self.queue([key]);
    }

    /// An explicit request for a pass now (a route upsert), queued at once: the pass covers
    /// any wake still waiting for its debounce or spacing. A failure backoff still holds it.
    fn prompt(&mut self, key: RouteKey) {
        if self.parked.contains(&key) {
            return;
        }
        self.reset_idle(key);
        if !self.failures.contains_key(&key) {
            self.woken.remove(&key);
        }
        self.queue([key]);
    }

    fn completed(&mut self, key: RouteKey, generation: u64, idle: bool, interval: Duration) {
        self.failures.remove(&key);
        // A mutation/upsert queued in flight belongs to a newer activity
        // generation. Its rerun must not inherit the old pass's idle delay.
        if self.activity_generation(key) != generation {
            return;
        }
        if idle {
            self.idle_until
                .insert(key, Instant::now() + idle_resync_delay(interval));
        } else {
            self.reset_idle(key);
        }
    }

    fn ready_at(&self, key: RouteKey) -> Option<Instant> {
        let delayed = self
            .failures
            .get(&key)
            .map(|(_, deadline)| *deadline)
            .into_iter()
            .chain(self.idle_until.get(&key).copied())
            .max();
        match (self.woken.get(&key), delayed) {
            (Some(wake), Some(delayed)) => Some(wake.at.min(delayed)),
            (Some(wake), None) => Some(wake.at),
            (None, delayed) => delayed,
        }
    }

    /// A failed pass: its retry follows the failure backoff alone.
    fn failed(&mut self, key: RouteKey) {
        self.idle_until.remove(&key);
        let attempts = self
            .failures
            .get(&key)
            .map_or(1, |(attempts, _)| attempts.saturating_add(1));
        self.failures.insert(
            key,
            (
                attempts,
                Instant::now() + failure_retry_delay(key, attempts),
            ),
        );
    }

    /// A failed pass to an inactive sibling: the route waits, without retries, for
    /// [`Self::unpark`].
    fn park(&mut self, key: RouteKey) {
        self.membership.remove(&key);
        self.failures.remove(&key);
        self.idle_until.remove(&key);
        self.woken.remove(&key);
        self.parked.insert(key);
    }

    /// Takes back the parked routes `still_inactive` no longer holds.
    fn unpark(&mut self, mut still_inactive: impl FnMut(RouteKey) -> bool) {
        let returned = self
            .parked
            .iter()
            .copied()
            .filter(|key| !still_inactive(*key))
            .collect::<Vec<_>>();
        for key in returned {
            self.parked.remove(&key);
        }
    }

    fn retry_deadline(&self) -> Option<Instant> {
        self.membership
            .iter()
            .filter_map(|key| self.ready_at(*key))
            .filter(|deadline| *deadline > Instant::now())
            .min()
    }

    /// Takes the queued routes that may start now, at most a batch, each with the trigger
    /// of the wake that started it, if one did.
    fn take_available(
        &mut self,
        routes: &BTreeMap<RouteKey, AccountSyncRoute>,
        active: &BTreeSet<RouteKey>,
    ) -> Vec<(AccountSyncRoute, Option<AccountSyncTrigger>)> {
        let available = MAX_ROUTES_PER_BATCH.saturating_sub(active.len());
        let mut selected = Vec::with_capacity(available);
        let mut remaining_scans = self.queue.len();
        while selected.len() < available && remaining_scans > 0 {
            remaining_scans -= 1;
            let Some(key) = self.queue.pop_front() else {
                break;
            };
            if active.contains(&key) {
                self.queue.push_back(key);
                continue;
            }
            let now = Instant::now();
            if self.ready_at(key).is_some_and(|deadline| deadline > now) {
                self.queue.push_back(key);
                continue;
            }
            if !self.membership.remove(&key) {
                continue;
            }
            if let Some(route) = routes.get(&key) {
                let wake = self.woken.remove(&key);
                self.last_started.insert(key, now);
                if wake.is_some_and(|wake| wake.trigger == AccountSyncTrigger::SiblingAhead) {
                    self.last_sibling_started.insert(key, now);
                }
                selected.push((route.clone(), wake.map(|wake| wake.trigger)));
            }
        }
        selected
    }
}

struct RuntimeInputs {
    routes: BTreeMap<RouteKey, AccountSyncRoute>,
    config: AccountSyncRuntimeConfig,
    state_rx: broadcast::Receiver<StateInvalidation>,
    sibling_wakes: watch::Receiver<u64>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<AccountSyncRuntimeSnapshot>>,
    observation_actor: Arc<crate::device_connection_observations::ObservationActor>,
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
        mut state_rx,
        mut sibling_wakes,
        mut command_rx,
        snapshots,
        observation_actor,
    } = inputs;
    let mut sibling_wakes_open = true;
    let mut syncs = JoinSet::<SyncCompletion>::new();
    let mut task_owners = BTreeMap::new();
    let mut cancellations = BTreeMap::new();
    let mut cancelled_routes = BTreeSet::new();
    let mut remove_waiters = BTreeMap::<RouteKey, Vec<oneshot::Sender<bool>>>::new();
    let mut upsert_waiters =
        BTreeMap::<RouteKey, Vec<oneshot::Sender<Result<(), AccountSyncRuntimeError>>>>::new();
    let mut pending = PendingRoutes::default();
    let mut active_routes = BTreeSet::new();
    pending.queue(routes.keys().copied());
    spawn_available_routes(
        &mut syncs,
        &mut task_owners,
        &mut cancellations,
        &app,
        &endpoint,
        identity,
        &local_device,
        &routes,
        &mut pending,
        &mut active_routes,
        config.attempt_timeout,
        AccountSyncTrigger::Startup,
    );

    loop {
        let retry_deadline = pending.retry_deadline();
        tokio::select! {
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::Upsert { route, reply }) => {
                    let key = route.key();
                    if !routes.contains_key(&key) && routes.len() >= MAX_ACCOUNT_SYNC_ROUTES {
                        let _ = reply.send(Err(AccountSyncRuntimeError::RouteCapacityExceeded));
                    } else {
                        let changed = routes.get(&key) != Some(route.as_ref());
                        if changed {
                            pending.parked.remove(&key);
                            pending.succeeded(key);
                        }
                        routes.insert(key, *route);
                        // Reconcile doubles as the local-mutation nudge. A no-op sync emits no
                        // account-state notification, so the reciprocal reconciliation stops.
                        pending.prompt(key);
                        if changed && active_routes.contains(&key) {
                            cancelled_routes.insert(key);
                            if let Some(cancel) = cancellations.get(&key) {
                                cancel.abort();
                            }
                            upsert_waiters.entry(key).or_default().push(reply);
                            continue;
                        }
                        spawn_available_routes(
                            &mut syncs,
                            &mut task_owners,
                            &mut cancellations,
                            &app,
                            &endpoint,
                            identity,
                            &local_device,
                            &routes,
                            &mut pending,
                            &mut active_routes,
                            config.attempt_timeout,
                            AccountSyncTrigger::RouteUpsert,
                        );
                        let _ = reply.send(Ok(()));
                    }
                }
                Some(RuntimeCommand::Remove { key, reply }) => {
                    pending.remove(key);
                    let removed = routes.remove(&key).is_some();
                    if removed && active_routes.contains(&key) {
                        cancelled_routes.insert(key);
                        if let Some(cancel) = cancellations.get(&key) {
                            cancel.abort();
                        }
                        remove_waiters.entry(key).or_default().push(reply);
                    } else {
                        let _ = reply.send(removed);
                    }
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    abort_all_and_join(&mut syncs).await;
                    let _ = reply.send(());
                    return;
                }
                None => {
                    abort_all_and_join(&mut syncs).await;
                    return;
                },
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
                    unpark_seen(&app, &mut pending);
                    let now = Instant::now();
                    for key in routes.keys().copied() {
                        pending.wake(key, now, AccountSyncTrigger::AccountMutation);
                    }
                    spawn_available_routes(
                        &mut syncs,
                        &mut task_owners,
                        &mut cancellations,
                        &app,
                        &endpoint,
                        identity,
                        &local_device,
                        &routes,
                        &mut pending,
                        &mut active_routes,
                        config.attempt_timeout,
                        AccountSyncTrigger::AccountMutation,
                    );
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let now = Instant::now();
                    for key in routes.keys().copied() {
                        pending.wake(key, now, AccountSyncTrigger::AccountMutation);
                    }
                    spawn_available_routes(
                        &mut syncs,
                        &mut task_owners,
                        &mut cancellations,
                        &app,
                        &endpoint,
                        identity,
                        &local_device,
                        &routes,
                        &mut pending,
                        &mut active_routes,
                        config.attempt_timeout,
                        AccountSyncTrigger::AccountMutation,
                    );
                }
                Err(broadcast::error::RecvError::Closed) => {
                    abort_all_and_join(&mut syncs).await;
                    return;
                },
            },
            // A sibling holds what this device can only take by pulling: pull from every
            // sibling, each route spaced from its last pass.
            changed = sibling_wakes.changed(), if sibling_wakes_open => match changed {
                Ok(()) => {
                    tracing::debug!(
                        local = %short_device(identity.device_id()),
                        "account sync: a sibling is ahead"
                    );
                    unpark_seen(&app, &mut pending);
                    let now = Instant::now();
                    for key in routes.keys().copied() {
                        pending.wake(key, now, AccountSyncTrigger::SiblingAhead);
                    }
                    spawn_available_routes(
                        &mut syncs,
                        &mut task_owners,
                        &mut cancellations,
                        &app,
                        &endpoint,
                        identity,
                        &local_device,
                        &routes,
                        &mut pending,
                        &mut active_routes,
                        config.attempt_timeout,
                        AccountSyncTrigger::SiblingAhead,
                    );
                }
                Err(_) => sibling_wakes_open = false,
            },
            _ = wait_retry_deadline(retry_deadline) => {
                spawn_available_routes(
                    &mut syncs,
                    &mut task_owners,
                    &mut cancellations,
                    &app,
                    &endpoint,
                    identity,
                    &local_device,
                    &routes,
                    &mut pending,
                    &mut active_routes,
                    config.attempt_timeout,
                    AccountSyncTrigger::RecoveryCoalesced,
                );
            },
            completion = syncs.join_next_with_id(), if !syncs.is_empty() => {
                match completion {
                    Some(Ok((task_id, completion))) => {
                        let owner = task_owners.remove(&task_id);
                        debug_assert_eq!(owner, Some((completion.key, completion.trigger)));
                        cancellations.remove(&completion.key);
                        active_routes.remove(&completion.key);
                        let cancelled = cancelled_routes.remove(&completion.key);
                        if !cancelled {
                            // DM-only offline changes do not alter account_core. A successful
                            // sibling exchange still wakes its separate durable history cursor.
                            if completion.report.succeeded > 0 && completion.report.failed == 0 {
                                if let Some(app) = app.upgrade() {
                                    app.notify_dm_history_peer_ready(
                                        identity.account_id(), completion.key.1, completion.key.2,
                                    );
                                }
                            }
                            if completion.report.succeeded > 0
                                && completion.report.failed == 0
                                && completion.report.deferred == 0
                                && let Ok(elapsed) = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                && let Ok(observed_at_ms) = u64::try_from(elapsed.as_millis())
                            {
                                observation_actor.sync_succeeded(
                                    completion.key.0,
                                    completion.key.1,
                                    completion.key.2,
                                    observed_at_ms,
                                );
                            }
                            if completion.report.failed != 0 {
                                if sibling_inactive(&app, completion.key) {
                                    tracing::info!(
                                        peer = %short_device(completion.key.1),
                                        "account sync: an inactive sibling is not retried until it is seen"
                                    );
                                    pending.park(completion.key);
                                } else {
                                    pending.failed(completion.key);
                                    pending.queue([completion.key]);
                                }
                            } else {
                                // Code review P1: no ticker re-queues routes. A finished route
                                // stays queued behind its own delay: the idle resync, or, after a
                                // pass that changed something, one interval.
                                let quiet = completion.report.changed_routes == 0;
                                let current = pending.activity_generation(completion.key)
                                    == completion.activity_generation;
                                pending.completed(completion.key, completion.activity_generation,
                                    quiet,
                                    config.interval);
                                if !quiet && current {
                                    pending
                                        .idle_until
                                        .insert(completion.key, Instant::now() + config.interval);
                                }
                                pending.queue([completion.key]);
                            }
                            tracing::debug!(
                                local = %short_device(identity.device_id()),
                                peer = %short_device(completion.key.1),
                                trigger = ?completion.trigger,
                                succeeded = completion.report.succeeded,
                                deferred = completion.report.deferred,
                                failed = completion.report.failed,
                                changed = completion.report.changed_routes,
                                catalog_failure = completion.report.last_catalog_failure,
                                device_sync_failure = ?completion.report.last_device_sync_failure,
                                local_state_failure = completion.report.last_local_state_failure,
                                peer_governance_failure =
                                    completion.report.last_peer_governance_failure,
                                retry_in_ms = pending.ready_at(completion.key).map(|at| {
                                    at.saturating_duration_since(Instant::now()).as_millis()
                                }),
                                "account sync: pass completed"
                            );
                            snapshots.send_replace(Some(AccountSyncRuntimeSnapshot {
                                trigger: completion.trigger,
                                report: completion.report,
                            }));
                        }
                        resolve_route_waiters(
                            completion.key,
                            &mut remove_waiters,
                            &mut upsert_waiters,
                        );
                    }
                    Some(Err(error)) => {
                        if let Some((key, trigger)) = task_owners.remove(&error.id()) {
                            cancellations.remove(&key);
                            active_routes.remove(&key);
                            let cancelled = cancelled_routes.remove(&key);
                            if !cancelled {
                                pending.failed(key);
                                pending.queue([key]);
                                snapshots.send_replace(Some(AccountSyncRuntimeSnapshot {
                                    trigger,
                                    report: runtime_task_failure_report(1),
                                }));
                            }
                            resolve_route_waiters(
                                key,
                                &mut remove_waiters,
                                &mut upsert_waiters,
                            );
                        } else {
                            let report = runtime_task_failure_report(active_routes.len());
                            syncs.abort_all();
                            while syncs.join_next().await.is_some() {}
                            task_owners.clear();
                            cancellations.clear();
                            cancelled_routes.clear();
                            active_routes.clear();
                            for waiters in std::mem::take(&mut upsert_waiters).into_values() {
                                for waiter in waiters {
                                    let _ = waiter.send(Err(AccountSyncRuntimeError::RuntimeClosed));
                                }
                            }
                            for waiters in std::mem::take(&mut remove_waiters).into_values() {
                                for waiter in waiters {
                                    let _ = waiter.send(false);
                                }
                            }
                            snapshots.send_replace(Some(AccountSyncRuntimeSnapshot {
                                trigger: AccountSyncTrigger::RecoveryCoalesced,
                                report,
                            }));
                        }
                    }
                    None => {}
                }
                spawn_available_routes(
                    &mut syncs,
                    &mut task_owners,
                    &mut cancellations,
                    &app,
                    &endpoint,
                    identity,
                    &local_device,
                    &routes,
                    &mut pending,
                    &mut active_routes,
                    config.attempt_timeout,
                    AccountSyncTrigger::RecoveryCoalesced,
                );
            },
        }
    }
}

/// The first four bytes of a device id, for diagnostics.
/// Whether the sibling of `key` is inactive (`own_devices`).
fn sibling_inactive(app: &Weak<HubApp>, key: RouteKey) -> bool {
    let Some(app) = app.upgrade() else {
        return false;
    };
    hub_core::time::unix_now_ms()
        .is_ok_and(|now| app.own_device_inactive(key.0, (key.1, key.2), now))
}

/// Takes back the parked routes whose siblings were seen again.
fn unpark_seen(app: &Weak<HubApp>, pending: &mut PendingRoutes) {
    if !pending.parked.is_empty() {
        pending.unpark(|key| sibling_inactive(app, key));
    }
}

fn short_device(device: hub_core::ids::DeviceId) -> String {
    device.as_bytes()[..4]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn wait_retry_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}

async fn abort_all_and_join(syncs: &mut JoinSet<SyncCompletion>) {
    syncs.abort_all();
    while syncs.join_next().await.is_some() {}
}

#[allow(clippy::too_many_arguments)]
fn spawn_available_routes(
    syncs: &mut JoinSet<SyncCompletion>,
    task_owners: &mut BTreeMap<tokio::task::Id, (RouteKey, AccountSyncTrigger)>,
    cancellations: &mut BTreeMap<RouteKey, tokio::task::AbortHandle>,
    app: &Weak<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    local_device: &Arc<DeviceKeyBundle>,
    routes: &BTreeMap<RouteKey, AccountSyncRoute>,
    pending: &mut PendingRoutes,
    active_routes: &mut BTreeSet<RouteKey>,
    attempt_timeout: Duration,
    trigger: AccountSyncTrigger,
) {
    let selected = pending.take_available(routes, active_routes);
    if selected.is_empty() {
        return;
    }
    for (route, woken_by) in selected {
        let trigger = woken_by.unwrap_or(trigger);
        let key = route.key();
        tracing::debug!(
            local = %short_device(identity.device_id()),
            peer = %short_device(key.1),
            ?trigger,
            "account sync: pass started"
        );
        let activity_generation = pending.activity_generation(key);
        let inserted = active_routes.insert(key);
        debug_assert!(inserted);
        let app = app.clone();
        let endpoint = endpoint.clone();
        let local_device = Arc::clone(local_device);
        let abort = syncs.spawn(async move {
            let report = sync_routes(
                app,
                endpoint,
                identity,
                local_device,
                vec![route],
                attempt_timeout,
            )
            .await;
            SyncCompletion {
                trigger,
                report,
                key,
                activity_generation,
            }
        });
        let previous = task_owners.insert(abort.id(), (key, trigger));
        debug_assert!(previous.is_none());
        let previous = cancellations.insert(key, abort);
        debug_assert!(previous.is_none());
    }
}

fn resolve_route_waiters(
    key: RouteKey,
    remove_waiters: &mut BTreeMap<RouteKey, Vec<oneshot::Sender<bool>>>,
    upsert_waiters: &mut BTreeMap<
        RouteKey,
        Vec<oneshot::Sender<Result<(), AccountSyncRuntimeError>>>,
    >,
) {
    if let Some(waiters) = remove_waiters.remove(&key) {
        for waiter in waiters {
            let _ = waiter.send(true);
        }
    }
    if let Some(waiters) = upsert_waiters.remove(&key) {
        for waiter in waiters {
            let _ = waiter.send(Ok(()));
        }
    }
}

struct SyncCompletion {
    trigger: AccountSyncTrigger,
    report: AccountSyncRuntimeReport,
    key: RouteKey,
    activity_generation: u64,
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
                report.changed_routes = report
                    .changed_routes
                    .saturating_add(u32::from(sync.changed));
                report.documents_processed = report
                    .documents_processed
                    .saturating_add(u32::try_from(sync.documents.len()).unwrap_or(u32::MAX));
                if let Some(core) = sync
                    .documents
                    .iter()
                    .find(|document| Some(document.document_id) == sync.account_core_document_id)
                {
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
                report.skipped_contacts = report
                    .skipped_contacts
                    .saturating_add(sync.skipped_contacts);
                if sync.last_contact_skip.is_some() {
                    report.last_peer_governance_failure = sync.last_contact_skip;
                }
            }
            Some(Err(error)) => {
                let class = classify_sync_failure(&error);
                let detail = failure_detail(class, &error);
                if PASS_FAILURE_WARNINGS.admit((class, detail), Instant::now()) {
                    tracing::warn!(
                        class = class.name(),
                        detail,
                        ?error,
                        "account sync: pass failed"
                    );
                } else {
                    tracing::debug!(
                        class = class.name(),
                        detail,
                        ?error,
                        "account sync: pass failed"
                    );
                }
                match class {
                    AccountSyncFailureClass::LocalState => {
                        report.last_local_state_failure = Some(detail);
                    }
                    AccountSyncFailureClass::PeerGovernance => {
                        report.last_peer_governance_failure = Some(detail);
                    }
                    _ => {}
                }
                if let crate::AccountSyncError::Catalog(catalog) = &error {
                    report.last_catalog_failure = Some(classify_catalog_failure(catalog));
                }
                if let crate::AccountSyncError::DeviceSync(device_sync) = &error {
                    report.last_device_sync_failure =
                        Some(classify_device_sync_failure(device_sync));
                }
                report.record_failure(class);
            }
            None => {
                let class = AccountSyncFailureClass::AttemptTimeout;
                if PASS_FAILURE_WARNINGS.admit((class, class.name()), Instant::now()) {
                    tracing::warn!(class = class.name(), "account sync: pass timed out");
                }
                report.record_failure(class);
            }
        }
    }
    report
}

/// The rate-limit and diagnostics detail of one failed pass within its class.
fn failure_detail(class: AccountSyncFailureClass, error: &crate::AccountSyncError) -> &'static str {
    use crate::AccountSyncError;

    match (class, error) {
        (AccountSyncFailureClass::LocalState, error) => classify_local_state_failure(error),
        (AccountSyncFailureClass::PeerGovernance, error) => classify_peer_governance_failure(error),
        (_, AccountSyncError::Catalog(catalog)) => classify_catalog_failure(catalog),
        (_, AccountSyncError::CatalogDescriptorConflict) => "catalog_descriptor_conflict",
        (_, AccountSyncError::InvalidCatalogEntry) => "invalid_catalog_entry",
        (_, AccountSyncError::AccountCoreMissing) => "account_core_missing",
        (class, _) => class.name(),
    }
}

fn classify_peer_governance_failure(error: &crate::AccountSyncError) -> &'static str {
    match error {
        crate::AccountSyncError::PeerGovernanceRefreshFailed { detail } => *detail,
        crate::AccountSyncError::PeerGovernance(error) => {
            crate::account_sync::peer_governance_failure_detail(error)
        }
        _ => "misclassified",
    }
}

fn classify_local_state_failure(error: &crate::AccountSyncError) -> &'static str {
    use crate::AccountSyncError;

    match error {
        AccountSyncError::AccountNotInitialized => "account_not_initialized",
        AccountSyncError::LocalIdentityMismatch => "local_identity_mismatch",
        AccountSyncError::ReportOverflow => "report_overflow",
        AccountSyncError::ClockUnavailable => "clock_unavailable",
        AccountSyncError::FinalCheckpointNonCurrent { phase } => phase,
        AccountSyncError::Activation(_) => "activation",
        AccountSyncError::GovernanceSnapshot(_) => "governance_snapshot",
        AccountSyncError::Governance(_) => "governance",
        AccountSyncError::Manifest(_) => "manifest",
        AccountSyncError::Store(_) => "store",
        AccountSyncError::Document(_) => "document",
        AccountSyncError::AccountViewCheckpoint(_) => "account_view_checkpoint",
        AccountSyncError::Limit(_) => "limit",
        AccountSyncError::PairingRuntime(_) => "pairing_runtime",
        AccountSyncError::ManifestAuthority(_) => "manifest_authority",
        AccountSyncError::Rebuild(_) => "account_rebuild",
        AccountSyncError::RebuildView(_) => "account_view_rebuild",
        AccountSyncError::AcceptedCatalogAdoption(error) => {
            crate::account_sync::catalog_adoption_detail(error)
        }
        AccountSyncError::CatalogDescriptorConflict
        | AccountSyncError::InvalidCatalogEntry
        | AccountSyncError::PeerGovernanceRefreshFailed { .. }
        | AccountSyncError::AccountCoreMissing
        | AccountSyncError::PeerNotActive
        | AccountSyncError::EndpointHint(_)
        | AccountSyncError::DeviceRoute(_)
        | AccountSyncError::Catalog(_)
        | AccountSyncError::PeerGovernance(_)
        | AccountSyncError::DeviceSync(_)
        | AccountSyncError::ManifestRefresh(_) => "misclassified",
    }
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
        DeviceCatalogError::RequesterManifestNotCurrent => "manifest_not_current",
        DeviceCatalogError::InvalidPagination => "invalid_pagination",
        DeviceCatalogError::InvalidPeerGovernanceTarget => "invalid_peer_governance_target",
        DeviceCatalogError::InvalidAccountCore => "invalid_account_core",
        DeviceCatalogError::Store(_) => "document_store",
        DeviceCatalogError::AccountView(_) => "account_view",
        DeviceCatalogError::AccountViewCheckpoint(_) => "account_view_checkpoint",
        DeviceCatalogError::GovernanceStore(_) => "governance_store",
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
    let mut report = AccountSyncRuntimeReport {
        routes_considered: u32::try_from(active_routes).unwrap_or(u32::MAX),
        ..AccountSyncRuntimeReport::default()
    };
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
        | AccountSyncError::ClockUnavailable
        | AccountSyncError::FinalCheckpointNonCurrent { .. }
        | AccountSyncError::Activation(_)
        | AccountSyncError::GovernanceSnapshot(_)
        | AccountSyncError::Governance(_)
        | AccountSyncError::Manifest(_)
        | AccountSyncError::Store(_)
        | AccountSyncError::Document(_)
        | AccountSyncError::AccountViewCheckpoint(_)
        | AccountSyncError::Limit(_)
        | AccountSyncError::PairingRuntime(_)
        | AccountSyncError::ManifestAuthority(_)
        | AccountSyncError::Rebuild(_)
        | AccountSyncError::RebuildView(_)
        // Only local store failures leave the per-contact catalog adoption.
        | AccountSyncError::AcceptedCatalogAdoption(_) => AccountSyncFailureClass::LocalState,
        AccountSyncError::EndpointHint(_) | AccountSyncError::DeviceRoute(_) => {
            AccountSyncFailureClass::RouteUnavailable
        }
        AccountSyncError::PeerNotActive => AccountSyncFailureClass::PeerAuthority,
        AccountSyncError::CatalogDescriptorConflict
        | AccountSyncError::InvalidCatalogEntry
        | AccountSyncError::AccountCoreMissing
        | AccountSyncError::Catalog(_) => AccountSyncFailureClass::Catalog,
        AccountSyncError::PeerGovernanceRefreshFailed { .. }
        | AccountSyncError::PeerGovernance(_) => AccountSyncFailureClass::PeerGovernance,
        AccountSyncError::DeviceSync(_) => AccountSyncFailureClass::DeviceSync,
        AccountSyncError::ManifestRefresh(_) => AccountSyncFailureClass::ManifestRefresh,
    }
}

#[cfg(test)]
mod tests;
