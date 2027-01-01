//! The one managed holder of the open desktop account and the swap between slots.
//!
//! A command asks for [`Active`] instead of `State<'_, DesktopState>`; a remaining app-level
//! lookup goes through [`current`] and does nothing when no account is open. A swap closes the
//! old account completely and opens another slot in the same process: see [`AccountHost::swap_to`].

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use hub_core::sync::LockExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::account_slots::{AccountSlots, AccountSlotsError, SlotId, WhileInactive};
use crate::command_error::CommandError;
use crate::startup_recovery::DesktopStartup;
use crate::state::{DesktopStartupFailure, DesktopState};

/// The one bound on a swap's drain: in-flight commands, account tasks, every `Arc`, and the
/// process-state reset must all finish within it.
pub(crate) const SWAP_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

use crate::startup_recovery::WHOLE_DEVICE_WIPE_FILE;
const WHOLE_DEVICE_WIPE_MARKER: &[u8; 8] = b"HUBWIPE1";

/// Managed once, in setup. The only thing that knows which account is open.
pub(crate) struct AccountHost {
    root: PathBuf,
    current: RwLock<Phase>,
    /// Wakes every waiter when the phase changes: a push wake waits on it for an open or a
    /// swap to end (H2).
    phase_changed: tokio::sync::Notify,
    /// When the other accounts last heard that the person is here ([`Self::record_other_accounts`]).
    last_sweep_ms: AtomicU64,
    /// One swap, open, retry or remove at a time.
    pub(crate) swap: tokio::sync::Mutex<()>,
    /// The session the page is bound to; 0 while no page is bound.
    ui_session: AtomicU64,
    in_flight: Arc<InFlight>,
    /// The last `Suspended`/`Resumed` a swap applies to the next account.
    foreground: AtomicBool,
    /// The registry and layout; `None` when the root itself could not be opened.
    slots: Mutex<Option<AccountSlots>>,
    /// The runtime a timed-out swap could not unwrap, kept for Retry. Never a "draining" state:
    /// the registry already names the new account and Retry only finishes the bound.
    retry_runtime: Mutex<Option<Arc<AccountRuntime>>>,
    retry_state: Mutex<Option<Arc<DesktopState>>>,
    /// The runtime of every eligible inactive slot in its mode, started after the open account.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    inactive: tokio::sync::Mutex<InactiveRuntimes>,
    /// Wakes a stop waiting for a slot's start to land.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    inactive_started: tokio::sync::Notify,
    /// The budget every Seeder of this process shares, made at the first seeder start.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    seeder_budget: std::sync::OnceLock<Arc<hub_app::SeederBudget>>,
    /// The device's content conditions, which the open account's watcher keeps current; every
    /// seeder's budget and content server read them.
    content_signals: tokio::sync::watch::Sender<hub_app::ContentResourceSignals>,
    /// The hourly eligibility tick runs once per process.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    eligibility_tick: AtomicBool,
    /// The slots a removal wipes now: none of them may start an inactive runtime.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    inactive_removing: Mutex<std::collections::HashSet<SlotId>>,
    /// A whole-device wipe owns every slot: no light runtime may start until the
    /// process restarts, or the wipe failed and the app keeps running.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    inactive_suspended: AtomicBool,
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    light_fake: AtomicBool,
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    light_network_disabled: AtomicBool,
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    light_blocked: Mutex<std::collections::HashSet<SlotId>>,
    #[cfg(test)]
    sync_open: AtomicBool,
    #[cfg(test)]
    drain_timeout_ms: AtomicU64,
    #[cfg(test)]
    crash_after: std::sync::atomic::AtomicU8,
    #[cfg(test)]
    step_hook: Mutex<Option<StepHook>>,
    /// Fake inactive starts open the slot's real store and hold it until their slow stop.
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    inactive_fake_holds_store: AtomicBool,
    /// Awaited by the next fake inactive start, so a test holds a start open.
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    inactive_start_hook: Mutex<Option<std::pin::Pin<Box<dyn Future<Output = ()> + Send>>>>,
    #[cfg(test)]
    unregister_times_out: AtomicBool,
    /// Run once by the next page binding while it holds the swap lock, so a test can queue a
    /// switch behind that binding.
    #[cfg(test)]
    bind_ui_hold: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Swaps queued behind another holder of the swap lock (their first lock poll was pending).
    #[cfg(test)]
    queued_swaps: AtomicU64,
}

enum Phase {
    /// The process started and the first open has not ended.
    Opening,
    Ready(Arc<AccountRuntime>),
    /// The open failed; `slot` is `None` when the accounts root itself could not be opened.
    Failed {
        slot: Option<SlotId>,
        failure: DesktopStartupFailure,
    },
    /// Opening with no account: the page shows the startup picker until one is chosen.
    Picker,
    /// Between teardown and the new open.
    Switching,
}

/// One open account: its state and every task that serves it.
pub(crate) struct AccountRuntime {
    slot: SlotId,
    state: Arc<DesktopState>,
    tasks: Mutex<Vec<(&'static str, tauri::async_runtime::JoinHandle<()>)>>,
    services_started: AtomicBool,
}

impl AccountRuntime {
    fn new(slot: SlotId, state: Arc<DesktopState>) -> Self {
        Self {
            slot,
            state,
            tasks: Mutex::new(Vec::new()),
            services_started: AtomicBool::new(false),
        }
    }

    /// The account this runtime serves.
    pub(crate) fn state(&self) -> &Arc<DesktopState> {
        &self.state
    }

    /// The slot this runtime serves.
    pub(crate) fn slot(&self) -> &SlotId {
        &self.slot
    }

    /// Starts this runtime's services once, whichever path installed the account.
    pub(crate) fn start_services_once(self: &Arc<Self>, app: &AppHandle) {
        if !self.services_started.swap(true, Ordering::AcqRel) {
            crate::start_account_services(app, self);
        }
    }

    /// Starts a task of this account and keeps its handle. The only way an account task starts.
    pub(crate) fn spawn(
        &self,
        name: &'static str,
        task: impl Future<Output = ()> + Send + 'static,
    ) {
        let handle = tauri::async_runtime::spawn(task);
        let mut tasks = self.tasks.lock_unpoisoned();
        // Per-command tasks end on their own; drop their handles so the list stays the live set.
        tasks.retain(|(_, task)| !task.inner().is_finished());
        tasks.push((name, handle));
    }

    /// Aborts every task and waits for each to end. Answers the names still running at `deadline`.
    pub(crate) async fn stop_tasks(&self, deadline: tokio::time::Instant) -> Vec<&'static str> {
        let tasks = std::mem::take(&mut *self.tasks.lock_unpoisoned());
        for (_, task) in &tasks {
            task.abort();
        }
        let mut running = Vec::new();
        for (name, task) in tasks {
            if tokio::time::timeout_at(deadline, task).await.is_err() {
                running.push(name);
            }
        }
        running
    }

    fn into_state(self) -> Arc<DesktopState> {
        self.state
    }

    /// Every task name this runtime keeps, in spawn order.
    #[cfg(test)]
    fn task_names(&self) -> Vec<&'static str> {
        self.tasks
            .lock_unpoisoned()
            .iter()
            .map(|(name, _)| *name)
            .collect()
    }
}

/// One inactive slot's runtime in the mode it was started in, or the recorder a host test
/// drives in its place.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct InactiveHandle {
    mode: WhileInactive,
    kind: InactiveKind,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum InactiveKind {
    Real(Box<crate::light_runtime::InactiveRuntime>),
    #[cfg(test)]
    Fake,
    /// A fake whose stop takes this long, for the concurrent-stop test.
    #[cfg(test)]
    SlowFake(Duration),
    /// A fake that holds the slot's real store (its redb lock) until its slow stop ends, as a
    /// real runtime does while it goes offline and closes.
    #[cfg(test)]
    HeldStore(Box<DesktopState>),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InactiveHandle {
    /// The host test's recorder in `mode`.
    #[cfg(test)]
    const fn fake(mode: WhileInactive) -> Self {
        Self {
            mode,
            kind: InactiveKind::Fake,
        }
    }

    async fn stop(self) {
        match self.kind {
            InactiveKind::Real(runtime) => runtime.stop().await,
            #[cfg(test)]
            InactiveKind::Fake => {}
            #[cfg(test)]
            InactiveKind::SlowFake(stop) => tokio::time::sleep(stop).await,
            #[cfg(test)]
            InactiveKind::HeldStore(state) => {
                tokio::time::sleep(HELD_STORE_STOP).await;
                drop(state);
            }
        }
    }

    #[cfg(test)]
    fn task_count(&self) -> usize {
        match &self.kind {
            InactiveKind::Fake | InactiveKind::SlowFake(_) | InactiveKind::HeldStore(_) => 2,
            InactiveKind::Real(runtime) => runtime.task_count(),
        }
    }
}

/// The inactive runtimes: those running, and the slots whose start runs outside the swap lock
/// now. A stop of a starting slot waits for its start to land first.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
struct InactiveRuntimes {
    running: HashMap<SlotId, InactiveHandle>,
    starting: std::collections::HashSet<SlotId>,
}

/// The pause between two inactive starts of one reconcile, before its jitter.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const INACTIVE_START_STAGGER: std::time::Duration = std::time::Duration::from_secs(2);
/// How often the host re-checks every inactive slot's eligibility: a dead-hand deadline that
/// passes while a slot runs stops it within this.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const INACTIVE_ELIGIBILITY_TICK: std::time::Duration = std::time::Duration::from_secs(60 * 60);
/// How long the host test's store-holding fake takes to stop.
#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
const HELD_STORE_STOP: std::time::Duration = std::time::Duration::from_millis(400);
/// The bound on each inactive runtime's stop; every stop runs at once.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const INACTIVE_STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Counts the live [`Active`] values and wakes the swap when the last one drops.
struct InFlight {
    count: Mutex<usize>,
    zero: tokio::sync::Notify,
}

impl InFlight {
    fn new() -> Self {
        Self {
            count: Mutex::new(0),
            zero: tokio::sync::Notify::new(),
        }
    }

    fn guard(self: &Arc<Self>) -> InFlightGuard {
        *self.count.lock_unpoisoned() += 1;
        InFlightGuard {
            in_flight: Arc::clone(self),
        }
    }

    /// Waits until no `Active` is alive. Answers whether it reached zero in time.
    async fn wait_zero(&self, deadline: tokio::time::Instant) -> bool {
        loop {
            let notified = self.zero.notified();
            if *self.count.lock_unpoisoned() == 0 {
                return true;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return *self.count.lock_unpoisoned() == 0;
            }
        }
    }
}

/// Tries to take the only reference until `deadline`; a holder that drops within the bound is
/// not a drain failure.
async fn unwrap_within<T>(mut value: Arc<T>, deadline: tokio::time::Instant) -> Result<T, Arc<T>> {
    loop {
        match Arc::try_unwrap(value) {
            Ok(value) => return Ok(value),
            Err(kept) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(kept);
                }
                value = kept;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}

struct InFlightGuard {
    in_flight: Arc<InFlight>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut count = self.in_flight.count.lock_unpoisoned();
        *count = count.saturating_sub(1);
        if *count == 0 {
            drop(count);
            self.in_flight.zero.notify_waiters();
        }
    }
}

#[cfg(test)]
type StepHook = Arc<dyn Fn(SwapStep) + Send + Sync>;

/// The numbered steps a swap test may stop after, and the ordering a probe records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwapStep {
    UiGateClosed,
    EdgesEnded,
    ShutdownReturned,
    DrainDone,
    StateForgotten,
    RegistryWritten,
    TargetOpenStarted,
    TargetOpened,
}

impl AccountHost {
    /// Opens the accounts root and its registry; a root that cannot be opened is a Retry-only
    /// startup failure held in the phase.
    pub(crate) fn open(root: &Path, now_ms: u64) -> Self {
        let host = Self {
            root: root.to_path_buf(),
            current: RwLock::new(Phase::Opening),
            phase_changed: tokio::sync::Notify::new(),
            last_sweep_ms: AtomicU64::new(0),
            swap: tokio::sync::Mutex::new(()),
            ui_session: AtomicU64::new(0),
            in_flight: Arc::new(InFlight::new()),
            foreground: AtomicBool::new(true),
            slots: Mutex::new(None),
            retry_runtime: Mutex::new(None),
            retry_state: Mutex::new(None),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            inactive: tokio::sync::Mutex::new(InactiveRuntimes::default()),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            inactive_started: tokio::sync::Notify::new(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            seeder_budget: std::sync::OnceLock::new(),
            content_signals: tokio::sync::watch::Sender::new(
                hub_app::ContentResourceSignals::unknown(),
            ),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            eligibility_tick: AtomicBool::new(false),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            inactive_removing: Mutex::new(std::collections::HashSet::new()),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            inactive_suspended: AtomicBool::new(false),
            #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
            light_fake: AtomicBool::new(false),
            #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
            light_network_disabled: AtomicBool::new(false),
            #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
            light_blocked: Mutex::new(std::collections::HashSet::new()),
            #[cfg(test)]
            sync_open: AtomicBool::new(false),
            #[cfg(test)]
            drain_timeout_ms: AtomicU64::new(SWAP_DRAIN_TIMEOUT.as_millis() as u64),
            #[cfg(test)]
            crash_after: std::sync::atomic::AtomicU8::new(0),
            #[cfg(test)]
            step_hook: Mutex::new(None),
            #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
            inactive_fake_holds_store: AtomicBool::new(false),
            #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
            inactive_start_hook: Mutex::new(None),
            #[cfg(test)]
            unregister_times_out: AtomicBool::new(false),
            #[cfg(test)]
            bind_ui_hold: Mutex::new(None),
            #[cfg(test)]
            queued_swaps: AtomicU64::new(0),
        };
        // A whole-device wipe that a kill interrupted owns every slot: open and adopt
        // nothing until prepare_startup finishes it.
        if host.whole_device_wipe_pending() {
            return host;
        }
        let opened = AccountSlots::open(root, now_ms);
        match opened {
            Ok(slots) => *host.slots.lock_unpoisoned() = Some(slots),
            Err(error) => {
                let failure = root_failure(&error);
                tracing::error!(code = failure.code(), %error, "accounts root did not open");
                host.set_phase(Phase::Failed {
                    slot: None,
                    failure,
                });
            }
        }
        host
    }

    /// Makes `state` the open account and answers the runtime every account task starts through.
    /// The page binds separately with `accounts_bind_ui`; a swap must not inherit an old binding.
    pub(crate) fn install(&self, slot: SlotId, state: DesktopState) -> Arc<AccountRuntime> {
        let runtime = Arc::new(AccountRuntime::new(slot, Arc::new(state)));
        self.set_phase(Phase::Ready(Arc::clone(&runtime)));
        runtime
    }

    /// The session the page is bound to; 0 while no page is bound.
    pub(crate) fn ui_session(&self) -> u64 {
        self.ui_session.load(Ordering::Acquire)
    }

    /// The accounts root this host opened.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Records that a slot wipe owes its page storage a purge; a failure only delays it.
    fn mark_page_storage_purge(&self, slot: &SlotId) {
        if let Err(error) = crate::web_storage_purge::mark(&self.root, slot) {
            tracing::warn!(
                slot = %slot.as_str(),
                %error,
                "the page storage purge marker could not be written"
            );
        }
    }

    /// Drops a purge mark whose wipe never started: the account survives, so its page data must.
    fn discard_page_storage_purge(&self, slot: &SlotId) {
        if let Err(error) = crate::web_storage_purge::discard(&self.root, slot) {
            tracing::warn!(
                slot = %slot.as_str(),
                %error,
                "the page storage purge marker could not be rolled back"
            );
        }
    }

    /// Records that an open attempt failed.
    pub(crate) fn fail(&self, slot: Option<SlotId>, failure: DesktopStartupFailure) {
        self.set_phase(Phase::Failed { slot, failure });
    }

    /// The current phase's failure, when it failed.
    pub(crate) fn failure(&self) -> Option<DesktopStartupFailure> {
        match &*self.read() {
            Phase::Failed { failure, .. } => Some(*failure),
            _ => None,
        }
    }

    /// Whether the failure belongs to the accounts root rather than one slot.
    pub(crate) fn root_failed(&self) -> bool {
        matches!(&*self.read(), Phase::Failed { slot: None, .. })
    }

    /// The person uses `state`'s account now: the inactivity wipe of every other account on this
    /// device counts from here too. It runs on a blocking worker, under the same lock as switches
    /// and removals.
    pub(crate) fn record_other_accounts(&self, state: &Arc<DesktopState>, now: u64, interval: u64) {
        let _swap = self.swap.blocking_lock();
        if !self
            .current()
            .is_some_and(|current| Arc::ptr_eq(&current, state))
        {
            return;
        }
        let Some(active) = self.current_slot() else {
            return;
        };
        let last = self.last_sweep_ms.load(Ordering::Relaxed);
        if last != 0 && now >= last && now - last < interval {
            return;
        }
        self.last_sweep_ms.store(now, Ordering::Relaxed);
        for entry in self.entries().unwrap_or_default() {
            let Ok(slot) = SlotId::parse(&entry.slot) else {
                continue;
            };
            if slot == active {
                continue;
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                let inactive = self.inactive.blocking_lock();
                if inactive.running.contains_key(&slot) || inactive.starting.contains(&slot) {
                    continue;
                }
            }
            if let Some(dir) = self.slot_dir(&slot)
                && let Err(error) =
                    hub_app::DeadhandSettings::record_closed_slot_presence(&dir, now)
            {
                tracing::warn!(%error, "could not record account activity");
            }
        }
    }

    /// The slot the phase names, else the registry's active one. The picker names none: its
    /// rows are all inactive until one is chosen.
    pub(crate) fn current_slot(&self) -> Option<SlotId> {
        match &*self.read() {
            Phase::Ready(runtime) => Some(runtime.slot().clone()),
            Phase::Failed {
                slot: Some(slot), ..
            } => Some(slot.clone()),
            Phase::Picker => return None,
            Phase::Failed { slot: None, .. } | Phase::Opening | Phase::Switching => None,
        }
        .or_else(|| {
            self.slots
                .lock_unpoisoned()
                .as_ref()
                .and_then(|slots| SlotId::parse(&slots.active().slot).ok())
        })
    }

    /// The open account; `None` while the first open runs, after it failed, or during a swap.
    pub(crate) fn current(&self) -> Option<Arc<DesktopState>> {
        self.current_runtime()
            .map(|runtime| Arc::clone(runtime.state()))
    }

    /// The open account's runtime; `None` while the first open runs, after it failed, or during
    /// a swap.
    pub(crate) fn current_runtime(&self) -> Option<Arc<AccountRuntime>> {
        match &*self.read() {
            Phase::Ready(runtime) => Some(Arc::clone(runtime)),
            Phase::Opening | Phase::Failed { .. } | Phase::Picker | Phase::Switching => None,
        }
    }

    /// A command's account: only a bound page may use it.
    pub(crate) fn active(&self) -> Result<Active, &'static str> {
        match &*self.read() {
            Phase::Ready(runtime) => {
                if self.ui_session.load(Ordering::Acquire) != runtime.state.event_session_id() {
                    return Err("account_switching");
                }
                Ok(Active {
                    state: Arc::clone(runtime.state()),
                    runtime: Arc::clone(runtime),
                    _guard: self.in_flight.guard(),
                })
            }
            Phase::Failed { failure, .. } => Err(failure.code()),
            Phase::Picker => Err("account_no_open"),
            Phase::Opening | Phase::Switching => Err("account_switching"),
        }
    }

