//! #173: the host's chat-lock session and gate. The locked set and the account's settings are
//! device-local rows (`hub_store::chat_locks`), loaded once per account and updated in place. The
//! session lives in this process's memory only: it opens after a fresh platform prompt or app
//! password entry, and closes on the app lock, the view's own Lock, leaving the view, the window
//! going away, and after five minutes without input.
//!
//! No webview input can assert the gate: the platform prompt is raised here and the app password
//! is checked against the sealed vault under its own throttle. While the session is closed, the
//! command guard (`chat_lock_guard.rs`) refuses every target that names a locked chat and the
//! redacting reads remove its content.

use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;

use hub_app::{ChatLockError, HubApp};
use hub_core::ids::{AccountId, RoomId};
use hub_store::{ChatLockSettings, ChatLockTarget};
use serde::Serialize;

use super::{DesktopState, DesktopStateError, now_ms};
use crate::command_error::CommandError;
use crate::presence::{self, Presence};

/// A session that saw no input for this long closes by itself.
pub(crate) const CHAT_LOCK_IDLE_MS: u64 = 5 * 60 * 1_000;
/// The first wrong codes cost nothing; the next ones wait.
const WRONG_CODE_FREE_ATTEMPTS: u32 = 5;
/// The first pause; each further miss doubles it up to the maximum.
const WRONG_CODE_START_PAUSE_MS: u64 = 30_000;
const WRONG_CODE_MAX_PAUSE_MS: u64 = 15 * 60 * 1_000;
/// Each full period this long without a wrong code takes one miss off the count. It is the
/// longest pause, so waiting out the pause never buys a free guess back (F8).
const WRONG_CODE_QUIET_MS: u64 = WRONG_CODE_MAX_PAUSE_MS;
const _: () = assert!(
    WRONG_CODE_QUIET_MS >= WRONG_CODE_MAX_PAUSE_MS,
    "waiting out the longest pause must not buy a free guess back"
);
/// The maximum doubling steps (30s, 1m, 2m, 4m, 8m, then the cap).
const WRONG_CODE_DOUBLINGS: u32 = 5;

/// How long attempt `wrong` is refused for. Only the sixth and later misses wait.
#[must_use]
pub(crate) fn wrong_code_pause_ms(wrong: u32) -> u64 {
    if wrong <= WRONG_CODE_FREE_ATTEMPTS {
        return 0;
    }
    let step = (wrong - WRONG_CODE_FREE_ATTEMPTS - 1).min(WRONG_CODE_DOUBLINGS);
    WRONG_CODE_START_PAUSE_MS
        .saturating_mul(1_u64 << step)
        .min(WRONG_CODE_MAX_PAUSE_MS)
}

/// When this process first used the chat lock: with no miss seen in this process, the time
/// since a stored miss counts at most from here.
static PROCESS_START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

/// F8: the stored throttle at `now_ms`, with `monotonic_ms` the time since the last miss on
/// this process's monotonic clock. The time since the miss is the smaller of the wall clock's
/// and the monotonic one, so moving the system date forward neither ends a pause nor takes
/// misses off. Each full quiet period takes one miss off; only a right code clears them.
/// A miss stored at a time still ahead of `now_ms` (the clock was far ahead then and set right
/// since, D07) counts as made now, so the pause runs once more from now instead of until the
/// wall clock reaches that date. Returns the attempts to keep and whether a code may be tried
/// now.
pub(crate) fn throttle(
    mut attempts: hub_store::ChatLockAttempts,
    now_ms: u64,
    monotonic_ms: u64,
) -> (hub_store::ChatLockAttempts, bool) {
    if attempts.wrong == 0 {
        return (attempts, true);
    }
    if attempts.last_wrong_ms > now_ms {
        attempts.last_wrong_ms = now_ms;
        attempts.blocked_until_ms = now_ms.saturating_add(wrong_code_pause_ms(attempts.wrong));
    }
    let elapsed = now_ms
        .saturating_sub(attempts.last_wrong_ms)
        .min(monotonic_ms);
    if elapsed < wrong_code_pause_ms(attempts.wrong) {
        return (attempts, false);
    }
    let quiet = elapsed / WRONG_CODE_QUIET_MS;
    if quiet > 0 {
        attempts.wrong = attempts
            .wrong
            .saturating_sub(u32::try_from(quiet).unwrap_or(u32::MAX));
        attempts.last_wrong_ms = now_ms;
        attempts.blocked_until_ms = now_ms;
    }
    (attempts, true)
}

/// One gate attempt as the UI asked for it: the printed reason, whether the user chose the app
/// password, and that password when they did.
pub(crate) struct ChatLockGate {
    pub password: Option<String>,
    pub use_password: bool,
    pub reason: String,
}

/// What the UI knows of the chat lock.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLockStatus {
    /// A way through the gate exists (a platform prompt or an app password).
    pub can_lock: bool,
    /// This platform can raise a fresh user-presence prompt.
    pub device_auth: bool,
    /// An app password is set.
    pub app_password: bool,
    /// At least one chat is locked and the entry is not hidden.
    pub entry_visible: bool,
    /// Unread messages in locked chats, or `null` when the entry is hidden.
    pub entry_unread: Option<u32>,
    /// A secret code is set: the chat search may try one on Enter.
    pub code_set: bool,
    /// Every locked chat, always filled: a surface hides these rows from the first status on.
    pub locked: Vec<String>,
    /// The Locked chats session is open in this process.
    pub session_open: bool,
    /// Grows with every change in this process.
    pub seq: u64,
}

/// An open Locked chats session.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLockSession {
    pub status: ChatLockStatus,
    /// Every locked chat, as `dm:<64 hex>` or `group:<64 hex>`.
    pub chats: Vec<String>,
    pub entry_hidden: bool,
}

/// Announces a session the idle limit closed.
type IdleCloseNotice = Box<dyn FnOnce() + Send>;

struct State {
    account: Option<AccountId>,
    targets: BTreeSet<ChatLockTarget>,
    settings: ChatLockSettings,
    /// The lock rows or settings could not be read. The guard refuses every chat until a later
    /// read succeeds: a newer row version must never silently unlock.
    read_failed: bool,
    session_open: bool,
    last_activity: Instant,
    /// Held by the open session, for whichever caller finds it idle; any other close drops it.
    on_idle_close: Option<IdleCloseNotice>,
    /// The last wrong code this process saw, on the monotonic clock (F8).
    last_wrong_at: Option<Instant>,
    /// The unread count of the last full status read, so a cheap status stays well formed.
    entry_unread: u32,
    /// Grows with every close and account change: a gate that was still asking when one
    /// happened opens nothing (an app lock during a platform prompt or a code check).
    epoch: u64,
}

impl State {
    fn empty() -> Self {
        Self {
            account: None,
            targets: BTreeSet::new(),
            settings: ChatLockSettings::default(),
            read_failed: false,
            session_open: false,
            last_activity: Instant::now(),
            on_idle_close: None,
            last_wrong_at: None,
            entry_unread: 0,
            epoch: 0,
        }
    }
}

/// Whether the open session has gone the idle limit without input.
fn idle_expired(state: &State) -> bool {
    state.session_open && state.last_activity.elapsed() >= Duration::from_millis(CHAT_LOCK_IDLE_MS)
}

/// The process's chat-lock state.
pub(super) struct DesktopChatLock {
    state: Mutex<State>,
    seq: AtomicU64,
    /// The one task that closes an idle session, so a touch replaces it instead of adding one.
    idle_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Held across a code attempt's throttle read, check and write, so concurrent attempts are
    /// counted one by one and none tries a code on a count another is about to raise.
    code_attempt: tokio::sync::Mutex<()>,
}

