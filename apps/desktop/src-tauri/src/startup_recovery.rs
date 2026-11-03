//! A start whose desktop state did not open (R-DESK-3). Every open error becomes a
//! [`DesktopStartupFailure`] with a stable code, logged in full first so "Save logs" holds it, and
//! the window opens on the startup error screen, which `get_app_snapshot` feeds that code. Setup
//! never fails for it: Tauri would end the process with no window and no word.
//!
//! The screen offers two ways forward:
//!
//! - `retry_startup_open` opens the state again in this process. Once it opens, everything setup
//!   starts after a good open starts too (`start_services` in `lib.rs`).
//! - `move_data_aside_and_restart`, for a damaged store or one another build's schema wrote
//!   ([`DesktopStartupFailure::allows_fresh_start`]): renames the data folder to a sibling named
//!   after the time, deletes nothing, and restarts the app. The next start creates an empty
//!   folder where it was, so the person lands in onboarding and restores from their words.
//!
//! The open runs on the blocking pool, never on the event loop's thread: opening the store reads
//! and may repair the database, which can take long on a slow disk.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde::Serialize;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex as AsyncMutex;

use crate::state::{DesktopStartupFailure, DesktopState};

/// How many siblings a move tries when the time-named one is taken.
const MOVE_ASIDE_ATTEMPTS: u32 = 100;

pub(crate) static PHASE_APP: OnceLock<AppHandle> = OnceLock::new();
static OPTIMIZING: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub(crate) fn get_startup_phase() -> Option<&'static str> {
    OPTIMIZING
        .load(Ordering::Acquire)
        .then_some("optimizing_storage")
}

pub(crate) fn set_startup_phase(active: bool) {
    if OPTIMIZING.swap(active, Ordering::AcqRel) != active
        && let Some(app) = PHASE_APP.get()
    {
        let _ = app.emit("startup-phase", get_startup_phase());
    }
}