    /// Binds the loaded page to the current account while no swap can start between the wait
    /// and the binding: the first call of a freshly loaded page. A slot whose page storage is
    /// still waiting for its purge refuses the bind, so no command reads the old page's data.
    pub(crate) async fn bind_ui_after_swap(&self) -> Result<(String, u64), &'static str> {
        let _swap = self.swap.lock().await;
        // A purge the page keeps failing refuses only a bounded number of binds (D03).
        let pending_bind = self.current_slot().is_some_and(|slot| {
            crate::web_storage_purge::pending(&self.root).contains(&slot)
                && crate::web_storage_purge::refuse_bind(&self.root, &slot).unwrap_or_else(
                    |error| {
                        tracing::warn!(%error, "the page storage purge refusal was not counted");
                        true
                    },
                )
        });
        if pending_bind {
            return Err("account_storage_purge_pending");
        }
        Ok(self.bind_ui())
    }

    /// Binds the loaded page to the current account; the picker and a failed slot bind with
    /// no session. The picker binds no slot: every row is inert until one is chosen.
    pub(crate) fn bind_ui(&self) -> (String, u64) {
        #[cfg(test)]
        if let Some(hold) = self.bind_ui_hold.lock_unpoisoned().take() {
            hold();
        }
        let phase = self.read();
        if matches!(&*phase, Phase::Picker) {
            self.ui_session.store(0, Ordering::Release);
            return (String::new(), 0);
        }
        let (slot, session) = match &*phase {
            Phase::Ready(runtime) => (
                Some(runtime.slot().clone()),
                runtime.state.event_session_id(),
            ),
            Phase::Failed { slot, .. } => (slot.clone(), 0),
            Phase::Opening | Phase::Picker | Phase::Switching => (None, 0),
        };
        let slot = slot
            .or_else(|| {
                self.slots
                    .lock_unpoisoned()
                    .as_ref()
                    .and_then(|slots| SlotId::parse(&slots.active().slot).ok())
            })
            .map_or_else(String::new, |slot| slot.as_str().to_owned());
        self.ui_session.store(session, Ordering::Release);
        (slot, session)
    }

    /// The window went to the background (`false`) or came back. The record waits for an
    /// account that opens later, and the open account, answered here, hears it at once (H1).
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    pub(crate) fn foreground_changed(
        &self,
        foreground: bool,
        platform: &dyn SwapPlatform,
    ) -> Option<Arc<DesktopState>> {
        self.foreground.store(foreground, Ordering::Release);
        let state = self.current()?;
        platform.apply_lifecycle(&state, foreground);
        Some(state)
    }

    #[must_use]
    pub(crate) fn foreground(&self) -> bool {
        self.foreground.load(Ordering::Acquire)
    }

    /// The directory a slot's store lives in.
    pub(crate) fn slot_dir(&self, slot: &SlotId) -> Option<PathBuf> {
        self.slots
            .lock_unpoisoned()
            .as_ref()
            .map(|slots| slots.slot_dir(slot))
    }

    /// The registry entries in display order, if the root opened.
    pub(crate) fn entries(&self) -> Option<Vec<crate::account_slots::AccountEntry>> {
        self.slots
            .lock_unpoisoned()
            .as_ref()
            .map(|slots| slots.accounts().to_vec())
    }

    /// Whether a slot holds a switcher avatar within its size bound.
    pub(crate) fn has_avatar(&self, slot: &SlotId) -> bool {
        self.slots
            .lock_unpoisoned()
            .as_ref()
            .is_some_and(|slots| slots.has_avatar(slot))
    }

    /// The cached switcher avatar, at most one MiB.
    pub(crate) fn avatar_bytes(&self, slot: &SlotId) -> Result<Vec<u8>, CommandError> {
        let path = {
            let slots = self.slots.lock_unpoisoned();
            let slots = slots
                .as_ref()
                .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
            if slots.entry(slot).is_none() {
                return Err(CommandError::from_code("account_slot_unknown"));
            }
            slots.avatar_path(slot)
        };
        const MAX_AVATAR_IPC_BYTES: u64 = 1024 * 1024;
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_AVATAR_IPC_BYTES => {
                std::fs::read(path)
                    .map_err(|_| CommandError::from_code("accounts_registry_write_failed"))
            }
            _ => Ok(Vec::new()),
        }
    }

    /// Renames a slot and rewrites the native route list with the shown label.
    pub(crate) fn rename(&self, slot: &SlotId, label: &str) -> Result<(), CommandError> {
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots
            .as_mut()
            .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
        slots
            .rename(slot, label)
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))?;
        slots
            .write_push_routes()
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))
    }

    /// Marks the one slot the next start opens directly, or clears the mark.
    pub(crate) fn set_auto_open(&self, slot: &SlotId, enabled: bool) -> Result<(), CommandError> {
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots
            .as_mut()
            .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
        slots
            .set_auto_open(slot, enabled)
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))
    }

    /// Records the open account's unread badge, which the picker reads without its store.
    pub(crate) fn record_unread(&self, slot: &SlotId, count: u32) -> Result<(), CommandError> {
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots
            .as_mut()
            .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
        slots
            .set_unread_count(slot, count)
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))
    }

    /// Records what `slot` does while it is not the one in use. The caller then runs the
    /// reconcile, which stops its runtime and starts it again in the new mode.
    pub(crate) fn set_while_inactive(
        &self,
        slot: &SlotId,
        mode: WhileInactive,
    ) -> Result<(), CommandError> {
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots
            .as_mut()
            .ok_or_else(|| CommandError::from_code("account_while_inactive_write_failed"))?;
        slots
            .set_while_inactive(slot, mode)
            .map_err(|error| match error {
                AccountSlotsError::UnknownSlot => CommandError::from_code(slot_error_code(&error)),
                _ => CommandError::from_code("account_while_inactive_write_failed"),
            })
    }

    /// Whether `entry` may run while not in use at all: it holds an account, its last open did
    /// not fail, no wipe is pending and the app password does not seal it. Phones never run one.
    pub(crate) fn inactive_eligible(
        &self,
        entry: &crate::account_slots::AccountEntry,
        slot: &SlotId,
    ) -> bool {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let Some(directory) = self.slot_dir(slot) else {
                return false;
            };
            self.light_slot_is_eligible(
                entry,
                slot,
                &directory,
                hub_core::time::unix_now_ms_saturating(),
            )
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = (entry, slot);
            false
        }
    }

    /// Whether the app password seals `slot`'s account, the reason its row names when it may not
    /// run while not in use. Phones say no: they hide the choice.
    pub(crate) fn password_sealed(&self, slot: &SlotId) -> bool {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            #[cfg(test)]
            if self.light_fake.load(Ordering::Acquire) {
                return self.light_blocked.lock_unpoisoned().contains(slot);
            }
            self.slot_dir(slot)
                .is_some_and(|directory| crate::light_runtime::vault_needs_password(&directory))
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = slot;
            false
        }
    }

    /// Publishes the device's content conditions to every seeder; the open account's watcher
    /// calls it with each reading.
    pub(crate) fn set_content_signals(&self, signals: hub_app::ContentResourceSignals) {
        self.content_signals.send_if_modified(|current| {
            let changed = *current != signals;
            *current = signals;
            changed
        });
    }

    /// The eligible inactive slots that run in some mode, in registry order, with their
    /// directories and modes.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn inactive_candidates(&self) -> Vec<(SlotId, PathBuf, WhileInactive)> {
        if self.light_network_is_disabled()
            || self.inactive_suspended.load(Ordering::Acquire)
            || self.whole_device_wipe_pending()
        {
            return Vec::new();
        }
        let active = self.current_slot();
        let now = hub_core::time::unix_now_ms_saturating();
        let slots = self.slots.lock_unpoisoned();
        let Some(slots) = slots.as_ref() else {
            return Vec::new();
        };
        slots
            .accounts()
            .iter()
            .filter(|entry| entry.while_inactive != WhileInactive::Off)
            .filter(|entry| {
                let removing = self.inactive_removing.lock_unpoisoned();
                !removing.iter().any(|slot| slot.as_str() == entry.slot)
            })
            .filter(|entry| {
                active
                    .as_ref()
                    .is_none_or(|active| active.as_str() != entry.slot)
            })
            .filter_map(|entry| {
                let slot = SlotId::parse(&entry.slot).ok()?;
                let directory = slots.slot_dir(&slot);
                self.light_slot_is_eligible(entry, &slot, &directory, now)
                    .then_some((slot, directory, entry.while_inactive))
            })
            .collect()
    }

    /// Whether the process runs with the network disabled (the host test sets it directly).
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn light_network_is_disabled(&self) -> bool {
        #[cfg(test)]
        if self.light_network_disabled.load(Ordering::Acquire) {
            return true;
        }
        crate::light_runtime::light_network_disabled()
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn light_slot_is_eligible(
        &self,
        entry: &crate::account_slots::AccountEntry,
        slot: &SlotId,
        directory: &Path,
        now_ms: u64,
    ) -> bool {
        #[cfg(not(test))]
        let _ = slot;
        #[cfg(test)]
        if self.light_fake.load(Ordering::Acquire) {
            return entry.account_id.is_some()
                && entry.last_failure.is_none()
                && !self.light_blocked.lock_unpoisoned().contains(slot);
        }
        crate::light_runtime::slot_is_eligible(entry, directory, now_ms)
    }

    /// Starts and stops inactive runtimes until every eligible inactive slot runs one in its
    /// mode and no other slot does. The stops run under the swap lock; each start runs outside
    /// it, one after another with a short stagger, and lands only if its slot still wants that
    /// mode, so a swap issued meanwhile never waits for every start.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    ///
    /// A start that lands unwanted (its slot was opened, removed or given another mode while it
    /// ran) is stopped, and the reconcile runs again, so a mode chosen meanwhile still starts.
    pub(crate) async fn reconcile_inactive_runtimes(&self, app: Option<&AppHandle>) {
        loop {
            let missing = {
                let _swap = self.swap.lock().await;
                self.stop_stale_inactive_runtimes().await
            };
            let now = hub_core::time::unix_now_ms_saturating();
            let mut changed_meanwhile = false;
            for (index, (slot, directory, mode)) in missing.into_iter().enumerate() {
                if index > 0 && !self.fake_inactive() {
                    let jitter =
                        Duration::from_millis(hub_core::time::unix_now_ms_saturating() % 1_000);
                    tokio::time::sleep(INACTIVE_START_STAGGER + jitter).await;
                }
                if !self.claim_inactive_start(&slot, mode).await {
                    continue;
                }
                let handle = self.start_inactive(app, &slot, &directory, mode, now).await;
                changed_meanwhile |= self.land_inactive_start(slot, mode, handle).await;
            }
            if !changed_meanwhile {
                return;
            }
        }
    }

    /// Stops every runtime whose slot no longer wants it in its mode, all at once, and answers
    /// the candidates that run nothing yet. Called under the swap lock.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn stop_stale_inactive_runtimes(&self) -> Vec<(SlotId, PathBuf, WhileInactive)> {
        let candidates = self.inactive_candidates();
        let stale = {
            let mut runtimes = self.inactive.lock().await;
            let stale_slots = runtimes
                .running
                .iter()
                .filter(|(slot, handle)| {
                    !candidates
                        .iter()
                        .any(|(wanted, _, mode)| wanted == *slot && *mode == handle.mode)
                })
                .map(|(slot, _)| slot.clone())
                .collect::<Vec<_>>();
            stale_slots
                .into_iter()
                .filter_map(|slot| runtimes.running.remove(&slot))
                .collect::<Vec<_>>()
        };
        stop_concurrently(stale).await;
        let runtimes = self.inactive.lock().await;
        candidates
            .into_iter()
            .filter(|(slot, _, _)| {
                !runtimes.running.contains_key(slot) && !runtimes.starting.contains(slot)
            })
            .collect()
    }

    /// Whether `slot` still wants to run in `mode`.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn wants_inactive(&self, slot: &SlotId, mode: WhileInactive) -> bool {
        self.inactive_candidates()
            .iter()
            .any(|(candidate, _, wanted)| candidate == slot && *wanted == mode)
    }

    /// Marks `slot` as starting in `mode` if it still wants that and runs nothing.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// "Wanted" is read under the runtimes' lock: a swap or removal makes the slot unwanted
    /// before its stop takes that lock, so a claim either sees that or is seen by the stop.
    async fn claim_inactive_start(&self, slot: &SlotId, mode: WhileInactive) -> bool {
        let mut runtimes = self.inactive.lock().await;
        if runtimes.running.contains_key(slot)
            || runtimes.starting.contains(slot)
            || !self.wants_inactive(slot, mode)
        {
            return false;
        }
        runtimes.starting.insert(slot.clone());
        true
    }

    /// Keeps a finished start if its slot still wants that mode. Else it stops it while the
    /// slot still counts as starting, so a swap or removal waiting for the start goes on only
    /// once the store is free. Answers whether it stopped an unwanted start.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn land_inactive_start(
        &self,
        slot: SlotId,
        mode: WhileInactive,
        handle: Option<InactiveHandle>,
    ) -> bool {
        let unwanted = {
            let mut runtimes = self.inactive.lock().await;
            match handle {
                Some(handle) if self.wants_inactive(&slot, mode) => {
                    runtimes.running.insert(slot.clone(), handle);
                    None
                }
                other => other,
            }
        };
        let stopped = unwanted.is_some();
        if let Some(handle) = unwanted {
            handle.stop().await;
        }
        self.inactive.lock().await.starting.remove(&slot);
        self.inactive_started.notify_waiters();
        stopped
    }

    /// Whether the host test's recorder stands in for every inactive runtime.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn fake_inactive(&self) -> bool {
        #[cfg(test)]
        if self.light_fake.load(Ordering::Acquire) {
            return true;
        }
        false
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn start_inactive(
        &self,
        app: Option<&AppHandle>,
        slot: &SlotId,
        directory: &Path,
        mode: WhileInactive,
        now_ms: u64,
    ) -> Option<InactiveHandle> {
        #[cfg(test)]
        if self.light_fake.load(Ordering::Acquire) {
            let held = self
                .inactive_fake_holds_store
                .load(Ordering::Acquire)
                .then(|| DesktopState::open(Some(directory)).expect("the fake holds the store"));
            let hook = self.inactive_start_hook.lock_unpoisoned().take();
            if let Some(hook) = hook {
                hook.await;
            }
            return Some(match held {
                Some(state) => InactiveHandle {
                    mode,
                    kind: InactiveKind::HeldStore(Box::new(state)),
                },
                None => InactiveHandle::fake(mode),
            });
        }
        let app = app?;
        let seeder = (mode == WhileInactive::Seeder).then(|| self.seeder_budget());
        match crate::light_runtime::InactiveRuntime::start(
            app,
            slot.clone(),
            directory,
            now_ms,
            seeder,
        )
        .await
        {
            Ok(runtime) => Some(InactiveHandle {
                mode,
                kind: InactiveKind::Real(Box::new(runtime)),
            }),
            Err(error) => {
                tracing::warn!(slot = %slot.as_str(), ?mode, %error, "inactive runtime: not started");
                None
            }
        }
    }

    /// The budget every seeder shares, made once with the device's content conditions.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn seeder_budget(&self) -> Arc<hub_app::SeederBudget> {
        Arc::clone(
            self.seeder_budget.get_or_init(|| {
                Arc::new(hub_app::SeederBudget::new(self.content_signals.subscribe()))
            }),
        )
    }

    /// The device's content conditions, for a seeder's content server.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn subscribe_content_signals(
        &self,
    ) -> tokio::sync::watch::Receiver<hub_app::ContentResourceSignals> {
        self.content_signals.subscribe()
    }

    /// Stops one slot's inactive runtime, if it runs, after a start of it already under way has
    /// landed. Called before a full open of that slot.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn stop_inactive_runtime(&self, slot: &SlotId) {
        loop {
            let started = self.inactive_started.notified();
            tokio::pin!(started);
            started.as_mut().enable();
            let mut runtimes = self.inactive.lock().await;
            if !runtimes.starting.contains(slot) {
                let handle = runtimes.running.remove(slot);
                drop(runtimes);
                if let Some(handle) = handle {
                    handle.stop().await;
                }
                return;
            }
            drop(runtimes);
            started.await;
        }
    }

    /// Stops every inactive runtime within one bound, for the desktop's quit deadline. A
    /// reconcile that holds the runtimes' lock across a stop cannot delay the exit forever.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn stop_all_inactive_runtimes_within(&self, timeout: Duration) -> bool {
        tokio::time::timeout(timeout, self.stop_all_inactive_runtimes())
            .await
            .is_ok()
    }

    /// Stops every inactive runtime at once, each within its own bound: app quit or a wipe.
    /// No start begins from here (a failed wipe resumes them), and a start in flight lands as
    /// unwanted and stops before this returns.
    pub(crate) async fn stop_all_inactive_runtimes(&self) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            self.suspend_inactive_runtimes();
            let handles = {
                let mut runtimes = self.inactive.lock().await;
                runtimes
                    .running
                    .drain()
                    .map(|(_, handle)| handle)
                    .collect::<Vec<_>>()
            };
            stop_concurrently(handles).await;
            loop {
                let started = self.inactive_started.notified();
                tokio::pin!(started);
                started.as_mut().enable();
                if self.inactive.lock().await.starting.is_empty() {
                    return;
                }
                started.await;
            }
        }
    }

    /// A whole-device wipe owns every slot from here: no reconcile may start a
    /// light runtime again, even if the best-effort wipe marker could not be written.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn suspend_inactive_runtimes(&self) {
        self.inactive_suspended.store(true, Ordering::Release);
    }

    /// The wipe failed and the app keeps running: lights may start again.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn resume_inactive_runtimes(&self) {
        self.inactive_suspended.store(false, Ordering::Release);
    }

    /// Records activity a light runtime saw and tells the page, so the picker and switcher
    /// refresh without reading that slot's store.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn mark_light_activity(
        &self,
        slot: &SlotId,
        count: u32,
    ) -> Result<(), CommandError> {
        if count == 0 {
            return Ok(());
        }
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots
            .as_mut()
            .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
        slots
            .mark_light_activity(slot, count)
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))
    }

    /// The local label a light notice shows, and whether the whole-app lock hides its content.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn light_notice_target(&self, slot: &SlotId) -> (String, bool) {
        let label = self
            .entries()
            .and_then(|entries| {
                entries
                    .into_iter()
                    .find(|entry| entry.slot == slot.as_str())
                    .map(|entry| entry.label)
            })
            .unwrap_or_default();
        (label, self.content_hidden())
    }

    /// Whether the open account's whole-app lock hides content. No open account counts as
    /// hidden: the picker is a locked-surface screen.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn content_hidden(&self) -> bool {
        self.current().is_none_or(|state| {
            state
                .app_lock_status()
                .map_or(true, |status| status.locked())
        })
    }

    /// The number of account tasks the current runtime keeps, for the swap leak tests.
    #[cfg(test)]
    pub(crate) fn current_task_count(&self) -> Option<usize> {
        self.current_runtime()
            .map(|runtime| runtime.task_names().len())
    }

    /// Opens the root again after it failed.
    fn reopen_root(&self, now_ms: u64) -> Result<(), DesktopStartupFailure> {
        let slots = AccountSlots::open(&self.root, now_ms).map_err(|error| root_failure(&error))?;
        *self.slots.lock_unpoisoned() = Some(slots);
        self.set_phase(Phase::Opening);
        Ok(())
    }
}

/// The code an account-slot refusal answers.
pub(crate) fn slot_error_code(error: &AccountSlotsError) -> &'static str {
    match error {
        AccountSlotsError::UnknownSlot => "account_slot_unknown",
        AccountSlotsError::ActiveSlot => "account_slot_active",
        AccountSlotsError::LabelInvalid => "account_label_invalid",
        AccountSlotsError::LegacyLayout => "store_schema_reset_required",
        AccountSlotsError::NeedsNewerApp => "store_needs_newer_app",
        AccountSlotsError::Registry(_)
        | AccountSlotsError::Io { .. }
        | AccountSlotsError::Entropy => "accounts_registry_write_failed",
    }
}

/// The startup failure a root that will not open answers. Retry only, never a
/// Start fresh for a permission or disk failure.
fn root_failure(error: &AccountSlotsError) -> DesktopStartupFailure {
    match error {
        AccountSlotsError::LegacyLayout => DesktopStartupFailure::SchemaResetRequired,
        AccountSlotsError::NeedsNewerApp => DesktopStartupFailure::NewerAppRequired,
        // 112 is a full disk on Windows, 28 on Unix.
        AccountSlotsError::Io { source, .. }
            if matches!(source.raw_os_error(), Some(112) | Some(28)) =>
        {
            DesktopStartupFailure::StoreDiskFull
        }
        AccountSlotsError::Io { .. } => DesktopStartupFailure::StoreIo,
        AccountSlotsError::Registry(_) | AccountSlotsError::Entropy => {
            DesktopStartupFailure::StoreIo
        }
        AccountSlotsError::UnknownSlot
        | AccountSlotsError::ActiveSlot
        | AccountSlotsError::LabelInvalid => DesktopStartupFailure::StoreIo,
    }
}

/// What a command takes instead of `State<'_, DesktopState>`: the account that is open now and
/// the runtime every task it starts belongs to.
pub(crate) struct Active {
    state: Arc<DesktopState>,
    runtime: Arc<AccountRuntime>,
    _guard: InFlightGuard,
}

impl Active {
    /// The account's shared state.
    pub(crate) fn state(&self) -> &Arc<DesktopState> {
        &self.state
    }

    /// The runtime that owns the account's tasks.
    pub(crate) fn runtime(&self) -> &Arc<AccountRuntime> {
        &self.runtime
    }
}

impl std::ops::Deref for Active {
    type Target = DesktopState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl<'de, R: Runtime> tauri::ipc::CommandArg<'de, R> for Active {
    fn from_command(
        command: tauri::ipc::CommandItem<'de, R>,
    ) -> Result<Self, tauri::ipc::InvokeError> {
        let state = command.message.state_ref();
        let Some(host) = state.try_get::<AccountHost>() else {
            return Err(CommandError::from_code("store_unavailable").into());
        };
        host.active()
            .map_err(CommandError::from_code)
            .map_err(Into::into)
    }
}

/// The account that is open now, for an app-level lookup that can do nothing without one.
pub(crate) fn current<R: Runtime>(app: &AppHandle<R>) -> Option<Arc<DesktopState>> {
    app.try_state::<AccountHost>()
        .and_then(|host| host.current())
}

/// The window went to the background (`false`) or came back; answers the open account, which
/// has already heard it (H1).
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn foreground_changed(app: &AppHandle, foreground: bool) -> Option<Arc<DesktopState>> {
    app.try_state::<AccountHost>()?
        .foreground_changed(foreground, &AppPlatform(app))
}

/// The open account's runtime, for an app-level lookup that can do nothing without one.
pub(crate) fn current_runtime<R: Runtime>(app: &AppHandle<R>) -> Option<Arc<AccountRuntime>> {
    app.try_state::<AccountHost>()
        .and_then(|host| host.current_runtime())
}

impl AccountHost {
    /// Opens the layout, sweeps every slot before any store opens, and answers the slot the
    /// startup should open, or `None` when the page starts on the picker. A root failure is
    /// Retry only.
    pub(crate) async fn prepare_startup(
        &self,
        now_ms: u64,
    ) -> Result<Option<SlotId>, DesktopStartupFailure> {
        // A panic or duress wipe that a kill interrupted before its slow part: every
        // remaining slot goes now, before any store opens. The root marker is checked
        // before a reopen, so no survivor is ever adopted while it exists.
        if self.whole_device_wipe_pending() {
            self.finish_whole_device_wipe(now_ms).await?;
        } else if self.slots.lock_unpoisoned().is_none() {
            self.reopen_root(now_ms)?;
        }
        // iOS: the accounts root holds every slot and the registry, so it is
        // excluded from backup as a whole, not only the active slot's folder.
        #[cfg(target_os = "ios")]
        let _ =
            crate::ios_backup::prepare_data_dir(&self.root, crate::ios_backup::exclude_from_backup);
        let (listed, unlisted) = {
            let slots = self.slots.lock_unpoisoned();
            let slots = slots.as_ref().ok_or(DesktopStartupFailure::StoreIo)?;
            let listed = slots
                .accounts()
                .iter()
                .filter_map(|entry| {
                    SlotId::parse(&entry.slot)
                        .ok()
                        .map(|slot| (slot.clone(), slots.slot_dir(&slot)))
                })
                .collect::<Vec<_>>();
            let unlisted = slots.unlisted_slot_dirs().unwrap_or_else(|error| {
                tracing::warn!(%error, "the unlisted slots could not be read; the start sweep goes on");
                Vec::new()
            });
            (listed, unlisted)
        };
        let mut wiped = Vec::new();
        for (slot, directory) in listed {
            // Only a whole-device wipe takes the one WebView profile every account shares; a
            // slot's own wipe or Start fresh leaves it for the other accounts. Its page
            // storage is named here before the wipe, so a kill mid-wipe leaves the purge due.
            let wiping = hub_app::deadhand_wipe_pending(&directory, now_ms);
            if wiping {
                self.mark_page_storage_purge(&slot);
            }
            match hub_app::deadhand_start(&directory, now_ms, &[], None).await {
                Ok(hub_app::DeadhandStart::Continue) => {}
                Ok(_) => {
                    tracing::info!(slot = %slot.as_str(), "a start sweep finished this slot");
                    wiped.push(slot);
                }
                Err(error) => {
                    if wiping && !hub_app::deadhand_wipe_pending(&directory, now_ms) {
                        self.discard_page_storage_purge(&slot);
                    }
                    tracing::warn!(slot = %slot.as_str(), %error, "a start sweep could not finish");
                }
            }
        }
        for directory in unlisted {
            // An unlisted directory is not proof of a removal: only a marker is. A valid
            // registry that lost an entry must not destroy that account silently.
            if !hub_app::deadhand_wipe_pending(&directory, now_ms) {
                tracing::warn!(
                    directory = %directory.display(),
                    "an unlisted account directory has no wipe marker; it is left alone"
                );
                continue;
            }
            let slot = directory
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| SlotId::parse(name).ok());
            if let Some(slot) = &slot {
                self.mark_page_storage_purge(slot);
            }
            if let Err(error) = hub_app::wipe_closed_data_dir(&directory).await {
                if let Some(slot) = &slot
                    && !hub_app::deadhand_wipe_pending(&directory, now_ms)
                {
                    self.discard_page_storage_purge(slot);
                }
                tracing::warn!(%error, "an unlisted account slot could not be wiped at start");
            }
        }
        let startup_slot = {
            let mut slots = self.slots.lock_unpoisoned();
            let slots = slots.as_mut().ok_or(DesktopStartupFailure::StoreIo)?;
            slots
                .finish_start_sweep(&wiped, now_ms)
                .map_err(|error| root_failure(&error))?;
            slots.startup_slot()
        };
        if startup_slot.is_none() {
            // No single choice: the page starts on the picker with every account closed.
            self.ui_session.store(0, Ordering::Release);
            self.set_phase(Phase::Picker);
        }
        Ok(startup_slot)
    }

    /// Opens one slot's store, with the account's own directory.
    pub(crate) async fn open_slot(
        &self,
        slot: &SlotId,
        resource_dir: Option<&Path>,
    ) -> Result<DesktopState, DesktopStartupFailure> {
        let directory = self.slot_dir(slot).ok_or(DesktopStartupFailure::StoreIo)?;
        #[cfg(test)]
        if self.sync_open.load(Ordering::Acquire) {
            return DesktopState::open(Some(directory.as_path()))
                .map_err(|error| DesktopStartupFailure::from_open_error(&error));
        }
        DesktopState::open_runtime(Some(directory.as_path()), resource_dir)
            .await
            .map_err(|error| DesktopStartupFailure::from_open_error(&error))
    }

    /// Finishes a startup open: the duplicate check, the vault check, the registry record and
    /// the services.
    pub(crate) async fn finish_startup_open(
        &self,
        startup: &DesktopStartup,
        slot: &SlotId,
        state: DesktopState,
        app: &AppHandle,
    ) {
        let account_id = state
            .event_account_id()
            .map(|id| crate::state::encode_id(id.as_bytes()));
        if let Some(account_id) = account_id.as_deref()
            && self.duplicate_account(slot, account_id)
        {
            let failure = DesktopStartupFailure::AccountDuplicateOnDevice;
            startup.set_failure(Some(failure));
            self.fail(Some(slot.clone()), failure);
            self.record_failure(slot, failure);
            return;
        }
        let runtime = self.install(slot.clone(), state);
        if let Some(failure) = startup.check_device_vault(runtime.state()).await {
            self.fail(Some(slot.clone()), failure);
            self.record_failure(slot, failure);
            return;
        }
        self.record_ready(slot, runtime.state());
        #[cfg(all(feature = "runtime-e2e", feature = "swarm-hooks"))]
        crate::runtime_e2e::install_synthetic_voice(runtime.state());
        startup.start_app_services_once(app);
        runtime.start_services_once(app);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        spawn_inactive_reconcile(app);
    }

    /// Whether another slot already caches `account_id`.
    fn duplicate_account(&self, slot: &SlotId, account_id: &str) -> bool {
        self.slots.lock_unpoisoned().as_ref().is_some_and(|slots| {
            slots.accounts().iter().any(|entry| {
                entry.slot != slot.as_str() && entry.account_id.as_deref() == Some(account_id)
            })
        })
    }

    /// Writes a good open's identity and clears its failure.
    pub(crate) fn record_ready(&self, slot: &SlotId, state: &DesktopState) {
        let (account_id, display_name) = match state.registry_identity() {
            Ok(identity) => identity,
            Err(error) => {
                tracing::warn!(slot = %slot.as_str(), ?error, "the account identity could not be read");
                (None, None)
            }
        };
        let mut slots = self.slots.lock_unpoisoned();
        if let Some(slots) = slots.as_mut()
            && let Err(error) =
                slots.record_open(slot, account_id.as_deref(), display_name.as_deref(), None)
        {
            tracing::warn!(slot = %slot.as_str(), %error, "the account record could not be written");
        }
    }

    /// Writes a failed open's code, keeping the identity cache it already had.
    pub(crate) fn record_failure(&self, slot: &SlotId, failure: DesktopStartupFailure) {
        let mut slots = self.slots.lock_unpoisoned();
        let Some(slots) = slots.as_mut() else {
            return;
        };
        let cached = slots
            .entry(slot)
            .map(|entry| (entry.account_id.clone(), entry.display_name.clone()));
        let (account_id, display_name) = cached.unwrap_or((None, None));
        if let Err(error) = slots.record_open(
            slot,
            account_id.as_deref(),
            display_name.as_deref(),
            Some(failure.code()),
        ) {
            tracing::warn!(slot = %slot.as_str(), %error, "the account failure could not be written");
        }
    }

    /// Creates one empty slot and swaps into it.
    pub(crate) async fn add_account(&self, app: &AppHandle) -> Result<(), CommandError> {
        let _swap = self.swap.lock().await;
        self.add_account_locked(&AppPlatform(app)).await
    }

    async fn add_account_locked(&self, platform: &dyn SwapPlatform) -> Result<(), CommandError> {
        let now = hub_core::time::unix_now_ms_saturating();
        let picker = self.current_runtime().is_none();
        let target = {
            let mut slots = self.slots.lock_unpoisoned();
            let slots = slots
                .as_mut()
                .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
            // On the picker an existing empty slot is the account being added: the first
            // start's slot, or one whose first launch failed before onboarding finished, is
            // resumed rather than orphaned by its own Add account button.
            let reuse = if picker {
                slots
                    .accounts()
                    .iter()
                    .find(|entry| entry.account_id.is_none())
                    .map(|entry| entry.slot.clone())
            } else {
                None
            };
            let slot = match reuse {
                Some(slot) => slot,
                None => {
                    slots
                        .create_slot(now)
                        .map_err(|error| CommandError::from_code(slot_error_code(&error)))?
                        .slot
                }
            };
            SlotId::parse(&slot)
                .map_err(|error| CommandError::from_code(slot_error_code(&error)))?
        };
        self.swap_locked(target, false, platform).await.map(|_| ())
    }

    /// Removes one slot. An inactive ready account is refused; an active one
    /// swaps to the newest other slot (or a new empty one) first, then drops
    /// its registry entry and wipes its closed directory. Answers whether the
    /// removed slot was active.
    pub(crate) async fn remove_account(
        &self,
        app: &AppHandle,
        target: SlotId,
        force: bool,
        discard_old_data: bool,
    ) -> Result<bool, CommandError> {
        let _swap = self.swap.lock().await;
        self.remove_account_locked(&target, force, discard_old_data, &AppPlatform(app))
            .await
    }