impl DesktopChatLock {
    /// A process starts with the session closed; the account's locked rows load lazily.
    pub(super) fn open() -> Self {
        Self {
            state: Mutex::new(State::empty()),
            seq: AtomicU64::new(0),
            idle_task: Mutex::new(None),
            code_attempt: tokio::sync::Mutex::new(()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn bump(&self) {
        self.seq.fetch_add(1, Ordering::AcqRel);
    }

    fn seq(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    /// Loads the current account's rows when the account changed; an uninitialized account has
    /// nothing locked. A failed identity read never replaces a loaded set: the guard keeps
    /// refusing the chats this process already knows are locked.
    fn sync(&self, app: &HubApp) {
        let mut state = self.state();
        let account = match app.store().local_identity() {
            Ok(identity) => identity.map(|identity| identity.account_id()),
            Err(error) => {
                tracing::warn!(?error, "chat-lock identity read failed");
                state.read_failed = true;
                return;
            }
        };
        match account {
            Some(account) if state.account == Some(account) => {
                // The account did not change: the in-memory set is the one the lock and unlock
                // paths keep in place, so no store table is read on a guard check. A read that
                // failed before and works again ends the fail-closed state: the loaded set is
                // still this account's.
                state.read_failed = false;
            }
            Some(account) => {
                // A failed first read leaves the account unloaded, so the next check retries it;
                // it must never mark the account loaded with an empty set.
                let targets = match app.store().chat_locks().try_targets(account) {
                    Ok(targets) => targets,
                    Err(error) => {
                        tracing::warn!(?error, "chat-lock rows read failed");
                        state.read_failed = true;
                        return;
                    }
                };
                let settings = match app.chat_lock_settings(account) {
                    Ok(settings) => settings,
                    Err(error) => {
                        tracing::warn!(?error, "chat-lock settings read failed");
                        state.read_failed = true;
                        return;
                    }
                };
                let epoch = state.epoch.wrapping_add(1);
                *state = State {
                    account: Some(account),
                    targets,
                    settings,
                    read_failed: false,
                    session_open: false,
                    last_activity: Instant::now(),
                    on_idle_close: None,
                    last_wrong_at: None,
                    entry_unread: 0,
                    epoch,
                };
            }
            None => {
                let epoch = state.epoch.wrapping_add(1);
                *state = State {
                    epoch,
                    ..State::empty()
                };
            }
        }
    }

    /// The account whose rows this state holds, after a sync.
    fn account(&self, app: &HubApp) -> Option<AccountId> {
        self.sync(app);
        self.state().account
    }

    /// Whether `target` is locked for the current account.
    pub(crate) fn is_locked(&self, app: &HubApp, target: ChatLockTarget) -> bool {
        self.sync(app);
        let state = self.state();
        state.read_failed || state.targets.contains(&target)
    }

    /// Whether `target` is locked and the session closed, with one sync for the whole answer.
    pub(crate) fn blocks(&self, app: &HubApp, target: ChatLockTarget) -> bool {
        self.sync(app);
        self.close_if_idle();
        let state = self.state();
        state.read_failed || state.targets.contains(&target) && !state.session_open
    }

    /// Every locked chat the guard refuses now; empty while the session is open. A list read
    /// asks once, not once per row.
    pub(crate) fn blocked_targets(&self, app: &HubApp) -> BTreeSet<ChatLockTarget> {
        self.sync(app);
        self.close_if_idle();
        let state = self.state();
        if state.session_open {
            BTreeSet::new()
        } else {
            state.targets.clone()
        }
    }

    /// Whether the Locked chats session is open; an idle session closes here.
    pub(crate) fn is_open(&self, app: &HubApp) -> bool {
        self.sync(app);
        self.close_if_idle();
        self.state().session_open
    }

    /// Closes a session that has gone the idle limit without input and announces it. The armed
    /// task calls this at the limit; every read, status and touch calls it too, as the guard's
    /// own safety, so a late task finds the session closed and announced.
    pub(crate) fn close_if_idle(&self) {
        let notice = self.end_idle(&mut self.state());
        if let Some(notice) = notice {
            notice();
        }
    }

    /// Closes `state`'s session when it has gone the idle limit without input. The caller runs
    /// the notice only after it let the state lock go: a notice may read the status.
    fn end_idle(&self, state: &mut State) -> Option<IdleCloseNotice> {
        if !idle_expired(state) {
            return None;
        }
        state.session_open = false;
        self.bump();
        state.on_idle_close.take()
    }

    /// Records input while the session is open, so the idle limit counts from it. An already
    /// expired session closes here instead of being revived. Returns whether it stayed open.
    pub(crate) fn note_activity(&self) -> bool {
        let mut state = self.state();
        let notice = self.end_idle(&mut state);
        let open = state.session_open;
        if open {
            state.last_activity = Instant::now();
        }
        drop(state);
        if let Some(notice) = notice {
            notice();
        }
        open
    }

    /// The one idle-close task: aborts the previous one and, while the session is open, sleeps
    /// until the limit and closes it. `on_closed` runs once, when the idle limit closes this
    /// session, whoever finds it first; it never runs for a session closed otherwise.
    /// A caller outside a Tokio runtime (a plain command handler on the main thread) keeps the
    /// task already armed instead of panicking or disarming it.
    pub(crate) fn arm_idle_close(self: &Arc<Self>, on_closed: impl FnOnce() + Send + 'static) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!("chat-lock idle close is not armed: no Tokio runtime");
            return;
        };
        self.disarm_idle_close();
        let deadline = {
            let mut state = self.state();
            if !state.session_open {
                return;
            }
            state.on_idle_close = Some(Box::new(on_closed));
            state.last_activity + Duration::from_millis(CHAT_LOCK_IDLE_MS)
        };
        let lock = Arc::clone(self);
        let handle = runtime.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            lock.close_if_idle();
        });
        *self
            .idle_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
    }

    /// Stops the idle-close task; a closed session needs none.
    pub(crate) fn disarm_idle_close(&self) {
        if let Some(previous) = self
            .idle_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            previous.abort();
        }
    }

    /// Test-only: open or close the session without the gate.
    #[cfg(test)]
    pub(crate) fn set_session_for_test(&self, open: bool) {
        let mut state = self.state();
        state.session_open = open;
        state.last_activity = Instant::now();
        drop(state);
        self.bump();
    }

    /// The current status, and the locked targets it names.
    pub(crate) fn status(
        &self,
        app: &HubApp,
        device_auth: bool,
    ) -> (ChatLockStatus, BTreeSet<ChatLockTarget>) {
        self.sync(app);
        self.close_if_idle();
        let state = self.state();
        let app_password = app.chat_lock_app_password_set().unwrap_or(false);
        let entry_visible = !state.targets.is_empty() && !state.settings.entry_hidden;
        let status = ChatLockStatus {
            can_lock: device_auth || app_password,
            device_auth,
            app_password,
            entry_visible,
            entry_unread: entry_visible.then_some(state.entry_unread),
            code_set: state.settings.code.is_some(),
            locked: state.targets.iter().copied().map(chat_key).collect(),
            session_open: state.session_open,
            seq: self.seq(),
        };
        (status, state.targets.clone())
    }

    /// Keeps the last full read's unread count for the statuses that do not count again.
    pub(crate) fn remember_unread(&self, count: u32) {
        self.state().entry_unread = count;
    }

    /// The account's settings as loaded.
    pub(crate) fn settings(&self, app: &HubApp) -> ChatLockSettings {
        self.sync(app);
        self.state().settings
    }

    /// The current close epoch: a gate started at it opens the session only while no close or
    /// account change came after. A caller reads it before checking that the app is unlocked.
    pub(crate) fn epoch(&self, app: &HubApp) -> u64 {
        self.sync(app);
        self.state().epoch
    }

    /// Opens the session through the gate: a fresh platform prompt when this device has one and
    /// the user did not pick the password, else a fresh app password entry under its throttle.
    /// A close or account change while the gate asks (`epoch` moved) opens nothing.
    pub(crate) async fn open_session(
        &self,
        app: &HubApp,
        gate: ChatLockGate,
        now_ms: u64,
        epoch: u64,
    ) -> Result<(), CommandError> {
        self.sync(app);
        if self.is_open(app) {
            self.note_activity();
            return Ok(());
        }
        self.authorize_gate(app, gate, now_ms).await?;
        self.begin_session(epoch)
    }

    /// The gate alone, always fresh: the app password never counts as "already open", and a
    /// platform prompt is raised whatever the session's state.
    async fn authorize_gate(
        &self,
        app: &HubApp,
        gate: ChatLockGate,
        now_ms: u64,
    ) -> Result<(), CommandError> {
        let device_auth = presence::available().await;
        if !gate.use_password && device_auth {
            match presence::user_presence(&gate.reason).await {
                Presence::Verified => return Ok(()),
                Presence::Cancelled => {
                    return Err(CommandError::from_code("chat_lock_cancelled"));
                }
                Presence::Unavailable => {}
            }
        }
        let app_password = app.chat_lock_app_password_set().map_err(chat_lock_error)?;
        if !app_password {
            return Err(CommandError::from_code("chat_lock_unavailable"));
        }
        let Some(password) = gate.password else {
            return Err(CommandError::from_code("chat_lock_cancelled"));
        };
        app.chat_lock_authorize_password(&password, now_ms)
            .await
            .map_err(chat_lock_error)
    }