/// What a later open needs, and why the last one failed.
pub(crate) struct DesktopStartup {
    data_dir: Mutex<Option<PathBuf>>,
    resource_dir: Option<PathBuf>,
    failure: Mutex<Option<DesktopStartupFailure>>,
    #[cfg(target_os = "ios")]
    backup_exclusion_failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// One open or move at a time: a double click never opens the store twice.
    pub(crate) busy: AsyncMutex<()>,
    pub(crate) initial_open_done: tokio::sync::watch::Sender<bool>,
    #[cfg(test)]
    pub(crate) open_gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl DesktopStartup {
    pub(crate) fn new(data_dir: Option<PathBuf>, resource_dir: Option<PathBuf>) -> Self {
        Self {
            data_dir: Mutex::new(data_dir),
            resource_dir,
            failure: Mutex::new(None),
            #[cfg(target_os = "ios")]
            backup_exclusion_failed: Default::default(),
            busy: AsyncMutex::new(()),
            initial_open_done: tokio::sync::watch::channel(false).0,
            #[cfg(test)]
            open_gate: Mutex::new(None),
        }
    }

    /// Initial IPC reads wait without blocking setup or exposing a half-open state.
    pub(crate) async fn wait_for_open(&self) {
        let mut done = self.initial_open_done.subscribe();
        let _ = done.wait_for(|done| *done).await;
    }

    /// Why the state is not open; `None` once it is (or before the first open ended).
    pub(crate) fn failure(&self) -> Option<DesktopStartupFailure> {
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_failure(&self, failure: Option<DesktopStartupFailure>) {
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = failure;
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn backup_exclusion_failed(&self) -> bool {
        self.backup_exclusion_failed
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Opens the desktop state on the blocking pool; a failure is logged and recorded.
    pub(crate) async fn open(&self) -> Result<DesktopState, DesktopStartupFailure> {
        let data_dir = self
            .data_dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let resource_dir = self.resource_dir.clone();
        #[cfg(target_os = "ios")]
        let backup_exclusion_failed = self.backup_exclusion_failed.clone();
        #[cfg(test)]
        let open_gate = self
            .open_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let opened = tauri::async_runtime::spawn_blocking(move || {
            #[cfg(test)]
            if let Some(gate) = open_gate {
                let _ = gate.recv();
            }
            #[cfg(target_os = "ios")]
            if let Some(path) = data_dir.as_deref() {
                let protected = crate::ios_backup::prepare_data_dir(
                    path,
                    crate::ios_backup::exclude_from_backup,
                )
                .map_err(|error| {
                    tracing::error!(%error, "iOS data directory could not be created");
                    DesktopStartupFailure::StoreIo
                })?;
                backup_exclusion_failed.store(!protected, std::sync::atomic::Ordering::Relaxed);
                if !protected {
                    tracing::warn!(
                        code = "ios_backup_exclusion_failed",
                        "iOS backup protection failed; continuing startup with a visible warning"
                    );
                }
            }
            let open = DesktopState::open_runtime(data_dir.as_deref(), resource_dir.as_deref());
            tauri::async_runtime::block_on(open).map_err(|error| {
                let failure = DesktopStartupFailure::from_open_error(&error);
                tracing::error!(
                    code = failure.code(),
                    error = %error,
                    detail = ?error,
                    "desktop state did not open"
                );
                failure
            })
        })
        .await
        .unwrap_or_else(|error| {
            // The open panicked: the join error carries its message.
            tracing::error!(%error, "desktop state open did not finish");
            Err(DesktopStartupFailure::StoreOpen)
        });
        set_startup_phase(false); // Also clear a phase left by an open worker panic.
        self.set_failure(opened.as_ref().err().copied());
        opened
    }
}

/// A refused startup command: `{ code }`, as every command error.
#[derive(Debug, Serialize)]
pub struct StartupCommandError {
    code: &'static str,
}

impl StartupCommandError {
    const fn new(code: &'static str) -> Self {
        Self { code }
    }
}

/// The startup record setup manages; an async command can arrive while setup still runs.
fn managed_startup(
    app: &AppHandle,
) -> Result<tauri::State<'_, DesktopStartup>, StartupCommandError> {
    app.try_state::<DesktopStartup>()
        .ok_or(StartupCommandError::new("store_unavailable"))
}

/// Opens the desktop state again after a failed start, without restarting the process. Answers
/// at once when it is open already; a failure answers its code, which `get_app_snapshot` reports
/// from then on.
#[tauri::command]
pub async fn retry_startup_open(app: AppHandle) -> Result<(), StartupCommandError> {
    let startup = managed_startup(&app)?;
    startup.wait_for_open().await;
    let _busy = startup.busy.lock().await;
    if app.try_state::<DesktopState>().is_some() {
        return Ok(());
    }
    let state = startup
        .open()
        .await
        .map_err(|failure| StartupCommandError::new(failure.code()))?;
    app.manage(state);
    crate::start_services(&app);
    tracing::info!("desktop state opened on retry");
    Ok(())
}

/// Moves the data folder aside and restarts the app (see the module doc). Refused unless the
/// state is not open and its failure allows a fresh start; the folder is renamed, never deleted.
#[tauri::command]
pub async fn move_data_aside_and_restart(app: AppHandle) -> Result<(), StartupCommandError> {
    let startup = managed_startup(&app)?;
    let _busy = startup.busy.lock().await;
    if app.try_state::<DesktopState>().is_some()
        || !startup
            .failure()
            .is_some_and(DesktopStartupFailure::allows_fresh_start)
    {
        return Err(StartupCommandError::new("startup_fresh_start_unavailable"));
    }
    let data_dir = startup
        .data_dir
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let moved = tauri::async_runtime::spawn_blocking(move || {
        let data_dir = match data_dir {
            Some(data_dir) => data_dir,
            None => hub_store::DataDir::resolve(None)
                .map_err(|error| io::Error::other(error.to_string()))?
                .path()
                .to_path_buf(),
        };
        move_data_aside(&data_dir, unix_seconds())
    })
    .await;
    match moved {
        Ok(Ok(target)) => {
            tracing::warn!(to = %target.display(), "data folder moved aside; restarting");
            // As the deadhand's restart: the answer never comes, so the screen stays busy.
            app.request_restart();
            std::future::pending().await
        }
        Ok(Err(error)) => {
            tracing::error!(%error, "data folder could not be moved aside");
            Err(StartupCommandError::new("startup_fresh_start_failed"))
        }
        Err(error) => {
            tracing::error!(%error, "data folder move did not finish");
            Err(StartupCommandError::new("startup_fresh_start_failed"))
        }
    }
}

/// Renames `data_dir` to a sibling named after it and `seconds` (`yappers` becomes
/// `yappers.moved-20261006-141320`; a taken name tries `-2`, `-3` and on), and answers the new
/// path. Nothing is deleted, and an existing sibling is never replaced.
fn move_data_aside(data_dir: &Path, seconds: u64) -> io::Result<PathBuf> {
    let (Some(parent), Some(name)) = (data_dir.parent(), data_dir.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let stamp = moved_aside_stamp(seconds);
    for attempt in 1..=MOVE_ASIDE_ATTEMPTS {
        let mut sibling = OsString::from(name);
        sibling.push(format!(".moved-{stamp}"));
        if attempt > 1 {
            sibling.push(format!("-{attempt}"));
        }
        let target = parent.join(sibling);
        match fs::symlink_metadata(&target) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::rename(data_dir, &target)?;
                return Ok(target);
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn moved_aside_stamp(seconds: u64) -> String {
    crate::save_file_commands::Utc::of(seconds).file_stamp()
}

/// The mobile builds have no file stamp: the Unix time names the folder.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn moved_aside_stamp(seconds: u64) -> String {
    seconds.to_string()
}

fn unix_seconds() -> u64 {
    hub_core::time::unix_now_ms_saturating() / 1_000
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-09-21 14:13:20 UTC.
    const MOVED_AT: u64 = 1_790_000_000;

    #[cfg(windows)]
    #[test]
    fn a_read_only_database_can_be_moved_aside_and_replaced() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("read-only-store");
        drop(DesktopState::open(Some(&data)).unwrap());
        let database = data.join("hub.redb");
        let writable = fs::metadata(&database).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&database, read_only).unwrap();
        let error = DesktopState::open(Some(&data)).err().unwrap();
        let failure = DesktopStartupFailure::from_open_error(&error);
        assert_eq!(failure, DesktopStartupFailure::StoreIo);
        assert!(failure.allows_fresh_start());
        let moved = move_data_aside(&data, MOVED_AT).unwrap();
        let state = DesktopState::open(Some(&data)).unwrap();
        assert_eq!(
            serde_json::to_value(state.snapshot().unwrap()).unwrap()["backend"]["storeOpen"],
            true
        );
        drop(state);
        fs::set_permissions(moved.join("hub.redb"), writable).unwrap();
    }

    #[test]
    fn a_data_folder_moves_to_a_time_named_sibling_with_everything_in_it() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        fs::create_dir_all(data_dir.join("vault")).unwrap();
        fs::write(data_dir.join("vault").join("identity"), b"fixture").unwrap();

        let moved = move_data_aside(&data_dir, MOVED_AT).unwrap();

        assert_eq!(moved, root.path().join("yappers.moved-20260921-141320"));
        assert!(!data_dir.exists());
        assert_eq!(
            fs::read(moved.join("vault").join("identity")).unwrap(),
            b"fixture"
        );
    }

    #[test]
    fn a_taken_sibling_is_kept_and_the_move_takes_the_next_name() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        fs::create_dir(&data_dir).unwrap();
        let taken = root.path().join("yappers.moved-20260921-141320");
        fs::create_dir(&taken).unwrap();
        fs::write(taken.join("kept"), b"earlier").unwrap();

        let moved = move_data_aside(&data_dir, MOVED_AT).unwrap();

        assert_eq!(moved, root.path().join("yappers.moved-20260921-141320-2"));
        assert_eq!(fs::read(taken.join("kept")).unwrap(), b"earlier");
        assert!(!data_dir.exists());
    }

    #[test]
    fn a_missing_data_folder_is_not_moved() {
        let root = tempfile::tempdir().unwrap();
        let error = move_data_aside(&root.path().join("yappers"), MOVED_AT).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
