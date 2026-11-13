//! Startup recovery for unreadable data (R-DESK-3). Every open error becomes a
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
    ffi::{OsStr, OsString},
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
const FRESH_START_MARKER: &str = ".start-fresh-confirmed";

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
    /// T2: a device-vault failure found after the state was managed. It is reported by
    /// `get_app_snapshot` while the state itself stays managed, so Retry can check again.
    vault_failure: Mutex<Option<DesktopStartupFailure>>,
    #[cfg(target_os = "ios")]
    backup_exclusion_failed: std::sync::atomic::AtomicBool,
    /// One open or move at a time: a double click never opens the store twice.
    pub(crate) busy: AsyncMutex<()>,
    pub(crate) initial_open_done: tokio::sync::watch::Sender<bool>,
    /// T2: `start_services` runs once, whichever path turned the state ready.
    services_started: AtomicBool,
    #[cfg(test)]
    pub(crate) open_gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl DesktopStartup {
    pub(crate) fn new(data_dir: Option<PathBuf>, resource_dir: Option<PathBuf>) -> Self {
        Self {
            data_dir: Mutex::new(data_dir),
            resource_dir,
            failure: Mutex::new(None),
            vault_failure: Mutex::new(None),
            #[cfg(target_os = "ios")]
            backup_exclusion_failed: Default::default(),
            busy: AsyncMutex::new(()),
            initial_open_done: tokio::sync::watch::channel(false).0,
            services_started: AtomicBool::new(false),
            #[cfg(test)]
            open_gate: Mutex::new(None),
        }
    }

    /// Initial IPC reads wait without blocking setup or exposing a half-open state.
    pub(crate) async fn wait_for_open(&self) {
        let mut done = self.initial_open_done.subscribe();
        let _ = done.wait_for(|done| *done).await;
    }

    /// The open failure, or a managed vault proven unreadable by an authenticated unlock.
    pub(crate) fn failure(&self) -> Option<DesktopStartupFailure> {
        self.vault_failure()
            .or(*self.failure.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The device-vault failure found after the state was managed, if any (T2).
    pub(crate) fn vault_failure(&self) -> Option<DesktopStartupFailure> {
        *self
            .vault_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn record_unlock_failure(&self, error: &crate::state::DesktopStateError) {
        if matches!(
            error,
            crate::state::DesktopStateError::AppLock(
                crate::state::AppLockErrorKind::UnreadablePayload
            )
        ) {
            self.set_failure(Some(DesktopStartupFailure::StoreCorrupt));
        }
    }

    pub(crate) fn set_failure(&self, failure: Option<DesktopStartupFailure>) {
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = failure;
    }

    /// T2: checks a managed state's device vault, with its own deadline (see
    /// [`DesktopState::device_vault_check`]), and records what that means for the start.
    pub(crate) async fn check_device_vault(
        &self,
        state: &DesktopState,
    ) -> Option<DesktopStartupFailure> {
        let failure = state.device_vault_check().await;
        *self
            .vault_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = failure;
        failure
    }

    /// Runs the setup-after-open work once; a Retry that succeeds runs it too.
    pub(crate) fn start_services_once(&self, app: &AppHandle) {
        if !self.services_started.swap(true, Ordering::AcqRel) {
            crate::start_services(app);
        }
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
        #[cfg(target_os = "ios")]
        if let Ok(state) = &opened {
            self.backup_exclusion_failed
                .store(state.backup_exclusion_failed, Ordering::Relaxed);
        }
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
    if let Some(state) = app.try_state::<DesktopState>() {
        // T2: the vault check ran after the state was managed; Retry runs it again.
        if let Some(failure) = startup.check_device_vault(&state).await {
            return Err(StartupCommandError::new(failure.code()));
        }
        startup.start_services_once(&app);
        return Ok(());
    }
    let state = startup
        .open()
        .await
        .map_err(|failure| StartupCommandError::new(failure.code()))?;
    app.manage(state);
    startup.start_services_once(&app);
    tracing::info!("desktop state opened on retry");
    Ok(())
}

/// Moves the data folder aside and restarts the app (see the module doc). Refused unless the
/// failure allows a fresh start. An authenticated unreadable vault restarts before the move,
/// so the next process has no managed database handles. Nothing is deleted.
#[tauri::command]
pub async fn move_data_aside_and_restart(app: AppHandle) -> Result<(), StartupCommandError> {
    let startup = managed_startup(&app)?;
    let _busy = startup.busy.lock().await;
    let managed = app.try_state::<DesktopState>().is_some();
    if (managed && startup.failure() != Some(DesktopStartupFailure::StoreCorrupt))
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
        if managed {
            // Restart closes every managed store handle before the next process moves the folder.
            fs::File::create(data_dir.join(FRESH_START_MARKER))?.sync_all()?;
            Ok(None)
        } else {
            move_aside_for_fresh_start(&data_dir, unix_seconds()).map(Some)
        }
    })
    .await;
    match moved {
        Ok(Ok(target)) => {
            tracing::warn!(
                moved = target.is_some(),
                "confirmed fresh start; restarting"
            );
            // As the deadhand's restart: the answer never comes, so the screen stays busy.
            crate::restart_app(&app).await;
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

pub(crate) fn finish_pending_fresh_start(data_dir: &Path) -> io::Result<()> {
    match fs::metadata(data_dir.join(FRESH_START_MARKER)) {
        Ok(_) => {
            let moved = move_data_aside(data_dir, unix_seconds())?;
            fs::remove_file(moved.join(FRESH_START_MARKER))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// D1: moves the data folder aside after releasing the process's log files; when the move fails
/// the process continues, so its logs are reopened on the folder that stayed.
fn move_aside_for_fresh_start(data_dir: &Path, seconds: u64) -> io::Result<PathBuf> {
    crate::log_capture::release();
    match move_path_aside(data_dir, seconds) {
        Ok(moved) => Ok(moved),
        Err(error) => {
            if crate::log_capture::persist(data_dir).is_err() {
                tracing::warn!("persistent logs could not be reopened after a refused fresh start");
            }
            Err(error)
        }
    }
}

/// Renames `data_dir` to a sibling named after it and `seconds` (`yappers` becomes
/// `yappers.moved-20261006-141320`; a taken name tries `-2`, `-3` and on), and answers the new
/// path. Nothing is deleted, and an existing sibling is never replaced. A deadhand wipe deletes
/// these siblings with the data folder: keep the name `hub_app::is_moved_aside_name` accepts.
fn move_data_aside(data_dir: &Path, seconds: u64) -> io::Result<PathBuf> {
    move_path_aside(data_dir, seconds)
}

/// [`move_data_aside`] for any folder, such as the content store (D4): the same sibling name
/// shape, prefix and stamp.
pub(crate) fn move_path_aside(path: &Path, seconds: u64) -> io::Result<PathBuf> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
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
                fs::rename(path, &target)?;
                return Ok(target);
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// Keeps at most `keep` moved-aside folders for `base` in `parent`, named
/// `<base>.moved-<stamp>` (see [`move_path_aside`]), deleting the older ones. Only real
/// directories are deleted: a link or junction with an app-created name is left alone, never
/// followed. Best effort: a folder that cannot be listed or deleted is logged.
pub(crate) fn expire_moved_aside(parent: &Path, base: &OsStr, keep: usize) {
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::debug!(%error, "moved-aside folders could not be listed for expiry");
            return;
        }
    };
    let mut moved = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        if !hub_app::is_moved_aside_name(base, &name) {
            continue;
        }
        let path = entry.path();
        match fs::symlink_metadata(&path) {
            Ok(metadata) if is_real_directory(&metadata) => moved.push((name, path)),
            Ok(_) => tracing::warn!("a moved-aside name is not a real folder; left alone"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "a moved-aside folder could not be read");
            }
        }
    }
    moved.sort_by(|left, right| left.0.cmp(&right.0));
    let excess = moved.len().saturating_sub(keep);
    for (_, path) in moved.into_iter().take(excess) {
        match fs::remove_dir_all(&path) {
            Ok(()) => {
                tracing::info!(path = %path.display(), "an old moved-aside folder was deleted")
            }
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "an old moved-aside folder could not be deleted")
            }
        }
    }
}

/// A real directory, not a symlink or a Windows junction: deletions never follow links.
fn is_real_directory(metadata: &fs::Metadata) -> bool {
    let file_type = metadata.file_type();
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        file_type.is_dir() && !file_type.is_symlink() && !file_type.is_symlink_dir()
    }
    #[cfg(not(windows))]
    {
        file_type.is_dir() && !file_type.is_symlink()
    }
}

/// Keeps at most the last two Start-fresh folders beside `data_dir`, and the last two moved-aside
/// content stores inside it (D4).
pub(crate) fn expire_old_moved_aside(data_dir: &Path) {
    if let (Some(parent), Some(name)) = (data_dir.parent(), data_dir.file_name()) {
        expire_moved_aside(parent, name, 2);
    }
    expire_moved_aside(data_dir, OsStr::new("content-blobs"), 2);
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

    #[test]
    fn only_an_authenticated_unreadable_payload_enables_managed_recovery() {
        use crate::state::{AppLockErrorKind, DesktopStateError};
        let directory = tempfile::tempdir().unwrap();
        let startup = DesktopStartup::new(Some(directory.path().to_path_buf()), None);
        startup.record_unlock_failure(&DesktopStateError::AppLock(AppLockErrorKind::Wrong {
            retry_at_ms: 250,
        }));
        assert_eq!(startup.failure(), None);
        startup.record_unlock_failure(&DesktopStateError::AppLock(
            AppLockErrorKind::UnreadablePayload,
        ));
        assert_eq!(startup.failure(), Some(DesktopStartupFailure::StoreCorrupt));
    }

    #[tokio::test]
    async fn a_pending_wipe_takes_precedence_over_a_confirmed_fresh_start() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("store");
        let app = hub_app::HubApp::open(Some(&data)).unwrap();
        fs::write(data.join(FRESH_START_MARKER), []).unwrap();
        fs::write(data.join("private-probe"), b"must be wiped").unwrap();
        app.begin_deadhand_wipe().await.unwrap();
        drop(app);
        let state = DesktopState::open_runtime_with_options(
            Some(&data),
            true,
            hub_net::EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .unwrap();
        assert!(state.deadhand_wiped_at_start());
        assert!(!data.join("private-probe").exists());
        assert!(!data.join(FRESH_START_MARKER).exists());
        assert_eq!(
            fs::read_dir(root.path()).unwrap().count(),
            1,
            "no archive bypasses the wipe"
        );
    }

    #[test]
    fn confirmed_managed_recovery_moves_data_only_after_the_store_closes() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("store");
        let state = DesktopState::open(Some(&data)).unwrap();
        fs::File::create(data.join(FRESH_START_MARKER))
            .unwrap()
            .sync_all()
            .unwrap();
        assert!(data.join("hub.redb").exists());
        drop(state);
        // Match Ready: release the startup guard before consuming the reset request.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let guard = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(data.join(crate::single_instance::STARTUP_LOCK_FILE))
            .unwrap();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        guard.lock().unwrap();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        drop(guard);
        finish_pending_fresh_start(&data).unwrap();
        assert!(!data.exists());
        let moved = fs::read_dir(root.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(moved.join("hub.redb").exists());
        assert!(!moved.join(FRESH_START_MARKER).exists());
        let fresh = DesktopState::open(Some(&data)).unwrap();
        finish_pending_fresh_start(&data).unwrap();
        assert!(!data.join(FRESH_START_MARKER).exists());
        drop(fresh);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }

    /// Item 12: only the newest two moved-aside folders stay; older ones go by their app-created
    /// name, and a look-alike or a file is never touched.
    #[test]
    fn only_the_newest_two_moved_aside_folders_stay() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("yappers");
        fs::create_dir_all(&data).unwrap();
        for stamp in ["1790000001", "1790000002", "1790000003", "1790000004"] {
            fs::create_dir_all(root.path().join(format!("yappers.moved-{stamp}"))).unwrap();
        }
        fs::create_dir_all(root.path().join("yappers.moved-backup")).unwrap();
        fs::write(root.path().join("yappers.moved-1790000000"), b"a file").unwrap();

        expire_moved_aside(root.path(), std::ffi::OsStr::new("yappers"), 2);

        let names = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            names,
            [
                "yappers",
                "yappers.moved-1790000003",
                "yappers.moved-1790000004",
                "yappers.moved-1790000000",
                "yappers.moved-backup",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect()
        );
    }

    /// 2026-09-21 14:13:20 UTC.
    const MOVED_AT: u64 = 1_790_000_000;

    /// D1: a Windows Start fresh from the error screen moves the data folder after a real
    /// `open_runtime` left its log files open in this process. Without the release the rename
    /// fails on `logs/app.log`.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_runtime_open_releases_its_logs_before_fresh_start_moves_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("store");
        let state = DesktopState::open_runtime_with_options(
            Some(&data),
            true,
            hub_net::EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .unwrap();
        drop(state);
        assert!(data.join("logs").join("app.log").is_file());

        let moved = move_aside_for_fresh_start(&data, MOVED_AT).unwrap();

        assert!(!data.exists());
        assert!(moved.join("logs").join("app.log").is_file());
        assert!(moved.join("hub.redb").exists());
        crate::log_capture::release();
    }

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

    /// The deadhand wipe finds the folders this moves aside by their name: every name this
    /// makes is one the wipe recognizes.
    #[test]
    fn the_deadhand_wipe_recognizes_every_moved_aside_name() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        for _ in 0..3 {
            fs::create_dir(&data_dir).unwrap();
            let moved = move_data_aside(&data_dir, MOVED_AT).unwrap();
            assert!(hub_app::is_moved_aside_name(
                data_dir.file_name().unwrap(),
                moved.file_name().unwrap()
            ));
        }
    }

    #[test]
    fn a_missing_data_folder_is_not_moved() {
        let root = tempfile::tempdir().unwrap();
        let error = move_data_aside(&root.path().join("yappers"), MOVED_AT).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