    /// Opens the session with the secret code; every miss answers `chat_lock_no_match`. The
    /// Argon2id check runs on a blocking worker, never under the state lock every guard check
    /// needs; attempts run one at a time, so each miss counts. A close or account change during
    /// the check (`epoch` moved) opens nothing.
    pub(crate) async fn open_with_code(
        &self,
        app: &HubApp,
        code: &str,
        now_ms: u64,
        epoch: u64,
    ) -> Result<(), CommandError> {
        let _attempt = self.code_attempt.lock().await;
        self.sync(app);
        let (stored, account) = {
            let state = self.state();
            let Some(stored) = state.settings.code else {
                return Err(CommandError::from_code("chat_lock_no_match"));
            };
            let account = state
                .account
                .ok_or_else(|| CommandError::from_code("account_not_initialized"))?;
            (stored, account)
        };
        let repository = app.store().chat_locks();
        let stored_attempts = repository
            .attempts(account)
            .map_err(|_| CommandError::from_code("chat_lock_failed"))?;
        let since = self
            .state()
            .last_wrong_at
            .unwrap_or(*PROCESS_START)
            .elapsed();
        let monotonic_ms = u64::try_from(since.as_millis()).unwrap_or(u64::MAX);
        let (mut attempts, may_try) = throttle(stored_attempts, now_ms, monotonic_ms);
        if attempts != stored_attempts {
            repository
                .set_attempts(account, attempts)
                .map_err(|_| CommandError::from_code("chat_lock_failed"))?;
        }
        if !may_try {
            return Err(CommandError::from_code("chat_lock_no_match"));
        }
        let candidate = zeroize::Zeroizing::new(code.to_owned());
        let matches =
            tokio::task::spawn_blocking(move || HubApp::chat_lock_code_matches(&candidate, stored))
                .await
                .map_err(|_| CommandError::from_code("chat_lock_failed"))?
                .map_err(chat_lock_error)?;
        if matches {
            repository
                .set_attempts(account, hub_store::ChatLockAttempts::default())
                .map_err(|_| CommandError::from_code("chat_lock_failed"))?;
            return self.begin_session(epoch);
        }
        attempts.wrong = attempts.wrong.saturating_add(1);
        attempts.last_wrong_ms = now_ms;
        attempts.blocked_until_ms = now_ms.saturating_add(wrong_code_pause_ms(attempts.wrong));
        self.state().last_wrong_at = Some(Instant::now());
        repository
            .set_attempts(account, attempts)
            .map_err(|_| CommandError::from_code("chat_lock_failed"))?;
        Err(CommandError::from_code("chat_lock_no_match"))
    }

    /// Test only: the last wrong code was seen `ms` ago on the monotonic clock.
    #[cfg(test)]
    pub(crate) fn backdate_last_wrong_for_test(&self, ms: u64) {
        self.state().last_wrong_at = Instant::now().checked_sub(Duration::from_millis(ms));
    }

    /// Opens the session unless a close or account change came since `epoch`.
    fn begin_session(&self, epoch: u64) -> Result<(), CommandError> {
        let mut state = self.state();
        if state.epoch != epoch {
            return Err(CommandError::from_code("chat_lock_cancelled"));
        }
        state.session_open = true;
        state.last_activity = Instant::now();
        drop(state);
        self.bump();
        Ok(())
    }

    /// Closes the session; the view's Lock, the app lock and leaving the view all use this.
    /// Every call ends the epoch, open or not, so a gate still asking opens nothing.
    pub(crate) fn close(&self) -> bool {
        let mut state = self.state();
        state.epoch = state.epoch.wrapping_add(1);
        if !state.session_open {
            return false;
        }
        state.session_open = false;
        state.on_idle_close = None;
        drop(state);
        self.bump();
        true
    }

    /// Unlocks every chat of the current account; the app password removal uses this when no
    /// platform prompt is left to open them.
    pub(crate) fn unlock_all(&self, app: &HubApp) -> usize {
        self.sync(app);
        let Some(account) = self.account(app) else {
            return 0;
        };
        let targets: Vec<ChatLockTarget> = self.state().targets.iter().copied().collect();
        let mut unlocked = BTreeSet::new();
        for target in &targets {
            match app.chat_lock_unlock(account, *target) {
                Ok(()) => {
                    unlocked.insert(*target);
                }
                Err(error) => {
                    tracing::warn!(?error, chat = ?target, "chat-lock row was not unlocked");
                }
            }
        }
        let mut state = self.state();
        // A row whose write failed stays locked in memory too: the guarded read keeps refusing it
        // until a later attempt removes it.
        state.targets.retain(|target| !unlocked.contains(target));
        state.session_open = false;
        state.on_idle_close = None;
        drop(state);
        self.bump();
        unlocked.len()
    }

    /// Drops stored rows whose chat no longer exists; the read that knows the current chats
    /// supplies `keep`.
    pub(crate) fn retain(
        &self,
        app: &HubApp,
        keep: &BTreeSet<ChatLockTarget>,
    ) -> Result<(), CommandError> {
        self.sync(app);
        let Some(account) = self.state().account else {
            return Ok(());
        };
        app.chat_lock_retain(account, keep)
            .map_err(chat_lock_error)?;
        let mut state = self.state();
        let before = state.targets.len();
        state.targets.retain(|target| keep.contains(target));
        let changed = state.targets.len() != before;
        drop(state);
        if changed {
            self.bump();
        }
        Ok(())
    }

    /// Locks or unlocks `target`. A lock asks the gate unless the session is open; an unlock
    /// needs the open session.
    pub(crate) async fn set(
        &self,
        app: &HubApp,
        target: ChatLockTarget,
        locked: bool,
        gate: ChatLockGate,
        now_ms: u64,
    ) -> Result<(), CommandError> {
        self.sync(app);
        if locked {
            // Locking is not opening: a lock from a closed session passes the gate and keeps the
            // session closed, so the chat leaves the list at once.
            if !self.is_open(app) {
                self.authorize_gate(app, gate, now_ms).await?;
            }
            let account = self
                .account(app)
                .ok_or_else(|| CommandError::from_code("account_not_initialized"))?;
            app.chat_lock_lock(account, target, now_ms)
                .map_err(chat_lock_error)?;
            let mut state = self.state();
            state.targets.insert(target);
            state.last_activity = Instant::now();
            drop(state);
            self.bump();
            return Ok(());
        }
        if !self.is_open(app) {
            return Err(CommandError::from_code("chat_locked"));
        }
        let account = self
            .account(app)
            .ok_or_else(|| CommandError::from_code("account_not_initialized"))?;
        app.chat_lock_unlock(account, target)
            .map_err(chat_lock_error)?;
        let mut state = self.state();
        state.targets.remove(&target);
        state.last_activity = Instant::now();
        drop(state);
        self.bump();
        Ok(())
    }

    /// Sets or removes the secret code; `None` also clears the hidden entry.
    pub(crate) fn set_code(&self, app: &HubApp, code: Option<&str>) -> Result<(), CommandError> {
        self.sync(app);
        if !self.is_open(app) {
            return Err(CommandError::from_code("chat_locked"));
        }
        let account = self
            .account(app)
            .ok_or_else(|| CommandError::from_code("account_not_initialized"))?;
        let mut settings = self.settings(app);
        match code {
            Some(code) => {
                let (stored, _normalised) =
                    app.chat_lock_prepare_code(code).map_err(chat_lock_error)?;
                settings.code = Some(stored);
            }
            None => {
                settings.code = None;
                settings.entry_hidden = false;
            }
        }
        app.chat_lock_write_settings(account, settings)
            .map_err(chat_lock_error)?;
        app.store()
            .chat_locks()
            .set_attempts(account, hub_store::ChatLockAttempts::default())
            .map_err(|_| CommandError::from_code("chat_lock_failed"))?;
        let mut state = self.state();
        state.settings = settings;
        state.last_activity = Instant::now();
        drop(state);
        self.bump();
        Ok(())
    }