    async fn remove_account_locked(
        &self,
        target: &SlotId,
        force: bool,
        discard_old_data: bool,
        platform: &dyn SwapPlatform,
    ) -> Result<bool, CommandError> {
        let entry = {
            let slots = self.slots.lock_unpoisoned();
            slots
                .as_ref()
                .and_then(|slots| slots.entry(target).cloned())
        }
        .ok_or_else(|| CommandError::from_code("account_slot_unknown"))?;
        let active = self.current_slot();
        let is_active = active.as_ref() == Some(target);
        let ready = entry.account_id.is_some() && entry.last_failure.is_none();
        if !is_active && ready {
            return Err(CommandError::from_code("account_remove_inactive"));
        }
        // SD-14: the data Start fresh kept aside for this slot goes only when the person
        // confirmed that too; asked before anything changes (no swap, no unregister).
        if !discard_old_data {
            self.refuse_old_data(target)?;
        }
        if is_active && ready {
            let state = self
                .current()
                .ok_or_else(|| CommandError::from_code("account_switching"))?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            let acknowledged = self.unregister_push(&state, deadline).await;
            if !acknowledged && !force {
                // The local unregister turned push off before the mailbox refused. Put the
                // local choice back on so it matches the registry, and the next attempt waits
                // for the mailbox acknowledgement again instead of skipping it.
                if let Ok(registration) = state.push_registration() {
                    let _ = registration.set_choice(true);
                }
                return Err(CommandError::from_code("account_remove_unregister_failed"));
            }
            // The removal goes on (or was forced): record the local off in the registry too.
            let _ = self.set_push_enabled(target, false);
        }
        if is_active {
            let now = hub_core::time::unix_now_ms_saturating();
            let next = self.next_removal_target(target, now)?;
            let report = self.swap_locked(next, true, platform).await?;
            if !report.drained && !report.restarted {
                return Err(CommandError::from_code("account_switch_drain_timeout"));
            }
        }
        self.remove_inactive_slot_checked(target, discard_old_data)
            .await?;
        platform.inactive_after_open();
        Ok(is_active)
    }

    /// SD-14: refuses with `account_remove_has_old_data` while folders Start fresh moved aside
    /// from `slot` lie beside it. Removing a slot wipes those too (with their keys), and
    /// "Back to {account}" on a fresh slot asks nothing, so it must never take them silently.
    /// A parent that cannot be listed refuses as well: the old data may be there.
    fn refuse_old_data(&self, slot: &SlotId) -> Result<(), CommandError> {
        let directory = self
            .slot_dir(slot)
            .ok_or_else(|| CommandError::from_code("account_slot_unknown"))?;
        match slot_has_old_data(&directory) {
            Ok(false) => Ok(()),
            Ok(true) => Err(CommandError::from_code("account_remove_has_old_data")),
            Err(error) => {
                tracing::warn!(slot = %slot.as_str(), %error, "the slot's kept-aside folders could not be listed");
                Err(CommandError::from_code("account_remove_has_old_data"))
            }
        }
    }

    /// The newest other slot by last use, when one exists.
    pub(crate) fn next_slot_after(&self, removed: &SlotId) -> Option<SlotId> {
        let next = self
            .slots
            .lock_unpoisoned()
            .as_ref()?
            .accounts()
            .iter()
            .filter(|entry| entry.slot != removed.as_str())
            .max_by_key(|entry| entry.last_active_at_ms)
            .map(|entry| entry.slot.clone())?;
        SlotId::parse(&next).ok()
    }

