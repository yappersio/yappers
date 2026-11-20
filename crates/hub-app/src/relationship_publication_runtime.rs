use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::ids::{AccountId, PacketId};
use hub_store::MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{
    HubApp,
    relationship_publication::{
        RelationshipPublicationError, RelationshipPublicationRecovery,
        RelationshipPublicationRecoveryDisposition,
    },
};

const COMMAND_CAPACITY: usize = 1;
const DEFAULT_INTERVAL: Duration = Duration::from_secs(30);
const DEFAULT_BACKOFF_BASE: Duration = Duration::from_secs(1);
const DEFAULT_BACKOFF_CAP: Duration = Duration::from_secs(5 * 60);
const DEFAULT_PAGE_LIMIT: usize = 32;
const DEFAULT_MAX_PAGES_PER_SWEEP: usize = 4;
const DEFAULT_MAX_MARKERS_PER_SWEEP: usize = 64;
const MAX_PAGES_PER_SWEEP: usize = 8;
const MAX_MARKERS_PER_SWEEP: usize =
    MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS * MAX_PAGES_PER_SWEEP;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Valid by construction: [`Self::new`] checks every field, and [`Default`] is valid.
pub struct RelationshipPublicationRuntimeConfig {
    interval: Duration,
    page_limit: usize,
    max_pages_per_sweep: usize,
    max_markers_per_sweep: usize,
    retry_backoff_base: Duration,
    retry_backoff_cap: Duration,
}

impl RelationshipPublicationRuntimeConfig {
    pub fn new(
        interval: Duration,
        page_limit: usize,
        max_pages_per_sweep: usize,
        max_markers_per_sweep: usize,
        retry_backoff_base: Duration,
        retry_backoff_cap: Duration,
    ) -> Result<Self, RelationshipPublicationRuntimeError> {
        if interval.is_zero()
            || !(1..=MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS).contains(&page_limit)
            || !(1..=MAX_PAGES_PER_SWEEP).contains(&max_pages_per_sweep)
            || !(1..=MAX_MARKERS_PER_SWEEP).contains(&max_markers_per_sweep)
            || retry_backoff_base.is_zero()
            || retry_backoff_cap < retry_backoff_base
        {
            return Err(RelationshipPublicationRuntimeError::InvalidConfig);
        }
        Ok(Self {
            interval,
            page_limit,
            max_pages_per_sweep,
            max_markers_per_sweep,
            retry_backoff_base,
            retry_backoff_cap,
        })
    }
}

impl Default for RelationshipPublicationRuntimeConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_INTERVAL,
            page_limit: DEFAULT_PAGE_LIMIT,
            max_pages_per_sweep: DEFAULT_MAX_PAGES_PER_SWEEP,
            max_markers_per_sweep: DEFAULT_MAX_MARKERS_PER_SWEEP,
            retry_backoff_base: DEFAULT_BACKOFF_BASE,
            retry_backoff_cap: DEFAULT_BACKOFF_CAP,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipPublicationRuntimeTrigger {
    Startup,
    Continuation,
    Interval,
    Wake,
    Manual,
    Retry,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelationshipPublicationRuntimeReport {
    pub pages: u32,
    pub scanned: u32,
    pub completed: u32,
    pub terminal: u32,
    pub retryable: u32,
    pub fatal: u32,
    pub deferred: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipPublicationRuntimeDisposition {
    Healthy,
    Retryable,
    Fatal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipPublicationRuntimeSnapshot {
    pub trigger: RelationshipPublicationRuntimeTrigger,
    pub report: RelationshipPublicationRuntimeReport,
    pub running: bool,
    pub degraded: bool,
    pub fatal: bool,
    pub fatal_count: usize,
    pub disposition: RelationshipPublicationRuntimeDisposition,
    pub last_error: Option<String>,
    pub pending_estimate: usize,
    pub last_sweep: Option<Instant>,
}

pub struct RelationshipPublicationRuntime {
    wake: Arc<RelationshipPublicationWakeHandle>,
    snapshots: watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>>,
    startup: Option<oneshot::Receiver<RelationshipPublicationRuntimeSnapshot>>,
    cancel: CancellationToken,
    join: Option<JoinHandle<()>>,
}

impl RelationshipPublicationRuntime {
    pub fn spawn(
        app: Arc<HubApp>,
        local_account: AccountId,
        config: RelationshipPublicationRuntimeConfig,
    ) -> Result<Self, RelationshipPublicationRuntimeError> {
        Self::spawn_with(app, local_account, config, false)
    }

    /// [`Self::spawn`] for recovery before the account activates, when no network runs: a marker
    /// waiting on its peer's governance cannot complete here, so it stays for the full network
    /// instead of ending with a hold (AP-4, T8,
    /// `RelationshipPublicationRecovery::reconcile_one_disposition_offline`).
    pub fn spawn_without_network(
        app: Arc<HubApp>,
        local_account: AccountId,
        config: RelationshipPublicationRuntimeConfig,
    ) -> Result<Self, RelationshipPublicationRuntimeError> {
        Self::spawn_with(app, local_account, config, true)
    }

    fn spawn_with(
        app: Arc<HubApp>,
        local_account: AccountId,
        config: RelationshipPublicationRuntimeConfig,
        offline: bool,
    ) -> Result<Self, RelationshipPublicationRuntimeError> {
        let owner = app.relationship_publication_owners.claim(local_account)?;
        let worker: Arc<dyn RecoveryWorker> = Arc::new(StoreRecoveryWorker {
            app: Arc::clone(&app),
            offline,
        });
        Ok(Self::spawn_owned(
            app.relationship_publication_wakes.clone(),
            local_account,
            config,
            owner,
            worker,
            Arc::new(TokioMonotonicClock),
        ))
    }

    fn spawn_owned(
        wake_registry: Arc<RelationshipPublicationWakeRegistry>,
        local_account: AccountId,
        config: RelationshipPublicationRuntimeConfig,
        owner: RelationshipPublicationOwnerClaim,
        worker: Arc<dyn RecoveryWorker>,
        clock: Arc<dyn MonotonicClock>,
    ) -> Self {
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let wake = Arc::new(RelationshipPublicationWakeHandle {
            commands,
            pending_error: Mutex::new(None),
            settle: AtomicBool::new(false),
        });
        let wake_registration = wake_registry.register(local_account, &wake);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (startup_tx, startup) = oneshot::channel();
        let cancel = CancellationToken::new();
        let join = tokio::spawn(run(
            local_account,
            config,
            worker,
            clock,
            owner,
            Arc::clone(&wake),
            wake_registration,
            command_rx,
            snapshot_tx,
            startup_tx,
            cancel.clone(),
        ));
        Self {
            wake,
            snapshots,
            startup: Some(startup),
            cancel,
            join: Some(join),
        }
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>> {
        self.snapshots.clone()
    }

    pub fn wake(&self) -> Result<(), RelationshipPublicationRuntimeError> {
        self.wake.signal(None)
    }

    pub async fn reconcile_now(
        &self,
    ) -> Result<RelationshipPublicationRuntimeSnapshot, RelationshipPublicationRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.wake
            .commands
            .send(RuntimeCommand::Manual { reply })
            .await
            .map_err(|_| RelationshipPublicationRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| RelationshipPublicationRuntimeError::RuntimeClosed)
    }

    pub async fn wait_startup(
        &mut self,
    ) -> Result<RelationshipPublicationRuntimeSnapshot, RelationshipPublicationRuntimeError> {
        self.startup
            .take()
            .ok_or(RelationshipPublicationRuntimeError::StartupAlreadyObserved)?
            .await
            .map_err(|_| RelationshipPublicationRuntimeError::RuntimeClosed)
    }

    pub async fn shutdown(mut self) -> Result<(), RelationshipPublicationRuntimeError> {
        self.cancel.cancel();
        if let Some(join) = self.join.take() {
            join.await
                .map_err(|_| RelationshipPublicationRuntimeError::RuntimeJoin)?;
        }
        Ok(())
    }
}

impl Drop for RelationshipPublicationRuntime {
    fn drop(&mut self) {
        self.cancel.cancel();
        let _ = self.join.take();
    }
}

enum RuntimeCommand {
    Wake,
    Manual {
        reply: oneshot::Sender<RelationshipPublicationRuntimeSnapshot>,
    },
}

#[allow(clippy::too_many_arguments)]
async fn run(
    local_account: AccountId,
    config: RelationshipPublicationRuntimeConfig,
    worker: Arc<dyn RecoveryWorker>,
    clock: Arc<dyn MonotonicClock>,
    owner: RelationshipPublicationOwnerClaim,
    wake: Arc<RelationshipPublicationWakeHandle>,
    _wake_registration: RelationshipPublicationWakeRegistration,
    mut commands: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<RelationshipPublicationRuntimeSnapshot>>,
    startup: oneshot::Sender<RelationshipPublicationRuntimeSnapshot>,
    cancel: CancellationToken,
) {
    let mut finalizer = RuntimeFinalizer::new(snapshots, owner);
    let mut state = RuntimeState::default();
    let mut startup_snapshot = sweep(
        local_account,
        &config,
        &worker,
        &clock,
        &mut state,
        RelationshipPublicationRuntimeTrigger::Startup,
    )
    .await;
    apply_external_failure(&mut startup_snapshot, wake.take_error());
    finalizer.publish(startup_snapshot.clone());
    let _ = startup.send(startup_snapshot);

    let mut next_interval = clock.now() + config.interval;
    // A manual request taken off the queue while coalescing wakes: it gets its own pass next.
    let mut manual: Option<oneshot::Sender<RelationshipPublicationRuntimeSnapshot>> = None;
    loop {
        if cancel.is_cancelled() {
            break;
        }
        release_retries_for_waiter(&wake, &mut state, clock.now());
        if let Some(reply) = manual.take() {
            coalesce_queued_wakes(&mut commands, &mut manual);
            let mut snapshot = sweep(
                local_account,
                &config,
                &worker,
                &clock,
                &mut state,
                RelationshipPublicationRuntimeTrigger::Manual,
            )
            .await;
            apply_external_failure(&mut snapshot, wake.take_error());
            finalizer.publish(snapshot.clone());
            let _ = reply.send(snapshot);
            continue;
        }
        let now = clock.now();
        if state.continuation && state.account_retry_due(now) {
            coalesce_queued_wakes(&mut commands, &mut manual);
            let mut snapshot = sweep(
                local_account,
                &config,
                &worker,
                &clock,
                &mut state,
                RelationshipPublicationRuntimeTrigger::Continuation,
            )
            .await;
            apply_external_failure(&mut snapshot, wake.take_error());
            finalizer.publish(snapshot);
            continue;
        }

        // P2 #9: no timer while nothing is pending; staging, a failed live publication and a
        // waiting friend operation wake the runtime. The interval sweep runs only while degraded.
        if !state.degraded {
            next_interval = now + config.interval;
        }
        let timer_at = match state.next_retry_at() {
            Some(retry) => Some(retry.min(next_interval)),
            None => state.degraded.then_some(next_interval),
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            _ = clock.sleep_until(timer_at.unwrap_or(now)), if timer_at.is_some() => {
                let now = clock.now();
                let retry_due = state.next_retry_at().is_some_and(|retry| retry <= now);
                if next_interval <= now {
                    next_interval = now + config.interval;
                }
                let trigger = if retry_due {
                    RelationshipPublicationRuntimeTrigger::Retry
                } else {
                    RelationshipPublicationRuntimeTrigger::Interval
                };
                coalesce_queued_wakes(&mut commands, &mut manual);
                let mut snapshot = sweep(local_account, &config, &worker, &clock, &mut state, trigger).await;
                apply_external_failure(&mut snapshot, wake.take_error());
                finalizer.publish(snapshot);
            }
            command = commands.recv() => match command {
                Some(RuntimeCommand::Wake) => {
                    release_retries_for_waiter(&wake, &mut state, clock.now());
                    coalesce_queued_wakes(&mut commands, &mut manual);
                    let mut snapshot = sweep(local_account, &config, &worker, &clock, &mut state, RelationshipPublicationRuntimeTrigger::Wake).await;
                    apply_external_failure(&mut snapshot, wake.take_error());
                    finalizer.publish(snapshot);
                }
                Some(RuntimeCommand::Manual { reply }) => {
                    coalesce_queued_wakes(&mut commands, &mut manual);
                    let mut snapshot = sweep(local_account, &config, &worker, &clock, &mut state, RelationshipPublicationRuntimeTrigger::Manual).await;
                    apply_external_failure(&mut snapshot, wake.take_error());
                    finalizer.publish(snapshot.clone());
                    let _ = reply.send(snapshot);
                }
                None => break,
            },
        }
    }
    finalizer.finish();
}

/// P2 #3: a friend operation waiting for a publication in flight asked for it: every marker's
/// retry is due now, its attempts kept, so its backoff still grows if it fails again.
fn release_retries_for_waiter(
    wake: &RelationshipPublicationWakeHandle,
    state: &mut RuntimeState,
    now: Instant,
) {
    if wake.settle.swap(false, Ordering::AcqRel) {
        for retry in state.retries.values_mut() {
            retry.at = retry.at.min(now);
        }
    }
}

/// Takes the wakes queued before a pass off the queue: the pass about to run answers them, so
/// none runs a pass of its own after it. A manual request met on the way is kept, unanswered,
/// in `manual` -- it gets its own pass and reply next -- and nothing after it is taken, so the
/// requests keep their order.
fn coalesce_queued_wakes(
    commands: &mut mpsc::Receiver<RuntimeCommand>,
    manual: &mut Option<oneshot::Sender<RelationshipPublicationRuntimeSnapshot>>,
) {
    if manual.is_some() {
        return;
    }
    // Drain only the batch already queued. Concurrent producers must not keep this loop
    // running indefinitely and prevent the pass that answers their wakes.
    for _ in 0..commands.len() {
        let Ok(command) = commands.try_recv() else {
            break;
        };
        match command {
            RuntimeCommand::Wake => {}
            RuntimeCommand::Manual { reply } => {
                *manual = Some(reply);
                return;
            }
        }
    }
}

fn apply_external_failure(
    snapshot: &mut RelationshipPublicationRuntimeSnapshot,
    error: Option<String>,
) {
    if let Some(error) = error {
        snapshot.degraded = true;
        if !snapshot.fatal {
            snapshot.disposition = RelationshipPublicationRuntimeDisposition::Retryable;
        }
        snapshot.last_error = Some(error);
    }
}

async fn sweep(
    local_account: AccountId,
    config: &RelationshipPublicationRuntimeConfig,
    worker: &Arc<dyn RecoveryWorker>,
    clock: &Arc<dyn MonotonicClock>,
    state: &mut RuntimeState,
    trigger: RelationshipPublicationRuntimeTrigger,
) -> RelationshipPublicationRuntimeSnapshot {
    let mut report = RelationshipPublicationRuntimeReport::default();
    state.continuation = false;
    let now = clock.now();
    if state.account_fatal {
        report.deferred = 1;
        return state.snapshot(trigger, report, now);
    }
    if state.account_retry.is_some_and(|retry| retry.at > now) {
        report.deferred = 1;
        return state.snapshot(trigger, report, now);
    }

    let mut pages = 0;
    let mut work = 0;
    while pages < config.max_pages_per_sweep && work < config.max_markers_per_sweep {
        if state.pending_page.is_empty() {
            let page = match run_page(
                Arc::clone(worker),
                local_account,
                state.cursor,
                config.page_limit,
            )
            .await
            {
                Ok(page) => page,
                Err(error) => {
                    state.last_error = Some(error.message);
                    if error.retryable {
                        state.account_retry = Some(RetryState::next(
                            state.account_retry,
                            now,
                            config,
                            jitter_seed(local_account, None),
                        ));
                        report.retryable += 1;
                    } else {
                        tracing::warn!(
                            error = state.last_error.as_deref().unwrap_or_default(),
                            "relationship publication: the marker page failed fatally; recovery \
                             waits for a restart"
                        );
                        state.account_retry = None;
                        state.account_fatal = true;
                        state.degraded = true;
                        report.fatal += 1;
                    }
                    break;
                }
            };
            state.account_retry = None;
            pages += 1;
            report.pages += 1;
            report.scanned = report.scanned.saturating_add(page.packet_ids.len() as u32);
            state.cycle_seen.extend(page.packet_ids.iter().copied());
            state.pending_page.extend(page.packet_ids);
            state.pending_page_next_cursor = page.next_cursor;
            if state.pending_page.is_empty() && state.finish_page() {
                break;
            }
        }

        while work < config.max_markers_per_sweep {
            let Some(packet_id) = state.pending_page.pop_front() else {
                break;
            };
            work += 1;
            if state.fatal_markers.contains(&packet_id) {
                report.deferred += 1;
                continue;
            }
            if state
                .retries
                .get(&packet_id)
                .is_some_and(|retry| retry.at > now)
            {
                report.deferred += 1;
                continue;
            }
            match run_one(Arc::clone(worker), local_account, packet_id).await {
                WorkResult::Completed => {
                    worker.note_waiting(local_account, packet_id, false);
                    state.retries.remove(&packet_id);
                    state.fatal_markers.remove(&packet_id);
                    report.completed += 1;
                }
                WorkResult::Terminal => {
                    worker.note_waiting(local_account, packet_id, false);
                    state.retries.remove(&packet_id);
                    state.fatal_markers.remove(&packet_id);
                    report.terminal += 1;
                }
                // AP-4: only the full network can complete this marker; it is not a retry of
                // this runtime and does not degrade it.
                WorkResult::Waiting => {
                    worker.note_waiting(local_account, packet_id, true);
                    state.retries.remove(&packet_id);
                    state.fatal_markers.remove(&packet_id);
                    report.deferred += 1;
                }
                WorkResult::Retryable(error) => {
                    let retry = RetryState::next(
                        state.retries.get(&packet_id).copied(),
                        now,
                        config,
                        jitter_seed(local_account, Some(packet_id)),
                    );
                    state.retries.insert(packet_id, retry);
                    state.last_error = Some(error);
                    report.retryable += 1;
                }
                WorkResult::Fatal(error) => {
                    // SW-26: a fatal marker holds its publication gate, which refuses every
                    // ordinary account-view rebuild until a restart; say so once.
                    tracing::warn!(
                        ?packet_id,
                        %error,
                        "relationship publication: recovery failed fatally; the marker waits \
                         for a restart"
                    );
                    state.retries.remove(&packet_id);
                    state.fatal_markers.insert(packet_id);
                    state.last_error = Some(error);
                    report.fatal += 1;
                }
            }
        }

        if !state.pending_page.is_empty() {
            break;
        }
        if state.finish_page() {
            break;
        }
    }

    state.continuation = !state.pending_page.is_empty() || state.cursor.is_some();
    state.refresh_health();
    state.snapshot(trigger, report, clock.now())
}

async fn run_page(
    worker: Arc<dyn RecoveryWorker>,
    local_account: AccountId,
    cursor: Option<PacketId>,
    limit: usize,
) -> Result<WorkPage, WorkError> {
    tokio::task::spawn_blocking(move || worker.page(local_account, cursor, limit))
        .await
        .unwrap_or_else(|_| Err(WorkError::fatal("relationship publication worker stopped")))
}

async fn run_one(
    worker: Arc<dyn RecoveryWorker>,
    local_account: AccountId,
    packet_id: PacketId,
) -> WorkResult {
    tokio::task::spawn_blocking(move || worker.reconcile(local_account, packet_id))
        .await
        .unwrap_or_else(|_| WorkResult::Fatal("relationship publication worker stopped".to_owned()))
}

#[derive(Default)]
struct RuntimeState {
    cursor: Option<PacketId>,
    pending_page: VecDeque<PacketId>,
    pending_page_next_cursor: Option<PacketId>,
    cycle_seen: BTreeSet<PacketId>,
    continuation: bool,
    retries: BTreeMap<PacketId, RetryState>,
    account_retry: Option<RetryState>,
    fatal_markers: BTreeSet<PacketId>,
    account_fatal: bool,
    degraded: bool,
    last_error: Option<String>,
    pending_estimate: usize,
    last_sweep: Option<Instant>,
}

impl RuntimeState {
    fn finish_page(&mut self) -> bool {
        self.cursor = self.pending_page_next_cursor.take();
        if self.cursor.is_some() {
            return false;
        }
        self.retries
            .retain(|packet_id, _| self.cycle_seen.contains(packet_id));
        self.fatal_markers
            .retain(|packet_id| self.cycle_seen.contains(packet_id));
        self.cycle_seen.clear();
        self.refresh_health();
        true
    }

    fn refresh_health(&mut self) {
        self.degraded = self.account_fatal
            || self.account_retry.is_some()
            || !self.retries.is_empty()
            || !self.fatal_markers.is_empty();
        self.pending_estimate = self
            .retries
            .len()
            .saturating_add(self.fatal_markers.len())
            .saturating_add(self.pending_page.len())
            .saturating_add(usize::from(self.cursor.is_some()));
        if self.account_retry.is_none()
            && self.retries.is_empty()
            && self.fatal_markers.is_empty()
            && !self.account_fatal
        {
            self.last_error = None;
        }
    }

    fn account_retry_due(&self, now: Instant) -> bool {
        self.account_retry.is_none_or(|retry| retry.at <= now)
    }

    fn next_retry_at(&self) -> Option<Instant> {
        if self.account_fatal {
            return None;
        }
        self.account_retry
            .iter()
            .chain(self.retries.values())
            .map(|retry| retry.at)
            .min()
    }

    fn snapshot(
        &mut self,
        trigger: RelationshipPublicationRuntimeTrigger,
        report: RelationshipPublicationRuntimeReport,
        now: Instant,
    ) -> RelationshipPublicationRuntimeSnapshot {
        self.last_sweep = Some(now);
        let fatal_count = self
            .fatal_markers
            .len()
            .saturating_add(usize::from(self.account_fatal));
        let fatal = fatal_count != 0;
        let disposition = if fatal {
            RelationshipPublicationRuntimeDisposition::Fatal
        } else if self.account_retry.is_some() || !self.retries.is_empty() {
            RelationshipPublicationRuntimeDisposition::Retryable
        } else {
            RelationshipPublicationRuntimeDisposition::Healthy
        };
        RelationshipPublicationRuntimeSnapshot {
            trigger,
            report,
            running: true,
            degraded: self.degraded,
            fatal,
            fatal_count,
            disposition,
            last_error: self.last_error.clone(),
            pending_estimate: self.pending_estimate,
            last_sweep: self.last_sweep,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RetryState {
    attempts: u8,
    at: Instant,
}

impl RetryState {
    fn next(
        previous: Option<Self>,
        now: Instant,
        config: &RelationshipPublicationRuntimeConfig,
        seed: u64,
    ) -> Self {
        let attempts = previous.map_or(1, |retry| retry.attempts.saturating_add(1));
        let shift = u32::from(attempts.saturating_sub(1)).min(20);
        let nominal = config
            .retry_backoff_base
            .checked_mul(1_u32 << shift)
            .unwrap_or(config.retry_backoff_cap)
            .min(config.retry_backoff_cap);
        let spread = nominal / 4;
        let floor = nominal.saturating_sub(spread);
        let slots = spread.as_nanos().saturating_add(1);
        let mixed = mix64(seed ^ u64::from(attempts));
        let jitter_ns = u128::from(mixed) % slots;
        let jitter = Duration::new(
            u64::try_from(jitter_ns / 1_000_000_000).unwrap_or(u64::MAX),
            u32::try_from(jitter_ns % 1_000_000_000).unwrap_or(u32::MAX),
        );
        let delay = floor.saturating_add(jitter).min(config.retry_backoff_cap);
        Self {
            attempts,
            at: now + delay,
        }
    }
}

fn jitter_seed(local_account: AccountId, packet_id: Option<PacketId>) -> u64 {
    let mut hasher = blake3::Hasher::new_derive_key("hub relationship publication retry jitter");
    hasher.update(local_account.as_bytes());
    if let Some(packet_id) = packet_id {
        hasher.update(packet_id.as_bytes());
    }
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&hasher.finalize().as_bytes()[..8]);
    u64::from_le_bytes(bytes)
}

const fn mix64(mut value: u64) -> u64 {
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

struct WorkPage {
    packet_ids: Vec<PacketId>,
    next_cursor: Option<PacketId>,
}

enum WorkResult {
    Completed,
    Terminal,
    /// Left for the full network (AP-4).
    Waiting,
    Retryable(String),
    Fatal(String),
}

struct WorkError {
    retryable: bool,
    message: String,
}

impl WorkError {
    #[cfg(test)]
    fn retryable(message: impl Into<String>) -> Self {
        Self {
            retryable: true,
            message: message.into(),
        }
    }

    fn fatal(message: impl Into<String>) -> Self {
        Self {
            retryable: false,
            message: message.into(),
        }
    }
}

trait RecoveryWorker: Send + Sync {
    fn page(
        &self,
        local_account: AccountId,
        cursor: Option<PacketId>,
        limit: usize,
    ) -> Result<WorkPage, WorkError>;
    fn reconcile(&self, local_account: AccountId, packet_id: PacketId) -> WorkResult;
    /// F8: records whether `packet_id` is waiting for the network in this runtime.
    fn note_waiting(&self, _local_account: AccountId, _packet_id: PacketId, _waiting: bool) {}
}

struct StoreRecoveryWorker {
    app: Arc<HubApp>,
    /// No network runs: see [`RelationshipPublicationRuntime::spawn_without_network`].
    offline: bool,
}

impl RecoveryWorker for StoreRecoveryWorker {
    fn page(
        &self,
        local_account: AccountId,
        cursor: Option<PacketId>,
        limit: usize,
    ) -> Result<WorkPage, WorkError> {
        #[cfg(test)]
        if crate::friend_test_hooks::reached(
            crate::friend_test_hooks::Keyed::StoreRecoveryPageFails,
            crate::friend_test_hooks::account(local_account),
            &self.app,
        ) {
            return Err(WorkError::fatal(
                "relationship publication page failed by test hook",
            ));
        }
        self.app
            .store()
            .relationships()
            .page_publications(local_account, cursor, limit)
            .map(|page| WorkPage {
                packet_ids: page
                    .records
                    .into_iter()
                    .map(|record| record.packet_id)
                    .collect(),
                next_cursor: page.next_cursor,
            })
            .map_err(work_error)
    }

    fn reconcile(&self, local_account: AccountId, packet_id: PacketId) -> WorkResult {
        let recovery = RelationshipPublicationRecovery::new(&self.app);
        let disposition = if self.offline {
            recovery.reconcile_one_disposition_offline(local_account, packet_id)
        } else {
            recovery.reconcile_one_disposition(local_account, packet_id)
        };
        match disposition {
            RelationshipPublicationRecoveryDisposition::Completed(_) => WorkResult::Completed,
            RelationshipPublicationRecoveryDisposition::Terminal(_) => WorkResult::Terminal,
            RelationshipPublicationRecoveryDisposition::Waiting => WorkResult::Waiting,
            RelationshipPublicationRecoveryDisposition::Retryable(error) => {
                WorkResult::Retryable(error.to_string())
            }
            RelationshipPublicationRecoveryDisposition::Fatal(error) => {
                WorkResult::Fatal(error.to_string())
            }
        }
    }

    fn note_waiting(&self, local_account: AccountId, packet_id: PacketId, waiting: bool) {
        self.app
            .note_network_waiting_publication(local_account, packet_id, waiting);
        if waiting
            && let Err(error) = self.app.store().relationships().mark_publication_waiting(
                local_account,
                packet_id,
                hub_core::time::unix_now_ms_saturating(),
            )
        {
            tracing::warn!(
                ?packet_id,
                %error,
                "relationship publication: the first wait could not be recorded"
            );
        }
    }
}

fn work_error(error: hub_store::RelationshipStoreError) -> WorkError {
    let error = RelationshipPublicationError::from(error);
    WorkError {
        retryable: error.is_retryable(),
        message: error.to_string(),
    }
}

type SleepFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

trait MonotonicClock: Send + Sync {
    fn now(&self) -> Instant;
    fn sleep_until(&self, deadline: Instant) -> SleepFuture<'_>;
}

struct TokioMonotonicClock;

impl MonotonicClock for TokioMonotonicClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep_until(&self, deadline: Instant) -> SleepFuture<'_> {
        Box::pin(tokio::time::sleep_until(deadline))
    }
}

/// Publishes the runtime's snapshots, and holds its owner claim so the stopped snapshot goes out
/// only after the claim is released: a caller that sees the runtime stopped can start the next
/// owner at once.
struct RuntimeFinalizer {
    snapshots: watch::Sender<Option<RelationshipPublicationRuntimeSnapshot>>,
    _owner: Option<RelationshipPublicationOwnerClaim>,
    last: RelationshipPublicationRuntimeSnapshot,
    finished: bool,
}

impl RuntimeFinalizer {
    fn new(
        snapshots: watch::Sender<Option<RelationshipPublicationRuntimeSnapshot>>,
        owner: RelationshipPublicationOwnerClaim,
    ) -> Self {
        Self {
            snapshots,
            _owner: Some(owner),
            last: RelationshipPublicationRuntimeSnapshot {
                trigger: RelationshipPublicationRuntimeTrigger::Startup,
                report: RelationshipPublicationRuntimeReport::default(),
                running: true,
                degraded: true,
                fatal: false,
                fatal_count: 0,
                disposition: RelationshipPublicationRuntimeDisposition::Retryable,
                last_error: Some(
                    "relationship publication runtime stopped before startup".to_owned(),
                ),
                pending_estimate: 0,
                last_sweep: None,
            },
            finished: false,
        }
    }

    fn publish(&mut self, snapshot: RelationshipPublicationRuntimeSnapshot) {
        self.last = snapshot.clone();
        self.snapshots.send_replace(Some(snapshot));
    }

    fn finish(&mut self) {
        self._owner = None;
        self.last.running = false;
        self.snapshots.send_replace(Some(self.last.clone()));
        self.finished = true;
    }
}

impl Drop for RuntimeFinalizer {
    fn drop(&mut self) {
        if !self.finished {
            self._owner = None;
            self.last.running = false;
            self.last.degraded = true;
            if self.last.last_error.is_none() {
                self.last.last_error =
                    Some("relationship publication runtime task stopped".to_owned());
            }
            self.snapshots.send_replace(Some(self.last.clone()));
        }
    }
}

#[derive(Default)]
pub(crate) struct RelationshipPublicationOwnerRegistry {
    owners: Mutex<BTreeMap<AccountId, Weak<RelationshipPublicationOwnerLease>>>,
}

struct RelationshipPublicationWakeHandle {
    commands: mpsc::Sender<RuntimeCommand>,
    pending_error: Mutex<Option<String>>,
    /// A waiting friend operation asked for the next pass (P2 #3).
    settle: AtomicBool,
}

impl RelationshipPublicationWakeHandle {
    fn signal(&self, error: Option<String>) -> Result<(), RelationshipPublicationRuntimeError> {
        if let Some(error) = error {
            *self
                .pending_error
                .lock()
                .map_err(|_| RelationshipPublicationRuntimeError::WakeUnavailable)? = Some(error);
        }
        match self.commands.try_send(RuntimeCommand::Wake) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(RelationshipPublicationRuntimeError::RuntimeClosed)
            }
        }
    }

    fn take_error(&self) -> Option<String> {
        self.pending_error.lock().ok()?.take()
    }
}

#[derive(Default)]
pub(crate) struct RelationshipPublicationWakeRegistry {
    next_id: AtomicU64,
    state: Mutex<RelationshipPublicationWakeRegistryState>,
}

#[derive(Default)]
struct RelationshipPublicationWakeRegistryState {
    handles: BTreeMap<AccountId, RegisteredRelationshipPublicationWake>,
    unowned_errors: BTreeMap<AccountId, String>,
}

struct RegisteredRelationshipPublicationWake {
    id: u64,
    handle: Weak<RelationshipPublicationWakeHandle>,
}

impl RelationshipPublicationWakeRegistry {
    fn register(
        self: &Arc<Self>,
        local_account: AccountId,
        handle: &Arc<RelationshipPublicationWakeHandle>,
    ) -> RelationshipPublicationWakeRegistration {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let pending_error = self.state.lock().ok().and_then(|mut state| {
            let pending_error = state.unowned_errors.remove(&local_account);
            state.handles.insert(
                local_account,
                RegisteredRelationshipPublicationWake {
                    id,
                    handle: Arc::downgrade(handle),
                },
            );
            pending_error
        });
        if let Some(error) = pending_error {
            let _ = handle.signal(Some(error));
        }
        RelationshipPublicationWakeRegistration {
            registry: Arc::clone(self),
            local_account,
            id,
        }
    }

    pub(crate) fn signal_failure(&self, local_account: AccountId, error: String) -> bool {
        let registered = match self.state.lock() {
            Ok(mut state) => {
                let registered = state.handles.get(&local_account).and_then(|registered| {
                    registered
                        .handle
                        .upgrade()
                        .map(|handle| (registered.id, handle))
                });
                if registered.is_none() {
                    state.handles.remove(&local_account);
                    state.unowned_errors.insert(local_account, error.clone());
                }
                registered
            }
            Err(_) => return false,
        };
        let Some((id, handle)) = registered else {
            return false;
        };
        if handle.signal(Some(error.clone())).is_ok() {
            return true;
        }
        if let Ok(mut state) = self.state.lock() {
            if state
                .handles
                .get(&local_account)
                .is_some_and(|registered| registered.id == id)
            {
                state.handles.remove(&local_account);
                state.unowned_errors.insert(local_account, error);
            } else if let Some(replacement) = state
                .handles
                .get(&local_account)
                .and_then(|registered| registered.handle.upgrade())
            {
                drop(state);
                return replacement.signal(Some(error)).is_ok();
            }
        }
        false
    }

    pub(crate) fn signal_wake(&self, local_account: AccountId) -> bool {
        self.wake_registered(local_account, false)
    }

    /// [`Self::signal_wake`] for a friend operation waiting for a publication in flight: the
    /// pass it wakes retries every marker at once, past its backoff.
    pub(crate) fn signal_settle(&self, local_account: AccountId) -> bool {
        self.wake_registered(local_account, true)
    }

    fn wake_registered(&self, local_account: AccountId, settle: bool) -> bool {
        let registered = match self.state.lock() {
            Ok(mut state) => {
                let registered = state
                    .handles
                    .get(&local_account)
                    .and_then(|registered| registered.handle.upgrade());
                if registered.is_none() {
                    state.handles.remove(&local_account);
                }
                registered
            }
            Err(_) => return false,
        };
        registered.is_some_and(|handle| {
            if settle {
                handle.settle.store(true, Ordering::Release);
            }
            handle.signal(None).is_ok()
        })
    }

    pub(crate) fn unowned_error(&self, local_account: AccountId) -> Option<String> {
        self.state
            .lock()
            .ok()?
            .unowned_errors
            .get(&local_account)
            .cloned()
    }

    pub(crate) fn clear_unowned_error(
        &self,
        local_account: AccountId,
    ) -> Result<bool, RelationshipPublicationRuntimeError> {
        self.state
            .lock()
            .map(|mut state| state.unowned_errors.remove(&local_account).is_some())
            .map_err(|_| RelationshipPublicationRuntimeError::WakeUnavailable)
    }

    fn unregister(&self, local_account: AccountId, id: u64) {
        if let Ok(mut state) = self.state.lock()
            && state
                .handles
                .get(&local_account)
                .is_some_and(|registered| registered.id == id)
        {
            state.handles.remove(&local_account);
        }
    }
}

struct RelationshipPublicationWakeRegistration {
    registry: Arc<RelationshipPublicationWakeRegistry>,
    local_account: AccountId,
    id: u64,
}

impl Drop for RelationshipPublicationWakeRegistration {
    fn drop(&mut self) {
        self.registry.unregister(self.local_account, self.id);
    }
}

impl RelationshipPublicationOwnerRegistry {
    fn claim(
        &self,
        local_account: AccountId,
    ) -> Result<RelationshipPublicationOwnerClaim, RelationshipPublicationRuntimeError> {
        let mut owners = self
            .owners
            .lock()
            .map_err(|_| RelationshipPublicationRuntimeError::OwnerUnavailable)?;
        owners.retain(|_, owner| owner.strong_count() > 0);
        if owners.get(&local_account).and_then(Weak::upgrade).is_some() {
            return Err(RelationshipPublicationRuntimeError::DuplicateOwner);
        }
        let lease = Arc::new(RelationshipPublicationOwnerLease);
        owners.insert(local_account, Arc::downgrade(&lease));
        Ok(RelationshipPublicationOwnerClaim { _lease: lease })
    }

    #[cfg(all(test, windows))]
    pub(crate) fn has_active_owner(&self, local_account: AccountId) -> bool {
        self.owners
            .lock()
            .ok()
            .and_then(|owners| owners.get(&local_account).and_then(Weak::upgrade))
            .is_some()
    }
}

impl HubApp {
    #[cfg(all(test, windows))]
    pub(crate) fn relationship_publication_owner_active(&self, local_account: AccountId) -> bool {
        self.relationship_publication_owners
            .has_active_owner(local_account)
    }

    #[cfg(all(test, windows))]
    pub(crate) fn relationship_publication_wake_registered(
        &self,
        local_account: AccountId,
    ) -> bool {
        self.relationship_publication_wakes
            .signal_wake(local_account)
    }

    pub(crate) fn recover_pending_relationship_publications_for_activation(
        &self,
        local_account: AccountId,
    ) -> Result<
        crate::RelationshipPublicationActivationRecoveryReport,
        crate::RelationshipPublicationActivationRecoveryError,
    > {
        let Some(packet_id) = crate::relationship_publication::first_pending_for_activation(
            self.store(),
            local_account,
        )?
        else {
            self.set_network_waiting_publications(local_account, std::collections::BTreeSet::new());
            return Ok(crate::RelationshipPublicationActivationRecoveryReport::default());
        };
        let _owner = self
            .relationship_publication_owners
            .claim(local_account)
            .map_err(|error| match error {
                RelationshipPublicationRuntimeError::DuplicateOwner => {
                    let _ = self
                        .relationship_publication_wakes
                        .signal_wake(local_account);
                    crate::RelationshipPublicationActivationRecoveryError::RecoveryInProgress {
                        packet_id,
                    }
                }
                _ => crate::RelationshipPublicationActivationRecoveryError::OwnerUnavailable,
            })?;
        crate::relationship_publication::recover_pending_for_activation(self, local_account)
    }

    pub(crate) fn ensure_no_pending_relationship_publications_for_activation(
        &self,
        local_account: AccountId,
    ) -> Result<(), crate::RelationshipPublicationActivationRecoveryError> {
        let Some(packet_id) =
            crate::relationship_publication::first_blocking_for_activation(self, local_account)?
        else {
            return Ok(());
        };
        match self.relationship_publication_owners.claim(local_account) {
            Err(RelationshipPublicationRuntimeError::DuplicateOwner) => {
                let _ = self
                    .relationship_publication_wakes
                    .signal_wake(local_account);
                Err(
                    crate::RelationshipPublicationActivationRecoveryError::RecoveryInProgress {
                        packet_id,
                    },
                )
            }
            Err(_) => Err(crate::RelationshipPublicationActivationRecoveryError::OwnerUnavailable),
            Ok(_owner) => Err(
                crate::RelationshipPublicationActivationRecoveryError::MarkerAppeared { packet_id },
            ),
        }
    }
}

struct RelationshipPublicationOwnerLease;

struct RelationshipPublicationOwnerClaim {
    _lease: Arc<RelationshipPublicationOwnerLease>,
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipPublicationRuntimeError {
    #[error("relationship publication runtime configuration is invalid")]
    InvalidConfig,
    #[error("relationship publication recovery already has an owner for this local account")]
    DuplicateOwner,
    #[error("relationship publication owner registry is unavailable")]
    OwnerUnavailable,
    #[error("relationship publication runtime is closed")]
    RuntimeClosed,
    #[error("relationship publication runtime startup result was already observed")]
    StartupAlreadyObserved,
    #[error("relationship publication runtime task failed")]
    RuntimeJoin,
    #[error("relationship publication recovery wake state is unavailable")]
    WakeUnavailable,
}

#[cfg(test)]
#[path = "relationship_publication_runtime/tests.rs"]
mod tests;