    /// Shows or hides the Locked chats entry; hiding needs a set code.
    pub(crate) fn set_entry_hidden(&self, app: &HubApp, hidden: bool) -> Result<(), CommandError> {
        self.sync(app);
        if !self.is_open(app) {
            return Err(CommandError::from_code("chat_locked"));
        }
        let account = self
            .account(app)
            .ok_or_else(|| CommandError::from_code("account_not_initialized"))?;
        let mut state = self.state();
        if hidden && state.settings.code.is_none() {
            return Err(CommandError::from_code("chat_lock_code_invalid"));
        }
        let mut settings = state.settings;
        settings.entry_hidden = hidden;
        app.chat_lock_write_settings(account, settings)
            .map_err(chat_lock_error)?;
        state.settings = settings;
        state.last_activity = Instant::now();
        drop(state);
        self.bump();
        Ok(())
    }

    /// Clears the code and the hidden entry after the gate; the chats stay locked and the entry
    /// comes back.
    pub(crate) async fn reset_code(
        &self,
        app: &HubApp,
        gate: ChatLockGate,
        now_ms: u64,
    ) -> Result<(), CommandError> {
        self.sync(app);
        // A reset always passes the gate, even from an open Locked view: the code is the second
        // door, and whoever resets it must prove the first one.
        self.authorize_gate(app, gate, now_ms).await?;
        let account = self
            .account(app)
            .ok_or_else(|| CommandError::from_code("account_not_initialized"))?;
        let mut state = self.state();
        let mut settings = state.settings;
        settings.code = None;
        settings.entry_hidden = false;
        app.chat_lock_write_settings(account, settings)
            .map_err(chat_lock_error)?;
        app.store()
            .chat_locks()
            .set_attempts(account, hub_store::ChatLockAttempts::default())
            .map_err(|_| CommandError::from_code("chat_lock_failed"))?;
        state.settings = settings;
        state.last_activity = Instant::now();
        drop(state);
        self.bump();
        Ok(())
    }

    /// The open session's chat keys, or `None` while it is closed.
    pub(crate) fn session(
        &self,
        app: &HubApp,
        status: ChatLockStatus,
        targets: BTreeSet<ChatLockTarget>,
    ) -> Option<ChatLockSession> {
        if !status.session_open {
            return None;
        }
        let entry_hidden = self.settings(app).entry_hidden;
        Some(ChatLockSession {
            status,
            chats: targets.into_iter().map(chat_key).collect(),
            entry_hidden,
        })
    }
}

fn chat_lock_error(error: ChatLockError) -> CommandError {
    match error {
        ChatLockError::CodeInvalid => CommandError::from_code("chat_lock_code_invalid"),
        ChatLockError::CodeNoMatch => CommandError::from_code("chat_lock_no_match"),
        ChatLockError::Entropy | ChatLockError::CodeHash | ChatLockError::Store(_) => {
            CommandError::from_code("chat_lock_failed")
        }
        ChatLockError::AppPassword(error) => {
            CommandError::from(super::app_lock::map_app_password_error(error))
        }
    }
}

/// The wire-side key of a locked chat: `dm:<64 hex>` or `group:<64 hex>`.
pub(crate) fn chat_key(target: ChatLockTarget) -> String {
    let prefix = match target.kind() {
        hub_store::ChatLockKind::Dm => "dm:",
        hub_store::ChatLockKind::Room => "group:",
    };
    format!("{prefix}{}", super::encode_id(&target.id()))
}

/// Parses a `ChatKey`; a malformed key names no target.
pub(crate) fn parse_chat_key(value: &str) -> Option<ChatLockTarget> {
    let (prefix, id) = value.split_once(':')?;
    let bytes = data_encoding::HEXLOWER.decode(id.as_bytes()).ok()?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    if super::encode_id(&bytes) != id {
        return None;
    }
    match prefix {
        "dm" => Some(ChatLockTarget::dm(AccountId::from_bytes(bytes))),
        "group" => Some(ChatLockTarget::room(RoomId::from_bytes(bytes))),
        _ => None,
    }
}

impl DesktopState {
    /// The full status: it drops lock rows whose chat is gone and counts the locked chats' unread
    /// when the entry is visible. `refresh_device_auth` asks the platform again (the settings
    /// page); every other status reads the process's cached answer.
    pub async fn chat_lock_status(
        &self,
        refresh_device_auth: bool,
    ) -> Result<ChatLockStatus, CommandError> {
        if let Err(error) = self.prune_stale_chat_locks().await {
            tracing::warn!(?error, "chat-lock stale rows were not pruned");
        }
        let (mut status, targets) = self
            .chat_lock_status_with_targets(refresh_device_auth)
            .await?;
        if status.entry_visible {
            let unread = self.chat_lock_unread(&targets).await;
            self.chat_lock.remember_unread(unread);
            status.entry_unread = Some(unread);
        }
        Ok(status)
    }

    /// A status for a mutation, a close or a lifecycle event: the cached unread count and no
    /// pruning, so a person's own action answers at once.
    pub(crate) async fn chat_lock_event_status(&self) -> Result<ChatLockStatus, CommandError> {
        Ok(self.chat_lock_status_with_targets(false).await?.0)
    }