    /// The newest other slot by last use, else a new empty slot.
    fn next_removal_target(&self, removed: &SlotId, now_ms: u64) -> Result<SlotId, CommandError> {
        let next = {
            let slots = self.slots.lock_unpoisoned();
            let slots = slots
                .as_ref()
                .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
            slots
                .accounts()
                .iter()
                .filter(|entry| entry.slot != removed.as_str())
                .max_by_key(|entry| entry.last_active_at_ms)
                .map(|entry| entry.slot.clone())
        };
        if let Some(next) = next {
            return SlotId::parse(&next)
                .map_err(|error| CommandError::from_code(slot_error_code(&error)));
        }
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots
            .as_mut()
            .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
        let created = slots
            .create_slot(now_ms)
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))?;
        SlotId::parse(&created.slot)
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))
    }

    /// [`Self::remove_inactive_slot_checked`] that keeps the data Start fresh moved aside: a
    /// slot with such folders is refused with `account_remove_has_old_data`.
    #[cfg(test)]
    pub(crate) async fn remove_inactive_slot(&self, slot: &SlotId) -> Result<(), CommandError> {
        self.remove_inactive_slot_checked(slot, false).await
    }

    /// [`Self::remove_inactive_slot_checked`] that also wipes the data Start fresh moved aside
    /// (the deadhand's wipe, or a removal the person confirmed for that data too).
    pub(crate) async fn remove_inactive_slot_and_old_data(
        &self,
        slot: &SlotId,
    ) -> Result<(), CommandError> {
        self.remove_inactive_slot_checked(slot, true).await
    }

    /// Wipes a non-active slot's closed directory, then drops its registry entry. The wipe
    /// marker lands first: a kill after it leaves a directory the next start finishes, and a
    /// kill after the registry write leaves nothing to open. A route-list failure does not
    /// stop the wipe. Unless `discard_old_data`, a slot with folders Start fresh moved aside is
    /// refused before anything changes (SD-14): the wipe takes those folders and their keys.
    async fn remove_inactive_slot_checked(
        &self,
        slot: &SlotId,
        discard_old_data: bool,
    ) -> Result<(), CommandError> {
        if !discard_old_data {
            self.refuse_old_data(slot)?;
        }
        // No inactive runtime may hold the store the wipe destroys: none starts from here, and a
        // running one (or one whose start is under way) stops first.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let _removing = {
            self.inactive_removing
                .lock_unpoisoned()
                .insert(slot.clone());
            self.stop_inactive_runtime(slot).await;
            RemovingSlot {
                host: self,
                slot: slot.clone(),
            }
        };
        let directory = self
            .slot_dir(slot)
            .ok_or_else(|| CommandError::from_code("account_slot_unknown"))?;
        // The page storage lives in the shared WebView profile, so its purge is recorded
        // before the directory can go. A mark that cannot be written refuses the wipe.
        crate::web_storage_purge::mark(&self.root, slot).map_err(|error| {
            tracing::warn!(slot = %slot.as_str(), %error, "the page storage purge marker could not be written");
            CommandError::from_code("account_remove_wipe_failed")
        })?;
        #[cfg(desktop)]
        {
            let owner = self
                .slots
                .lock_unpoisoned()
                .as_ref()
                .and_then(|slots| slots.entry(slot)?.account_id.clone());
            if let Some(owner) = owner.filter(|id| !self.duplicate_account(slot, id))
                && let Err(error) =
                    crate::local_mcp::remove_owner_grants(&self.root.join("bots"), &owner)
            {
                self.discard_page_storage_purge(slot);
                tracing::warn!(%error, "personal bot permissions could not be removed");
                return Err(CommandError::from_code("account_remove_wipe_failed"));
            }
        }
        if let Err(error) = hub_app::wipe_closed_data_dir(&directory).await {
            if !hub_app::wipe_pending(&directory) {
                self.discard_page_storage_purge(slot);
                tracing::warn!(slot = %slot.as_str(), %error, "the removed slot could not be wiped");
                return Err(CommandError::from_code("account_remove_wipe_failed"));
            }
            tracing::warn!(slot = %slot.as_str(), %error, "the removed slot's wipe will finish at the next start");
        }
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots
            .as_mut()
            .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
        slots
            .remove_inactive(slot)
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))?;
        if let Err(error) = slots.write_push_routes() {
            tracing::warn!(slot = %slot.as_str(), %error, "the push route list could not be rewritten after a removal");
        }
        Ok(())
    }

    /// The whole-device wipe after the active slot's keys are gone: every other
    /// listed slot and every unlisted directory, concurrently, then the
    /// registry and route files and the root marker, but only once every slot
    /// directory is gone or carries a pending wipe marker. The active directory
    /// carries its wipe marker and is finished by the next start's sweep.
    /// Otherwise the marker and the registry stay, so a restart finishes the
    /// wipe and nothing adopts a survivor in this process.
    pub(crate) async fn wipe_whole_device_slots(
        &self,
        active: &SlotId,
    ) -> Result<(), CommandError> {
        let (listed, unlisted) = {
            let slots = self.slots.lock_unpoisoned();
            let slots = slots
                .as_ref()
                .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
            let listed = slots
                .accounts()
                .iter()
                .filter(|entry| entry.slot != active.as_str())
                .filter_map(|entry| SlotId::parse(&entry.slot).ok())
                .map(|slot| slots.slot_dir(&slot))
                .collect::<Vec<_>>();
            let unlisted = slots.unlisted_slot_dirs().unwrap_or_else(|error| {
                tracing::warn!(%error, "the unlisted slots could not be read; the wipe goes on");
                Vec::new()
            });
            (listed, unlisted)
        };
        let moved_aside = match self.root_moved_aside_dirs() {
            Ok(dirs) => dirs,
            Err(error) => {
                tracing::warn!(%error, "the folders beside the accounts root could not be read; the wipe goes on");
                Vec::new()
            }
        };
        let mut handles = Vec::new();
        for directory in listed.into_iter().chain(unlisted).chain(moved_aside) {
            handles.push(tauri::async_runtime::spawn(async move {
                hub_app::wipe_closed_data_dir(&directory).await
            }));
        }
        for handle in handles {
            match handle.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "a whole-device wipe will finish at the next start")
                }
                Err(error) => tracing::warn!(%error, "a whole-device wipe task did not finish"),
            }
        }
        self.remove_staged_webview_profiles().await;
        if !self.whole_device_wipe_finished() {
            tracing::warn!(
                "the whole-device wipe left a slot with no wipe marker; the root marker stays"
            );
            return Err(CommandError::from_code("deadhand_wipe_unfinished"));
        }
        if !self.delete_registry_files() || !self.clear_whole_device_wipe() {
            return Err(CommandError::from_code("deadhand_wipe_unfinished"));
        }
        Ok(())
    }

    /// Deletes `accounts.json`, `push-routes.json` and the page-storage purge list, answering
    /// whether all are gone. A whole-device wipe clears the shared profile, so no slot purge
    /// remains to run; the next start rebuilds a new registry from the directories that survived.
    pub(crate) fn delete_registry_files(&self) -> bool {
        let mut deleted = true;
        for name in [
            crate::account_slots::ACCOUNTS_FILE,
            crate::account_slots::PUSH_ROUTES_FILE,
            crate::web_storage_purge::WEB_STORAGE_PURGE_FILE,
            crate::web_storage_purge::WEB_STORAGE_EPOCH_FILE,
            crate::web_storage_purge::WEB_STORAGE_EPOCH_FLOOR_FILE,
        ] {
            let path = self.root.join(name);
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "a wipe could not delete a registry file");
                    deleted = false;
                }
            }
        }
        *self.slots.lock_unpoisoned() = None;
        deleted
    }

    /// Writes the whole-device wipe marker durably before the active slot's own wipe begins.
    /// A start that finds it wipes every remaining slot, so a kill in the slow part of the
    /// panic or duress wipe can never reopen another account.
    pub(crate) fn mark_whole_device_wipe(&self) -> Result<(), CommandError> {
        let path = self.root.join(WHOLE_DEVICE_WIPE_FILE);
        let write = || -> std::io::Result<()> {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&path)?;
            file.write_all(WHOLE_DEVICE_WIPE_MARKER)?;
            file.sync_all()?;
            #[cfg(unix)]
            if let Some(parent) = path.parent() {
                std::fs::File::open(parent)?.sync_all()?;
            }
            Ok(())
        };
        if let Err(error) = write() {
            tracing::warn!(%error, path = %path.display(), "the whole-device wipe marker could not be written");
            return Err(CommandError::from_code("accounts_registry_write_failed"));
        }
        Ok(())
    }

    /// Removes the whole-device wipe marker once every slot is gone, answering whether it is.
    pub(crate) fn clear_whole_device_wipe(&self) -> bool {
        let path = self.root.join(WHOLE_DEVICE_WIPE_FILE);
        match std::fs::remove_file(&path) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "the whole-device wipe marker could not be removed");
                false
            }
        }
    }

    fn whole_device_wipe_pending(&self) -> bool {
        std::fs::symlink_metadata(self.root.join(WHOLE_DEVICE_WIPE_FILE)).is_ok()
    }

    /// Wipes every slot directory named by a whole-device marker and opens a fresh layout, but
    /// only once no slot without a wipe marker survives. A survivor keeps the marker, answers
    /// `WipeUnfinished` and is retried at the next start; no slot is adopted meanwhile.
    async fn finish_whole_device_wipe(&self, now_ms: u64) -> Result<(), DesktopStartupFailure> {
        let mut handles = Vec::new();
        for directory in self.slot_directories() {
            handles.push(tauri::async_runtime::spawn(async move {
                hub_app::wipe_closed_data_dir(&directory).await
            }));
        }
        match self.root_moved_aside_dirs() {
            Ok(dirs) => {
                for directory in dirs {
                    handles.push(tauri::async_runtime::spawn(async move {
                        hub_app::wipe_closed_data_dir(&directory).await
                    }));
                }
            }
            Err(error) => {
                tracing::warn!(%error, "the folders beside the accounts root could not be read; the wipe goes on")
            }
        }
        for handle in handles {
            match handle.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "a whole-device wipe will finish at the next start")
                }
                Err(error) => tracing::warn!(%error, "a whole-device wipe task did not finish"),
            }
        }
        self.remove_staged_webview_profiles().await;
        if !self.whole_device_wipe_finished() {
            tracing::warn!(
                "the whole-device wipe left a slot with no wipe marker; the next start retries"
            );
            return Err(DesktopStartupFailure::WipeUnfinished);
        }
        if !self.delete_registry_files() || !self.clear_whole_device_wipe() {
            return Err(DesktopStartupFailure::WipeUnfinished);
        }
        self.reopen_root(now_ms)
    }

    /// Every real, slot-named directory under the accounts root, listed or not.
    fn slot_directories(&self) -> Vec<PathBuf> {
        let accounts = self.root.join(crate::account_slots::ACCOUNTS_DIRECTORY);
        let entries = match std::fs::read_dir(&accounts) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => {
                tracing::warn!(%error, "the account slot directories could not be read");
                return Vec::new();
            }
        };
        let mut dirs = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!(%error, "an account slot directory could not be read");
                    continue;
                }
            };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !crate::account_slots::is_slot_id(&name) {
                continue;
            }
            let path = entry.path();
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if crate::account_slots::is_real_directory(&metadata) => {
                    dirs.push(path);
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "an account slot could not be read")
                }
            }
        }
        dirs.sort();
        dirs
    }

    /// The staged WebView profile folders a pre-window wipe step moved into the root.
    fn staged_webview_profile_dirs(&self) -> std::io::Result<Vec<PathBuf>> {
        let mut dirs = Vec::new();
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !name.starts_with(hub_app::STAGED_WEBVIEW_PROFILE) {
                continue;
            }
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if crate::account_slots::is_real_directory(&metadata) {
                dirs.push(path);
            }
        }
        Ok(dirs)
    }

    /// Deletes the staged profile folders; a failure leaves the root marker for the retry.
    async fn remove_staged_webview_profiles(&self) {
        let dirs = match self.staged_webview_profile_dirs() {
            Ok(dirs) => dirs,
            Err(error) => {
                tracing::warn!(%error, "the staged WebView profiles could not be read");
                return;
            }
        };
        for directory in dirs {
            if let Err(error) = hub_app::wipe_closed_data_dir(&directory).await {
                tracing::warn!(
                    %error,
                    path = %directory.display(),
                    "a staged WebView profile could not be deleted"
                );
            }
        }
    }

    /// Whether every slot directory is gone or carries a pending wipe marker, no moved-aside
    /// folder is left beside the root, and no staged WebView profile remains in it.
    fn whole_device_wipe_finished(&self) -> bool {
        match self.every_slot_wiped_or_pending() {
            Ok(true) => {}
            Ok(false) => return false,
            Err(error) => {
                tracing::warn!(%error, "the slot directories could not be read; the wipe keeps its marker");
                return false;
            }
        }
        match self.root_moved_aside_dirs() {
            Ok(dirs) if dirs.is_empty() => {}
            Ok(_) => return false,
            Err(error) => {
                tracing::warn!(%error, "the folders beside the accounts root could not be read; the wipe keeps its marker");
                return false;
            }
        }
        if std::fs::symlink_metadata(self.root.join(hub_app::WEBVIEW_PROFILE_PENDING_FILE)).is_ok()
        {
            return false;
        }
        match self.staged_webview_profile_dirs() {
            Ok(dirs) => dirs.is_empty(),
            Err(error) => {
                tracing::warn!(%error, "the staged WebView profiles could not be read; the wipe keeps its marker");
                false
            }
        }
    }

    /// Whether every real slot-named directory is gone or carries a wipe marker the next
    /// start's sweep finishes.
    fn every_slot_wiped_or_pending(&self) -> std::io::Result<bool> {
        let accounts = self.root.join(crate::account_slots::ACCOUNTS_DIRECTORY);
        let entries = match std::fs::read_dir(&accounts) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !crate::account_slots::is_slot_id(&name) {
                continue;
            }
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if crate::account_slots::is_real_directory(&metadata) && !hub_app::wipe_pending(&path) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The folders a root-scope Start fresh moved aside beside the accounts root. They hold a
    /// complete old account, so a whole-device wipe destroys their keys and data too.
    fn root_moved_aside_dirs(&self) -> std::io::Result<Vec<PathBuf>> {
        let (Some(parent), Some(name)) = (self.root.parent(), self.root.file_name()) else {
            return Ok(Vec::new());
        };
        let mut dirs = Vec::new();
        for entry in std::fs::read_dir(parent)? {
            let entry = entry?;
            if !hub_app::is_moved_aside_name(name, &entry.file_name()) {
                continue;
            }
            let path = parent.join(entry.file_name());
            match entry.file_type() {
                Ok(file_type) if file_type.is_dir() => dirs.push(path),
                Ok(_) => tracing::warn!(
                    path = %path.display(),
                    "a moved-aside name beside the accounts root is no directory"
                ),
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "a moved-aside folder could not be read")
                }
            }
        }
        Ok(dirs)
    }

    /// Records an account's push choice and rewrites the native route list.
    pub(crate) fn set_push_enabled(
        &self,
        slot: &SlotId,
        enabled: bool,
    ) -> Result<(), CommandError> {
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots
            .as_mut()
            .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
        slots
            .set_push_enabled(slot, enabled)
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))?;
        slots
            .write_push_routes()
            .map_err(|error| CommandError::from_code(slot_error_code(&error)))
    }

    /// Records that `slot` has push on, writing only when the list does not say so already.
    pub(crate) fn note_push_on(&self, slot: &SlotId) -> Result<(), CommandError> {
        let noted = self
            .slots
            .lock_unpoisoned()
            .as_ref()
            .and_then(|slots| slots.entry(slot).map(|entry| entry.push_enabled));
        if noted == Some(true) {
            return Ok(());
        }
        self.set_push_enabled(slot, true)
    }

    /// Whether any slot still has push on.
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    pub(crate) fn any_push_on(&self) -> bool {
        self.slots
            .lock_unpoisoned()
            .as_ref()
            .is_some_and(|slots| slots.accounts().iter().any(|entry| entry.push_enabled))
    }

    /// One slot's push route, as the registration extension carries it. The caller passes the
    /// slot whose state it registers, so a swap between the two lookups cannot mix accounts.
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    pub(crate) fn push_route(&self, slot: &SlotId) -> Option<[u8; 8]> {
        let route = self
            .slots
            .lock_unpoisoned()
            .as_ref()
            .and_then(|slots| slots.entry(slot).cloned())?
            .push_route;
        route_bytes(&route)
    }

    /// Sends a wake to the account its tag names. The native bridge decides
    /// what to show: handled, the ordinary cold notice, or a routed notice for
    /// another slot, which is marked waiting and counted without opening it.
    pub(crate) fn route_wake(&self, tag: Option<&str>) -> WakeRoute {
        let runtime = self.current_runtime();
        // Only the picker (no account by design) routes a wake with no runtime; a swap, an
        // opening or a failed slot answers the ordinary cold notice, as a sealed key does.
        if runtime.is_none() && !matches!(&*self.read(), Phase::Picker) {
            return WakeRoute::ColdNotice;
        }
        let active_route = runtime.as_ref().and_then(|runtime| {
            self.slots
                .lock_unpoisoned()
                .as_ref()
                .and_then(|slots| slots.entry(runtime.slot()).cloned())
                .map(|entry| entry.push_route)
        });
        let Some(tag) = tag else {
            return if runtime.is_some() {
                WakeRoute::Handled
            } else {
                WakeRoute::ColdNotice
            };
        };
        let Some((nonce, wanted)) = hub_core::push::parse_push_wake_tag(tag) else {
            return WakeRoute::Dropped;
        };
        if runtime.is_some()
            && active_route
                .as_deref()
                .is_some_and(|route| route_tag_matches(route, &nonce, &wanted))
        {
            return WakeRoute::Handled;
        }
        let routed = {
            let mut slots = self.slots.lock_unpoisoned();
            let Some(slots) = slots.as_mut() else {
                return WakeRoute::ColdNotice;
            };
            let target = slots
                .accounts()
                .iter()
                .find(|entry| route_tag_matches(&entry.push_route, &nonce, &wanted))
                .map(|entry| (entry.slot.clone(), entry.label.clone()));
            let Some((slot, label)) = target else {
                return WakeRoute::Dropped;
            };
            let Ok(slot) = SlotId::parse(&slot) else {
                return WakeRoute::Dropped;
            };
            if slots.mark_push_wake(&slot).is_err() {
                return WakeRoute::Dropped;
            }
            (label, slot)
        };
        WakeRoute::Routed {
            label: routed.0,
            slot: routed.1,
        }
    }

    /// Waits for the phase `ready` accepts; every phase change checks again. The caller bounds
    /// the wait with its own budget.
    async fn wait_for_phase<T>(&self, ready: impl Fn(&Phase) -> Option<T>) -> T {
        loop {
            let changed = self.phase_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let value = ready(&self.read());
            if let Some(value) = value {
                return value;
            }
            changed.await;
        }
    }

    /// [`Self::route_wake`] once no open or swap is under way. A push that launched the app
    /// reaches the account it woke instead of the cold notice (H2); the picker and a failed
    /// open answer at once.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub(crate) async fn route_wake_when_settled(&self, tag: Option<&str>) -> WakeRoute {
        self.wait_for_phase(|phase| {
            (!matches!(phase, Phase::Opening | Phase::Switching)).then_some(())
        })
        .await;
        self.route_wake(tag)
    }

    /// The open account's runtime, waiting for an account to open, the first one or a swap's.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub(crate) async fn runtime_when_open(&self) -> Arc<AccountRuntime> {
        self.wait_for_phase(|phase| match phase {
            Phase::Ready(runtime) => Some(Arc::clone(runtime)),
            Phase::Opening | Phase::Failed { .. } | Phase::Picker | Phase::Switching => None,
        })
        .await
    }

    /// Records a routed wake's label for the native notice without opening the slot.
    #[cfg(test)]
    pub(crate) fn route_wake_for_test(&self, tag: Option<&str>) -> WakeRoute {
        self.route_wake(tag)
    }

    /// Whether any other slot still has push on.
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    pub(crate) fn another_slot_has_push(&self, active: &SlotId) -> bool {
        self.slots.lock_unpoisoned().as_ref().is_some_and(|slots| {
            slots
                .accounts()
                .iter()
                .any(|entry| entry.slot != active.as_str() && entry.push_enabled)
        })
    }

    async fn unregister_push(&self, state: &DesktopState, deadline: tokio::time::Instant) -> bool {
        let Ok(registration) = state.push_registration() else {
            return true;
        };
        #[cfg(test)]
        if self.unregister_times_out.load(Ordering::Acquire) {
            // The local choice goes off as the real path does, and the mailbox never answers.
            let _ = registration.set_choice(false);
            return false;
        }
        if !registration.snapshot().enabled && registration.unregister_settled() {
            return true;
        }
        if registration.set_choice(false).is_err() {
            return false;
        }
        loop {
            // The mailbox's `Ok(None)` is the acknowledgement that matters: only then may
            // the network go without leaving a registration that still wakes this device.
            if registration.unregister_acknowledged() {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[cfg(test)]
    pub(crate) async fn remove_account_for_test(
        &self,
        target: SlotId,
        force: bool,
        platform: &dyn SwapPlatform,
    ) -> Result<bool, CommandError> {
        self.remove_account_locked(&target, force, false, platform)
            .await
    }

    /// The swap that follows an account's own wipe. Nobody asked for it, so it is no sign that
    /// the person is here.
    pub(crate) async fn swap_after_wipe(
        &self,
        app: &AppHandle,
        target: SlotId,
    ) -> Result<(), CommandError> {
        self.swap_impl(target, true, &AppPlatform(app))
            .await
            .map(|_| ())
    }

    /// Swaps the open account to `target` under the one swap lock.
    pub(crate) async fn swap_to(
        &self,
        app: &AppHandle,
        target: SlotId,
        force: bool,
    ) -> Result<(), CommandError> {
        self.swap_impl(target, force, &AppPlatform(app)).await?;
        if let Some(state) = self.current() {
            state.account_foreground();
        }
        Ok(())
    }

    /// Finishes the drain a timed-out iOS swap could not finish, then opens the slot the
    /// registry already names. The caller holds the swap lock.
    pub(crate) async fn retry_drain(&self, app: &AppHandle) -> Result<(), CommandError> {
        self.retry_drain_locked(&AppPlatform(app)).await.map(|_| ())
    }

    async fn retry_drain_locked(
        &self,
        platform: &dyn SwapPlatform,
    ) -> Result<SwapReport, CommandError> {
        let target = match &*self.read() {
            Phase::Failed {
                slot: Some(slot),
                failure: DesktopStartupFailure::AccountSwitchDrainTimeout,
            } => slot.clone(),
            Phase::Failed { failure, .. } => return Err(CommandError::from_code(failure.code())),
            _ => return Err(CommandError::from_code("account_switching")),
        };
        let deadline = tokio::time::Instant::now() + self.drain_timeout();
        let old_app = self.retry_state_app();
        let drained = self.take_retry_drain(deadline).await;
        if !drained {
            return Err(CommandError::from_code("account_switch_drain_timeout"));
        }
        if self
            .forget_account_process_state(old_app.as_ref())
            .await
            .is_err()
        {
            return self
                .finish_timed_out_swap(
                    target,
                    hub_core::time::unix_now_ms_saturating(),
                    platform,
                    None,
                )
                .await;
        }
        // The old app holds its store's data-directory lock; the target must not share it.
        drop(old_app);
        let resource_dir = platform.resource_dir();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.stop_inactive_runtime(&target).await;
        self.open_target(&target, platform, resource_dir.as_deref())
            .await;
        platform.reload_page(&target);
        platform.inactive_after_open();
        Ok(SwapReport {
            drained: true,
            restarted: false,
            timed_out: false,
        })
    }

    async fn swap_impl(
        &self,
        target: SlotId,
        force: bool,
        platform: &dyn SwapPlatform,
    ) -> Result<SwapReport, CommandError> {
        #[cfg(not(test))]
        let _swap = self.swap.lock().await;
        #[cfg(test)]
        let _swap = {
            // A pending first poll has taken this swap's place in the lock's FIFO queue: count
            // it, so a test knows the swap is queued behind the current holder.
            let mut lock = std::pin::pin!(self.swap.lock());
            match std::future::poll_fn(|cx| std::task::Poll::Ready(lock.as_mut().poll(cx))).await {
                std::task::Poll::Ready(guard) => guard,
                std::task::Poll::Pending => {
                    self.queued_swaps.fetch_add(1, Ordering::AcqRel);
                    let guard = lock.await;
                    self.queued_swaps.fetch_sub(1, Ordering::AcqRel);
                    guard
                }
            }
        };
        self.swap_locked(target, force, platform).await
    }

    /// The swap body; the caller holds the swap lock.
    async fn swap_locked(
        &self,
        target: SlotId,
        force: bool,
        platform: &dyn SwapPlatform,
    ) -> Result<SwapReport, CommandError> {
        // 1. Refuse or confirm.
        let Some(runtime) = self.current_runtime() else {
            // The picker has nothing to tear down: the chosen slot opens directly. A slot
            // that failed still offers its error screen's other account.
            let (failed, picker) = {
                let phase = self.read();
                match &*phase {
                    Phase::Failed {
                        slot: Some(slot), ..
                    } => (Some(slot.clone()), false),
                    Phase::Picker => (None, true),
                    _ => (None, false),
                }
            };
            if picker {
                return self.open_from_picker(target, platform).await;
            }
            return match failed {
                Some(old_slot) if old_slot != target => {
                    self.swap_from_failed(&old_slot, target, platform).await
                }
                Some(_) => Err(CommandError::from_code("account_slot_active")),
                None => Err(CommandError::from_code("account_switching")),
            };
        };
        let old_slot = runtime.slot().clone();
        let old_app = Arc::clone(runtime.state().app());
        {
            let mut slots = self.slots.lock_unpoisoned();
            let slots = slots
                .as_mut()
                .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
            if slots.entry(&target).is_none() {
                return Err(CommandError::from_code("account_slot_unknown"));
            }
            if slots.active().slot == target.as_str() {
                return Err(CommandError::from_code("account_slot_active"));
            }
        }
        if !force {
            if runtime.state().call_or_share_live() {
                return Err(CommandError::from_code("account_switch_busy"));
            }
            if runtime.state().account_setup_running() {
                return Err(CommandError::from_code("account_switch_setup_running"));
            }
        }
        let now = hub_core::time::unix_now_ms_saturating();
        // 2. Close the UI gate, and keep an iOS process awake for the swap.
        let background = crate::ios_background_task::begin();
        self.ui_session.store(0, Ordering::Release);
        self.set_phase(Phase::Switching);
        platform.emit_switching();
        self.step(SwapStep::UiGateClosed);
        self.crash_point(2)?;
        // 3. Stop the edges outside the state.
        platform.uninstall_global_shortcuts();
        platform.clear_notifications();
        runtime.state().chat_lock_close();
        runtime.state().disarm_chat_lock_idle_close();
        runtime.state().flush_deadhand_activity();
        runtime.state().cancel_shown_pairing_code();
        crate::recovery_clipboard::clear_now();
        platform.end_mobile_services();
        platform.privacy_cover_off();
        self.step(SwapStep::EdgesEnded);
        self.crash_point(3)?;
        // 4. Shut the old account down.
        let _outcome = runtime.state().shutdown_network().await;
        hub_net::dht::uninstall();
        let deadline = tokio::time::Instant::now() + self.drain_timeout();
        let still_running = runtime.stop_tasks(deadline).await;
        if !still_running.is_empty() {
            tracing::warn!(
                slot = %old_slot.as_str(),
                tasks = ?still_running,
                "account tasks outlived their deadline"
            );
            return self
                .finish_timed_out_swap(target, now, platform, Some((runtime, None)))
                .await;
        }
        self.step(SwapStep::ShutdownReturned);
        self.crash_point(4)?;
        // 5. Drain every `Active`, the runtime and its state.
        let drained = self.drain_runtime(runtime, deadline).await;
        if !drained.0 {
            return self
                .finish_timed_out_swap(target, now, platform, drained.1)
                .await;
        }
        self.step(SwapStep::DrainDone);
        self.crash_point(5)?;
        // 6. Reset the process state.
        if self
            .forget_account_process_state(Some(&old_app))
            .await
            .is_err()
        {
            return self
                .finish_timed_out_swap(target, now, platform, None)
                .await;
        }
        self.step(SwapStep::StateForgotten);
        self.crash_point(6)?;
        // The old app holds the old store's data-directory lock. A failed commit reopens
        // that slot below, so it must be gone by then; a successful commit opens another one.
        drop(old_app);
        // 7. Commit the choice.
        if let Err(error) = self.set_active(&target, now) {
            tracing::warn!(slot = %target.as_str(), %error, "the active account could not be written");
            self.reopen_after_registry_failure(&old_slot, platform)
                .await;
            // The registry and the phase name A again, but the page's session was closed at
            // step 2: reload so it binds A instead of answering every command with
            // `account_switching`.
            platform.reload_page(&old_slot);
            return Err(CommandError::from_code("accounts_registry_write_failed"));
        }
        self.step(SwapStep::RegistryWritten);
        self.crash_point(7)?;
        // 8. Open the target.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.stop_inactive_runtime(&target).await;
        self.step(SwapStep::TargetOpenStarted);
        let resource_dir = platform.resource_dir();
        self.open_target(&target, platform, resource_dir.as_deref())
            .await;
        drop(background);
        self.step(SwapStep::TargetOpened);
        self.crash_point(8)?;
        // 9. Reload: the new page binds at step 10.
        platform.reload_page(&target);
        platform.inactive_after_open();
        Ok(SwapReport {
            drained: true,
            restarted: false,
            timed_out: false,
        })
    }

    /// Opens a slot chosen on the startup picker: no old runtime to shut down or drain, but
    /// the same registry commit, open and reload.
    async fn open_from_picker(
        &self,
        target: SlotId,
        platform: &dyn SwapPlatform,
    ) -> Result<SwapReport, CommandError> {
        {
            let slots = self.slots.lock_unpoisoned();
            let slots = slots
                .as_ref()
                .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
            if slots.entry(&target).is_none() {
                return Err(CommandError::from_code("account_slot_unknown"));
            }
        }
        let now = hub_core::time::unix_now_ms_saturating();
        let background = crate::ios_background_task::begin();
        self.ui_session.store(0, Ordering::Release);
        self.set_phase(Phase::Switching);
        platform.emit_switching();
        self.step(SwapStep::UiGateClosed);
        platform.clear_notifications();
        crate::recovery_clipboard::clear_now();
        self.step(SwapStep::EdgesEnded);
        if let Err(error) = self.set_active(&target, now) {
            tracing::warn!(slot = %target.as_str(), %error, "the active account could not be written");
            self.set_phase(Phase::Picker);
            return Err(CommandError::from_code("accounts_registry_write_failed"));
        }
        self.step(SwapStep::RegistryWritten);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.stop_inactive_runtime(&target).await;
        self.step(SwapStep::TargetOpenStarted);
        let resource_dir = platform.resource_dir();
        self.open_target(&target, platform, resource_dir.as_deref())
            .await;
        drop(background);
        self.step(SwapStep::TargetOpened);
        platform.reload_page(&target);
        platform.inactive_after_open();
        Ok(SwapReport {
            drained: true,
            restarted: false,
            timed_out: false,
        })
    }

    /// A swap away from a slot whose open failed: no runtime means no shutdown
    /// or drain, but the registry commit, the new open and the reload are the same.
    async fn swap_from_failed(
        &self,
        old_slot: &SlotId,
        target: SlotId,
        platform: &dyn SwapPlatform,
    ) -> Result<SwapReport, CommandError> {
        {
            let slots = self.slots.lock_unpoisoned();
            let slots = slots
                .as_ref()
                .ok_or_else(|| CommandError::from_code("accounts_registry_write_failed"))?;
            if slots.entry(&target).is_none() {
                return Err(CommandError::from_code("account_slot_unknown"));
            }
            if slots.active().slot == target.as_str() {
                return Err(CommandError::from_code("account_slot_active"));
            }
        }
        let now = hub_core::time::unix_now_ms_saturating();
        let old_app = self.retry_state_app();
        // A previous timed-out swap may still hold the old runtime: finish its drain
        // before this open, or the old store stays open beside the new one.
        if self.retry_drain_pending() {
            let deadline = tokio::time::Instant::now() + self.drain_timeout();
            if !self.take_retry_drain(deadline).await {
                return self
                    .finish_timed_out_swap(target, now, platform, None)
                    .await;
            }
            if self
                .forget_account_process_state(old_app.as_ref())
                .await
                .is_err()
            {
                return self
                    .finish_timed_out_swap(target, now, platform, None)
                    .await;
            }
        }
        let background = crate::ios_background_task::begin();
        self.ui_session.store(0, Ordering::Release);
        self.set_phase(Phase::Switching);
        platform.emit_switching();
        self.step(SwapStep::UiGateClosed);
        self.crash_point(2)?;
        platform.uninstall_global_shortcuts();
        platform.clear_notifications();
        crate::recovery_clipboard::clear_now();
        platform.end_mobile_services();
        platform.privacy_cover_off();
        self.step(SwapStep::EdgesEnded);
        self.crash_point(3)?;
        self.step(SwapStep::ShutdownReturned);
        self.crash_point(4)?;
        self.step(SwapStep::DrainDone);
        self.crash_point(5)?;
        if self
            .forget_account_process_state(old_app.as_ref())
            .await
            .is_err()
        {
            return self
                .finish_timed_out_swap(target, now, platform, None)
                .await;
        }
        self.step(SwapStep::StateForgotten);
        self.crash_point(6)?;
        // The old app holds its store's data-directory lock; a failed commit reopens it.
        drop(old_app);
        if let Err(error) = self.set_active(&target, now) {
            tracing::warn!(slot = %target.as_str(), %error, "the active account could not be written");
            self.reopen_after_registry_failure(old_slot, platform).await;
            platform.reload_page(old_slot);
            return Err(CommandError::from_code("accounts_registry_write_failed"));
        }
        self.step(SwapStep::RegistryWritten);
        self.crash_point(7)?;
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.stop_inactive_runtime(&target).await;
        self.step(SwapStep::TargetOpenStarted);
        let resource_dir = platform.resource_dir();
        self.open_target(&target, platform, resource_dir.as_deref())
            .await;
        drop(background);
        self.step(SwapStep::TargetOpened);
        self.crash_point(8)?;
        platform.reload_page(&target);
        platform.inactive_after_open();
        Ok(SwapReport {
            drained: true,
            restarted: false,
            timed_out: false,
        })
    }

    /// Past the bound: the registry still names the target, then the platform either restarts
    /// (desktop and Android) or stays failed with Retry (iOS).
    async fn finish_timed_out_swap(
        &self,
        target: SlotId,
        now_ms: u64,
        platform: &dyn SwapPlatform,
        kept: Option<(Arc<AccountRuntime>, Option<Arc<DesktopState>>)>,
    ) -> Result<SwapReport, CommandError> {
        if let Some((runtime, state)) = kept {
            *self.retry_runtime.lock_unpoisoned() = Some(runtime);
            *self.retry_state.lock_unpoisoned() = state;
        }
        if let Err(error) = self.set_active(&target, now_ms) {
            tracing::warn!(slot = %target.as_str(), %error, "the active account could not be written");
            // The swap is past tearing A down but cannot commit B: restarting is the only
            // outcome that leaves neither account half-switched.
            self.fail(
                Some(target.clone()),
                DesktopStartupFailure::AccountSwitchDrainTimeout,
            );
            platform.request_restart();
            return Ok(SwapReport {
                drained: false,
                restarted: true,
                timed_out: true,
            });
        }
        let failure = DesktopStartupFailure::AccountSwitchDrainTimeout;
        self.fail(Some(target.clone()), failure);
        self.record_failure(&target, failure);
        if platform.wants_restart_on_timeout() {
            tracing::warn!(
                slot = %target.as_str(),
                "the old account could not drain; restarting into the new one"
            );
            platform.request_restart();
            return Ok(SwapReport {
                drained: false,
                restarted: true,
                timed_out: true,
            });
        }
        tracing::warn!(
            slot = %target.as_str(),
            "the old account could not drain; Retry runs the drain again"
        );
        // The page still shows the switching modal. Reload it against the slot the registry
        // now names: the bind answers that slot (or its failure) with session 0, and the
        // startup error screen offers Retry and "Switch account" without killing the app.
        platform.reload_page(&target);
        Ok(SwapReport {
            drained: false,
            restarted: false,
            timed_out: true,
        })
    }

    /// Waits for in-flight commands, then unwraps the runtime and the state. Answers whether
    /// both unwrapped, and what Retry must keep when they did not.
    async fn drain_runtime(
        &self,
        runtime: Arc<AccountRuntime>,
        deadline: tokio::time::Instant,
    ) -> (
        bool,
        Option<(Arc<AccountRuntime>, Option<Arc<DesktopState>>)>,
    ) {
        if !self.in_flight.wait_zero(deadline).await {
            return (false, Some((runtime, None)));
        }
        let runtime = match unwrap_within(runtime, deadline).await {
            Ok(runtime) => runtime,
            Err(runtime) => return (false, Some((runtime, None))),
        };
        let slot = runtime.slot().clone();
        let state = runtime.into_state();
        match unwrap_within(state, deadline).await {
            Ok(state) => {
                drop(state);
                (true, None)
            }
            Err(state) => (
                false,
                Some((
                    Arc::new(AccountRuntime::new(slot, Arc::clone(&state))),
                    Some(state),
                )),
            ),
        }
    }

    /// Whether a timed-out swap kept a runtime or state for this retry.
    fn retry_drain_pending(&self) -> bool {
        self.retry_runtime.lock_unpoisoned().is_some()
            || self.retry_state.lock_unpoisoned().is_some()
    }

    /// The app of the account a timed-out swap kept for Retry, if one is kept:
    /// the step-6 guard count must not see another account's light runtime.
    fn retry_state_app(&self) -> Option<Arc<hub_app::HubApp>> {
        if let Some(state) = self.retry_state.lock_unpoisoned().as_ref() {
            return Some(Arc::clone(state.app()));
        }
        self.retry_runtime
            .lock_unpoisoned()
            .as_ref()
            .map(|runtime| Arc::clone(runtime.state().app()))
    }

    async fn take_retry_drain(&self, deadline: tokio::time::Instant) -> bool {
        let runtime = self.retry_runtime.lock_unpoisoned().take();
        let state = self.retry_state.lock_unpoisoned().take();
        if let Some(runtime) = runtime {
            drop(state);
            let (drained, kept) = self.drain_runtime(runtime, deadline).await;
            if let Some((runtime, state)) = kept {
                *self.retry_runtime.lock_unpoisoned() = Some(runtime);
                *self.retry_state.lock_unpoisoned() = state;
            }
            return drained;
        }
        if let Some(state) = state {
            return match unwrap_within(state, deadline).await {
                Ok(state) => {
                    drop(state);
                    true
                }
                Err(state) => {
                    *self.retry_state.lock_unpoisoned() = Some(state);
                    false
                }
            };
        }
        // Nothing was kept: the earlier drain did finish.
        self.in_flight.wait_zero(deadline).await
    }

    async fn open_target(
        &self,
        target: &SlotId,
        platform: &dyn SwapPlatform,
        resource_dir: Option<&Path>,
    ) {
        platform.begin_open(self.slot_dir(target));
        let state = match self.open_slot(target, resource_dir).await {
            Ok(state) => state,
            Err(failure) => {
                platform.record_open_failure(failure);
                self.fail(Some(target.clone()), failure);
                self.record_failure(target, failure);
                return;
            }
        };
        let account_id = state
            .event_account_id()
            .map(|id| crate::state::encode_id(id.as_bytes()));
        if let Some(account_id) = account_id.as_deref()
            && self.duplicate_account(target, account_id)
        {
            let failure = DesktopStartupFailure::AccountDuplicateOnDevice;
            platform.record_open_failure(failure);
            self.fail(Some(target.clone()), failure);
            self.record_failure(target, failure);
            return;
        }
        let runtime = self.install(target.clone(), state);
        let vault_failure = runtime.state().device_vault_check().await;
        if let Some(failure) = vault_failure {
            platform.record_open_failure(failure);
            self.fail(Some(target.clone()), failure);
            self.record_failure(target, failure);
            return;
        }
        self.record_ready(target, runtime.state());
        platform.start_app_services();
        platform.start_services(&runtime);
        platform.privacy_cover(runtime.state());
        platform.apply_foreground(runtime.state(), self.foreground());
    }

    async fn reopen_after_registry_failure(&self, old_slot: &SlotId, platform: &dyn SwapPlatform) {
        platform.begin_open(self.slot_dir(old_slot));
        let resource_dir = platform.resource_dir();
        match self.open_slot(old_slot, resource_dir.as_deref()).await {
            Ok(state) => {
                let runtime = self.install(old_slot.clone(), state);
                platform.start_services(&runtime);
                platform.privacy_cover(runtime.state());
                platform.apply_foreground(runtime.state(), self.foreground());
            }
            Err(failure) => {
                platform.record_open_failure(failure);
                self.fail(Some(old_slot.clone()), failure);
            }
        }
    }

    fn set_active(&self, slot: &SlotId, now_ms: u64) -> Result<(), AccountSlotsError> {
        let mut slots = self.slots.lock_unpoisoned();
        let slots = slots.as_mut().ok_or(AccountSlotsError::UnknownSlot)?;
        slots.set_active(slot, now_ms)?;
        // The route snapshot is for external push tooling; a failed write must not turn a
        // committed registry choice into a failed swap.
        if let Err(error) = slots.write_push_routes() {
            tracing::warn!(slot = %slot.as_str(), %error, "the push route list could not be rewritten after a swap");
        }
        Ok(())
    }

    /// Clears every process-level cache the old account left. Each line is a leak test.
    /// `old` is the app being swapped away; another account's light guards are not counted.
    pub(crate) async fn forget_account_process_state(
        &self,
        old: Option<&Arc<hub_app::HubApp>>,
    ) -> Result<(), hub_app::ProcessStateBusy> {
        crate::log_capture::release();
        crate::log_capture::clear_ring();
        crate::background_notify::forget_process_state();
        crate::invalidation::forget_process_state();
        crate::received_file_safety::forget_process_state();
        #[cfg(target_os = "android")]
        crate::android_push::forget_process_state();
        crate::recovery_clipboard::forget_process_state();
        let result = hub_app::forget_process_state(old).await;
        if let Err(busy) = &result {
            tracing::warn!(
                peers = busy.users.manifest_peers,
                accounts = busy.users.manifest_accounts,
                profile_locks = busy.users.profile_locks,
                dht_nodes = busy.users.dht_nodes,
                "process state still held the old account"
            );
        }
        crate::heap_trim::trim_now();
        result
    }

    #[cfg(test)]
    pub(crate) fn set_ui_session_for_test(&self, session: u64) {
        self.ui_session.store(session, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn use_sync_open(&self) {
        self.sync_open.store(true, Ordering::Release);
    }

    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) fn use_fake_light_for_test(&self) {
        self.light_fake.store(true, Ordering::Release);
    }

    /// The host test's deterministic stand-in for `HUB_NETWORK_DISABLED=1`.
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) fn set_light_network_disabled_for_test(&self) {
        self.light_network_disabled.store(true, Ordering::Release);
    }

    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) fn block_light_for_test(&self, slot: &SlotId) {
        self.light_blocked.lock_unpoisoned().insert(slot.clone());
    }

    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) fn unblock_light_for_test(&self, slot: &SlotId) {
        self.light_blocked.lock_unpoisoned().remove(slot);
    }

    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) async fn inactive_running_for_test(&self, slot: &SlotId) -> bool {
        self.inactive.lock().await.running.contains_key(slot)
    }

    /// The mode `slot`'s inactive runtime runs in, if one runs.
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) async fn inactive_mode_for_test(&self, slot: &SlotId) -> Option<WhileInactive> {
        self.inactive
            .lock()
            .await
            .running
            .get(slot)
            .map(|handle| handle.mode)
    }

    /// Fake inactive starts hold the slot's real store until their slow stop ends.
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) fn fake_inactive_holds_store_for_test(&self) {
        self.inactive_fake_holds_store
            .store(true, Ordering::Release);
    }

    /// The next fake inactive start awaits `hold` before it lands.
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) fn hold_next_inactive_start_for_test(
        &self,
        hold: impl Future<Output = ()> + Send + 'static,
    ) {
        *self.inactive_start_hook.lock_unpoisoned() = Some(Box::pin(hold));
    }

    /// Runs `count` fake runtimes whose stop each takes `stop_ms`, as if `count` slots seeded.
    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) async fn run_slow_fakes_for_test(&self, count: u8, stop_ms: u64) {
        let mut runtimes = self.inactive.lock().await;
        for index in 0..count {
            let slot = SlotId::parse(&format!("{index:016x}")).unwrap();
            runtimes.running.insert(
                slot,
                InactiveHandle {
                    mode: WhileInactive::Seeder,
                    kind: InactiveKind::SlowFake(Duration::from_millis(stop_ms)),
                },
            );
        }
    }

    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) async fn light_task_count_for_test(&self) -> usize {
        self.inactive
            .lock()
            .await
            .running
            .values()
            .map(InactiveHandle::task_count)
            .sum()
    }

    #[cfg(test)]
    pub(crate) fn create_slot_for_test(&self, now_ms: u64) -> SlotId {
        let mut slots = self.slots.lock_unpoisoned();
        let entry = slots
            .as_mut()
            .expect("test root opens")
            .create_slot(now_ms)
            .expect("test slot creates");
        SlotId::parse(&entry.slot).expect("created slot parses")
    }

    #[cfg(test)]
    pub(crate) fn set_active_for_test(&self, slot: &SlotId, now_ms: u64) {
        self.set_active(slot, now_ms).expect("test registry writes");
    }

    #[cfg(test)]
    pub(crate) fn record_for_test(
        &self,
        slot: &SlotId,
        account_id: Option<&str>,
        display_name: Option<&str>,
        failure: Option<&str>,
    ) {
        self.slots
            .lock_unpoisoned()
            .as_mut()
            .expect("test root opens")
            .record_open(slot, account_id, display_name, failure)
            .expect("test record writes");
    }

    #[cfg(test)]
    pub(crate) fn entry_for_test(
        &self,
        slot: &SlotId,
    ) -> Option<crate::account_slots::AccountEntry> {
        self.slots
            .lock_unpoisoned()
            .as_ref()
            .and_then(|slots| slots.entry(slot).cloned())
    }

    #[cfg(test)]
    pub(crate) fn set_drain_timeout(&self, timeout: Duration) {
        self.drain_timeout_ms
            .store(timeout.as_millis() as u64, Ordering::Release);
    }

    /// Runs `hold` inside the next page binding, while that binding holds the swap lock.
    #[cfg(test)]
    pub(crate) fn hold_next_bind_for_test(&self, hold: impl FnOnce() + Send + 'static) {
        *self.bind_ui_hold.lock_unpoisoned() = Some(Box::new(hold));
    }

    /// The swaps currently queued behind another holder of the swap lock.
    #[cfg(test)]
    pub(crate) fn queued_swaps_for_test(&self) -> u64 {
        self.queued_swaps.load(Ordering::Acquire)
    }

    /// Makes the next push unregistration turn the local choice off and never hear an
    /// acknowledgement, for a refused removal.
    #[cfg(test)]
    pub(crate) fn time_out_push_unregister_for_test(&self) {
        self.unregister_times_out.store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn stop_after_step(&self, step: u8) {
        self.crash_after.store(step, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn watch_steps(&self, hook: StepHook) {
        *self.step_hook.lock_unpoisoned() = Some(hook);
    }

    #[cfg(test)]
    pub(crate) async fn swap_for_test(
        &self,
        target: SlotId,
        force: bool,
        platform: &dyn SwapPlatform,
    ) -> Result<SwapReport, CommandError> {
        self.swap_impl(target, force, platform).await
    }

    #[cfg(test)]
    pub(crate) async fn prepare_startup_for_test(
        &self,
        now_ms: u64,
    ) -> Result<Option<SlotId>, DesktopStartupFailure> {
        self.prepare_startup(now_ms).await
    }

    fn drain_timeout(&self) -> Duration {
        #[cfg(test)]
        {
            Duration::from_millis(self.drain_timeout_ms.load(Ordering::Acquire))
        }
        #[cfg(not(test))]
        {
            SWAP_DRAIN_TIMEOUT
        }
    }

    fn step(&self, step: SwapStep) {
        #[cfg(test)]
        if let Some(hook) = self.step_hook.lock_unpoisoned().as_ref() {
            hook(step);
        }
        #[cfg(not(test))]
        let _ = step;
    }

    fn crash_point(&self, step: u8) -> Result<(), CommandError> {
        #[cfg(test)]
        if self.crash_after.load(Ordering::Acquire) == step {
            return Err(CommandError::from_code("account_switching"));
        }
        #[cfg(not(test))]
        let _ = step;
        Ok(())
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Phase> {
        self.current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The only writer of the phase: every change wakes [`Self::wait_for_phase`]'s waiters.
    fn set_phase(&self, phase: Phase) {
        *self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = phase;
        self.phase_changed.notify_waiters();
    }
}

/// The app-level event a routed wake sends the page, so it can refresh the list and show the
/// waiting account without polling.
pub(crate) const ACCOUNTS_PUSH_WAKE_EVENT: &str = "accounts-push-wake";

/// What a routed wake tells the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PushWakeEvent {
    pub slot: String,
    pub label: String,
}

/// Prefixes a native routed answer with a byte labels cannot contain.
pub(crate) const ROUTED_WAKE_PREFIX: char = '\u{1}';
/// Separates the label from the slot in a native routed answer; labels refuse control characters.
pub(crate) const ROUTED_WAKE_SLOT_SEPARATOR: char = '\u{2}';

/// Where a tagged wake belongs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WakeRoute {
    /// The active account: fetch it as today.
    Handled,
    /// No account is open, or no tag: the native cold notice stands in.
    ColdNotice,
    /// Another slot's tag: touch nothing, show its label and remember its slot.
    Routed { label: String, slot: SlotId },
    /// No listing holds this tag: drop it silently.
    Dropped,
}

impl WakeRoute {
    /// The native bridge's answer: null means handled; an empty string is the ordinary cold
    /// notice; anything else is a routed notice, prefixed so an unnamed slot's empty label
    /// stays distinct from the cold notice and followed by the slot the tap opens.
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    pub(crate) fn native_answer(&self) -> Option<String> {
        match self {
            Self::Handled | Self::Dropped => None,
            Self::ColdNotice => Some(String::new()),
            Self::Routed { label, slot } => Some(format!(
                "{ROUTED_WAKE_PREFIX}{label}{ROUTED_WAKE_SLOT_SEPARATOR}{}",
                slot.as_str()
            )),
        }
    }
}

/// What a routed wake tells the page, if it names another slot.
#[cfg(any(target_os = "android", target_os = "ios", test))]
fn push_wake_event(route: &WakeRoute) -> Option<PushWakeEvent> {
    match route {
        WakeRoute::Routed { label, slot } => Some(PushWakeEvent {
            slot: slot.as_str().to_owned(),
            label: label.clone(),
        }),
        WakeRoute::Handled | WakeRoute::ColdNotice | WakeRoute::Dropped => None,
    }
}

/// Tells the bound page that another slot is waiting; the event is app-level, so the picker
/// hears it too. Native push on Android and iOS calls it.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn announce_push_wake<R: Runtime>(app: &AppHandle<R>, route: &WakeRoute) {
    if let Some(event) = push_wake_event(route) {
        let _ = app.emit(ACCOUNTS_PUSH_WAKE_EVENT, event);
    }
}

/// Records activity a light runtime saw and refreshes the page's account list.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn light_activity<R: Runtime>(app: &AppHandle<R>, slot: &SlotId, count: u32) {
    let Some(host) = app.try_state::<AccountHost>() else {
        return;
    };
    if host.mark_light_activity(slot, count).is_err() {
        return;
    }
    let label = host
        .entries()
        .and_then(|entries| {
            entries
                .into_iter()
                .find(|entry| entry.slot == slot.as_str())
                .map(|entry| entry.label)
        })
        .unwrap_or_default();
    let _ = app.emit(
        ACCOUNTS_PUSH_WAKE_EVENT,
        PushWakeEvent {
            slot: slot.as_str().to_owned(),
            label,
        },
    );
}

