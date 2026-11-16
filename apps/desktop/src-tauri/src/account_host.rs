//! The one managed holder of the open desktop account.
//!
//! A command asks for [`Active`] instead of `State<'_, DesktopState>`; every lookup outside a
//! command goes through [`current`] or [`required`]. Later slices replace the open account in
//! this holder without restarting the process.

use std::sync::{Arc, RwLock};

use tauri::{AppHandle, Manager, Runtime};

use crate::commands::CommandError;
use crate::startup_recovery::DesktopStartup;
use crate::state::{DesktopStartupFailure, DesktopState};

/// Managed once, in setup. The only thing that knows which account is open.
pub(crate) struct AccountHost {
    current: RwLock<Phase>,
}

enum Phase {
    /// The process started and the first open has not ended.
    Opening,
    Ready(Arc<DesktopState>),
    /// The open failed; `retry_startup_open` may replace it.
    Failed,
}

impl AccountHost {
    pub(crate) const fn new() -> Self {
        Self {
            current: RwLock::new(Phase::Opening),
        }
    }

    /// Makes `state` the open account and answers the shared handle the commands use.
    pub(crate) fn install(&self, state: DesktopState) -> Arc<DesktopState> {
        let state = Arc::new(state);
        *self.write() = Phase::Ready(Arc::clone(&state));
        state
    }

    /// Records that the open attempt failed.
    pub(crate) fn fail(&self) {
        *self.write() = Phase::Failed;
    }

    /// The open account; `None` while the first open runs or after it failed.
    pub(crate) fn current(&self) -> Option<Arc<DesktopState>> {
        match &*self.read() {
            Phase::Ready(state) => Some(Arc::clone(state)),
            Phase::Opening | Phase::Failed => None,
        }
    }

    pub(crate) fn active(&self) -> Option<Active> {
        self.current().map(Active)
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

/// What a command takes instead of `State<'_, DesktopState>`: the account that is open now.
pub(crate) struct Active(Arc<DesktopState>);

impl std::ops::Deref for Active {
    type Target = DesktopState;

    fn deref(&self) -> &Self::Target {
        &self.0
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

/// The account that is open now. Panics when none is, as Tauri's `state()` did before the
/// holder existed. This is a bridge for this slice only: H1 deletes it.
pub(crate) fn required<R: Runtime>(app: &AppHandle<R>) -> Arc<DesktopState> {
    current(app).unwrap_or_else(|| panic!("no desktop account is open"))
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
        let installed = host.install(open_state(root.path()));
        let current = host.current().unwrap();
        assert!(Arc::ptr_eq(&installed, &current));
    }

    #[test]
    fn active_derefs_to_the_installed_state() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::new();
        let installed = host.install(open_state(root.path()));
        let active = host.active().unwrap();
        assert!(std::ptr::eq(&*active, &*installed));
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
