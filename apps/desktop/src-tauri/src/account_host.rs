//! The one managed holder of the open desktop account.
//!
//! A command asks for [`Active`] instead of `State<'_, DesktopState>`; a remaining app-level
//! lookup goes through [`current`] and does nothing when no account is open. Later slices
//! replace the open account in this holder without restarting the process.

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use hub_core::sync::LockExt;
use tauri::{AppHandle, Manager, Runtime};

use crate::commands::CommandError;
use crate::startup_recovery::DesktopStartup;
use crate::state::{DesktopStartupFailure, DesktopState};

/// Managed once, in setup. The only thing that knows which account is open.
pub(crate) struct AccountHost {
    current: RwLock<Phase>,
    /// The session the page is bound to; 0 while no page is bound.
    ui_session: AtomicU64,
}

enum Phase {
    /// The process started and the first open has not ended.
    Opening,
    Ready(Arc<AccountRuntime>),
    /// The open failed; `retry_startup_open` may replace it.
    Failed,
}

/// One open account: its state and every task that serves it.
pub(crate) struct AccountRuntime {
    state: Arc<DesktopState>,
    tasks: Mutex<Vec<(&'static str, tauri::async_runtime::JoinHandle<()>)>>,
    services_started: AtomicBool,
}

impl AccountRuntime {
    fn new(state: Arc<DesktopState>) -> Self {
        Self {
            state,
            tasks: Mutex::new(Vec::new()),
            services_started: AtomicBool::new(false),
        }
    }