/// The only words a light notice carries before its content: the account's local label.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn light_notice_title<R: Runtime>(app: &AppHandle<R>, slot: &SlotId) -> String {
    let label = app
        .try_state::<AccountHost>()
        .map(|host| host.light_notice_target(slot).0)
        .unwrap_or_default();
    if label.is_empty() {
        "Yappers".to_owned()
    } else {
        label
    }
}

/// Whether the whole-app lock hides every light runtime's notice content.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn light_content_hidden<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<AccountHost>()
        .is_none_or(|host| host.content_hidden())
}

/// Reconciles the light runtimes after an open, swap or removal, off the calling task.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn spawn_inactive_reconcile(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let host = app.state::<AccountHost>();
        host.reconcile_inactive_runtimes(Some(&app)).await;
        host.spawn_eligibility_tick(&app);
    });
}

/// Lets a slot start an inactive runtime again once its removal ended, wiped or refused.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct RemovingSlot<'a> {
    host: &'a AccountHost,
    slot: SlotId,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for RemovingSlot<'_> {
    fn drop(&mut self) {
        self.host
            .inactive_removing
            .lock_unpoisoned()
            .remove(&self.slot);
    }
}

/// Stops every handle at once, each within [`INACTIVE_STOP_TIMEOUT`]: N runtimes stop in the
/// time of one, not N times it.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn stop_concurrently(handles: Vec<InactiveHandle>) {
    let mut stops = tokio::task::JoinSet::new();
    for handle in handles {
        stops.spawn(async move {
            if tokio::time::timeout(INACTIVE_STOP_TIMEOUT, handle.stop())
                .await
                .is_err()
            {
                tracing::warn!("inactive runtime: a stop ran past its bound");
            }
        });
    }
    while stops.join_next().await.is_some() {}
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl AccountHost {
    /// Starts, once per process, the hourly reconcile that stops a slot whose eligibility ended
    /// while it ran (a dead-hand inactivity deadline that passed, a wipe marked).
    fn spawn_eligibility_tick(&self, app: &AppHandle) {
        if self.eligibility_tick.swap(true, Ordering::AcqRel) {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(INACTIVE_ELIGIBILITY_TICK).await;
                let host = app.state::<AccountHost>();
                host.reconcile_inactive_runtimes(Some(&app)).await;
            }
        });
    }
}

#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
fn route_bytes(route: &str) -> Option<[u8; 8]> {
    let bytes = data_encoding::HEXLOWER.decode(route.as_bytes()).ok()?;
    bytes.try_into().ok()
}

/// Whether one slot's stable route produced `tag` for this wake's `nonce`.
fn route_tag_matches(
    route: &str,
    nonce: &[u8; hub_core::push::PUSH_WAKE_NONCE_BYTES],
    tag: &[u8; hub_core::push::PUSH_WAKE_TAG_BYTES],
) -> bool {
    route_bytes(route).is_some_and(|route| {
        hub_core::push::push_wake_tag(&hub_core::push::push_route_key(route), nonce) == *tag
    })
}

/// One swap's result, for the leak tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SwapReport {
    pub(crate) drained: bool,
    pub(crate) restarted: bool,
    pub(crate) timed_out: bool,
}

/// The platform edges a swap touches, apart so a host test drives the real sequence.
pub(crate) trait SwapPlatform: Send + Sync {
    /// Points the startup record at the directory about to open and clears its old failure.
    fn begin_open(&self, directory: Option<PathBuf>);
    /// Records the failure of that open for the startup screen's Retry and Start fresh.
    fn record_open_failure(&self, failure: DesktopStartupFailure);
    fn emit_switching(&self);
    fn reload_page(&self, slot: &SlotId);
    fn start_app_services(&self);
    fn start_services(&self, runtime: &Arc<AccountRuntime>);
    fn uninstall_global_shortcuts(&self);
    fn clear_notifications(&self);
    fn privacy_cover_off(&self);
    fn privacy_cover(&self, state: &DesktopState);
    fn apply_foreground(&self, state: &DesktopState, foreground: bool);
    /// Hands a live `Suspended`/`Resumed` to the open account (H1). Unlike
    /// [`Self::apply_foreground`] it never blocks: the lifecycle event runs on the UI thread.
    fn apply_lifecycle(&self, state: &DesktopState, foreground: bool);
    fn end_mobile_services(&self);
    fn wants_restart_on_timeout(&self) -> bool;
    fn request_restart(&self);
    fn resource_dir(&self) -> Option<PathBuf>;
    /// Reconciles the inactive slots' light runtimes after the page reloads.
    fn inactive_after_open(&self) {}
}

/// The script a swap runs before the page reloads: the slot mirror is written for the next
/// page load, and the reload runs even when the storage write throws (a full or disabled
/// `localStorage`), so the page never stays on the old account's session.
fn reload_script(slot: &SlotId) -> String {
    format!(
        "try {{ localStorage.setItem('yappers.active-slot.v1','{}'); }} finally {{ location.reload(); }}",
        slot.as_str()
    )
}

struct AppPlatform<'a>(&'a AppHandle);

impl SwapPlatform for AppPlatform<'_> {
    fn begin_open(&self, directory: Option<PathBuf>) {
        if let Some(startup) = self.0.try_state::<DesktopStartup>() {
            startup.begin_open(directory);
        }
    }

    fn record_open_failure(&self, failure: DesktopStartupFailure) {
        if let Some(startup) = self.0.try_state::<DesktopStartup>() {
            startup.set_failure(Some(failure));
        }
    }

    fn emit_switching(&self) {
        let _ = self.0.emit("accounts-phase", "switching");
    }

    fn reload_page(&self, slot: &SlotId) {
        let script = reload_script(slot);
        let Some(window) = self.0.get_webview_window("main") else {
            return;
        };
        if window.eval(&script).is_err() {
            let _ = window.reload();
        }
    }

    fn start_app_services(&self) {
        if let Some(startup) = self.0.try_state::<DesktopStartup>() {
            startup.start_app_services_once(self.0);
        }
    }

    fn start_services(&self, runtime: &Arc<AccountRuntime>) {
        crate::start_account_services(self.0, runtime);
    }

    fn uninstall_global_shortcuts(&self) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri_plugin_global_shortcut::GlobalShortcutExt;
            let _ = self.0.global_shortcut().unregister_all();
        }
    }

    fn clear_notifications(&self) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        crate::system_notification::clear_all_delivered(self.0);
        #[cfg(any(target_os = "android", target_os = "ios"))]
        crate::push_commands::clear_delivered_notifications();
    }

    fn privacy_cover_off(&self) {
        // The swap reloads the page, so a view showing a secret never says it closed.
        crate::secret_capture::forget(self.0);
        crate::mirror_privacy_cover(false);
    }

    fn privacy_cover(&self, state: &DesktopState) {
        if let Ok(status) = state.app_lock_status() {
            crate::mirror_privacy_cover(status.password_set());
        }
    }

    fn apply_foreground(&self, state: &DesktopState, foreground: bool) {
        state.foreground_changed(foreground);
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if !foreground {
            state.prepare_for_background();
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let _ = foreground;
    }

    fn apply_lifecycle(&self, state: &DesktopState, foreground: bool) {
        state.foreground_changed(foreground);
    }

    fn end_mobile_services(&self) {
        #[cfg(target_os = "android")]
        crate::android_background::stop_transfer_service();
    }

    fn wants_restart_on_timeout(&self) -> bool {
        !cfg!(target_os = "ios")
    }

    fn request_restart(&self) {
        let app = self.0.clone();
        tauri::async_runtime::spawn(async move {
            crate::restart_app(&app).await;
        });
    }

    fn resource_dir(&self) -> Option<PathBuf> {
        self.0.path().resource_dir().ok()
    }

    fn inactive_after_open(&self) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        spawn_inactive_reconcile(self.0);
    }
}