    /// Drops lock rows whose chat is gone: the accepted contacts and the current groups are
    /// known here, so no other lane's flow has to remember to clean up.
    async fn prune_stale_chat_locks(&self) -> Result<(), CommandError> {
        if self.app.store().local_identity().ok().flatten().is_none() {
            return Ok(());
        }
        let snapshot = self.snapshot().map_err(CommandError::from)?;
        use super::snapshot::AccountSnapshot;
        let AccountSnapshot::Ready(ready) = snapshot.account else {
            return Ok(());
        };
        // Every room the store knows: the group list below this omits a room whose state cannot
        // be read and one the owner archived, and its absence must never unlock it. An
        // unreadable room registry skips the whole sweep.
        let known_rooms = match self.app.store().room_scoped_known_rooms() {
            Ok(rooms) => rooms,
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "chat-lock stale sweep skipped: the room list is unreadable"
                );
                return Ok(());
            }
        };
        let mut keep = BTreeSet::new();
        for peer in ready.accepted_contact_ids() {
            if let Some(target) = parse_chat_key(&format!("dm:{peer}")) {
                keep.insert(target);
            }
        }
        for room in known_rooms {
            keep.insert(ChatLockTarget::room(room));
        }
        self.chat_lock.retain(&self.app, &keep)
    }

    async fn chat_lock_status_with_targets(
        &self,
        refresh_device_auth: bool,
    ) -> Result<(ChatLockStatus, BTreeSet<ChatLockTarget>), CommandError> {
        let device_auth = if refresh_device_auth {
            presence::refresh_available().await
        } else {
            presence::available().await
        };
        Ok(self.chat_lock.status(&self.app, device_auth))
    }

    /// The open session, if any.
    pub async fn chat_lock_session(&self) -> Result<Option<ChatLockSession>, CommandError> {
        let (status, targets) = self.chat_lock_status_with_targets(false).await?;
        Ok(self.chat_lock.session(&self.app, status, targets))
    }

    /// Opens the Locked chats view through the gate.
    pub async fn chat_lock_open(
        &self,
        gate: ChatLockGate,
    ) -> Result<ChatLockSession, CommandError> {
        let epoch = self.chat_lock_epoch_while_unlocked()?;
        self.chat_lock
            .open_session(&self.app, gate, now_ms(), epoch)
            .await?;
        // A locked chat's files waited for this.
        self.app.dm_automatic_download_rule_changed();
        self.chat_lock_session()
            .await?
            .ok_or_else(|| CommandError::from_code("state_unavailable"))
    }

    /// Opens the Locked chats view with the secret code.
    pub async fn chat_lock_open_with_code(
        &self,
        code: &str,
    ) -> Result<ChatLockSession, CommandError> {
        let epoch = self.chat_lock_epoch_while_unlocked()?;
        self.chat_lock
            .open_with_code(&self.app, code, now_ms(), epoch)
            .await?;
        // A locked chat's files waited for this.
        self.app.dm_automatic_download_rule_changed();
        self.chat_lock_session()
            .await?
            .ok_or_else(|| CommandError::from_code("state_unavailable"))
    }

    /// The epoch a gate opens the session at, read before the app lock: an app lock after this
    /// read closes the chat lock and ends the epoch, so the gate opens nothing; one before it
    /// is refused here.
    fn chat_lock_epoch_while_unlocked(&self) -> Result<u64, CommandError> {
        let epoch = self.chat_lock.epoch(&self.app);
        if self.app_ui_locked() {
            return Err(CommandError::from(DesktopStateError::AppLock(
                super::AppLockErrorKind::Locked,
            )));
        }
        Ok(epoch)
    }

    /// Closes the session; the buttons, a route change and the app lock all come here.
    pub fn chat_lock_close(&self) -> bool {
        self.chat_lock.close()
    }

    /// Locks or unlocks one chat.
    pub async fn chat_lock_set(
        &self,
        chat: &str,
        locked: bool,
        gate: ChatLockGate,
    ) -> Result<ChatLockStatus, CommandError> {
        let target =
            parse_chat_key(chat).ok_or_else(|| CommandError::from_code("invalid_account_id"))?;
        self.chat_lock
            .set(&self.app, target, locked, gate, now_ms())
            .await?;
        self.chat_lock_event_status().await
    }

    /// Sets (`Some`) or removes (`None`) the secret code.
    pub async fn chat_lock_set_code(
        &self,
        code: Option<&str>,
    ) -> Result<ChatLockSession, CommandError> {
        self.chat_lock.set_code(&self.app, code)?;
        self.chat_lock_session()
            .await?
            .ok_or_else(|| CommandError::from_code("state_unavailable"))
    }

    /// Shows or hides the Locked chats entry.
    pub async fn chat_lock_set_entry_hidden(
        &self,
        hidden: bool,
    ) -> Result<ChatLockSession, CommandError> {
        self.chat_lock.set_entry_hidden(&self.app, hidden)?;
        self.chat_lock_session()
            .await?
            .ok_or_else(|| CommandError::from_code("state_unavailable"))
    }

    /// Clears the secret code and the hidden mode after the gate; the chats stay locked.
    pub async fn chat_lock_reset_code(
        &self,
        gate: ChatLockGate,
    ) -> Result<ChatLockStatus, CommandError> {
        self.chat_lock.reset_code(&self.app, gate, now_ms()).await?;
        self.chat_lock_event_status().await
    }

    /// Records real input while the Locked view is open (the host's idle close). The webview
    /// sends it from the app lock's input events, at most once a minute. Returns whether the
    /// session stayed open; the caller re-arms the idle task on `true`.
    pub(crate) fn chat_lock_touch(&self) -> bool {
        self.chat_lock.note_activity()
    }

    /// Arms the one task that closes an idle session; `on_closed` is called once when the idle
    /// limit closed it, by the task or by an earlier read, status or touch.
    pub(crate) fn arm_chat_lock_idle_close(&self, on_closed: impl FnOnce() + Send + 'static) {
        self.chat_lock.arm_idle_close(on_closed);
    }

    /// Stops the idle-close task after an explicit close.
    pub(crate) fn disarm_chat_lock_idle_close(&self) {
        self.chat_lock.disarm_idle_close();
    }

    /// Test-only: put the session in the state a test needs without a platform prompt.
    #[cfg(test)]
    pub(crate) fn chat_lock_set_session_for_test(&self, open: bool) {
        self.chat_lock.sync(&self.app);
        self.chat_lock.set_session_for_test(open);
    }

    /// Whether the Locked chats session is open now, without a device probe.
    pub(crate) fn chat_lock_session_open(&self) -> bool {
        self.chat_lock.is_open(&self.app)
    }

    /// Whether `target` is locked, whatever the session's state: a notice is content-free also
    /// while the Locked view is open, because a toast outlives the view.
    pub(crate) fn chat_lock_is_locked(&self, target: ChatLockTarget) -> bool {
        self.chat_lock.is_locked(&self.app, target)
    }

    /// Whether `target` is locked and the session is closed: the guard's question.
    pub(crate) fn chat_lock_blocks(&self, target: ChatLockTarget) -> bool {
        self.chat_lock.blocks(&self.app, target)
    }

    /// Every chat the guard refuses now, for a list to test its rows against; empty while the
    /// session is open.
    pub(crate) fn chat_lock_blocked_targets(&self) -> BTreeSet<ChatLockTarget> {
        self.chat_lock.blocked_targets(&self.app)
    }

    /// Whether the Locked chats entry is hidden, for a notification's click target.
    pub(crate) fn chat_lock_entry_hidden(&self) -> bool {
        self.chat_lock.settings(&self.app).entry_hidden
    }

    async fn chat_lock_unread(&self, targets: &BTreeSet<ChatLockTarget>) -> u32 {
        let mut total = 0_u32;
        // Counting unread is not opening a chat: one device bind for every locked DM, and no
        // profile-card ask, exactly as the DM list reads its rows.
        let locked_dms: Vec<ChatLockTarget> = targets
            .iter()
            .copied()
            .filter(|target| target.kind() == hub_store::ChatLockKind::Dm)
            .collect();
        if !locked_dms.is_empty()
            && let Ok(device) = self
                .bind_device_for_read(DesktopStateError::FriendNetworkUnavailable, || {
                    DesktopStateError::MessageHistory
                })
                .await
        {
            let local_account = device.identity().account_id();
            for target in locked_dms {
                let peer = AccountId::from_bytes(target.id());
                if let Ok(page) = self.read_conversation_summary(&device, local_account, peer) {
                    let unread = page.unread_incoming_since(0);
                    total = total.saturating_add(u32::try_from(unread).unwrap_or(u32::MAX));
                }
            }
        }
        for target in targets {
            if target.kind() != hub_store::ChatLockKind::Room {
                continue;
            }
            let room = super::encode_id(&target.id());
            if let Ok(info) = self.scoped_group_info(room).await {
                total = total.saturating_add(info.unread_count.unwrap_or(0));
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::DesktopState;

    fn code(error: CommandError) -> String {
        serde_json::to_value(error).unwrap()["code"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn ready_state(password: Option<&str>) -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        match password {
            Some(password) => {
                state
                    .create_account_with_password(Some(password.to_owned()))
                    .await
                    .unwrap();
            }
            None => {
                state.create_account().await.unwrap();
            }
        }
        (directory, state)
    }

    fn gate(password: &str) -> ChatLockGate {
        ChatLockGate {
            password: Some(password.to_owned()),
            use_password: true,
            reason: "Open".to_owned(),
        }
    }

    fn dm() -> ChatLockTarget {
        ChatLockTarget::dm(AccountId::from_bytes([7; 32]))
    }

    /// #173 C-5: a failed store read must not unlock the chats this process already loaded.
    #[tokio::test]
    async fn a_failed_store_read_keeps_the_loaded_locks() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state
            .chat_lock_set(&chat_key(dm()), true, gate("gate-pass"))
            .await
            .unwrap();
        assert!(state.chat_lock_blocks(dm()));
        // A damaged identity marker makes `local_identity` fail, as a closed store would.
        std::fs::write(
            state.app.store().data_dir().join("identity.current"),
            b"not a marker",
        )
        .unwrap();
        assert!(
            state.app.store().local_identity().is_err(),
            "the read really fails"
        );

        assert!(
            state.chat_lock_blocks(dm()),
            "the loaded lock still refuses"
        );
    }

    /// D01 (never-brick): one transient identity read failure refuses every chat, and the next
    /// good read of the same account must end that refusal instead of leaving it until restart.
    #[tokio::test]
    async fn a_transient_identity_read_failure_heals_on_the_next_good_read() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state
            .chat_lock_set(&chat_key(dm()), true, gate("gate-pass"))
            .await
            .unwrap();
        let other = ChatLockTarget::dm(AccountId::from_bytes([9; 32]));
        assert!(!state.chat_lock_is_locked(other));
        let marker = state.app.store().data_dir().join("identity.current");
        let good = std::fs::read(&marker).unwrap();
        std::fs::write(&marker, b"not a marker").unwrap();
        assert!(
            state.chat_lock_is_locked(other),
            "a failed read fails closed"
        );

        std::fs::write(&marker, good).unwrap();
        assert!(
            !state.chat_lock_is_locked(other),
            "the next good read of the same account ends the refusal"
        );
        assert!(state.chat_lock_is_locked(dm()), "the loaded lock stays");
    }

    /// FC-12: before any row was loaded, a failed read (a newer row layout, a damaged table)
    /// must refuse every chat rather than read as "nothing locked".
    #[tokio::test]
    async fn a_first_failed_store_read_blocks_every_chat() {
        let (directory, state) = ready_state(None).await;
        std::fs::write(directory.path().join("identity.current"), b"not a marker").unwrap();

        assert!(
            state.chat_lock_blocks(dm()),
            "an unreadable lock table keeps every chat locked"
        );
        assert!(state.chat_lock_is_locked(dm()));
    }

    /// #173 C-7: a mutation or lifecycle status keeps the last counted unread instead of reading
    /// one page per locked chat again.
    #[tokio::test]
    async fn a_cheap_status_keeps_the_last_unread_count() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state
            .chat_lock_set(&chat_key(dm()), true, gate("gate-pass"))
            .await
            .unwrap();
        state.chat_lock.remember_unread(7);

        let status = state.chat_lock_event_status().await.unwrap();

        assert!(status.entry_visible);
        assert_eq!(status.entry_unread, Some(7));
    }

    /// #173 R4-5: the blocked set is read once for a list and is empty while the session is
    /// open, so the list's lock flags follow the session.
    #[tokio::test]
    async fn the_blocked_set_names_locked_chats_only_while_the_session_is_closed() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state
            .chat_lock_set(&chat_key(dm()), true, gate("gate-pass"))
            .await
            .unwrap();
        assert!(state.chat_lock_blocked_targets().contains(&dm()));
        assert!(state.chat_lock_blocks(dm()));

        state.chat_lock_set_session_for_test(true);

        assert!(state.chat_lock_blocked_targets().is_empty());
        assert!(!state.chat_lock_blocks(dm()));

        state.chat_lock_set_session_for_test(false);

        assert!(state.chat_lock_blocked_targets().contains(&dm()));
        assert!(state.chat_lock_blocks(dm()));
    }

    /// #173 R4-3: counting a locked DM's unread binds the device once and never opens the DM,
    /// so no profile-card ask goes out.
    #[tokio::test]
    async fn counting_unread_does_not_open_a_locked_dm() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state
            .chat_lock_set(&chat_key(dm()), true, gate("gate-pass"))
            .await
            .unwrap();
        assert_eq!(
            state.dm_open_profile_card_asks.load(Ordering::Relaxed),
            0,
            "creating the account asked for no profile card"
        );

        // A status read first proves an unknown DM gone (R4-2), so the counter is called with
        // the target the list holds.
        let unread = state.chat_lock_unread(&BTreeSet::from([dm()])).await;

        assert_eq!(unread, 0);
        assert_eq!(
            state.dm_open_profile_card_asks.load(Ordering::Relaxed),
            0,
            "counting unread must not open the locked DM"
        );
    }

    /// #173 B1: locking from a closed session passes the gate but never opens the session.
    #[tokio::test]
    async fn locking_from_a_closed_session_keeps_the_session_closed() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state
            .chat_lock_set(&chat_key(dm()), true, gate("gate-pass"))
            .await
            .unwrap();
        assert!(state.chat_lock_blocks(dm()));
        assert!(!state.chat_lock_status(false).await.unwrap().session_open);
    }

    /// #173 C-1: the armed task closes an untouched session at the limit and announces it once.
    #[tokio::test(start_paused = true)]
    async fn an_idle_session_closes_by_itself_and_is_announced_once() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        let state = Arc::new(state);
        state.chat_lock_open(gate("gate-pass")).await.unwrap();
        let (announced, mut announcements) = tokio::sync::mpsc::unbounded_channel();
        let reader = Arc::clone(&state);
        state.arm_chat_lock_idle_close(move || {
            let (status, _) = reader.chat_lock.status(&reader.app, false);
            let _ = announced.send(status.session_open);
        });

        tokio::time::advance(Duration::from_millis(CHAT_LOCK_IDLE_MS + 1)).await;
        tokio::task::yield_now().await;

        assert_eq!(
            announcements.try_recv(),
            Ok(false),
            "the close is announced with the session closed"
        );
        assert!(announcements.try_recv().is_err(), "one announcement");
        assert!(!state.chat_lock_session_open());
    }

    /// #173 C-1: a touch at four minutes moves the close five minutes after it.
    #[tokio::test(start_paused = true)]
    async fn a_touch_moves_the_idle_close() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        let state = Arc::new(state);
        state.chat_lock_open(gate("gate-pass")).await.unwrap();
        state.arm_chat_lock_idle_close(|| {});

        tokio::time::advance(Duration::from_secs(4 * 60)).await;
        assert!(state.chat_lock_touch(), "the session is still open");
        let reader = Arc::clone(&state);
        let (announced, mut announcements) = tokio::sync::mpsc::unbounded_channel();
        state.arm_chat_lock_idle_close(move || {
            let (status, _) = reader.chat_lock.status(&reader.app, false);
            let _ = announced.send(status.session_open);
        });

        tokio::time::advance(Duration::from_millis(60_001)).await;
        tokio::task::yield_now().await;
        assert!(state.chat_lock_session_open(), "the old deadline passed");
        assert!(announcements.try_recv().is_err());

        tokio::time::advance(Duration::from_millis(CHAT_LOCK_IDLE_MS)).await;
        tokio::task::yield_now().await;
        assert_eq!(announcements.try_recv(), Ok(false));
        assert!(!state.chat_lock_session_open());
    }

    /// Whoever finds the session past its limit first -- a guarded read, a list read, the open
    /// check, a status or a touch -- announces the close, once, with the state lock free; the
    /// task armed for it then adds nothing.
    #[tokio::test(start_paused = true)]
    async fn an_idle_close_found_before_the_task_is_announced_once() {
        type Finder = fn(&DesktopChatLock, &HubApp);
        let finders: [(&str, Finder); 5] = [
            ("blocks", |lock, app| {
                lock.blocks(app, dm());
            }),
            ("blocked_targets", |lock, app| {
                lock.blocked_targets(app);
            }),
            ("is_open", |lock, app| {
                lock.is_open(app);
            }),
            ("status", |lock, app| {
                lock.status(app, false);
            }),
            ("touch", |lock, _| {
                assert!(!lock.note_activity(), "a late touch revives nothing");
            }),
        ];
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        let limit = Duration::from_millis(CHAT_LOCK_IDLE_MS);
        for (name, find) in finders {
            let (lock, mut announcements) = open_lock(&state).await;
            lock.state().last_activity -= limit;
            find(&lock, &state.app);
            assert_eq!(announcements.try_recv(), Ok(false), "{name} announces");

            tokio::time::advance(limit + Duration::from_millis(1)).await;
            tokio::task::yield_now().await;
            find(&lock, &state.app);
            assert!(announcements.try_recv().is_err(), "{name}: only once");
        }
    }

    /// A session closed by hand, or opened again after an idle close, is not announced by the
    /// task armed for the earlier one.
    #[tokio::test(start_paused = true)]
    async fn an_earlier_idle_task_announces_no_other_session() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        let limit = Duration::from_millis(CHAT_LOCK_IDLE_MS);

        let (lock, mut announcements) = open_lock(&state).await;
        assert!(lock.close());
        tokio::time::advance(limit).await;
        tokio::task::yield_now().await;
        assert!(!lock.is_open(&state.app));
        assert!(announcements.try_recv().is_err(), "closed by hand");

        let (lock, mut announcements) = open_lock(&state).await;
        lock.state().last_activity -= limit;
        assert!(!lock.is_open(&state.app));
        assert_eq!(announcements.try_recv(), Ok(false));
        tokio::time::advance(Duration::from_secs(60)).await;
        lock.set_session_for_test(true);
        tokio::time::advance(limit - Duration::from_secs(30)).await;
        tokio::task::yield_now().await;
        assert!(
            lock.is_open(&state.app),
            "the new session has its own limit"
        );
        assert!(announcements.try_recv().is_err(), "it did not close");
    }

    /// An open session on a lock of its own with the idle task armed, and what its
    /// announcements read: whether the session was open then.
    async fn open_lock(
        state: &DesktopState,
    ) -> (
        Arc<DesktopChatLock>,
        tokio::sync::mpsc::UnboundedReceiver<bool>,
    ) {
        // The paused clock starts near the host's own start: room to count back from it.
        tokio::time::advance(Duration::from_millis(CHAT_LOCK_IDLE_MS)).await;
        let lock = Arc::new(DesktopChatLock::open());
        lock.sync(&state.app);
        lock.set_session_for_test(true);
        let (announced, announcements) = tokio::sync::mpsc::unbounded_channel();
        let reader = Arc::downgrade(&lock);
        lock.arm_idle_close(move || {
            let lock = reader.upgrade().expect("the lock is in use");
            let open = lock
                .state
                .try_lock()
                .expect("announced with the state lock free")
                .session_open;
            let _ = announced.send(open);
        });
        // The task runs once, so its sleep counts from now.
        tokio::task::yield_now().await;
        (lock, announcements)
    }

    /// #173 R4-2: a locked group the group list omits (an archived group here, an unreadable
    /// one in the field) is still locked, in memory and in the store, after a status read.
    #[tokio::test]
    async fn a_locked_group_the_group_list_omits_keeps_its_lock() {
        let (_directory, state) = ready_state(None).await;
        state.chat_lock_set_session_for_test(true);
        let created = state
            .scoped_create_group("Friends".into(), vec![])
            .await
            .unwrap();
        let group_id = created.group.group_id;
        let key = format!("group:{group_id}");
        state.chat_lock_set(&key, true, gate("")).await.unwrap();
        let target = parse_chat_key(&key).unwrap();
        state.scoped_delete_space(group_id.clone()).await.unwrap();
        assert!(
            state
                .scoped_list_groups()
                .await
                .unwrap()
                .iter()
                .all(|group| group.group_id != group_id),
            "the group list omits the archived group"
        );

        state.chat_lock_set_session_for_test(false);
        let status = state.chat_lock_status(false).await.unwrap();

        assert!(status.locked.contains(&key));
        assert!(state.chat_lock_is_locked(target));
        let account = state
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        assert!(
            state
                .app
                .store()
                .chat_locks()
                .list(account)
                .iter()
                .any(|(row, _)| *row == target),
            "the store row is still there"
        );
    }

    /// #173 R4-1: arming from a thread outside Tokio must not panic and must leave the task
    /// already armed, which still closes the session at the limit.
    #[tokio::test(start_paused = true)]
    async fn arming_from_a_thread_without_a_runtime_keeps_the_armed_task() {
        let lock = Arc::new(DesktopChatLock::open());
        lock.set_session_for_test(true);
        let (closed, announcements) = std::sync::mpsc::channel();
        lock.arm_idle_close(move || {
            let _ = closed.send(());
        });
        let thread_lock = Arc::clone(&lock);
        std::thread::spawn(move || thread_lock.arm_idle_close(|| {}))
            .join()
            .expect("arming without a runtime must not panic");
        assert!(announcements.try_recv().is_err(), "nothing closed yet");

        tokio::time::advance(Duration::from_millis(CHAT_LOCK_IDLE_MS + 1)).await;
        tokio::task::yield_now().await;

        assert!(
            announcements.try_recv().is_ok(),
            "the earlier task still closed the session"
        );
        assert!(!lock.state().session_open);
    }

    /// #173 S3: a status read drops a row whose chat no longer exists.
    #[tokio::test]
    async fn a_status_read_drops_a_lock_for_a_chat_that_is_gone() {
        let (_directory, state) = ready_state(None).await;
        state.chat_lock_set_session_for_test(true);
        state
            .chat_lock_set(
                &chat_key(dm()),
                true,
                ChatLockGate {
                    password: None,
                    use_password: true,
                    reason: String::new(),
                },
            )
            .await
            .unwrap();
        state.chat_lock_set_session_for_test(false);
        assert_eq!(
            state.chat_lock_status(false).await.unwrap().locked,
            Vec::<String>::new()
        );
        assert!(!state.chat_lock.is_locked(&state.app, dm()));
    }

    /// #173 test 7: a process starts with the session closed, and the app lock closes it.
    #[tokio::test]
    async fn a_process_starts_with_the_session_closed_and_the_app_lock_closes_it() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        assert!(!state.chat_lock_status(false).await.unwrap().session_open);
        state.chat_lock_open(gate("gate-pass")).await.unwrap();
        assert!(state.chat_lock_status(false).await.unwrap().session_open);
        state.app_lock().unwrap();
        assert!(!state.chat_lock_status(false).await.unwrap().session_open);
        assert!(!state.chat_lock_close());
    }

    /// #173 tests 6, 9: the app password is the gate, a wrong entry keeps its retry wait, and a
    /// hidden entry reports no unread.
    #[tokio::test]
    async fn the_gate_uses_the_app_password_and_a_hidden_entry_reports_no_unread() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        let wrong = state.chat_lock_open(gate("wrong")).await.unwrap_err();
        let retry_at_ms = serde_json::to_value(&wrong).unwrap()["retryAtMs"]
            .as_u64()
            .expect("a wrong entry names its retry wait");
        // The miss's backoff runs from before its password check; a fast machine finishes that
        // check inside it, so wait it out before the right entry.
        let wait_ms = retry_at_ms.saturating_sub(now_ms());
        tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
        let session = state.chat_lock_open(gate("gate-pass")).await.unwrap();
        assert!(session.status.session_open);
        state.chat_lock_set_code(Some("kilit-1234")).await.unwrap();
        let hidden = state.chat_lock_set_entry_hidden(true).await.unwrap();
        assert!(hidden.entry_hidden);
        assert!(!hidden.status.entry_visible);
        assert_eq!(hidden.status.entry_unread, None);
        assert!(hidden.status.code_set);
    }

    /// A five-character code is refused and a six-character one is accepted.
    #[tokio::test]
    async fn a_secret_code_needs_six_characters() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state.chat_lock_open(gate("gate-pass")).await.unwrap();
        assert_eq!(
            code(state.chat_lock_set_code(Some("12345")).await.unwrap_err()),
            "chat_lock_code_invalid"
        );
        state
            .chat_lock_set_code(Some("123456"))
            .await
            .expect("six characters are enough");
    }

    /// F8: quiet time takes one miss off per full period instead of resetting, and a clock
    /// moved forward neither ends a pause nor takes misses off.
    #[test]
    fn the_throttle_decays_one_step_per_quiet_period_and_ignores_a_forward_clock() {
        let ten = hub_store::ChatLockAttempts {
            wrong: 10,
            last_wrong_ms: 1_000,
            blocked_until_ms: 1_000 + WRONG_CODE_MAX_PAUSE_MS,
        };
        // Within the pause: refused, on either clock.
        assert!(!throttle(ten, 1_000 + 60_000, 60_000).1);
        // The wall clock jumps a day ahead, the process saw a minute: still refused.
        assert!(!throttle(ten, 1_000 + 86_400_000, 60_000).1);
        assert_eq!(throttle(ten, 1_000 + 86_400_000, 60_000).0, ten);
        // One real quiet period: one miss off, so the next miss pauses the longest again.
        let (after, may_try) = throttle(ten, 1_000 + WRONG_CODE_QUIET_MS, WRONG_CODE_QUIET_MS);
        assert!(may_try);
        assert_eq!(after.wrong, 9);
        assert!(
            wrong_code_pause_ms(after.wrong + 1) > 0,
            "the next miss still pauses"
        );
    }

    /// D07: misses stored while the clock was far ahead pause the code for one pause from now
    /// once the clock is set right, not until the wall clock reaches the stored date.
    #[test]
    fn a_miss_stored_ahead_of_the_clock_pauses_from_now() {
        const NOW_MS: u64 = 1_760_000_000_000;
        let far = NOW_MS + 4 * 365 * 86_400_000;
        let ahead = hub_store::ChatLockAttempts {
            wrong: 10,
            last_wrong_ms: far,
            blocked_until_ms: far + WRONG_CODE_MAX_PAUSE_MS,
        };
        let (kept, may_try) = throttle(ahead, NOW_MS, 0);
        assert!(!may_try, "the pause still runs once");
        assert_eq!(kept.last_wrong_ms, NOW_MS);
        assert_eq!(kept.blocked_until_ms, NOW_MS + wrong_code_pause_ms(10));
        let later = NOW_MS + wrong_code_pause_ms(10);
        assert!(throttle(kept, later, wrong_code_pause_ms(10)).1);
    }

    /// The delay grows after the free misses and has a ceiling.
    #[test]
    fn wrong_code_pauses_grow_and_stop_at_the_ceiling() {
        assert_eq!(wrong_code_pause_ms(5), 0);
        assert_eq!(wrong_code_pause_ms(6), 30_000);
        assert_eq!(wrong_code_pause_ms(7), 60_000);
        assert_eq!(wrong_code_pause_ms(8), 120_000);
        assert_eq!(wrong_code_pause_ms(20), WRONG_CODE_MAX_PAUSE_MS);
    }

    /// A match opens; the sixth miss in a row pauses even a right code, and the durable throttle
    /// survives a restart with the next pause doubled.
    #[tokio::test]
    async fn the_secret_code_opens_and_its_lockout_survives_restart() {
        let (directory, state) = ready_state(Some("gate-pass")).await;
        state.chat_lock_open(gate("gate-pass")).await.unwrap();
        state.chat_lock_set_code(Some("kilit-1234")).await.unwrap();
        state.chat_lock_close();

        for _ in 0..6 {
            assert_eq!(
                code(
                    state
                        .chat_lock
                        .open_with_code(
                            &state.app,
                            "wrong",
                            1_000,
                            state.chat_lock.epoch(&state.app)
                        )
                        .await
                        .unwrap_err()
                ),
                "chat_lock_no_match"
            );
        }
        // Six misses now mean the right code waits until 31 s.
        assert_eq!(
            code(
                state
                    .chat_lock
                    .open_with_code(
                        &state.app,
                        "kilit-1234",
                        2_000,
                        state.chat_lock.epoch(&state.app)
                    )
                    .await
                    .unwrap_err()
            ),
            "chat_lock_no_match"
        );
        drop(state);
        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        // A process restart does not clear the lockout.
        assert_eq!(
            code(
                reopened
                    .chat_lock
                    .open_with_code(
                        &reopened.app,
                        "kilit-1234",
                        30_999,
                        reopened.chat_lock.epoch(&reopened.app)
                    )
                    .await
                    .unwrap_err()
            ),
            "chat_lock_no_match"
        );
        // The seventh miss doubles the next pause; the durable count is what decides.
        assert_eq!(
            code(
                reopened
                    .chat_lock
                    .open_with_code(
                        &reopened.app,
                        "wrong",
                        31_000,
                        reopened.chat_lock.epoch(&reopened.app)
                    )
                    .await
                    .unwrap_err()
            ),
            "chat_lock_no_match"
        );
        assert_eq!(
            code(
                reopened
                    .chat_lock
                    .open_with_code(
                        &reopened.app,
                        "kilit-1234",
                        31_001,
                        reopened.chat_lock.epoch(&reopened.app)
                    )
                    .await
                    .unwrap_err()
            ),
            "chat_lock_no_match"
        );
        // The pause passes on both clocks: the wall clock and this process's monotonic one.
        reopened.chat_lock.backdate_last_wrong_for_test(60_000);
        reopened
            .chat_lock
            .open_with_code(
                &reopened.app,
                "kilit-1234",
                91_000,
                reopened.chat_lock.epoch(&reopened.app),
            )
            .await
            .expect("the right code opens after the doubled pause");
        assert!(reopened.chat_lock.is_open(&reopened.app));
    }

    /// Concurrent code attempts are counted one by one: none tries a code on a miss count
    /// another attempt is about to raise, so the free misses and the pause hold under a burst.
    #[tokio::test]
    async fn concurrent_code_attempts_each_count() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state.chat_lock_open(gate("gate-pass")).await.unwrap();
        state.chat_lock_set_code(Some("kilit-1234")).await.unwrap();
        state.chat_lock_close();
        let epoch = state.chat_lock.epoch(&state.app);
        let attempt = || {
            state
                .chat_lock
                .open_with_code(&state.app, "wrong", 1_000, epoch)
        };
        let results = tokio::join!(
            attempt(),
            attempt(),
            attempt(),
            attempt(),
            attempt(),
            attempt(),
            attempt(),
            attempt(),
            attempt(),
            attempt()
        );
        for result in [
            results.0, results.1, results.2, results.3, results.4, results.5, results.6, results.7,
            results.8, results.9,
        ] {
            assert_eq!(code(result.unwrap_err()), "chat_lock_no_match");
        }
        let account = state
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let stored = state.app.store().chat_locks().attempts(account).unwrap();
        // Five free misses, the sixth counted, the rest refused by its pause.
        assert_eq!(stored.wrong, 6);
    }

    /// An app lock (or any close) while a gate is still checking opens nothing: the right code
    /// that finishes after it leaves the session closed.
    #[tokio::test]
    async fn a_close_during_a_gate_opens_nothing() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state.chat_lock_open(gate("gate-pass")).await.unwrap();
        state.chat_lock_set_code(Some("kilit-1234")).await.unwrap();
        state.chat_lock_close();
        let epoch = state.chat_lock.epoch(&state.app);
        // The app lock lands while the code is being checked.
        state.chat_lock_close();
        assert_eq!(
            code(
                state
                    .chat_lock
                    .open_with_code(&state.app, "kilit-1234", 1_000, epoch)
                    .await
                    .unwrap_err()
            ),
            "chat_lock_cancelled"
        );
        assert!(!state.chat_lock.is_open(&state.app));
        // A locked app refuses a gate before it starts.
        state.app_lock().unwrap();
        assert_eq!(
            code(
                state
                    .chat_lock_open_with_code("kilit-1234")
                    .await
                    .unwrap_err()
            ),
            "app_locked"
        );
        assert!(!state.chat_lock.is_open(&state.app));
    }

    /// #173 test 8: hiding needs a code, and a reset keeps the chats while bringing the entry back.
    #[tokio::test]
    async fn hiding_needs_a_code_and_a_reset_keeps_the_chats() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state.chat_lock_open(gate("gate-pass")).await.unwrap();
        assert_eq!(
            code(state.chat_lock_set_entry_hidden(true).await.unwrap_err()),
            "chat_lock_code_invalid"
        );
        state
            .chat_lock_set(
                &chat_key(dm()),
                true,
                ChatLockGate {
                    password: None,
                    use_password: true,
                    reason: String::new(),
                },
            )
            .await
            .unwrap();
        state.chat_lock_set_code(Some("kilit-1234")).await.unwrap();
        state.chat_lock_set_entry_hidden(true).await.unwrap();
        let reset = state.chat_lock_reset_code(gate("gate-pass")).await.unwrap();
        assert!(!reset.code_set);
        assert!(reset.entry_visible);
        assert_eq!(
            state.chat_lock.settings(&state.app).code,
            None,
            "the code is cleared, the lock row stays"
        );
        assert!(state.chat_lock.is_locked(&state.app, dm()));
    }

    /// #173 test 10: without a platform prompt left, removing the app password unlocks chats.
    #[tokio::test]
    async fn removing_the_app_password_without_a_platform_prompt_unlocks_the_chats() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state
            .chat_lock_set(&chat_key(dm()), true, gate("gate-pass"))
            .await
            .unwrap();
        assert!(state.chat_lock.is_locked(&state.app, dm()));
        if crate::presence::available().await {
            return;
        }
        state
            .app_password_remove("gate-pass".to_owned())
            .await
            .unwrap();
        assert!(!state.chat_lock.is_locked(&state.app, dm()));
        assert!(!state.chat_lock_status(false).await.unwrap().entry_visible);
    }

    /// DI-1: the Storage commands refuse a locked chat while its session is closed.
    #[tokio::test]
    async fn storage_refuses_a_locked_chat_while_the_session_is_closed() {
        let (_directory, state) = ready_state(Some("gate-pass")).await;
        state
            .chat_lock_set(&chat_key(dm()), true, gate("gate-pass"))
            .await
            .unwrap();
        state.chat_lock_close();
        assert!(state.chat_lock_blocks(dm()));
        let result = state
            .storage_unshare(crate::state::StorageUnshareInput {
                kind: "chat".to_owned(),
                key: format!("dm:{}", crate::state::encode_id(&[7; 32])),
                unshared: true,
            })
            .await;
        assert_eq!(result, Err("chat_locked"));
    }
}