    /// The account this runtime serves.
    pub(crate) fn state(&self) -> &Arc<DesktopState> {
        &self.state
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

impl AccountHost {
    pub(crate) const fn new() -> Self {
        Self {
            current: RwLock::new(Phase::Opening),
            ui_session: AtomicU64::new(0),
        }
    }

    /// Makes `state` the open account and answers the runtime every account task starts through.
    pub(crate) fn install(&self, state: DesktopState) -> Arc<AccountRuntime> {
        let session = state.event_session_id();
        let runtime = Arc::new(AccountRuntime::new(Arc::new(state)));
        self.ui_session.store(session, Ordering::Release);
        *self.write() = Phase::Ready(Arc::clone(&runtime));
        runtime
    }

    /// The session the page is bound to; 0 while no page is bound.
    pub(crate) fn ui_session(&self) -> u64 {
        self.ui_session.load(Ordering::Acquire)
    }

    /// Moves the page's binding, as a swap does; a test binds a number directly.
    #[cfg(test)]
    pub(crate) fn set_ui_session_for_test(&self, session: u64) {
        self.ui_session.store(session, Ordering::Release);
    }

    /// Records that the open attempt failed.
    pub(crate) fn fail(&self) {
        *self.write() = Phase::Failed;
    }

    /// The open account; `None` while the first open runs or after it failed.
    pub(crate) fn current(&self) -> Option<Arc<DesktopState>> {
        self.current_runtime()
            .map(|runtime| Arc::clone(runtime.state()))
    }

    /// The open account's runtime; `None` while the first open runs or after it failed.
    pub(crate) fn current_runtime(&self) -> Option<Arc<AccountRuntime>> {
        match &*self.read() {
            Phase::Ready(runtime) => Some(Arc::clone(runtime)),
            Phase::Opening | Phase::Failed => None,
        }
    }

    pub(crate) fn active(&self) -> Option<Active> {
        let runtime = self.current_runtime()?;
        let state = Arc::clone(runtime.state());
        Some(Active { state, runtime })
    }

    /// The lock is held only to read or replace the phase, never across an await.
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Phase> {
        self.current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Phase> {
        self.current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Default for AccountHost {
    fn default() -> Self {
        Self::new()
    }
}

/// What a command takes instead of `State<'_, DesktopState>`: the account that is open now and
/// the runtime every task it starts belongs to.
pub(crate) struct Active {
    state: Arc<DesktopState>,
    runtime: Arc<AccountRuntime>,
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
            return Err(
                CommandError::from_code(failure_code(state.try_get::<DesktopStartup>())).into(),
            );
        };
        host.active().ok_or_else(|| {
            CommandError::from_code(failure_code(state.try_get::<DesktopStartup>())).into()
        })
    }
}

/// The account that is open now, for an app-level lookup that can do nothing without one.
pub(crate) fn current<R: Runtime>(app: &AppHandle<R>) -> Option<Arc<DesktopState>> {
    app.try_state::<AccountHost>()
        .and_then(|host| host.current())
}

/// The open account's runtime, for an app-level lookup that can do nothing without one.
pub(crate) fn current_runtime<R: Runtime>(app: &AppHandle<R>) -> Option<Arc<AccountRuntime>> {
    app.try_state::<AccountHost>()
        .and_then(|host| host.current_runtime())
}

/// The code a command answers while no account is open: the startup failure's code, else the
/// store's. It is what `commands::opened_state` answered before the holder existed.
pub(crate) fn failure_code(startup: Option<tauri::State<'_, DesktopStartup>>) -> &'static str {
    startup
        .and_then(|startup| startup.failure())
        .map_or("store_unavailable", DesktopStartupFailure::code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn open_state(root: &Path) -> DesktopState {
        DesktopState::open(Some(&root.join("store"))).unwrap()
    }

    #[test]
    fn opening_and_failed_answer_no_current_account() {
        let host = AccountHost::new();
        assert!(host.current().is_none());
        host.fail();
        assert!(host.current().is_none());
    }

    #[test]
    fn install_makes_the_same_shared_state_current() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::new();
        let runtime = host.install(open_state(root.path()));
        let current = host.current().unwrap();
        assert!(Arc::ptr_eq(runtime.state(), &current));
    }

    #[test]
    fn install_binds_the_page_to_the_installed_session() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::new();
        let runtime = host.install(open_state(root.path()));
        assert_eq!(host.ui_session(), runtime.state().event_session_id());
    }

    #[test]
    fn active_derefs_to_the_installed_state() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::new();
        let runtime = host.install(open_state(root.path()));
        let active = host.active().unwrap();
        assert!(std::ptr::eq(&*active, &**runtime.state()));
        assert!(Arc::ptr_eq(active.runtime(), &runtime));
    }

    #[test]
    fn a_spawned_task_is_listed() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::new();
        let runtime = host.install(open_state(root.path()));
        runtime.spawn("probe", std::future::pending());
        assert_eq!(runtime.task_names(), vec!["probe"]);
    }

    #[test]
    fn a_finished_task_leaves_the_list_at_the_next_spawn() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::new();
        let runtime = host.install(open_state(root.path()));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn("one-shot", async move {
            let _ = done_tx.send(());
        });
        done_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while runtime
            .tasks
            .lock_unpoisoned()
            .iter()
            .any(|(_, task)| !task.inner().is_finished())
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        runtime.spawn("probe", std::future::pending());
        assert_eq!(runtime.task_names(), vec!["probe"]);
    }

    #[test]
    fn stop_tasks_ends_a_task_that_waits_forever() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::new();
        let runtime = host.install(open_state(root.path()));
        runtime.spawn("waiting", std::future::pending());
        let still_running = tauri::async_runtime::block_on(
            runtime.stop_tasks(tokio::time::Instant::now() + std::time::Duration::from_secs(5)),
        );
        assert!(still_running.is_empty(), "{still_running:?}");
    }

    #[test]
    fn stop_tasks_names_a_task_stuck_in_a_blocking_section() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::new();
        let runtime = host.install(open_state(root.path()));
        let (entered, is_entered) = std::sync::mpsc::channel();
        runtime.spawn("blocked", async move {
            entered.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
        });
        is_entered.recv().unwrap();
        let still_running = tauri::async_runtime::block_on(
            runtime.stop_tasks(tokio::time::Instant::now() + std::time::Duration::from_millis(20)),
        );
        assert_eq!(still_running, vec!["blocked"]);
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
        const ALLOWED: [(&str, &str); 3] = [
            ("startup_recovery.rs", "startup-phase is app-level"),
            ("update_commands.rs", "the updater's progress is app-level"),
            ("runtime_e2e.rs", "the runtime-e2e test hook is app-level"),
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
        const ALLOWED: [(&str, &str); 9] = [
            ("account_host.rs", "the runtime itself"),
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
            ("runtime_e2e.rs", "the runtime-e2e test hook"),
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
}