/// SD-14: whether a folder Start fresh moved aside from `directory` lies beside it, as the
/// deadhand's wipe would find it (`hub_app::is_moved_aside_name`, a real directory).
fn slot_has_old_data(directory: &Path) -> std::io::Result<bool> {
    let (Some(parent), Some(name)) = (directory.parent(), directory.file_name()) else {
        return Ok(false);
    };
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if hub_app::is_moved_aside_name(name, &entry.file_name())
            && std::fs::symlink_metadata(entry.path())?.is_dir()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// One wake's provider tag for a slot's stable route.
    fn wake_tag(route: &str, nonce: [u8; hub_core::push::PUSH_WAKE_NONCE_BYTES]) -> String {
        let route = route_bytes(route).expect("a test slot route");
        hub_core::push::push_wake_tag_hex(&hub_core::push::push_route_key(route), &nonce)
    }

    struct TestPlatform {
        log: Arc<Mutex<Vec<String>>>,
        restart: AtomicBool,
        ios: bool,
        spawn_probe: bool,
        app_services: AtomicBool,
        startup: Option<Arc<DesktopStartup>>,
    }

    impl TestPlatform {
        fn new(log: Arc<Mutex<Vec<String>>>) -> Self {
            Self {
                log,
                restart: AtomicBool::new(false),
                ios: false,
                spawn_probe: false,
                app_services: AtomicBool::new(false),
                startup: None,
            }
        }

        fn ios(log: Arc<Mutex<Vec<String>>>) -> Self {
            Self {
                log,
                restart: AtomicBool::new(false),
                ios: true,
                spawn_probe: false,
                app_services: AtomicBool::new(false),
                startup: None,
            }
        }

        fn record(&self, line: &str) {
            self.log.lock().unwrap().push(line.to_owned());
        }
    }

    impl SwapPlatform for TestPlatform {
        fn begin_open(&self, directory: Option<PathBuf>) {
            if let Some(startup) = &self.startup {
                startup.begin_open(directory);
            }
        }

        fn record_open_failure(&self, failure: DesktopStartupFailure) {
            if let Some(startup) = &self.startup {
                startup.set_failure(Some(failure));
            }
        }

        fn emit_switching(&self) {
            self.record("switching");
        }

        fn reload_page(&self, slot: &SlotId) {
            self.record(&format!("reload:{}", slot.as_str()));
        }

        fn start_app_services(&self) {
            self.app_services.store(true, Ordering::Release);
            self.record("app-services");
        }

        fn start_services(&self, runtime: &Arc<AccountRuntime>) {
            if self.spawn_probe {
                runtime.spawn("probe", std::future::pending());
            }
        }

        fn uninstall_global_shortcuts(&self) {
            self.record("shortcuts-off");
        }

        fn clear_notifications(&self) {
            self.record("notifications-cleared");
        }

        fn privacy_cover_off(&self) {
            self.record("cover-off");
        }

        fn privacy_cover(&self, _state: &DesktopState) {
            self.record("cover-on");
        }

        fn apply_foreground(&self, _state: &DesktopState, foreground: bool) {
            self.record(if foreground {
                "foreground-on"
            } else {
                "foreground-off"
            });
        }

        fn apply_lifecycle(&self, _state: &DesktopState, foreground: bool) {
            self.record(if foreground {
                "lifecycle-on"
            } else {
                "lifecycle-off"
            });
        }

        fn end_mobile_services(&self) {
            self.record("mobile-services-off");
        }

        fn wants_restart_on_timeout(&self) -> bool {
            !self.ios
        }

        fn request_restart(&self) {
            self.restart.store(true, Ordering::Release);
            self.record("restart");
        }

        fn resource_dir(&self) -> Option<PathBuf> {
            None
        }
    }

    fn slot(host: &AccountHost, index: usize) -> SlotId {
        SlotId::parse(&host.entries().unwrap()[index].slot).unwrap()
    }

    /// A root with two slots. A is open and bound; B is empty.
    fn two_slots() -> (tempfile::TempDir, AccountHost, SlotId, SlotId) {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        host.use_sync_open();
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        let directory = host.slot_dir(&a).unwrap();
        host.install(
            a.clone(),
            DesktopState::open(Some(directory.as_path())).unwrap(),
        );
        host.bind_ui();
        (root, host, a, b)
    }

    /// An account task that ignores its abort until the test ends it, however slow the machine:
    /// a swap reaches its drain deadline only after it shut the network down.
    struct StuckTask {
        release: std::sync::mpsc::Sender<()>,
        ended: std::sync::mpsc::Receiver<()>,
    }

    impl StuckTask {
        fn spawn(runtime: &AccountRuntime, held: Option<Arc<DesktopState>>) -> Self {
            let (entered, is_entered) = std::sync::mpsc::channel();
            let (release, released) = std::sync::mpsc::channel::<()>();
            let (ending, ended) = std::sync::mpsc::channel();
            runtime.spawn("stuck", async move {
                entered.send(()).unwrap();
                // Answers when the sender drops, so a failed test does not hang.
                let _ = released.recv();
                drop(held);
                let _ = ending.send(());
            });
            is_entered.recv().unwrap();
            Self { release, ended }
        }

        fn finish(self) {
            drop(self.release);
            self.ended.recv().unwrap();
        }
    }

    fn swap(host: &AccountHost, target: &SlotId, platform: &TestPlatform) -> SwapReport {
        tauri::async_runtime::block_on(host.swap_for_test(target.clone(), false, platform))
            .expect("test swap succeeds")
    }

    #[test]
    fn opening_and_failed_answer_no_current_account() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        assert!(host.current().is_none());
        host.fail(None, DesktopStartupFailure::StoreIo);
        assert!(host.current().is_none());
    }

    #[test]
    fn install_makes_the_same_shared_state_current_but_does_not_bind_the_page() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let runtime = host.install(
            a,
            DesktopState::open(Some(host.slot_dir(&slot(&host, 0)).unwrap().as_path())).unwrap(),
        );
        assert!(host.active().is_err(), "the page has not bound yet");
        let (_, session) = host.bind_ui();
        assert_eq!(session, runtime.state().event_session_id());
        let active = host.active().unwrap();
        assert!(std::ptr::eq(&*active, &**runtime.state()));
        assert!(Arc::ptr_eq(active.runtime(), &runtime));
    }

    #[test]
    fn a_spawned_task_is_listed() {
        let (_root, host, _a, _b) = two_slots();
        let runtime = host.current_runtime().unwrap();
        runtime.spawn("probe", std::future::pending());
        assert_eq!(runtime.task_names(), vec!["probe"]);
    }

    #[test]
    fn stop_tasks_ends_a_task_that_waits_forever() {
        let (_root, host, _a, _b) = two_slots();
        let runtime = host.current_runtime().unwrap();
        runtime.spawn("waiting", std::future::pending());
        let still_running = tauri::async_runtime::block_on(
            runtime.stop_tasks(tokio::time::Instant::now() + std::time::Duration::from_secs(5)),
        );
        assert!(still_running.is_empty(), "{still_running:?}");
    }

    /// P1: A's shutdown returned before the registry names B and before B's open starts.
    #[test]
    fn a_swap_shuts_the_old_network_down_before_the_registry_and_the_new_open() {
        let (_root, host, _a, b) = two_slots();
        let log = Arc::new(Mutex::new(Vec::new()));
        let steps = Arc::clone(&log);
        host.watch_steps(Arc::new(move |step| {
            steps.lock().unwrap().push(format!("{step:?}"));
        }));
        let platform = TestPlatform::new(Arc::clone(&log));
        swap(&host, &b, &platform);
        let log = log.lock().unwrap().clone();
        let position = |needle: &str| {
            log.iter()
                .position(|line| line == needle)
                .unwrap_or_else(|| panic!("{needle} missing from {log:?}"))
        };
        assert!(position("ShutdownReturned") < position("RegistryWritten"));
        assert!(position("RegistryWritten") < position("TargetOpenStarted"));
        assert!(position("notifications-cleared") < position("ShutdownReturned"));
        assert!(log.iter().any(|line| line.starts_with("reload:")));
    }

    /// P2: the gate drops A's late event and B's event before the new page binds.
    #[test]
    fn an_event_of_the_old_account_never_reaches_the_page_under_the_new_one() {
        let (_root, host, a, b) = two_slots();
        let host = Arc::new(host);
        let sink = Arc::new(Mutex::new(Vec::<String>::new()));
        let a_session = host.current_runtime().unwrap().state().event_session_id();
        let (release, wait) = tokio::sync::oneshot::channel();
        {
            let host = Arc::clone(&host);
            let sink = Arc::clone(&sink);
            tauri::async_runtime::spawn(async move {
                let _ = wait.await;
                crate::account_events::emit_if_heard(
                    host.ui_session(),
                    a_session,
                    "probe",
                    "A".to_owned(),
                    |_, payload| sink.lock().unwrap().push(payload),
                );
            });
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        swap(&host, &b, &platform);
        let (_, b_session) = host.bind_ui();
        assert_ne!(a_session, b_session);
        // B's event before its page bound was dropped too; bind happened above, so this one
        // arrives only after a second bind.
        host.set_ui_session_for_test(0);
        crate::account_events::emit_if_heard(
            host.ui_session(),
            b_session,
            "probe",
            "B-before-bind".to_owned(),
            |_, payload| sink.lock().unwrap().push(payload),
        );
        let (_, bound) = host.bind_ui();
        assert_eq!(bound, b_session);
        release.send(()).unwrap();
        tauri::async_runtime::block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        });
        assert!(
            sink.lock().unwrap().is_empty(),
            "nothing may arrive for A or before B bound"
        );
        crate::account_events::emit_if_heard(
            host.ui_session(),
            b_session,
            "probe",
            "B".to_owned(),
            |_, payload| sink.lock().unwrap().push(payload),
        );
        assert_eq!(sink.lock().unwrap().as_slice(), ["B"]);
        let _ = a;
    }

    /// P3: an `Active` taken before the swap keeps working on A; after the swap only a bind
    /// lets a command reach B.
    #[test]
    fn a_command_taken_before_the_swap_finishes_on_the_old_account_only() {
        let (_root, host, _a, b) = two_slots();
        let host = Arc::new(host);
        let before = host.active().unwrap();
        let a_session = before.event_session_id();
        let b_directory = host.slot_dir(&b).unwrap();
        let b_files_before = directory_listing(&b_directory);
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let swap_host = Arc::clone(&host);
        let running = tauri::async_runtime::spawn(async move {
            swap_host.swap_for_test(b, false, &platform).await
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while host.ui_session() != 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(host.ui_session(), 0, "the swap closed the UI gate");
        assert_eq!(before.event_session_id(), a_session);
        // A read the old command makes still answers from A's shut state, never B's.
        before.deadhand_status().expect("A keeps its own status");
        assert_eq!(directory_listing(&b_directory), b_files_before);
        drop(before);
        tauri::async_runtime::block_on(running).unwrap().unwrap();
        assert!(host.active().is_err(), "a swapped page has not bound yet");
        let (slot, _) = host.bind_ui();
        assert_eq!(slot, host.current_slot().unwrap().as_str());
        assert!(host.active().is_ok());
    }

    fn directory_listing(directory: &Path) -> Vec<String> {
        let mut names = std::fs::read_dir(directory)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Whether any WebView profile storage is left below `directory`.
    fn has_webview_storage(directory: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir()
                && (path.file_name().is_some_and(|name| name == "IndexedDB")
                    || has_webview_storage(&path))
            {
                return true;
            }
        }
        false
    }

    /// P4: after a swap nothing of A stays; A, B, A twenty times keeps one task per runtime.
    #[test]
    fn twenty_swaps_leave_no_task_and_reopen_every_directory() {
        let (_root, host, a, b) = two_slots();
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut platform = TestPlatform::new(log);
        platform.spawn_probe = true;
        for turn in 0..20 {
            let target = if turn % 2 == 0 { &b } else { &a };
            let report = swap(&host, target, &platform);
            assert!(report.drained, "turn {turn} drained");
            assert_eq!(host.current_task_count(), Some(1), "turn {turn}");
            if target == &b {
                let directory = host.slot_dir(&a).unwrap();
                drop(DesktopState::open(Some(directory.as_path())).unwrap());
            }
        }
    }

    /// P5: every process-state line of step 6 has its own check.
    #[test]
    fn a_swap_forgets_the_log_ring_and_the_other_process_state() {
        let (_root, host, _a, b) = two_slots();
        crate::log_capture::push_line_for_test("marker-of-account-a");
        crate::background_notify::poison_process_state_for_test();
        crate::invalidation::set_last_emitted_revision_for_test(9);
        crate::received_file_safety::forget_process_state();
        let account = hub_core::ids::AccountId::from_bytes([3; 32]);
        crate::received_file_safety::record_saved_attachment(
            account,
            std::path::Path::new("saved-a"),
        )
        .unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        swap(&host, &b, &platform);
        assert!(!crate::log_capture::ring_holds_for_test(
            "marker-of-account-a"
        ));
        assert!(crate::background_notify::process_state_is_empty_for_test());
        assert_eq!(crate::invalidation::last_emitted_revision_for_test(), 0);
        assert!(crate::received_file_safety::saved_attachments_empty_for_test());
        assert!(crate::recovery_clipboard::pending_is_empty_for_test());
        let current_app = host
            .current_runtime()
            .map(|runtime| Arc::clone(runtime.state().app()));
        let result =
            tauri::async_runtime::block_on(host.forget_account_process_state(current_app.as_ref()));
        assert!(result.is_ok(), "process state answered busy: {result:?}");
    }

    /// P5: entering a password account a second time opens sealed keys again.
    #[test]
    fn a_password_account_is_sealed_again_when_its_slot_is_entered_twice() {
        let (_root, host, a, b) = two_slots();
        tauri::async_runtime::block_on(async {
            let state = host.current().unwrap();
            state
                .create_account_with_password(Some("correct horse battery".to_owned()))
                .await
                .expect("the test account is created");
        });
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        swap(&host, &b, &platform);
        swap(&host, &a, &platform);
        let status = host
            .current()
            .unwrap()
            .app_lock_status()
            .expect("the reopened state reports its lock");
        let value = serde_json::to_value(status).unwrap();
        assert_eq!(value["passwordSet"], true);
        assert_eq!(value["keysSealed"], true);
    }

    /// H4.1: a suspension during `Switching` is recorded and applied to the new slot.
    #[test]
    fn a_suspension_during_switching_is_applied_to_the_new_slot() {
        let (_root, host, _a, b) = two_slots();
        let host = Arc::new(host);
        let held = host.active().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let swap_host = Arc::clone(&host);
        let running = tauri::async_runtime::spawn(async move {
            swap_host.swap_for_test(b, false, &platform).await
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while host.ui_session() != 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(host.current().is_none(), "no task may start for A");
        assert!(
            host.foreground_changed(false, &TestPlatform::new(Arc::clone(&log)))
                .is_none()
        );
        drop(held);
        tauri::async_runtime::block_on(running).unwrap().unwrap();
        assert!(!host.foreground());
        assert!(
            log.lock()
                .unwrap()
                .iter()
                .any(|line| line == "foreground-off"),
            "the new slot did not receive the suspension: {log:?}"
        );
    }

    /// H1: a suspension or a resume after the open reaches the open account at once, not only
    /// the record a later open applies.
    #[test]
    fn a_lifecycle_change_after_the_open_reaches_the_open_account() {
        let (_root, host, _a, _b) = two_slots();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let suspended = host.foreground_changed(false, &platform);
        assert!(suspended.is_some_and(|state| Arc::ptr_eq(&state, &host.current().unwrap())));
        let resumed = host.foreground_changed(true, &platform);
        assert!(resumed.is_some());
        assert!(host.foreground());
        assert_eq!(
            *log.lock().unwrap(),
            ["lifecycle-off", "lifecycle-on"],
            "the open account did not hear the lifecycle"
        );
    }

    /// H2: a wake that arrives while a swap runs waits for it and reaches the account that
    /// opened, instead of the cold notice the bare route answers mid-swap.
    #[test]
    fn a_wake_during_a_swap_waits_for_the_new_account() {
        let (_root, host, _a, b) = two_slots();
        let host = Arc::new(host);
        let held = host.active().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let swap_host = Arc::clone(&host);
        let target = b.clone();
        let running = tauri::async_runtime::spawn(async move {
            swap_host.swap_for_test(target, false, &platform).await
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while host.ui_session() != 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(host.current().is_none(), "the swap is under way");
        assert_eq!(host.route_wake_for_test(None), WakeRoute::ColdNotice);
        let wake_host = Arc::clone(&host);
        let wake =
            tauri::async_runtime::spawn(
                async move { wake_host.route_wake_when_settled(None).await },
            );
        let token_host = Arc::clone(&host);
        let token = tauri::async_runtime::spawn(async move {
            token_host.runtime_when_open().await.slot().clone()
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(held);
        tauri::async_runtime::block_on(running).unwrap().unwrap();
        let (route, opened) = tauri::async_runtime::block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                (wake.await.unwrap(), token.await.unwrap())
            })
            .await
        })
        .expect("the waits ended with the swap");
        assert_eq!(route, WakeRoute::Handled);
        assert_eq!(opened, b);
        assert_eq!(host.current_slot(), Some(b));
    }

    /// P11: a routed wake marks the inactive slot and touches no file under it.
    #[test]
    fn a_routed_wake_marks_the_inactive_slot_without_touching_it() {
        let (_root, host, _a, b) = two_slots();
        host.rename(&b, "Bea").unwrap();
        let route = host.entry_for_test(&b).unwrap().push_route;
        let before = directory_listing(&host.slot_dir(&b).unwrap());
        let routed = host.route_wake_for_test(Some(&wake_tag(&route, [0x11; 16])));
        let label = host.entry_for_test(&b).unwrap().label.clone();
        assert_eq!(
            routed,
            WakeRoute::Routed {
                label,
                slot: b.clone()
            }
        );
        assert!(host.entry_for_test(&b).unwrap().push_waiting);
        assert_eq!(host.entry_for_test(&b).unwrap().unread_count, 1);
        assert_eq!(directory_listing(&host.slot_dir(&b).unwrap()), before);
        assert_eq!(
            host.route_wake_for_test(Some(&"ff".repeat(8))),
            WakeRoute::Dropped
        );
    }

    /// Finding 14: a display name stays out of the route file and the routed notice; an
    /// unnamed slot answers an empty label, which native code shows as generic text.
    #[test]
    fn a_display_name_never_reaches_the_native_route_list_or_a_routed_notice() {
        let (root, host, _a, b) = two_slots();
        host.record_for_test(&b, Some(&"22".repeat(32)), Some("Bea Display"), None);
        host.rename(&b, "").unwrap();
        let route = host.entry_for_test(&b).unwrap().push_route;
        let file = std::fs::read_to_string(root.path().join("push-routes.json")).unwrap();
        assert!(!file.contains("Bea Display"));
        assert!(file.contains("\"label\":\"\""));
        assert_eq!(
            host.route_wake_for_test(Some(&wake_tag(&route, [0x11; 16]))),
            WakeRoute::Routed {
                label: String::new(),
                slot: b.clone(),
            }
        );
        assert_eq!(
            WakeRoute::Routed {
                label: String::new(),
                slot: b.clone(),
            }
            .native_answer(),
            Some(format!(
                "{ROUTED_WAKE_PREFIX}{ROUTED_WAKE_SLOT_SEPARATOR}{}",
                b.as_str()
            ))
        );
        assert_eq!(
            WakeRoute::Routed {
                label: "Bea".to_owned(),
                slot: b.clone(),
            }
            .native_answer(),
            Some(format!(
                "{ROUTED_WAKE_PREFIX}Bea{ROUTED_WAKE_SLOT_SEPARATOR}{}",
                b.as_str()
            ))
        );
        assert_eq!(WakeRoute::ColdNotice.native_answer(), Some(String::new()));
        assert_eq!(WakeRoute::Handled.native_answer(), None);
    }

    /// 0.0.3, found by the owner: push is on by default, but a new slot says off until the
    /// Settings switch is touched, so Android answered "no native push" and no call ever rang a
    /// phone with the app closed. Enabling push notes it in the list first.
    #[test]
    fn a_new_slot_with_default_push_is_noted_before_the_native_side_asks() {
        let (root, host, a, _b) = two_slots();
        assert!(!host.any_push_on());
        host.note_push_on(&a).unwrap();
        assert!(host.any_push_on());
        let file = root.path().join("push-routes.json");
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("\"notify\":true"));
        std::fs::remove_file(&file).unwrap();
        host.note_push_on(&a).unwrap();
        assert!(!file.exists(), "nothing new is written twice");
        // Turned off in Settings, it is off until push is enabled again.
        host.set_push_enabled(&a, false).unwrap();
        assert!(!host.any_push_on());
    }

    /// H4.3: the route reaches a registration and the native route file, and the
    /// device flag means "some slot has push on".
    #[test]
    fn the_push_route_reaches_the_registration_and_the_route_file() {
        let (root, host, _a, b) = two_slots();
        let route = host.entry_for_test(&b).unwrap().push_route.clone();
        host.set_push_enabled(&b, true).unwrap();
        assert!(host.any_push_on());
        assert!(host.another_slot_has_push(&host.current_slot().unwrap()));
        let file = std::fs::read_to_string(root.path().join("push-routes.json")).unwrap();
        assert!(file.contains(&route));
        assert!(file.contains("\"notify\":true"));
        let active_route = host
            .push_route(&host.current_slot().unwrap())
            .expect("the active slot has a route");
        assert_eq!(
            Some(active_route),
            route_bytes(
                &host
                    .entry_for_test(&host.current_slot().unwrap())
                    .unwrap()
                    .push_route
            )
        );
    }

    /// Finding 7: a token callback keeps the route of the slot whose state it registers, even
    /// while a swap has already closed the current account. Finding 13's shared-token guard
    /// reads the registry the same way, so it still sees the other slot's push choice.
    #[test]
    fn a_push_route_and_the_other_slots_push_choice_survive_the_switching_phase() {
        let (_root, host, a, b) = two_slots();
        let host = Arc::new(host);
        host.set_push_enabled(&b, true).unwrap();
        let route_a = host.push_route(&a).expect("A has a route");
        let held = host.active().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let swapping = Arc::clone(&host);
        let running = tauri::async_runtime::spawn(async move {
            swapping.swap_for_test(b, false, &platform).await
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while host.ui_session() != 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            host.current_runtime().is_none(),
            "the swap closed the phase"
        );
        assert_eq!(host.push_route(&a), Some(route_a));
        assert!(host.another_slot_has_push(&a));
        drop(held);
        tauri::async_runtime::block_on(running).unwrap().unwrap();
    }

    /// P13: a fresh start on the same root opens A before the registry write and B after it.
    #[test]
    fn a_crash_after_each_step_reopens_the_registry_choice() {
        for step in 2..=8 {
            let root = tempfile::tempdir().unwrap();
            let host = AccountHost::open(root.path(), 0);
            host.use_sync_open();
            let a = slot(&host, 0);
            let b = host.create_slot_for_test(0);
            host.set_active_for_test(&a, 0);
            let directory = host.slot_dir(&a).unwrap();
            host.install(
                a.clone(),
                DesktopState::open(Some(directory.as_path())).unwrap(),
            );
            host.bind_ui();
            host.stop_after_step(step);
            let log = Arc::new(Mutex::new(Vec::new()));
            let platform = TestPlatform::new(log);
            let stopped =
                tauri::async_runtime::block_on(host.swap_for_test(b.clone(), false, &platform));
            assert!(stopped.is_err(), "step {step} stopped");
            drop(host);

            let fresh = AccountHost::open(root.path(), 0);
            fresh.use_sync_open();
            tauri::async_runtime::block_on(fresh.prepare_startup_for_test(0))
                .unwrap_or_else(|failure| panic!("step {step}: {failure:?}"));
            // Both slots are still empty here, so the start resumes the active one; the
            // registry names A before step 7 and B after it.
            let active = fresh
                .slots
                .lock_unpoisoned()
                .as_ref()
                .expect("the rebuilt root opens")
                .active()
                .slot
                .clone();
            let expected = if step < 7 { &a } else { &b };
            assert_eq!(active, expected.as_str(), "step {step}");
            // The registry parsed and names exactly one active slot.
            assert_eq!(fresh.entries().unwrap().len(), 2, "step {step}");
        }
    }

    /// Finding 9: an `Arc` released inside the drain bound is not a timeout; the drain polls.
    #[test]
    fn a_state_arc_released_inside_the_deadline_still_drains() {
        let (_root, host, _a, b) = two_slots();
        host.set_drain_timeout(Duration::from_secs(2));
        let held = host.current().unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            drop(held);
        });
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        let report = swap(&host, &b, &platform);
        assert!(report.drained && !report.timed_out);
        release.join().unwrap();
    }

    /// Finding 8: a task still running at the deadline is a drain failure even when it holds
    /// no `Arc` of the state, so the swap takes the timeout path instead of opening beside it.
    #[test]
    fn a_task_that_outlives_the_deadline_routes_the_swap_to_a_timeout() {
        let (_root, host, _a, b) = two_slots();
        host.set_drain_timeout(Duration::from_millis(30));
        let runtime = host.current_runtime().unwrap();
        let stuck = StuckTask::spawn(&runtime, None);
        drop(runtime);
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let report = swap(&host, &b, &platform);
        assert!(report.timed_out && !report.drained && report.restarted);
        assert!(platform.restart.load(Ordering::Acquire));
        stuck.finish();
    }

    /// Finding 10: a timed-out swap that cannot write the registry restarts instead of
    /// staying in `Switching` with no way forward.
    #[test]
    fn a_timed_out_swap_that_cannot_write_the_registry_restarts() {
        let (_root, host, _a, b) = two_slots();
        host.set_drain_timeout(Duration::from_millis(30));
        let host = Arc::new(host);
        let cleared = Arc::clone(&host);
        host.watch_steps(Arc::new(move |step| {
            if step == SwapStep::ShutdownReturned {
                *cleared.slots.lock_unpoisoned() = None;
            }
        }));
        let runtime = host.current_runtime().unwrap();
        let stuck = StuckTask::spawn(&runtime, None);
        drop(runtime);
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let report =
            tauri::async_runtime::block_on(host.swap_for_test(b, false, &platform)).unwrap();
        assert!(report.timed_out && report.restarted && !report.drained);
        assert!(platform.restart.load(Ordering::Acquire));
        stuck.finish();
    }

    #[test]
    fn a_drain_timeout_names_the_new_slot_and_asks_for_the_desktop_restart() {
        let (_root, host, _a, b) = two_slots();
        host.set_drain_timeout(Duration::from_millis(30));
        let runtime = host.current_runtime().unwrap();
        let stuck = StuckTask::spawn(&runtime, Some(Arc::clone(runtime.state())));
        drop(runtime);
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let report = swap(&host, &b, &platform);
        assert!(report.timed_out && !report.drained && report.restarted);
        assert!(platform.restart.load(Ordering::Acquire));
        assert_eq!(host.current_slot().unwrap(), b);
        assert_eq!(
            host.failure(),
            Some(DesktopStartupFailure::AccountSwitchDrainTimeout)
        );
        stuck.finish();
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn the_ios_drain_timeout_fails_the_new_slot_and_retry_opens_it() {
        let (_root, host, _a, b) = two_slots();
        host.set_drain_timeout(Duration::from_millis(30));
        let runtime = host.current_runtime().unwrap();
        let stuck = StuckTask::spawn(&runtime, Some(Arc::clone(runtime.state())));
        drop(runtime);
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::ios(Arc::clone(&log));
        let report = swap(&host, &b, &platform);
        assert!(report.timed_out && !report.drained && !report.restarted);
        assert!(
            log.lock()
                .unwrap()
                .iter()
                .any(|line| line == &format!("reload:{}", b.as_str())),
            "the iOS timeout reloads the page against the new slot: {log:?}"
        );
        assert_eq!(
            host.failure(),
            Some(DesktopStartupFailure::AccountSwitchDrainTimeout)
        );
        assert_eq!(host.current_slot().unwrap(), b);
        stuck.finish();
        // The timed-out swap stopped before step 8, so the target's light is still running.
        tauri::async_runtime::block_on(async {
            host.inactive
                .lock()
                .await
                .running
                .insert(b.clone(), InactiveHandle::fake(WhileInactive::Light));
        });
        assert!(tauri::async_runtime::block_on(
            host.inactive_running_for_test(&b)
        ));
        tauri::async_runtime::block_on(host.retry_drain_locked(&platform)).unwrap();
        assert!(host.failure().is_none());
        assert_eq!(host.current_slot().unwrap(), b);
        assert!(
            !tauri::async_runtime::block_on(host.inactive_running_for_test(&b)),
            "Retry opened the target while its light runtime still held the store"
        );
    }

    /// Finding 5: a `localStorage.setItem` that throws must not skip the reload that binds the
    /// page to the new account.
    #[test]
    fn the_reload_script_reloads_even_when_the_slot_mirror_write_throws() {
        let slot = SlotId::parse("0001020304050607").unwrap();
        let script = reload_script(&slot);
        assert!(script.contains("try {"));
        assert!(script.contains("finally { location.reload(); }"));
    }

    /// Finding 11: leaving a failed slot after a drain timeout first finishes that drain,
    /// so the old store is closed before the new account opens.
    #[test]
    fn a_failed_slot_switch_drains_the_kept_runtime_first() {
        let (_root, host, a, b) = two_slots();
        let c = host.create_slot_for_test(0);
        host.set_drain_timeout(Duration::from_millis(30));
        let runtime = host.current_runtime().unwrap();
        let stuck = StuckTask::spawn(&runtime, Some(Arc::clone(runtime.state())));
        drop(runtime);
        let log = Arc::new(Mutex::new(Vec::new()));
        let report = swap(&host, &b, &TestPlatform::ios(Arc::clone(&log)));
        assert!(report.timed_out && !report.drained);

        // The task ends while the second swap drains.
        host.set_drain_timeout(Duration::from_secs(20));
        let finishing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            stuck.finish();
        });
        let report = swap(&host, &c, &TestPlatform::ios(log));
        finishing.join().unwrap();
        assert!(report.drained && !report.timed_out);
        assert_eq!(host.current_slot().unwrap(), c);
        let a_dir = host.slot_dir(&a).unwrap();
        drop(DesktopState::open(Some(a_dir.as_path())).unwrap());
    }

    /// An empty data directory goes straight to onboarding: its one new slot opens at start,
    /// and the page never starts on a picker that lists it as an unnamed account.
    #[test]
    fn a_fresh_root_gets_one_slot_and_opens_it_for_onboarding() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 7);
        let slot = tauri::async_runtime::block_on(host.prepare_startup_for_test(7)).unwrap();
        assert_eq!(host.entries().unwrap().len(), 1);
        let setup = SlotId::parse(&host.entries().unwrap()[0].slot).unwrap();
        assert_eq!(slot, Some(setup.clone()), "the never-onboarded slot opens");
        assert!(host.slot_dir(&setup).unwrap().is_dir());
        assert!(!matches!(&*host.read(), Phase::Picker));
    }

    /// A first launch that failed before onboarding finished (`keystore_unavailable`) leaves a
    /// slot with no account and its failure: the next start resumes it (a lasting failure
    /// shows its own Retry screen), and with real accounts beside it the picker's Add account
    /// resumes it instead of leaving it behind.
    #[test]
    fn a_slot_left_by_a_failed_first_launch_is_resumed_never_listed_as_an_account() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let setup = slot(&host, 0);
        host.record_for_test(&setup, None, None, Some("keystore_unavailable"));
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, Some(setup.clone()), "alone, it resumes at start");

        let a = host.create_slot_for_test(0);
        host.record_for_test(&a, Some(&"11".repeat(32)), Some("Ada"), None);
        let b = host.create_slot_for_test(0);
        host.record_for_test(&b, Some(&"22".repeat(32)), Some("Bea"), None);
        host.use_sync_open();
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, None, "two accounts show the picker");
        let platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        tauri::async_runtime::block_on(host.add_account_locked(&platform)).unwrap();
        assert_eq!(
            host.current_slot(),
            Some(setup),
            "Add account resumes the cut-short slot"
        );
        assert_eq!(host.entries().unwrap().len(), 3);
    }

    /// A never-onboarded slot whose first launch failed with `store_corrupt` is the one slot
    /// the start opens (never the picker), the failure binds that slot at session zero with its
    /// code, and the code is one the startup error screen answers with Retry and Start fresh.
    #[test]
    fn a_never_onboarded_corrupt_slot_opens_onto_the_retry_and_start_fresh_screen() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let setup = slot(&host, 0);
        host.record_for_test(&setup, None, None, Some("store_corrupt"));
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, Some(setup.clone()), "alone, it opens at start");
        assert!(!matches!(&*host.read(), Phase::Picker));
        // The open then fails the way the corrupt store does.
        host.fail(Some(setup.clone()), DesktopStartupFailure::StoreCorrupt);
        let (bound, session) = host.bind_ui();
        assert_eq!(bound, setup.as_str());
        assert_eq!(session, 0);
        assert!(matches!(host.active(), Err("store_corrupt")));
        // The screen's two answers: Retry is always offered; Start fresh needs this code to allow it.
        assert!(DesktopStartupFailure::StoreCorrupt.allows_fresh_start());
    }

    /// A real account whose name is not loaded yet keeps its behaviour: alone it opens at start.
    #[test]
    fn a_real_account_without_its_name_yet_still_opens_at_start() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let setup = slot(&host, 0);
        host.record_for_test(&setup, Some(&"11".repeat(32)), None, None);
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, Some(setup));
    }

    /// The owner's startup rule: one marked slot opens directly, else one account opens
    /// directly, else the picker. The marker is unique.
    #[test]
    fn the_start_opens_the_marked_slot_else_the_only_account_else_the_picker() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let setup = slot(&host, 0);
        host.record_for_test(&setup, Some(&"11".repeat(32)), Some("Ada"), None);
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, Some(setup.clone()));

        let second = host.create_slot_for_test(0);
        host.record_for_test(&second, Some(&"22".repeat(32)), Some("Bea"), None);
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, None, "two accounts with no marker show the picker");

        host.set_auto_open(&second, true).unwrap();
        assert!(!host.entry_for_test(&setup).unwrap().auto_open);
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, Some(second.clone()));

        host.set_auto_open(&second, false).unwrap();
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, None, "clearing the marker brings the picker back");
    }

    /// From the picker the page binds no slot and `accounts_switch` opens exactly one.
    #[test]
    fn the_picker_switches_into_a_chosen_slot() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        host.record_for_test(&a, Some(&"11".repeat(32)), Some("Ada"), None);
        let b = host.create_slot_for_test(0);
        host.record_for_test(&b, Some(&"22".repeat(32)), Some("Bea"), None);
        host.use_sync_open();
        tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(host.bind_ui(), (String::new(), 0));
        let platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        let report = swap(&host, &b, &platform);
        assert!(report.drained);
        assert!(
            platform.app_services.load(Ordering::Acquire),
            "the picker's open starts the app-level services too"
        );
        assert_eq!(host.current_slot(), Some(b.clone()));
        let (slot, session) = host.bind_ui();
        assert_eq!(slot, b.as_str());
        assert_ne!(session, 0);
        assert!(host.active().is_ok());
    }

    /// Finding 11: a switch queued behind a page bind waits until the binding is stored, so the
    /// boot cannot bind session 0 to a slot that is already switching. The binding pauses inside
    /// itself until the switch is queued on the swap lock, then finishes; no sleep orders the two.
    /// If the binding ran without the swap lock, the switch would take the free lock instead of
    /// queueing and the wait below would fail.
    #[test]
    fn a_switch_cannot_slip_between_waiting_for_and_binding_the_page() {
        let (_root, host, a, b) = two_slots();
        let host = Arc::new(host);
        let (entered, is_entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        host.hold_next_bind_for_test(move || {
            entered.send(()).unwrap();
            released.recv().unwrap();
        });
        let binding_host = Arc::clone(&host);
        let binding = std::thread::spawn(move || {
            tauri::async_runtime::block_on(binding_host.bind_ui_after_swap())
        });
        is_entered.recv().expect("the binding started");
        let platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        let switching_host = Arc::clone(&host);
        let target = b.clone();
        let switching = tauri::async_runtime::spawn(async move {
            switching_host.swap_for_test(target, false, &platform).await
        });
        let started = std::time::Instant::now();
        while host.queued_swaps_for_test() == 0 {
            assert!(
                !switching.inner().is_finished() && started.elapsed() < Duration::from_secs(30),
                "the switch did not queue behind the binding's swap lock"
            );
            std::thread::yield_now();
        }
        release.send(()).unwrap();
        let (slot, session) = binding.join().unwrap().unwrap();
        assert_eq!(slot, a.as_str());
        assert_ne!(session, 0, "the bind saw the account it waited for");
        tauri::async_runtime::block_on(switching).unwrap().unwrap();
        assert_eq!(host.current_slot().unwrap(), b);
    }

    /// Adding an account on the picker reuses a waiting empty slot instead of orphaning it.
    #[test]
    fn the_pickers_add_account_opens_the_waiting_empty_slot() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        host.use_sync_open();
        let setup = slot(&host, 0);
        let a = host.create_slot_for_test(0);
        host.record_for_test(&a, Some(&"11".repeat(32)), Some("Ada"), None);
        let b = host.create_slot_for_test(0);
        host.record_for_test(&b, Some(&"22".repeat(32)), Some("Bea"), None);
        let opened = tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert_eq!(opened, None, "two accounts show the picker");
        let platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        tauri::async_runtime::block_on(host.add_account_locked(&platform)).unwrap();
        assert_eq!(host.current_slot(), Some(setup));
        assert_eq!(host.entries().unwrap().len(), 3);
    }

    /// A routed wake while the picker is up still marks that slot; a wake with no tag cannot
    /// name an account and stays the ordinary cold notice.
    #[test]
    fn a_routed_wake_while_the_picker_is_up_marks_the_slot_and_adds_to_its_badge() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        host.record_for_test(&a, Some(&"11".repeat(32)), Some("Ada"), None);
        let b = host.create_slot_for_test(0);
        host.record_for_test(&b, Some(&"22".repeat(32)), Some("Bea"), None);
        tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        let route = host.entry_for_test(&b).unwrap().push_route;
        assert_eq!(
            host.route_wake_for_test(Some(&wake_tag(&route, [0x11; 16]))),
            WakeRoute::Routed {
                label: String::new(),
                slot: b.clone(),
            }
        );
        assert!(host.entry_for_test(&b).unwrap().push_waiting);
        assert_eq!(host.entry_for_test(&b).unwrap().unread_count, 1);
        assert_eq!(host.route_wake_for_test(None), WakeRoute::ColdNotice);
        // A failed root or a swap is no picker: the cold notice stands in.
        host.fail(None, DesktopStartupFailure::StoreIo);
        assert_eq!(
            host.route_wake_for_test(Some(&wake_tag(&route, [0x11; 16]))),
            WakeRoute::ColdNotice
        );
    }

    /// The event the page hears names the slot and the local label only, and only a routed
    /// wake announces one.
    #[test]
    fn the_push_wake_event_names_the_slot_and_the_local_label() {
        let slot = SlotId::parse("0001020304050607").unwrap();
        let event = push_wake_event(&WakeRoute::Routed {
            label: "Work".to_owned(),
            slot,
        })
        .expect("a routed wake announces");
        let value = serde_json::to_value(event).unwrap();
        assert_eq!(value["slot"], "0001020304050607");
        assert_eq!(value["label"], "Work");
        assert_eq!(push_wake_event(&WakeRoute::Handled), None);
        assert_eq!(push_wake_event(&WakeRoute::ColdNotice), None);
        assert_eq!(push_wake_event(&WakeRoute::Dropped), None);
    }

    /// The open account's reported badge lands in the registry and the picker reads it
    /// without opening the store.
    #[test]
    fn a_reported_unread_badge_is_read_from_the_registry_after_a_reopen() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        host.record_unread(&a, 9).unwrap();
        assert_eq!(host.entry_for_test(&a).unwrap().unread_count, 9);
        drop(host);
        let reopened = AccountHost::open(root.path(), 0);
        assert_eq!(reopened.entry_for_test(&a).unwrap().unread_count, 9);
    }

    #[test]
    fn a_legacy_root_is_a_schema_reset_and_a_root_io_failure_is_retry_only() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("hub.redb"), b"old").unwrap();
        let host = AccountHost::open(root.path(), 0);
        assert_eq!(
            host.failure(),
            Some(DesktopStartupFailure::SchemaResetRequired)
        );
        assert!(host.root_failed());
        assert!(tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).is_err());
    }

    /// FC-17: a registry a newer app wrote asks for an update at startup and
    /// never offers Start fresh; the file and its slot directories stay.
    #[test]
    fn a_newer_registry_asks_for_an_update_without_offering_a_fresh_start() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(crate::account_slots::ACCOUNTS_DIRECTORY))
            .unwrap();
        let path = root.path().join(crate::account_slots::ACCOUNTS_FILE);
        let bytes =
            br#"{"version":2,"value":{"version":1,"active":"0001020304050607","accounts":[]}}"#;
        std::fs::write(&path, bytes).unwrap();

        let host = AccountHost::open(root.path(), 0);
        assert_eq!(
            host.failure(),
            Some(DesktopStartupFailure::NewerAppRequired)
        );
        assert!(!DesktopStartupFailure::NewerAppRequired.allows_fresh_start());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn a_registry_naming_a_missing_inactive_slot_drops_it_and_a_missing_active_slot_is_recreated() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        std::fs::remove_dir_all(host.slot_dir(&b).unwrap()).unwrap();
        let reopened = AccountHost::open(root.path(), 0);
        assert!(reopened.entry_for_test(&b).is_none());
        let a_dir = reopened.slot_dir(&a).unwrap();
        std::fs::remove_dir_all(&a_dir).unwrap();
        let reopened = AccountHost::open(root.path(), 0);
        assert!(reopened.slot_dir(&a).unwrap().is_dir());
    }

    #[test]
    fn an_unlisted_directory_with_a_wipe_marker_is_wiped_before_the_open() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let left = host.create_slot_for_test(0);
        {
            let mut slots = host.slots.lock_unpoisoned();
            let slots = slots.as_mut().unwrap();
            slots.remove_inactive(&left).unwrap();
        }
        let directory = host.slot_dir(&left).unwrap();
        std::fs::write(directory.join("deadhand.wipe"), b"HUBWIPE1").unwrap();
        tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert!(!directory.exists());
        assert_eq!(host.entries().unwrap().len(), 1);
        assert_eq!(host.entries().unwrap()[0].slot, a.as_str());
    }

    #[test]
    fn adding_an_account_creates_a_slot_and_swaps_into_it() {
        let (_root, host, _a, _b) = two_slots();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        tauri::async_runtime::block_on(host.add_account_locked(&platform)).unwrap();
        let current = host.current_slot().unwrap();
        assert_eq!(host.entries().unwrap().len(), 3);
        assert!(host.entry_for_test(&current).is_some());
        assert!(host.current().is_some());
    }

    /// P10: a whole-device wipe takes every other slot and leaves a new
    /// registry; the next start finishes the active slot's marker and creates
    /// one fresh slot.
    #[test]
    fn a_whole_device_wipe_takes_every_slot_and_leaves_a_new_registry() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        let c = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        let a_dir = host.slot_dir(&a).unwrap();
        let b_dir = host.slot_dir(&b).unwrap();
        let c_dir = host.slot_dir(&c).unwrap();
        std::fs::write(a_dir.join("deadhand.wipe"), b"HUBWIPE1").unwrap();
        std::fs::write(b_dir.join("kept-b"), b"b").unwrap();
        std::fs::write(c_dir.join("kept-c"), b"c").unwrap();
        std::fs::write(
            root.path()
                .join(crate::web_storage_purge::WEB_STORAGE_PURGE_FILE),
            b"[]",
        )
        .unwrap();
        tauri::async_runtime::block_on(host.wipe_whole_device_slots(&a)).unwrap();
        assert!(!b_dir.exists());
        assert!(!c_dir.exists());
        assert!(!root.path().join("accounts.json").exists());
        assert!(
            !root
                .path()
                .join(crate::web_storage_purge::WEB_STORAGE_PURGE_FILE)
                .exists(),
            "the whole profile cleared every pending slot purge"
        );
        drop(host);

        let fresh = AccountHost::open(root.path(), 0);
        fresh.use_sync_open();
        let opened = tauri::async_runtime::block_on(fresh.prepare_startup_for_test(0)).unwrap();
        let only = SlotId::parse(&fresh.entries().unwrap()[0].slot).unwrap();
        assert_eq!(opened, Some(only), "a fresh wiped slot resumes onboarding");
        assert!(!a_dir.exists());
        assert!(!b_dir.exists());
        assert!(!c_dir.exists());
        assert_eq!(fresh.entries().unwrap().len(), 1);
        let fresh_slot = SlotId::parse(&fresh.entries().unwrap()[0].slot).unwrap();
        assert!(fresh.slot_dir(&fresh_slot).unwrap().is_dir());
        assert!(root.path().join("accounts.json").is_file());
    }

    /// Finding 4: the startup record follows the slot that opened and forgets the old failure,
    /// so Start fresh and a revoked reset act on the new account, never the previous one.
    #[test]
    fn a_swap_points_the_startup_record_at_the_new_slot() {
        let (_root, host, _a, b) = two_slots();
        let startup = Arc::new(DesktopStartup::new(None, None));
        startup.set_failure(Some(DesktopStartupFailure::StoreIo));
        let mut platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        platform.startup = Some(Arc::clone(&startup));
        swap(&host, &b, &platform);
        assert_eq!(startup.data_dir(), host.slot_dir(&b));
        assert_eq!(startup.failure(), None);
    }

    /// Finding 2: a slot listing that cannot be read must not abort the whole-device wipe.
    #[test]
    fn a_whole_device_wipe_goes_on_when_the_slot_list_cannot_be_read() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        std::fs::remove_dir_all(root.path().join(crate::account_slots::ACCOUNTS_DIRECTORY))
            .unwrap();
        assert!(host.slot_dir(&b).is_some());
        tauri::async_runtime::block_on(host.wipe_whole_device_slots(&a)).unwrap();
        assert!(
            !root
                .path()
                .join(crate::account_slots::ACCOUNTS_FILE)
                .exists()
        );
    }

    /// Finding 3: a root-scope Start fresh leaves a full old account beside the root; the
    /// whole-device wipe destroys it with the slots.
    #[test]
    fn a_whole_device_wipe_takes_the_roots_moved_aside_folder() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("store");
        let host = AccountHost::open(&root, 0);
        let a = slot(&host, 0);
        host.set_active_for_test(&a, 0);
        let a_dir = host.slot_dir(&a).unwrap();
        // The active slot's own marker is what makes the finished wipe clear the root marker.
        std::fs::write(a_dir.join("deadhand.wipe"), b"HUBWIPE1").unwrap();
        let moved = outer.path().join("store.moved-20261006-141320");
        std::fs::create_dir(&moved).unwrap();
        std::fs::write(moved.join("kept"), b"old account").unwrap();
        tauri::async_runtime::block_on(host.wipe_whole_device_slots(&a)).unwrap();
        assert!(!moved.exists());
    }

    /// Finding 6: a `push-routes.json` that cannot be written must not fail a committed swap;
    /// the registry is the authority and the route snapshot is best effort.
    #[test]
    fn a_refused_push_route_write_does_not_fail_the_swap() {
        let (root, host, _a, b) = two_slots();
        let routes = root.path().join(crate::account_slots::PUSH_ROUTES_FILE);
        std::fs::remove_file(&routes).unwrap();
        std::fs::create_dir(&routes).unwrap();
        let platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        let report = swap(&host, &b, &platform);
        assert!(report.drained);
        assert_eq!(host.current_slot().unwrap(), b);
        assert!(
            host.active().is_err(),
            "the page has not bound the new account yet"
        );
        let (slot, _) = host.bind_ui();
        assert_eq!(slot, b.as_str());
    }

    /// Finding 6: a swap whose registry write fails reopens A and reloads its page, so the
    /// page binds a session instead of answering `account_switching` forever.
    #[test]
    fn a_swap_that_cannot_write_the_registry_reloads_the_reopened_account() {
        let (root, host, a, b) = two_slots();
        let registry = root.path().join(crate::account_slots::ACCOUNTS_FILE);
        std::fs::remove_file(&registry).unwrap();
        std::fs::create_dir(&registry).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let error =
            tauri::async_runtime::block_on(host.swap_for_test(b, false, &platform)).unwrap_err();
        assert_eq!(error.code(), "accounts_registry_write_failed");
        assert_eq!(host.current_slot().unwrap(), a);
        assert!(
            log.lock()
                .unwrap()
                .iter()
                .any(|line| line == &format!("reload:{}", a.as_str())),
            "the reopened account's page reloads: {log:?}"
        );
        let (slot, session) = host.bind_ui();
        assert_eq!(slot, a.as_str());
        assert_ne!(session, 0, "the reloaded page binds a working session");
        assert!(host.active().is_ok());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// The light runtime of the target slot is still alive when the registry write fails. The
    /// old account must reopen and bind beside it, not stay failed on its store's lock.
    #[test]
    fn a_failed_registry_write_reopens_the_old_account_beside_a_light_runtime() {
        let (root, host, a, b) = two_slots();
        let registry = root.path().join(crate::account_slots::ACCOUNTS_FILE);
        std::fs::remove_file(&registry).unwrap();
        std::fs::create_dir(&registry).unwrap();
        tauri::async_runtime::block_on(async {
            host.inactive
                .lock()
                .await
                .running
                .insert(b.clone(), InactiveHandle::fake(WhileInactive::Light));
        });
        let platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        let error = tauri::async_runtime::block_on(host.swap_for_test(b.clone(), false, &platform))
            .unwrap_err();
        assert_eq!(error.code(), "accounts_registry_write_failed");
        assert_eq!(host.current_slot().unwrap(), a);
        let (slot, session) = host.bind_ui();
        assert_eq!(slot, a.as_str());
        assert_ne!(session, 0, "the reloaded page binds a working session");
        assert!(
            tauri::async_runtime::block_on(host.inactive_running_for_test(&b)),
            "the target's light runtime still exists after the refused swap"
        );
        assert!(host.active().is_ok());
    }

    /// Finding 1: a kill after the active slot's wipe marker and before the slow shutdown
    /// leaves the root marker, and the next start wipes every slot.
    #[test]
    fn a_kill_after_the_active_marker_wipes_every_slot_at_the_next_start() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        let c = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        let a_dir = host.slot_dir(&a).unwrap();
        let b_dir = host.slot_dir(&b).unwrap();
        let c_dir = host.slot_dir(&c).unwrap();
        // The active marker `begin_deadhand_wipe` writes; then the process dies.
        std::fs::write(a_dir.join("deadhand.wipe"), b"HUBWIPE1").unwrap();
        host.mark_whole_device_wipe().unwrap();
        drop(host);

        let fresh = AccountHost::open(root.path(), 0);
        fresh.use_sync_open();
        let opened = tauri::async_runtime::block_on(fresh.prepare_startup_for_test(0)).unwrap();
        let only = SlotId::parse(&fresh.entries().unwrap()[0].slot).unwrap();
        assert_eq!(opened, Some(only), "the fresh slot resumes onboarding");
        assert!(!a_dir.exists());
        assert!(!b_dir.exists());
        assert!(!c_dir.exists());
        assert!(!root.path().join(WHOLE_DEVICE_WIPE_FILE).exists());
        assert_eq!(fresh.entries().unwrap().len(), 1);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Finding 1: a kill after the root marker and before the active slot's marker leaves
    /// the shared WebView profile behind. The next start stages it before any window, and
    /// the finished wipe takes it.
    #[test]
    fn a_kill_after_the_root_marker_stages_the_webview_profile_at_the_next_start() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("store");
        let profile = outer.path().join("profile-live");
        std::fs::create_dir_all(profile.join("IndexedDB")).unwrap();
        std::fs::write(profile.join("IndexedDB").join("inbox"), b"secret").unwrap();
        let host = AccountHost::open(&root, 0);
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        // The root marker `wipe_and_restart` writes first; then the process dies.
        host.mark_whole_device_wipe().unwrap();
        drop(host);

        // The next start, before any window exists, stages the shared profile for the wipe.
        crate::startup_recovery::prepare_webview_before_windows(&root, Some(&profile));
        assert!(!profile.exists(), "the live profile was staged");

        let fresh = AccountHost::open(&root, 0);
        fresh.use_sync_open();
        tauri::async_runtime::block_on(fresh.prepare_startup_for_test(0)).unwrap();
        assert!(!has_webview_storage(&root));
        assert!(!root.join(WHOLE_DEVICE_WIPE_FILE).exists());
        assert!(
            !root
                .join(crate::web_storage_purge::WEB_STORAGE_PURGE_FILE)
                .exists(),
            "the whole-device start wipe records no slot purge"
        );
        assert!(!fresh.slot_dir(&a).unwrap().exists());
        assert!(!fresh.slot_dir(&b).unwrap().exists());
        assert_eq!(fresh.entries().unwrap().len(), 1);
    }

    /// Finding 2: a survivor with no wipe marker keeps the root marker and the registry;
    /// no start adopts anything, and the next start after it closes finishes the wipe.
    #[test]
    fn a_whole_device_wipe_keeps_its_marker_and_adopts_nothing_until_the_last_slot_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        std::fs::write(
            host.slot_dir(&a).unwrap().join("deadhand.wipe"),
            b"HUBWIPE1",
        )
        .unwrap();
        host.mark_whole_device_wipe().unwrap();
        // B's store is still open: its closed wipe refuses and leaves no wipe marker.
        let held = DesktopState::open(Some(host.slot_dir(&b).unwrap().as_path())).unwrap();

        let error = tauri::async_runtime::block_on(host.wipe_whole_device_slots(&a)).unwrap_err();
        assert_eq!(error.code(), "deadhand_wipe_unfinished");
        assert!(root.path().join(WHOLE_DEVICE_WIPE_FILE).exists());
        assert!(
            root.path()
                .join(crate::account_slots::ACCOUNTS_FILE)
                .exists()
        );
        assert!(host.slot_dir(&b).unwrap().exists());

        let fresh = AccountHost::open(root.path(), 0);
        assert!(fresh.entries().is_none(), "a survivor was adopted");
        let failure =
            tauri::async_runtime::block_on(fresh.prepare_startup_for_test(0)).unwrap_err();
        assert_eq!(failure, DesktopStartupFailure::WipeUnfinished);
        assert!(root.path().join(WHOLE_DEVICE_WIPE_FILE).exists());

        drop(held);
        let opened = tauri::async_runtime::block_on(fresh.prepare_startup_for_test(0)).unwrap();
        let only = SlotId::parse(&fresh.entries().unwrap()[0].slot).unwrap();
        assert_eq!(opened, Some(only), "the fresh slot resumes onboarding");
        assert!(!root.path().join(WHOLE_DEVICE_WIPE_FILE).exists());
        assert!(!fresh.slot_dir(&b).unwrap().exists());
        assert_eq!(fresh.entries().unwrap().len(), 1);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// A whole-device marker on a root with no slot yet stages the profile into the root
    /// itself; the finished wipe deletes that staged folder before it opens a fresh slot.
    #[test]
    fn a_root_marker_with_no_slot_takes_a_profile_staged_in_the_root() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("store");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(WHOLE_DEVICE_WIPE_FILE), b"HUBWIPE1").unwrap();
        let profile = outer.path().join("profile-live");
        std::fs::create_dir_all(profile.join("IndexedDB")).unwrap();
        std::fs::write(profile.join("IndexedDB").join("inbox"), b"secret").unwrap();

        crate::startup_recovery::prepare_webview_before_windows(&root, Some(&profile));
        assert!(!profile.exists());
        assert!(
            has_webview_storage(&root),
            "the profile was staged in the root"
        );

        let fresh = AccountHost::open(&root, 0);
        fresh.use_sync_open();
        tauri::async_runtime::block_on(fresh.prepare_startup_for_test(0)).unwrap();
        assert!(!has_webview_storage(&root));
        assert!(!root.join(WHOLE_DEVICE_WIPE_FILE).exists());
        assert_eq!(fresh.entries().unwrap().len(), 1);
    }

    /// The inactivity timer takes only its own slot; the other accounts open.
    #[test]
    fn an_inactivity_wipe_takes_only_the_due_slot_and_the_others_open() {
        let (_root, host, a, b) = two_slots();
        let c = host.create_slot_for_test(0);
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        swap(&host, &b, &platform);
        tauri::async_runtime::block_on(host.remove_inactive_slot(&a)).unwrap();
        assert!(!host.slot_dir(&a).unwrap().exists());
        assert!(host.slot_dir(&b).unwrap().exists());
        assert!(host.slot_dir(&c).unwrap().exists());
        assert_eq!(host.current_slot().unwrap(), b);
        assert!(host.entry_for_test(&a).is_none());
    }

    /// P9: an active setup slot swaps to the newest other slot, then wipes.
    #[test]
    fn removing_an_active_setup_slot_swaps_to_another_slot_and_wipes_it() {
        let (_root, host, a, b) = two_slots();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        let was_active = tauri::async_runtime::block_on(host.remove_account_for_test(
            a.clone(),
            false,
            &platform,
        ))
        .unwrap();
        assert!(was_active);
        assert_eq!(host.current_slot().unwrap(), b);
        assert!(!host.slot_dir(&a).unwrap().exists());
        assert!(host.entry_for_test(&a).is_none());
        assert_eq!(host.entries().unwrap().len(), 1);
    }

    /// P9: removing the only slot creates a new empty one first.
    #[test]
    fn removing_the_only_active_setup_slot_creates_and_opens_a_new_one() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        host.use_sync_open();
        let a = slot(&host, 0);
        host.install(
            a.clone(),
            DesktopState::open(Some(host.slot_dir(&a).unwrap().as_path())).unwrap(),
        );
        host.bind_ui();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        assert!(
            tauri::async_runtime::block_on(host.remove_account_for_test(
                a.clone(),
                false,
                &platform
            ))
            .unwrap()
        );
        assert!(host.entry_for_test(&a).is_none());
        assert!(!host.slot_dir(&a).unwrap().exists());
        let current = host.current_slot().unwrap();
        assert_ne!(current, a);
        assert_eq!(host.entries().unwrap().len(), 1);
    }

    /// P9: an inactive ready account is refused.
    #[test]
    fn removing_an_inactive_ready_slot_is_refused() {
        let (_root, host, _a, b) = two_slots();
        host.record_for_test(&b, Some(&"22".repeat(32)), Some("Bea"), None);
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        let error = tauri::async_runtime::block_on(host.remove_account_for_test(
            b.clone(),
            false,
            &platform,
        ))
        .unwrap_err();
        assert_eq!(error.code(), "account_remove_inactive");
        assert!(host.slot_dir(&b).unwrap().exists());
        assert!(host.entry_for_test(&b).is_some());
    }

    /// A slot wipe records the slot in the root page-storage purge list before its directory goes.
    #[test]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn fxc2_removing_a_slot_removes_only_that_accounts_bot_grants() {
        use hub_bot_host::mcp::access::{Access, OwnerPolicy};
        let (root, host, _a, b) = two_slots();
        let owner = "22".repeat(32);
        let other = "33".repeat(32);
        host.record_for_test(&b, Some(&owner), Some("TEST"), None);
        let policy = OwnerPolicy {
            my_yapps: true,
            ..Default::default()
        };
        let mut accounts = Vec::new();
        for bot in ["one", "two"] {
            let dir = root
                .path()
                .join("bots")
                .join(bot)
                .join(hub_bot_host::bot::ACCOUNT_DIR);
            std::fs::create_dir_all(&dir).unwrap();
            let access = Access::open(&dir);
            let key = access.enable(1).unwrap();
            for who in [&owner, &other] {
                access.set_owner_policy(who, 1, policy.clone()).unwrap();
            }
            accounts.push((dir, key, access));
        }
        tauri::async_runtime::block_on(host.remove_inactive_slot(&b)).unwrap();
        for (dir, key, cached) in accounts {
            let reopened = Access::open(&dir);
            let credential = reopened.authenticate(&key, 2).unwrap();
            assert_eq!(reopened.owner_policy(&owner, &credential), None);
            assert_eq!(cached.owner_policy(&owner, &credential), None);
            assert_eq!(
                reopened.owner_policy(&other, &credential),
                Some(policy.clone())
            );
        }
    }

    #[test]
    fn a_slot_wipe_marks_its_page_storage_for_purge() {
        let (root, host, _a, b) = two_slots();
        tauri::async_runtime::block_on(host.remove_inactive_slot(&b)).unwrap();
        let list =
            std::fs::read_to_string(root.path().join("web-storage-purge.json")).unwrap_or_default();
        assert!(list.contains(b.as_str()), "no purge recorded in {list:?}");
    }

    /// A start sweep that finishes a slot's deadhand wipe records that slot too.
    #[test]
    fn a_start_sweep_that_wipes_a_slot_marks_its_page_storage_for_purge() {
        let (root, host, _a, b) = two_slots();
        std::fs::write(
            host.slot_dir(&b).unwrap().join("deadhand.wipe"),
            b"HUBWIPE1",
        )
        .unwrap();
        tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        let list =
            std::fs::read_to_string(root.path().join("web-storage-purge.json")).unwrap_or_default();
        assert!(list.contains(b.as_str()), "no purge recorded in {list:?}");
    }

    /// A whole-device wipe sends the whole WebView profile, so it records no slot purge.
    #[test]
    fn a_whole_device_wipe_does_not_mark_page_storage_for_purge() {
        let (root, host, a, _b) = two_slots();
        host.mark_whole_device_wipe().unwrap();
        let _ = tauri::async_runtime::block_on(host.wipe_whole_device_slots(&a));
        assert!(
            !root.path().join("web-storage-purge.json").exists(),
            "a whole-device wipe left a slot purge list"
        );
    }

    /// A slot whose page storage is still pending cannot bind the page until it is acknowledged.
    #[test]
    fn a_pending_page_storage_purge_refuses_the_bind_until_acknowledged() {
        let (root, host, a, _b) = two_slots();
        std::fs::write(
            root.path().join("web-storage-purge.json"),
            format!(r#"{{"version":1,"value":[["{}",0]]}}"#, a.as_str()),
        )
        .unwrap();
        let error = tauri::async_runtime::block_on(host.bind_ui_after_swap()).unwrap_err();
        assert_eq!(error, "account_storage_purge_pending");
        std::fs::remove_file(root.path().join("web-storage-purge.json")).unwrap();
        let (slot, session) = tauri::async_runtime::block_on(host.bind_ui_after_swap()).unwrap();
        assert_eq!(slot, a.as_str());
        assert_ne!(session, 0);
    }

    /// P9: an inactive setup slot is dropped and wiped at once.
    #[test]
    fn removing_an_inactive_setup_slot_drops_it_and_wipes_it() {
        let (_root, host, _a, b) = two_slots();
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        assert!(
            !tauri::async_runtime::block_on(host.remove_account_for_test(
                b.clone(),
                false,
                &platform
            ))
            .unwrap()
        );
        assert!(!host.slot_dir(&b).unwrap().exists());
        assert!(host.entry_for_test(&b).is_none());
    }

    /// P9: a kill between the registry write and the wipe finishes at the next start.
    #[test]
    fn a_removal_cut_short_after_the_registry_write_is_finished_at_the_next_start() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        std::fs::write(host.slot_dir(&b).unwrap().join("kept"), b"b").unwrap();
        // A removal writes the wipe marker before the registry entry goes (finding 19).
        std::fs::write(
            host.slot_dir(&b).unwrap().join("deadhand.wipe"),
            b"HUBWIPE1",
        )
        .unwrap();
        {
            let mut slots = host.slots.lock_unpoisoned();
            slots.as_mut().unwrap().remove_inactive(&b).unwrap();
        }
        drop(host);
        let fresh = AccountHost::open(root.path(), 0);
        let opened = tauri::async_runtime::block_on(fresh.prepare_startup_for_test(0)).unwrap();
        assert_eq!(
            opened,
            Some(a.clone()),
            "the one never-onboarded slot resumes"
        );
        assert_eq!(fresh.entries().unwrap()[0].slot, a.as_str());
        assert!(!fresh.slot_dir(&b).unwrap().exists());
        assert!(fresh.entry_for_test(&b).is_none());
    }

    /// Finding 19: an unlisted directory without a wipe marker is not destroyed at start.
    #[test]
    fn an_unlisted_directory_without_a_marker_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        let b_dir = host.slot_dir(&b).unwrap();
        std::fs::write(b_dir.join("kept"), b"b").unwrap();
        {
            let mut slots = host.slots.lock_unpoisoned();
            slots.as_mut().unwrap().remove_inactive(&b).unwrap();
        }
        tauri::async_runtime::block_on(host.prepare_startup_for_test(0)).unwrap();
        assert!(b_dir.join("kept").is_file());
    }

    /// P9: a store that is still open makes the closed wipe refuse and destroy nothing.
    #[test]
    fn a_store_still_open_is_refused_by_the_closed_wipe() {
        let (_root, host, _a, b) = two_slots();
        let directory = host.slot_dir(&b).unwrap();
        std::fs::write(directory.join("keep"), b"keep").unwrap();
        let held = DesktopState::open(Some(directory.as_path())).unwrap();
        let error = tauri::async_runtime::block_on(hub_app::wipe_closed_data_dir(&directory))
            .expect_err("a store holding the slot refuses the wipe");
        let _ = error;
        assert!(directory.join("keep").is_file());
        drop(held);
        tauri::async_runtime::block_on(hub_app::wipe_closed_data_dir(&directory)).unwrap();
        assert!(!directory.exists());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Multi-account Seeder: a removal never wipes a slot an inactive runtime holds. The runtime
    /// stops before the wipe, and no reconcile starts one while the removal runs.
    #[test]
    fn a_removal_stops_the_slots_inactive_runtime_before_the_wipe() {
        let (_root, host, _a, b) = two_slots();
        host.use_fake_light_for_test();
        tauri::async_runtime::block_on(async {
            host.inactive
                .lock()
                .await
                .running
                .insert(b.clone(), InactiveHandle::fake(WhileInactive::Seeder));
        });
        host.inactive_removing.lock_unpoisoned().insert(b.clone());
        ready_entry(&host, &b);
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(
            !tauri::async_runtime::block_on(host.inactive_running_for_test(&b)),
            "a slot under removal is no candidate: the reconcile stops it and starts nothing"
        );
        host.inactive_removing.lock_unpoisoned().clear();
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(tauri::async_runtime::block_on(
            host.inactive_running_for_test(&b)
        ));
        tauri::async_runtime::block_on(host.remove_inactive_slot(&b)).unwrap();
        assert!(
            !tauri::async_runtime::block_on(host.inactive_running_for_test(&b)),
            "the removal stopped the runtime before it wiped the slot"
        );
        assert!(host.entry_for_test(&b).is_none());
        assert!(host.inactive_removing.lock_unpoisoned().is_empty());
    }

    /// The wipe refused before its marker lands answers its own code, not a registry failure.
    #[test]
    fn a_slot_wipe_that_cannot_start_answers_account_remove_wipe_failed() {
        let (_root, host, _a, b) = two_slots();
        let directory = host.slot_dir(&b).unwrap();
        let held = DesktopState::open(Some(directory.as_path())).unwrap();
        let error = tauri::async_runtime::block_on(host.remove_inactive_slot(&b)).unwrap_err();
        assert_eq!(error.code(), "account_remove_wipe_failed");
        assert!(host.entry_for_test(&b).is_some());
        drop(held);
    }

    /// A refused removal answers before the swap, but the local unregister already turned
    /// push off: restore it so the registry's on still matches the device.
    #[test]
    fn a_refused_remove_restores_the_push_the_local_unregister_turned_off() {
        let (root, host, a, _b) = two_slots();
        tauri::async_runtime::block_on(async {
            host.current()
                .unwrap()
                .create_account_with_password(None)
                .await
                .expect("the test account is created");
        });
        host.set_push_enabled(&a, true).unwrap();
        host.time_out_push_unregister_for_test();
        // The active slot is a ready account, so the removal takes the push refusal path.
        host.record_for_test(&a, Some(&"11".repeat(32)), Some("Ada"), None);
        let platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        let error = tauri::async_runtime::block_on(host.remove_account_for_test(
            a.clone(),
            false,
            &platform,
        ))
        .unwrap_err();
        assert_eq!(error.code(), "account_remove_unregister_failed");
        assert!(host.entry_for_test(&a).unwrap().push_enabled);
        let routes =
            std::fs::read_to_string(root.path().join(crate::account_slots::PUSH_ROUTES_FILE))
                .unwrap();
        assert!(routes.contains("\"notify\":true"));
        let explicit = host
            .current()
            .unwrap()
            .push_registration()
            .unwrap()
            .snapshot()
            .explicit;
        assert_eq!(explicit, Some(true), "the local push choice stayed off");
        assert!(host.slot_dir(&a).unwrap().exists());
    }

    /// P9: removing an active ready account turns its push off first, then swaps
    /// away and wipes its directory.
    #[test]
    fn removing_an_active_ready_account_turns_push_off_and_wipes_it() {
        let (_root, host, a, b) = two_slots();
        tauri::async_runtime::block_on(async {
            let state = host.current().unwrap();
            state
                .create_account_with_password(None)
                .await
                .expect("the test account is created");
        });
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        assert!(
            tauri::async_runtime::block_on(host.remove_account_for_test(
                a.clone(),
                false,
                &platform
            ))
            .unwrap()
        );
        assert_eq!(host.current_slot().unwrap(), b);
        assert!(!host.slot_dir(&a).unwrap().exists());
    }

    #[test]
    fn a_duplicate_account_sets_the_code_and_offers_no_fresh_start() {
        let (_root, host, a, b) = two_slots();
        let account_id = "11".repeat(32);
        host.record_for_test(&a, Some(&account_id), Some("Ada"), None);
        host.record_for_test(&b, Some(&account_id), Some("Ada"), None);
        assert!(host.duplicate_account(&b, &account_id));
        host.record_failure(&b, DesktopStartupFailure::AccountDuplicateOnDevice);
        assert_eq!(
            host.entry_for_test(&b).unwrap().last_failure.as_deref(),
            Some("account_duplicate_on_device")
        );
        assert!(!DesktopStartupFailure::AccountDuplicateOnDevice.allows_fresh_start());
    }

    /// H2.2: the startup error screen's "Use another account" switches away
    /// from a slot that could not open.
    #[test]
    fn a_failed_slot_can_switch_to_another_account() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        host.use_sync_open();
        let a = slot(&host, 0);
        let b = host.create_slot_for_test(0);
        host.set_active_for_test(&a, 0);
        host.fail(Some(a.clone()), DesktopStartupFailure::StoreCorrupt);
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(log);
        let report = swap(&host, &b, &platform);
        assert!(report.drained);
        assert_eq!(host.current_slot().unwrap(), b);
        assert!(host.entry_for_test(&b).is_some());
    }

    #[test]
    fn a_failed_slot_binds_with_session_zero_and_answers_its_code() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let a = slot(&host, 0);
        host.fail(Some(a.clone()), DesktopStartupFailure::StoreCorrupt);
        let (slot, session) = host.bind_ui();
        assert_eq!(slot, a.as_str());
        assert_eq!(session, 0);
        assert!(matches!(host.active(), Err("store_corrupt")));
    }

    /// The scan is text, so it also covers the mobile files this PC cannot compile.
    #[test]
    fn no_command_or_lookup_bypasses_the_host() {
        // `account_host.rs` owns the old type's name in the docs and the extractor.
        const ALLOWED: [&str; 1] = ["account_host.rs"];
        let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bypasses = Vec::new();
        for path in rust_sources(&source_root) {
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| ALLOWED.contains(&name))
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let name = path.strip_prefix(&source_root).unwrap_or(&path);
            for (index, line) in text.lines().enumerate() {
                let manages_state = matches!(
                    name.file_name().and_then(|file| file.to_str()),
                    Some("lib.rs" | "startup_recovery.rs")
                ) && manages_a_state_value(line);
                if state_parameter(line) || state_lookup(line) || manages_state {
                    bypasses.push(format!("{}:{}: {}", name.display(), index + 1, line.trim()));
                }
            }
        }
        assert!(
            bypasses.is_empty(),
            "commands or lookups bypass the account host:\n{}",
            bypasses.join("\n")
        );
    }

    fn rust_sources(directory: &Path) -> Vec<std::path::PathBuf> {
        let mut sources = Vec::new();
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources.extend(rust_sources(&path));
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                sources.push(path);
            }
        }
        sources.sort();
        sources
    }

    /// Every account event goes through `account_events`; only the app-level events emit directly.
    #[test]
    fn account_events_are_gated() {
        const ALLOWED: [(&str, &str); 5] = [
            ("startup_recovery.rs", "startup-phase is app-level"),
            ("update_commands.rs", "the updater's progress is app-level"),
            ("runtime_e2e.rs", "the runtime-e2e test hook is app-level"),
            (
                "navigation_guard.rs",
                "a refused navigation is offered to the main window, not an account",
            ),
            (
                "account_host.rs",
                "accounts-phase is app-level to the switcher",
            ),
        ];
        let needles = [[".", "emit("].concat(), [".", "emit_to("].concat()];
        let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bypasses = Vec::new();
        for path in rust_sources(&source_root) {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if name == "account_events.rs" || ALLOWED.iter().any(|(file, _)| *file == name) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let relative = path.strip_prefix(&source_root).unwrap_or(&path);
            for (index, line) in text.lines().enumerate() {
                if needles.iter().any(|needle| line.contains(needle.as_str())) {
                    bypasses.push(format!(
                        "{}:{}: {}",
                        relative.display(),
                        index + 1,
                        line.trim()
                    ));
                }
            }
        }
        assert!(
            bypasses.is_empty(),
            "an account event bypasses account_events:\n{}",
            bypasses.join("\n")
        );
    }

    /// Every account task starts through `AccountRuntime::spawn`; only app-level tasks are direct.
    #[test]
    fn account_tasks_start_through_the_runtime() {
        const ALLOWED: [(&str, &str); 14] = [
            ("account_host.rs", "the runtime itself"),
            (
                "local_bot_commands.rs",
                "marked bots belong to LocalBots for the app lifetime, across account switches",
            ),
            (
                "light_runtime.rs",
                "an inactive slot's light runtime owns its two watcher tasks",
            ),
            ("window_lifecycle.rs", "the opener task is app-level"),
            ("android_audio.rs", "a mobile audio bridge"),
            ("android_network.rs", "a mobile network bridge"),
            ("crash_capture.rs", "the panic-logging spawn wrapper"),
            ("lib.rs", "block_on_worker runs the exit work on a worker"),
            (
                "state/salvage.rs",
                "the headless swarm import the harness owns",
            ),
            ("swarm_hooks.rs", "the swarm test harness"),
            (
                "system_notification.rs",
                "a Linux toast is shown off the caller and holds no account state",
            ),
            ("runtime_e2e.rs", "the runtime-e2e test hook"),
            (
                "account_slots_commands.rs",
                "the command waits on the swap mutex",
            ),
            (
                "deadhand_commands.rs",
                "the inactivity swap must outlive the timer task it aborts",
            ),
        ];
        let needle = ["async_runtime::", "spawn("].concat();
        let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bypasses = Vec::new();
        for path in rust_sources(&source_root) {
            let relative = path.strip_prefix(&source_root).unwrap_or(&path);
            let relative = relative.to_string_lossy().replace('\\', "/");
            if ALLOWED.iter().any(|(file, _)| relative.ends_with(file)) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (index, line) in text.lines().enumerate() {
                if line.contains(needle.as_str()) {
                    bypasses.push(format!("{relative}:{}: {}", index + 1, line.trim()));
                }
            }
        }
        assert!(
            bypasses.is_empty(),
            "an account task starts outside AccountRuntime::spawn:\n{}",
            bypasses.join("\n")
        );
    }

    /// H1 removed the panicking bridge: an app-level lookup answers `None` instead.
    #[test]
    fn no_lookup_panics_without_an_account() {
        let needles = [
            ["account_host::", "required("].concat(),
            ["fn ", "required<"].concat(),
        ];
        let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for path in rust_sources(&source_root) {
            let text = std::fs::read_to_string(&path).unwrap();
            let name = path.strip_prefix(&source_root).unwrap_or(&path);
            for (index, line) in text.lines().enumerate() {
                if needles.iter().any(|needle| line.contains(needle.as_str())) {
                    found.push(format!("{}:{}: {}", name.display(), index + 1, line.trim()));
                }
            }
        }
        assert!(
            found.is_empty(),
            "a panic-on-no-account lookup remains:\n{}",
            found.join("\n")
        );
    }

    fn state_parameter(line: &str) -> bool {
        let mut rest = line;
        while let Some(start) = rest.find("State<") {
            let after = &rest[start + "State<".len()..];
            if after.starts_with('\'')
                && let Some(end) = after.find('>')
                && let Some((_, kind)) = after[..end].split_once(',')
                && kind.trim().ends_with("DesktopState")
            {
                return true;
            }
            rest = &rest[start + 1..];
        }
        false
    }

    fn state_lookup(line: &str) -> bool {
        let mut rest = line;
        while let Some(start) = rest.find("state::<") {
            let after = &rest[start + "state::<".len()..];
            if let Some(end) = after.find('>')
                && after[..end].trim().ends_with("DesktopState")
            {
                return true;
            }
            rest = &rest[start + 1..];
        }
        false
    }

    fn manages_a_state_value(line: &str) -> bool {
        let mut rest = line;
        while let Some(start) = rest.find(".manage(") {
            let after = rest[start + ".manage(".len()..].trim_start();
            if let Some(tail) = after.strip_prefix("state")
                && !tail
                    .starts_with(|character: char| character.is_alphanumeric() || character == '_')
            {
                return true;
            }
            rest = &rest[start + 1..];
        }
        false
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Marks a slot as a ready account without opening its store, for the lifecycle tests.
    fn ready_entry(host: &AccountHost, slot: &SlotId) {
        host.record_for_test(slot, Some(&"22".repeat(32)), None, None);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn a_light_runtime_starts_only_for_each_eligible_inactive_slot() {
        let (_root, host, active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(
            tauri::async_runtime::block_on(host.inactive_running_for_test(&other)),
            "the ready inactive slot runs one light runtime"
        );
        assert!(
            !tauri::async_runtime::block_on(host.inactive_running_for_test(&active)),
            "the open account runs the full runtime, never a light one"
        );
        assert_eq!(
            tauri::async_runtime::block_on(host.light_task_count_for_test()),
            2,
            "one watcher pair per light runtime"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn a_password_held_slot_and_a_switched_off_mode_stay_push_only() {
        let (_root, host, _active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        host.block_light_for_test(&other);
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(!tauri::async_runtime::block_on(
            host.inactive_running_for_test(&other)
        ));

        host.unblock_light_for_test(&other);
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(tauri::async_runtime::block_on(
            host.inactive_running_for_test(&other)
        ));
        host.set_while_inactive(&other, WhileInactive::Off).unwrap();
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(!tauri::async_runtime::block_on(
            host.inactive_running_for_test(&other)
        ));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Multi-account Seeder: a mode change stops the slot's runtime and starts it again in the
    /// new mode; a slot that stops being eligible stops at the next reconcile.
    #[test]
    fn a_mode_change_restarts_the_slot_in_its_new_mode() {
        let (_root, host, _active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert_eq!(
            tauri::async_runtime::block_on(host.inactive_mode_for_test(&other)),
            Some(WhileInactive::Light)
        );
        host.set_while_inactive(&other, WhileInactive::Seeder)
            .unwrap();
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert_eq!(
            tauri::async_runtime::block_on(host.inactive_mode_for_test(&other)),
            Some(WhileInactive::Seeder)
        );
        let entry = host
            .entries()
            .unwrap()
            .into_iter()
            .find(|entry| entry.slot == other.as_str())
            .unwrap();
        assert!(host.inactive_eligible(&entry, &other));
        host.block_light_for_test(&other);
        assert!(
            !host.inactive_eligible(&entry, &other),
            "a password-sealed slot is shown as push only"
        );
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert_eq!(
            tauri::async_runtime::block_on(host.inactive_mode_for_test(&other)),
            None,
            "a slot that stopped being eligible stops at the next reconcile, Seeder too"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Multi-account Seeder: a start runs outside the swap lock, so a swap into that slot issued
    /// meanwhile waits for the start to land, then stops it before the full open.
    #[test]
    fn a_swap_during_an_inactive_start_waits_for_it_and_stops_it() {
        let (_root, host, _active, other) = two_slots();
        let host = Arc::new(host);
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        host.set_while_inactive(&other, WhileInactive::Seeder)
            .unwrap();
        let (release, held) = tokio::sync::oneshot::channel::<()>();
        host.hold_next_inactive_start_for_test(async move {
            let _ = held.await;
        });
        tauri::async_runtime::block_on(async {
            let reconcile = {
                let host = Arc::clone(&host);
                tokio::spawn(async move { host.reconcile_inactive_runtimes(None).await })
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                while !host.inactive.lock().await.starting.contains(&other) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("the start is under way");
            let swap_lock = tokio::time::timeout(Duration::from_secs(1), host.swap.lock())
                .await
                .expect("a start never holds the swap lock");
            drop(swap_lock);
            let stop = {
                let host = Arc::clone(&host);
                let other = other.clone();
                tokio::spawn(async move { host.stop_inactive_runtime(&other).await })
            };
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(!stop.is_finished(), "the stop waits for the start to land");
            release.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(5), stop)
                .await
                .expect("the stop ends once the start landed")
                .unwrap();
            reconcile.await.unwrap();
        });
        assert!(!tauri::async_runtime::block_on(
            host.inactive_running_for_test(&other)
        ));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Holds the next fake inactive start open until `release` fires, starts a reconcile and
    /// waits until `slot`'s start is under way (its fake already holds the slot's store).
    async fn reconcile_with_held_start(
        host: &Arc<AccountHost>,
        slot: &SlotId,
    ) -> (
        tokio::task::JoinHandle<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (release, held) = tokio::sync::oneshot::channel::<()>();
        host.hold_next_inactive_start_for_test(async move {
            let _ = held.await;
        });
        let reconcile = {
            let host = Arc::clone(host);
            tokio::spawn(async move { host.reconcile_inactive_runtimes(None).await })
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            while !host.inactive.lock().await.starting.contains(slot) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the start is under way");
        (reconcile, release)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Lets a held start land a moment after the caller begins to wait for it.
    fn release_soon(release: tokio::sync::oneshot::Sender<()>) {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = release.send(());
        });
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Review HIGH-1: a swap into a slot whose inactive start is in flight makes the slot
    /// unwanted (the registry names it first), so the landed start is stopped; the full open
    /// must wait until that stop let the store go. Both legs, A to B and back to A.
    #[test]
    fn a_swap_into_a_slot_whose_start_is_in_flight_opens_it_after_the_store_is_free() {
        let (_root, host, a, b) = two_slots();
        let host = Arc::new(host);
        host.use_fake_light_for_test();
        host.fake_inactive_holds_store_for_test();
        ready_entry(&host, &a);
        ready_entry(&host, &b);
        let platform = TestPlatform::new(Arc::new(Mutex::new(Vec::new())));
        for target in [&b, &a] {
            tauri::async_runtime::block_on(async {
                // The first leg's reconcile ran again after its unwanted start and already
                // started the slot it left: stop it, so this leg's start is the held one.
                host.stop_inactive_runtime(target).await;
                let (reconcile, release) = reconcile_with_held_start(&host, target).await;
                release_soon(release);
                let report = host
                    .swap_for_test(target.clone(), false, &platform)
                    .await
                    .expect("the swap ends");
                assert!(!report.restarted);
                reconcile.await.unwrap();
            });
            assert_eq!(
                host.failure(),
                None,
                "the full open of {} found its store still held by the inactive start",
                target.as_str()
            );
            assert_eq!(host.current_slot().as_ref(), Some(target));
            assert!(!tauri::async_runtime::block_on(
                host.inactive_running_for_test(target)
            ));
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Review HIGH-1: a removal during the slot's inactive start wipes only after the landed
    /// start let the store go.
    #[test]
    fn a_removal_during_an_inactive_start_wipes_after_the_store_is_free() {
        let (_root, host, _a, b) = two_slots();
        let host = Arc::new(host);
        host.use_fake_light_for_test();
        host.fake_inactive_holds_store_for_test();
        ready_entry(&host, &b);
        let directory = host.slot_dir(&b).unwrap();
        tauri::async_runtime::block_on(async {
            let (reconcile, release) = reconcile_with_held_start(&host, &b).await;
            release_soon(release);
            host.remove_inactive_slot(&b)
                .await
                .expect("the wipe finds the store free");
            reconcile.await.unwrap();
        });
        assert!(!directory.join("hub.redb").exists());
        assert!(host.entry_for_test(&b).is_none());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Review MEDIUM-1: the quit or wipe stop of every inactive runtime also waits for a start in
    /// flight, which then never runs on.
    #[test]
    fn stopping_every_inactive_runtime_waits_for_a_start_in_flight() {
        let (_root, host, _a, b) = two_slots();
        let host = Arc::new(host);
        host.use_fake_light_for_test();
        host.fake_inactive_holds_store_for_test();
        ready_entry(&host, &b);
        let directory = host.slot_dir(&b).unwrap();
        tauri::async_runtime::block_on(async {
            let (reconcile, release) = reconcile_with_held_start(&host, &b).await;
            release_soon(release);
            host.stop_all_inactive_runtimes().await;
            {
                let runtimes = host.inactive.lock().await;
                assert!(runtimes.starting.is_empty() && runtimes.running.is_empty());
            }
            DesktopState::open(Some(directory.as_path())).expect("no start still holds the store");
            reconcile.await.unwrap();
        });
        assert!(!tauri::async_runtime::block_on(
            host.inactive_running_for_test(&b)
        ));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Review MEDIUM-2: a mode chosen while the slot's start is in flight runs once it lands.
    #[test]
    fn a_mode_change_during_a_start_applies_when_the_start_lands() {
        let (_root, host, _a, b) = two_slots();
        let host = Arc::new(host);
        host.use_fake_light_for_test();
        ready_entry(&host, &b);
        tauri::async_runtime::block_on(async {
            let (reconcile, release) = reconcile_with_held_start(&host, &b).await;
            host.set_while_inactive(&b, WhileInactive::Seeder).unwrap();
            // The settings command's own reconcile sees the start in flight and leaves it.
            host.reconcile_inactive_runtimes(None).await;
            release.send(()).unwrap();
            reconcile.await.unwrap();
        });
        assert_eq!(
            tauri::async_runtime::block_on(host.inactive_mode_for_test(&b)),
            Some(WhileInactive::Seeder)
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Multi-account Seeder: the quit stop of 8 seeders, each taking most of a second, runs them
    /// all at once and ends within one bound, not eight.
    #[test]
    fn the_quit_stop_of_eight_seeders_runs_them_at_once() {
        let (_root, host, _active, _other) = two_slots();
        tauri::async_runtime::block_on(host.run_slow_fakes_for_test(8, 800));
        let started = std::time::Instant::now();
        assert!(tauri::async_runtime::block_on(
            host.stop_all_inactive_runtimes_within(Duration::from_secs(3))
        ));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(
            tauri::async_runtime::block_on(host.light_task_count_for_test()),
            0
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn a_network_disabled_process_starts_no_light_runtime() {
        let (_root, host, _active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        host.set_light_network_disabled_for_test();
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(
            !tauri::async_runtime::block_on(host.inactive_running_for_test(&other)),
            "HUB_NETWORK_DISABLED=1 must keep every inactive account off the network"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn a_pending_whole_device_wipe_starts_no_light_runtime() {
        let (_root, host, _active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        host.mark_whole_device_wipe().unwrap();
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(
            !tauri::async_runtime::block_on(host.inactive_running_for_test(&other)),
            "a queued reconcile must not start a light while the whole-device wipe is pending"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn a_suspended_reconcile_starts_no_light_runtime_until_it_resumes() {
        let (_root, host, _active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        host.suspend_inactive_runtimes();
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(
            !tauri::async_runtime::block_on(host.inactive_running_for_test(&other)),
            "a whole-device wipe suspends every light start"
        );
        host.resume_inactive_runtimes();
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(
            tauri::async_runtime::block_on(host.inactive_running_for_test(&other)),
            "a failed wipe lets the reconcile run again"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn switching_into_a_slot_stops_its_light_runtime_before_the_full_open() {
        let (_root, host, _active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(tauri::async_runtime::block_on(
            host.inactive_running_for_test(&other)
        ));
        let log = Arc::new(Mutex::new(Vec::new()));
        let platform = TestPlatform::new(Arc::clone(&log));
        let report =
            tauri::async_runtime::block_on(host.swap_for_test(other.clone(), false, &platform))
                .expect("the swap reaches its target open");
        assert!(!report.restarted);
        assert!(
            !tauri::async_runtime::block_on(host.inactive_running_for_test(&other)),
            "the target is the full runtime from here, not a light one"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn app_quit_stops_every_light_runtime() {
        let (_root, host, _active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(tauri::async_runtime::block_on(
            host.inactive_running_for_test(&other)
        ));
        tauri::async_runtime::block_on(host.stop_all_inactive_runtimes());
        assert_eq!(
            tauri::async_runtime::block_on(host.light_task_count_for_test()),
            0
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn the_quit_stop_is_bounded_and_stops_every_light_runtime() {
        let (_root, host, _active, other) = two_slots();
        host.use_fake_light_for_test();
        ready_entry(&host, &other);
        tauri::async_runtime::block_on(host.reconcile_inactive_runtimes(None));
        assert!(tauri::async_runtime::block_on(
            host.stop_all_inactive_runtimes_within(Duration::from_secs(1))
        ));
        assert_eq!(
            tauri::async_runtime::block_on(host.light_task_count_for_test()),
            0
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn the_light_notice_names_the_local_label_and_no_account_hides_content() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        assert!(
            host.content_hidden(),
            "a picker or failed start hides content"
        );
        let (_root, host, _active, other) = two_slots();
        host.rename(&other, "Work").unwrap();
        let (label, hidden) = host.light_notice_target(&other);
        assert_eq!(label, "Work");
        assert!(
            !hidden,
            "an open, unlocked account shows light notice content"
        );
    }

    /// SD-14: Start fresh keeps the old data aside "not deleted". Leaving the fresh empty slot
    /// ("Back to {account}", nothing asked) must not destroy it.
    #[test]
    fn removing_a_fresh_slot_keeps_the_folder_start_fresh_moved_aside() {
        let (_root, host, _a, b) = two_slots();
        let directory = host.slot_dir(&b).unwrap();
        std::fs::write(directory.join("hub.redb"), b"old account data").unwrap();
        // What Start fresh does to slot b, then the next start's empty folder.
        let moved = crate::startup_recovery::move_path_aside(&directory, 1_790_000_000).unwrap();
        std::fs::create_dir_all(&directory).unwrap();
        // "Back to {a}" on the fresh slot's first onboarding step: accounts_remove(b).
        let error = tauri::async_runtime::block_on(host.remove_inactive_slot(&b)).unwrap_err();
        assert_eq!(error.code(), "account_remove_has_old_data");
        assert!(
            moved.join("hub.redb").is_file(),
            "the moved-aside data is still there"
        );
        assert!(host.entry_for_test(&b).is_some(), "the slot stays listed");
        // Confirmed for the old data too, the removal takes the slot and the old folder.
        tauri::async_runtime::block_on(host.remove_inactive_slot_and_old_data(&b)).unwrap();
        assert!(!moved.exists());
        assert!(host.entry_for_test(&b).is_none());
    }
}
