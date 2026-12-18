//! Startup recovery for unreadable data (R-DESK-3). Every open error becomes a
//! [`DesktopStartupFailure`] with a stable code, logged in full first so "Save logs" holds it, and
//! the window opens on the startup error screen, which `get_app_snapshot` feeds that code. Setup
//! never fails for it: Tauri would end the process with no window and no word.
//!
//! The screen offers two ways forward:
//!
//! - `retry_startup_open` opens the state again in this process. Once it opens, everything setup
//!   starts after a good open starts too (`start_app_services` and the runtime's
//!   `start_account_services` in `lib.rs`).
//! - `move_data_aside_and_restart`, for a damaged store or one another build's schema wrote
//!   ([`DesktopStartupFailure::allows_fresh_start`]): renames the data folder to a sibling named
//!   after the time, deletes nothing, and restarts the app. The next start creates an empty
//!   folder where it was, so the person lands in onboarding and restores from their words.
//!
//! The open runs on the blocking pool, never on the event loop's thread: opening the store reads
//! and may repair the database, which can take long on a slow disk.

use hub_core::sync::LockExt;
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::Serialize;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::ffi::OsStr;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
#[cfg(feature = "gui")]
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex as AsyncMutex;

use crate::account_slots::SlotId;
use crate::state::{DesktopStartupFailure, DesktopState};

/// How many siblings a move tries when the time-named one is taken.
/// The root marker a whole-device wipe writes before anything is destroyed: a start that finds
/// it wipes every slot and opens a fresh one instead of opening a survivor.
pub(crate) const WHOLE_DEVICE_WIPE_FILE: &str = "accounts.wipe";
const MOVE_ASIDE_ATTEMPTS: u32 = 100;
const FRESH_START_MARKER: &str = ".start-fresh-confirmed";
const RECOVER_DATA_MARKER: &str = ".recover-data-confirmed";
/// Beside the data folder: the WebView profile moves into the folder a Start fresh
/// just moved for a start whose window still held it (Windows).
const WEBVIEW_PENDING_SUFFIX: &str = ".webview-pending";

#[cfg(feature = "gui")]
pub(crate) static PHASE_APP: OnceLock<AppHandle> = OnceLock::new();
static OPTIMIZING: AtomicBool = AtomicBool::new(false);
/// The clock the desktop prepared its context with, so the deadhand's pending check
/// and its start wipe read the same time.
static STARTUP_NOW_MS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "gui")]
#[tauri::command]
pub(crate) fn get_startup_phase() -> Option<&'static str> {
    OPTIMIZING
        .load(Ordering::Acquire)
        .then_some("optimizing_storage")
}

pub(crate) fn set_startup_phase(active: bool) {
    let changed = OPTIMIZING.swap(active, Ordering::AcqRel) != active;
    #[cfg(feature = "gui")]
    if changed && let Some(app) = PHASE_APP.get() {
        let _ = app.emit("startup-phase", get_startup_phase());
    }
    #[cfg(not(feature = "gui"))]
    let _ = changed;
}

#[cfg(feature = "gui")]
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
    /// T2: `start_app_services` runs once, whichever path turned the state ready.
    app_services_started: AtomicBool,
    #[cfg(test)]
    pub(crate) open_gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

#[cfg(feature = "gui")]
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
            app_services_started: AtomicBool::new(false),
            #[cfg(test)]
            open_gate: Mutex::new(None),
        }
    }

    /// Initial IPC reads wait without blocking setup or exposing a half-open state.
    pub(crate) async fn wait_for_open(&self) {
        let mut done = self.initial_open_done.subscribe();
        let _ = done.wait_for(|done| *done).await;
    }

    /// The directory the next open, Retry or Start fresh acts on: the root before
    /// the account layout is known, then the active slot.
    pub(crate) fn set_data_dir(&self, data_dir: Option<PathBuf>) {
        *self.data_dir.lock_unpoisoned() = data_dir;
    }

    /// Starts an open of `data_dir`: the failure of the previous open no longer describes
    /// this one, whether the open runs at startup, on Retry or after a swap.
    pub(crate) fn begin_open(&self, data_dir: Option<PathBuf>) {
        self.set_data_dir(data_dir);
        self.set_failure(None);
        *self.vault_failure.lock_unpoisoned() = None;
    }

    #[must_use]
    pub(crate) fn data_dir(&self) -> Option<PathBuf> {
        self.data_dir.lock_unpoisoned().clone()
    }

    /// The open failure, or a managed vault proven unreadable by an authenticated unlock.
    pub(crate) fn failure(&self) -> Option<DesktopStartupFailure> {
        self.vault_failure().or(*self.failure.lock_unpoisoned())
    }

    /// The device-vault failure found after the state was managed, if any (T2).
    pub(crate) fn vault_failure(&self) -> Option<DesktopStartupFailure> {
        *self.vault_failure.lock_unpoisoned()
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
        *self.failure.lock_unpoisoned() = failure;
    }

    /// T2: checks a managed state's device vault, with its own deadline (see
    /// [`DesktopState::device_vault_check`]), and records what that means for the start.
    pub(crate) async fn check_device_vault(
        &self,
        state: &DesktopState,
    ) -> Option<DesktopStartupFailure> {
        let failure = state.device_vault_check().await;
        *self.vault_failure.lock_unpoisoned() = failure;
        failure
    }

    /// Runs the app-level setup-after-open work once; a Retry that succeeds runs it too.
    pub(crate) fn start_app_services_once(&self, app: &AppHandle) {
        self.run_app_services_once(|| crate::start_app_services(app));
    }

    /// The once guard behind [`Self::start_app_services_once`], apart so a test can count it.
    fn run_app_services_once(&self, start: impl FnOnce()) {
        if !self.app_services_started.swap(true, Ordering::AcqRel) {
            start();
        }
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn backup_exclusion_failed(&self) -> bool {
        self.backup_exclusion_failed
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Opens the desktop state on the blocking pool; a failure is logged and recorded.
    pub(crate) async fn open(&self) -> Result<DesktopState, DesktopStartupFailure> {
        let data_dir = self.data_dir.lock_unpoisoned().clone();
        let resource_dir = self.resource_dir.clone();
        #[cfg(test)]
        let open_gate = self.open_gate.lock_unpoisoned().take();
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

#[cfg(feature = "gui")]
/// The startup record setup manages; an async command can arrive while setup still runs.
fn managed_startup(
    app: &AppHandle,
) -> Result<tauri::State<'_, DesktopStartup>, StartupCommandError> {
    app.try_state::<DesktopStartup>()
        .ok_or(StartupCommandError::new("store_unavailable"))
}

#[cfg(feature = "gui")]
/// Opens the desktop state again after a failed start, without restarting the process. Answers
/// at once when it is open already; a failure answers its code, which `get_app_snapshot` reports
/// from then on.
#[tauri::command]
pub async fn retry_startup_open(app: AppHandle) -> Result<(), StartupCommandError> {
    let startup = managed_startup(&app)?;
    startup.wait_for_open().await;
    let _busy = startup.busy.lock().await;
    let host = app.state::<crate::account_host::AccountHost>();
    let _swap = host.swap.lock().await;
    if let Some(runtime) = host.current_runtime() {
        let state = runtime.state();
        // T2: the vault check ran after the state was managed; Retry runs it again.
        if let Some(failure) = startup.check_device_vault(state).await {
            return Err(StartupCommandError::new(failure.code()));
        }
        startup.start_app_services_once(&app);
        runtime.start_services_once(&app);
        return Ok(());
    }
    if host.failure() == Some(DesktopStartupFailure::AccountSwitchDrainTimeout) {
        host.retry_drain(&app)
            .await
            .map_err(|error| StartupCommandError::new(error.code()))?;
        if let Some(failure) = host.failure() {
            return Err(StartupCommandError::new(failure.code()));
        }
        tracing::info!("the swap drain finished on retry");
        return Ok(());
    }
    let slot = match host.current_slot() {
        Some(slot) => slot,
        None => match host
            .prepare_startup(hub_core::time::unix_now_ms_saturating())
            .await
            .map_err(|failure| StartupCommandError::new(failure.code()))?
        {
            Some(slot) => slot,
            // Still no single choice: the page stays on the picker, with every eligible
            // ready slot's light runtime.
            None => {
                startup.set_failure(None);
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                crate::account_host::spawn_inactive_reconcile(&app);
                return Ok(());
            }
        },
    };
    startup.begin_open(host.slot_dir(&slot));
    let state = match startup.open().await {
        Ok(state) => state,
        Err(failure) => {
            host.fail(Some(slot.clone()), failure);
            host.record_failure(&slot, failure);
            return Err(StartupCommandError::new(failure.code()));
        }
    };
    host.finish_startup_open(&startup, &slot, state, &app).await;
    if let Some(failure) = host.failure() {
        return Err(StartupCommandError::new(failure.code()));
    }
    tracing::info!("desktop state opened on retry");
    Ok(())
}

#[cfg(feature = "gui")]
/// Moves the data folder aside and restarts the app (see the module doc). Refused unless the
/// failure allows a fresh start. A failure found after the store opened restarts before the move,
/// so the next process has no managed database handles. Nothing is deleted.
#[tauri::command]
pub async fn move_data_aside_and_restart(app: AppHandle) -> Result<(), StartupCommandError> {
    move_and_restart(app, false).await
}

#[cfg(feature = "gui")]
/// The same move, but leaves a request naming the moved folder so "Recover data" finds it.
#[tauri::command]
pub async fn recover_data_and_restart(app: AppHandle) -> Result<(), StartupCommandError> {
    move_and_restart(app, true).await
}

#[cfg(feature = "gui")]
/// What "Export my data" wrote: the new folder, and how many files went in and were left out.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataExportResult {
    destination: String,
    copied: u64,
    failed: u64,
}

#[cfg(feature = "gui")]
static DATA_EXPORT_RUNNING: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "gui")]
/// Copies the failed account's data folder into a new folder inside one the person picks, for a
/// disk that is full or failing: nothing is moved or removed, so Retry still works afterwards.
/// Allowed only while a startup failure is showing. `Ok(None)`: the person cancelled the picker.
/// Refusals: `data_export_unavailable`, `data_export_busy`, `data_export_destination_inside`,
/// `data_export_failed`.
#[tauri::command]
pub async fn export_data_folder(
    app: AppHandle,
) -> Result<Option<DataExportResult>, StartupCommandError> {
    let startup = managed_startup(&app)?;
    let data_dir = {
        let _busy = startup.busy.lock().await;
        let host = app.state::<crate::account_host::AccountHost>();
        let _swap = host.swap.lock().await;
        if startup.failure().is_none() {
            return Err(StartupCommandError::new("data_export_unavailable"));
        }
        current_account_dir(&host, &startup)
    };
    if DATA_EXPORT_RUNNING.swap(true, Ordering::AcqRel) {
        return Err(StartupCommandError::new("data_export_busy"));
    }
    let result = export_data_folder_inner(&app, data_dir).await;
    DATA_EXPORT_RUNNING.store(false, Ordering::Release);
    result
}

#[cfg(all(feature = "gui", any(target_os = "android", target_os = "ios")))]
async fn export_data_folder_inner(
    _app: &AppHandle,
    _data_dir: Option<PathBuf>,
) -> Result<Option<DataExportResult>, StartupCommandError> {
    Err(StartupCommandError::new("data_export_unavailable"))
}

#[cfg(all(feature = "gui", not(any(target_os = "android", target_os = "ios"))))]
async fn export_data_folder_inner(
    app: &AppHandle,
    data_dir: Option<PathBuf>,
) -> Result<Option<DataExportResult>, StartupCommandError> {
    use tauri_plugin_dialog::DialogExt;

    let picker = app.clone();
    let picked =
        tauri::async_runtime::spawn_blocking(move || picker.dialog().file().blocking_pick_folder())
            .await
            .map_err(|_| StartupCommandError::new("data_export_unavailable"))?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let picked = picked
        .into_path()
        .map_err(|_| StartupCommandError::new("data_export_unavailable"))?;
    let copied = tauri::async_runtime::spawn_blocking(move || {
        let data_dir = resolve_data_dir(data_dir)
            .map_err(|_| StartupCommandError::new("data_export_failed"))?;
        let target = crate::data_export::export_target(&picked, &moved_aside_stamp(unix_seconds()));
        crate::data_export::copy_data_folder(&data_dir, &target)
            .map(|counts| (target, counts))
            .map_err(|error| {
                tracing::error!(?error, "the data folder could not be exported");
                StartupCommandError::new(match error {
                    crate::data_export::ExportError::DestinationInsideSource => {
                        "data_export_destination_inside"
                    }
                    _ => "data_export_failed",
                })
            })
    })
    .await
    .map_err(|_| StartupCommandError::new("data_export_failed"))??;
    let (target, counts) = copied;
    tracing::info!(
        copied = counts.copied,
        failed = counts.failed,
        "the data folder was exported"
    );
    Ok(Some(DataExportResult {
        destination: target.to_string_lossy().into_owned(),
        copied: counts.copied,
        failed: counts.failed,
    }))
}

#[cfg(feature = "gui")]
async fn move_and_restart(app: AppHandle, recover: bool) -> Result<(), StartupCommandError> {
    let startup = managed_startup(&app)?;
    // Same order as the startup worker and Retry: the startup's busy guard, then the one
    // swap/open guard. A switch never commits between resolving the account and marking it.
    let _busy = startup.busy.lock().await;
    let host = app.state::<crate::account_host::AccountHost>();
    let _swap = host.swap.lock().await;
    let managed = host.current().is_some();
    let root_retry_only = host.root_failed()
        && matches!(
            startup.failure(),
            Some(DesktopStartupFailure::StoreIo | DesktopStartupFailure::StoreDiskFull)
        );
    let allowed = !root_retry_only
        && if recover {
            recover_data_allowed(managed, startup.failure())
        } else {
            fresh_start_allowed(managed, startup.failure())
        };
    if !allowed {
        return Err(StartupCommandError::new("startup_fresh_start_unavailable"));
    }
    let data_dir = current_account_dir(&host, &startup);
    if managed {
        return confirm_managed_fresh_start(&app, data_dir, recover).await;
    }
    let moved = tauri::async_runtime::spawn_blocking(move || {
        let data_dir = resolve_data_dir(data_dir)?;
        let slot = slot_page_storage(&data_dir);
        if let Some((root, slot)) = &slot {
            crate::web_storage_purge::mark(root, slot)?;
        }
        let moved = match move_aside_for_fresh_start(&data_dir, unix_seconds()) {
            Ok(moved) => moved,
            Err(error) => {
                if let Some((root, slot)) = &slot {
                    let _ = crate::web_storage_purge::discard(root, slot);
                }
                return Err(error);
            }
        };
        if recover {
            crate::state::salvage::write_move_request(&data_dir, &moved)?;
        }
        Ok::<Option<PathBuf>, io::Error>(Some(moved))
    })
    .await;
    finish_restart(&app, moved).await
}

#[cfg(feature = "gui")]
/// A revoked device's "Set up this device again": the same Start fresh the startup screen uses.
/// It moves the data folder (and everything in it) aside, never deletes it, and restarts into
/// onboarding, where pairing and restoring from the recovery words already live. Refused unless
/// this exact device is revoked.
#[tauri::command]
pub async fn reset_revoked_device(app: AppHandle) -> Result<(), StartupCommandError> {
    let startup = managed_startup(&app)?;
    let _busy = startup.busy.lock().await;
    let host = app.state::<crate::account_host::AccountHost>();
    let _swap = host.swap.lock().await;
    let state = host
        .current()
        .ok_or(StartupCommandError::new("device_reset_unavailable"))?;
    state
        .confirm_revoked_device_reset()
        .await
        .map_err(|error| {
            StartupCommandError::new(match error {
                crate::state::DesktopStateError::DeviceNotRevoked => "device_not_revoked",
                _ => "device_reset_unavailable",
            })
        })?;
    let data_dir = current_account_dir(&host, &startup);
    confirm_managed_fresh_start(&app, data_dir, false).await
}

#[cfg(feature = "gui")]
/// The directory a managed Start fresh or revoked reset moves: the slot that is open now.
/// The startup record is only the fallback for a root-scope failure, before any slot exists.
fn current_account_dir(
    host: &crate::account_host::AccountHost,
    startup: &DesktopStartup,
) -> Option<PathBuf> {
    host.current_slot()
        .and_then(|slot| host.slot_dir(&slot))
        .or_else(|| startup.data_dir())
}

#[cfg(feature = "gui")]
/// The managed Start fresh: the marker it leaves moves the folder at the next start, after the
/// process's store and log handles are gone. The answer never comes, so the screen stays busy.
async fn confirm_managed_fresh_start(
    app: &AppHandle,
    data_dir: Option<PathBuf>,
    recover: bool,
) -> Result<(), StartupCommandError> {
    let marked = tauri::async_runtime::spawn_blocking(move || {
        let data_dir = resolve_data_dir(data_dir)?;
        confirm_fresh_start(&data_dir, recover)
    })
    .await;
    finish_restart(app, marked.map(|marked| marked.map(|()| None))).await
}

#[cfg(feature = "gui")]
/// The one place a confirmed Start fresh restarts: `moved` names the sibling the data folder went
/// to, or `None` when a marker waits for the next process.
async fn finish_restart(
    app: &AppHandle,
    moved: Result<io::Result<Option<PathBuf>>, tauri::Error>,
) -> Result<(), StartupCommandError> {
    match moved {
        Ok(Ok(target)) => {
            tracing::warn!(
                moved = target.is_some(),
                "confirmed fresh start; restarting"
            );
            // As the deadhand's restart: the answer never comes, so the screen stays busy.
            crate::restart_app(app).await;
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

/// The data directory a Start fresh moves: the one setup resolved, or the default.
fn resolve_data_dir(data_dir: Option<PathBuf>) -> io::Result<PathBuf> {
    Ok(match data_dir {
        Some(data_dir) => data_dir,
        None => hub_store::DataDir::resolve(None)
            .map_err(|error| io::Error::other(error.to_string()))?
            .path()
            .to_path_buf(),
    })
}

/// Leaves the marker a managed Start fresh or Recover data consumes at its next start.
pub(crate) fn confirm_fresh_start(data_dir: &Path, recover: bool) -> io::Result<()> {
    let marker = if recover {
        RECOVER_DATA_MARKER
    } else {
        FRESH_START_MARKER
    };
    fs::File::create(data_dir.join(marker))?.sync_all()
}

/// S3/S1: whether the startup screen may offer Start fresh for `failure`. A failure found before
/// the store opened moves the folder at once. One found after it opened needs the marker-and-
/// restart path, so only a failure that holds store handles (a damaged or unreadable vault, a
/// keystore that stayed away) may go ahead while the state is managed.
pub(crate) fn fresh_start_allowed(managed: bool, failure: Option<DesktopStartupFailure>) -> bool {
    failure.is_some_and(|failure| {
        failure.allows_fresh_start() && (!managed || failure.allows_managed_restart())
    })
}

/// D9: "Recover data" is also offered where only the old data is from a newer build, so the
/// person can move it aside and salvage what this build reads (the database reports "another
/// version"; keys and settings are still tried). A pending deadhand wipe never offers it.
pub(crate) fn recover_data_allowed(managed: bool, failure: Option<DesktopStartupFailure>) -> bool {
    failure.is_some_and(|failure| {
        (failure.allows_fresh_start() || failure == DesktopStartupFailure::NewerAppRequired)
            && (!managed
                || failure.allows_managed_restart()
                || failure == DesktopStartupFailure::NewerAppRequired)
    })
}

pub(crate) fn finish_pending_fresh_start(data_dir: &Path) -> io::Result<()> {
    finish_pending_fresh_start_with_profile(data_dir, crate::webview_profile::current().as_deref())
}

fn finish_pending_fresh_start_with_profile(
    data_dir: &Path,
    webview_profile: Option<&Path>,
) -> io::Result<()> {
    let recover = data_dir.join(RECOVER_DATA_MARKER).is_file();
    let marker = if recover {
        RECOVER_DATA_MARKER
    } else {
        FRESH_START_MARKER
    };
    match fs::metadata(data_dir.join(marker)) {
        Ok(_) => {
            // Only a root-scope fresh start takes the one WebView profile every account
            // shares. A slot's fresh start leaves the profile alone: the other accounts keep
            // their page storage. A profile that cannot move now is left for the next start
            // (a marker names the moved folder), as the interactive Start fresh does, so the
            // marker never fails every start (never-brick D12).
            let profile = webview_profile.filter(|_| !is_slot_directory(data_dir));
            // A slot keeps its id and may hold a new account next: its old page storage is
            // recorded before the move, so the boot clears it before the new account is read.
            let slot = slot_page_storage(data_dir);
            if let Some((root, slot)) = &slot {
                crate::web_storage_purge::mark(root, slot)?;
            }
            let moved = match move_data_aside_with_profile(data_dir, unix_seconds(), profile) {
                Ok(moved) => moved,
                Err(error) => {
                    if let Some((root, slot)) = &slot {
                        let _ = crate::web_storage_purge::discard(root, slot);
                    }
                    return Err(error);
                }
            };
            if recover {
                crate::state::salvage::write_move_request(data_dir, &moved)?;
            }
            fs::remove_file(moved.join(marker))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// The accounts root and slot a slot's Start fresh must purge out of the shared profile.
fn slot_page_storage(data_dir: &Path) -> Option<(PathBuf, SlotId)> {
    if !is_slot_directory(data_dir) {
        return None;
    }
    let slot = SlotId::parse(data_dir.file_name()?.to_str()?).ok()?;
    let root = data_dir.parent()?.parent()?;
    Some((root.to_path_buf(), slot))
}

/// The clock the desktop prepared its context with (see [`STARTUP_NOW_MS`]).
pub(crate) fn startup_now_ms() -> Option<u64> {
    let now = STARTUP_NOW_MS.load(Ordering::Acquire);
    (now != 0).then_some(now)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn record_startup_now_ms(now: u64) {
    if now != 0 {
        STARTUP_NOW_MS.store(now, Ordering::Release);
    }
}

/// Before any window exists: a Start fresh or a pending wipe takes the WebView profile
/// folder with the data folder, and a Start fresh whose window still held the profile
/// (Windows) moves it into the folder that start moved aside. A wipe that could not
/// take the profile left the profile-only marker; it is retried here alone and never
/// touches the store. A profile that cannot move is logged: the owning start fails or
/// retries rather than opening the old storage.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn prepare_webview_before_windows(data_dir: &Path, profile: Option<&Path>) {
    let Some(profile) = profile else {
        return;
    };
    if let Err(error) = finish_webview_pending_move(data_dir, profile) {
        tracing::warn!(%error, "a Start fresh WebView profile move did not finish");
    }
    let now = startup_now_ms().unwrap_or_else(hub_core::time::unix_now_ms_saturating);
    let root_wipe = fs::symlink_metadata(data_dir.join(WHOLE_DEVICE_WIPE_FILE)).is_ok();
    // A root-scope wipe of the whole accounts root takes the shared profile. A slot's own
    // pending wipe or Start fresh must not: the profile holds every other account's page
    // storage, so only the slot's own keys go.
    let wipe_pending = root_wipe || hub_app::deadhand_wipe_pending(data_dir, now);
    let fresh_pending =
        data_dir.join(FRESH_START_MARKER).is_file() || data_dir.join(RECOVER_DATA_MARKER).is_file();
    if wipe_pending || fresh_pending {
        // A profile an earlier wipe could not take is deleted now, never moved into a slot
        // another account will open from.
        if wipe_pending
            && let Err(error) = hub_app::retry_pending_webview_profile(data_dir, profile)
        {
            tracing::warn!(%error, "the WebView profile a wipe left could not be taken before the window opened");
        }
        // A whole-device wipe takes every slot, so the shared profile is staged into one
        // that goes with it. With no slot to hold it, the root's own whole-device wipe
        // deletes the staged profile folder there.
        let target = root_wipe
            .then(|| any_slot_directory(data_dir))
            .flatten()
            .unwrap_or_else(|| data_dir.to_path_buf());
        match hub_app::stage_webview_profile(&target, profile) {
            Ok(_) => clear_webview_profile_pending(data_dir),
            Err(error) => {
                tracing::warn!(%error, "the WebView profile could not be staged before the window opened");
                if wipe_pending {
                    record_webview_profile_pending(data_dir);
                }
            }
        }
        return;
    }
    if let Err(error) = hub_app::retry_pending_webview_profile(data_dir, profile) {
        tracing::warn!(%error, "the WebView profile a wipe left could not be taken before the window opened");
    }
}

/// Records a profile the pre-window step could not stage, so the next start retries it and a
/// whole-device wipe keeps its root marker until then.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn record_webview_profile_pending(data_dir: &Path) {
    let path = data_dir.join(hub_app::WEBVIEW_PROFILE_PENDING_FILE);
    let written = fs::File::create(&path).and_then(|file| file.sync_all());
    if let Err(error) = written {
        tracing::warn!(%error, path = %path.display(), "the WebView profile pending marker could not be written");
    }
}

/// Clears the profile-only marker once the profile it named is gone.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn clear_webview_profile_pending(data_dir: &Path) {
    let path = data_dir.join(hub_app::WEBVIEW_PROFILE_PENDING_FILE);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "the WebView profile pending marker could not be removed")
        }
    }
}

/// The real slot directories under `data_dir/accounts`, in name order: the ones a start
/// sweep can wipe.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn account_slot_dirs(data_dir: &Path) -> Vec<PathBuf> {
    let accounts = data_dir.join(crate::account_slots::ACCOUNTS_DIRECTORY);
    let Ok(entries) = fs::read_dir(&accounts) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !crate::account_slots::is_slot_id(&name) {
            continue;
        }
        let path = entry.path();
        if is_real_directory(&path) {
            dirs.push(path);
        }
    }
    dirs.sort();
    dirs
}

/// Whether `path` is one account's slot directory under an accounts root.
fn is_slot_directory(path: &Path) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == crate::account_slots::ACCOUNTS_DIRECTORY)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(crate::account_slots::is_slot_id)
}

/// A slot directory a whole-device wipe takes, so a staged profile leaves with it.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn any_slot_directory(data_dir: &Path) -> Option<PathBuf> {
    account_slot_dirs(data_dir).into_iter().next()
}

/// Moves the WebView profile into the folder a Start fresh moved aside for it: the
/// marker beside the data folder names that folder, and only a real sibling directory
/// with the moved-aside name is accepted.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn finish_webview_pending_move(data_dir: &Path, profile: &Path) -> io::Result<()> {
    let Some(marker) = webview_pending_path(data_dir) else {
        return Ok(());
    };
    match fs::symlink_metadata(&marker) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => {
            tracing::warn!(path = %marker.display(), "a WebView move marker is not a file; removed");
            return remove_webview_pending(data_dir);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let bytes = fs::read(&marker)?;
    let Some((parent, data_name)) = data_dir.parent().zip(data_dir.file_name()) else {
        return remove_webview_pending(data_dir);
    };
    let Ok(name) = std::str::from_utf8(&bytes) else {
        tracing::warn!(path = %marker.display(), "a WebView move marker is not a name; removed");
        return remove_webview_pending(data_dir);
    };
    let name = name.trim();
    let target = parent.join(name);
    if !hub_app::is_moved_aside_name(data_name, OsStr::new(name)) || !is_real_directory(&target) {
        tracing::warn!(path = %marker.display(), "a WebView move marker names no moved-aside folder; removed");
        return remove_webview_pending(data_dir);
    }
    let _ = hub_app::stage_webview_profile(&target, profile)?;
    remove_webview_pending(data_dir)
}

fn webview_pending_path(data_dir: &Path) -> Option<PathBuf> {
    let (parent, name) = data_dir.parent().zip(data_dir.file_name())?;
    let mut marker = OsString::from(name);
    marker.push(WEBVIEW_PENDING_SUFFIX);
    Some(parent.join(marker))
}

/// Writes the marker for a profile that stays where it is until the next start, then
/// syncs it: a crash must not leave a moved data folder with no word of the profile.
fn write_webview_pending(data_dir: &Path, moved: &Path) -> io::Result<()> {
    let marker = webview_pending_path(data_dir)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let target = moved
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    match fs::remove_file(&marker) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)?;
    file.write_all(target.as_encoded_bytes())?;
    file.sync_all()
}

fn remove_webview_pending(data_dir: &Path) -> io::Result<()> {
    let Some(marker) = webview_pending_path(data_dir) else {
        return Ok(());
    };
    match fs::remove_file(&marker) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn is_real_directory(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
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

/// D1: moves the data folder aside after releasing the process's log files; when the move fails
/// the process continues, so its logs are reopened on the folder that stayed.
fn move_aside_for_fresh_start(data_dir: &Path, seconds: u64) -> io::Result<PathBuf> {
    move_aside_for_fresh_start_with_profile(
        data_dir,
        seconds,
        crate::webview_profile::current().as_deref(),
    )
}

fn move_aside_for_fresh_start_with_profile(
    data_dir: &Path,
    seconds: u64,
    webview_profile: Option<&Path>,
) -> io::Result<PathBuf> {
    crate::log_capture::release();
    match move_data_aside_with_profile(data_dir, seconds, webview_profile) {
        Ok(moved) => Ok(moved),
        Err(error) => {
            if crate::log_capture::persist(data_dir).is_err() {
                tracing::warn!("persistent logs could not be reopened after a refused fresh start");
            }
            Err(error)
        }
    }
}

/// [`move_path_aside`] of a data folder with the WebView profile: it moves into the data folder when the
/// window does not hold it (Linux, macOS), or a marker names the moved folder for the
/// next start to move it into (Windows holds its profile until the process ends).
fn move_data_aside_with_profile(
    data_dir: &Path,
    seconds: u64,
    webview_profile: Option<&Path>,
) -> io::Result<PathBuf> {
    let target = next_moved_aside_target(data_dir, seconds)?;
    if let Some(profile) = webview_profile
        && let Err(error) = hub_app::stage_webview_profile(data_dir, profile)
    {
        write_webview_pending(data_dir, &target)?;
        tracing::warn!(%error, "the WebView profile moves at the next start");
    }
    match fs::rename(data_dir, &target) {
        Ok(()) => Ok(target),
        Err(error) => {
            let _ = remove_webview_pending(data_dir);
            Err(error)
        }
    }
}

/// Renames `path` (a data folder, or any folder such as the content store, D4) to a sibling
/// named after it and `seconds` (`yappers` becomes `yappers.moved-20261006-141320`; a taken
/// name tries `-2`, `-3` and on), and answers the new path. Nothing is deleted, and an existing
/// sibling is never replaced. A deadhand wipe deletes these siblings with the data folder: keep
/// the name `hub_app::is_moved_aside_name` accepts.
pub(crate) fn move_path_aside(path: &Path, seconds: u64) -> io::Result<PathBuf> {
    let target = next_moved_aside_target(path, seconds)?;
    fs::rename(path, &target)?;
    Ok(target)
}

/// The next free sibling name [`move_path_aside`] would use.
fn next_moved_aside_target(path: &Path, seconds: u64) -> io::Result<PathBuf> {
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
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(target),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn moved_aside_stamp(seconds: u64) -> String {
    crate::utc::Utc::of(seconds).file_stamp()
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

    /// The folders a staging put inside `data_dir`; their names carry a stamp.
    fn staged_profiles(directory: &Path) -> Vec<PathBuf> {
        fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(hub_app::STAGED_WEBVIEW_PROFILE))
            })
            .collect()
    }

    #[test]
    fn the_app_services_run_once_whichever_open_path_turned_ready() {
        let startup = DesktopStartup::new(None, None);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let start = || {
            calls.fetch_add(1, Ordering::AcqRel);
        };
        startup.run_app_services_once(start);
        startup.run_app_services_once(|| panic!("a second path must not start app services"));
        assert_eq!(calls.load(Ordering::Acquire), 1);
    }

    /// Finding 9: Start fresh, Recover data and a revoked-device reset resolve the account and
    /// move it under the same swap lock a switch takes.
    #[test]
    fn startup_moves_hold_the_swap_lock_before_resolving_the_account() {
        let source = include_str!("startup_recovery.rs").replace("\r\n", "\n");
        for function in ["move_and_restart", "reset_revoked_device"] {
            let body = source
                .split_once(&format!("async fn {function}("))
                .unwrap()
                .1
                .split_once("\n}\n")
                .unwrap()
                .0;
            let lock = body
                .find("host.swap.lock().await")
                .unwrap_or_else(|| panic!("{function} does not take the swap lock"));
            let resolve = body
                .find("host.current()")
                .or_else(|| body.find("current_account_dir("))
                .unwrap_or_else(|| panic!("{function} does not resolve the open account"));
            assert!(lock < resolve, "{function} resolves before the swap lock");
        }
    }

    /// Finding 10: a managed Recover data leaves the recover marker, and the next start moves
    /// the folder aside with an explicit source request instead of guessing the newest folder.
    #[test]
    fn a_managed_recover_writes_its_marker_and_the_next_start_names_the_moved_folder() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("store");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(data_dir.join("hub.redb"), b"corrupt").unwrap();

        confirm_fresh_start(&data_dir, true).unwrap();

        assert!(data_dir.join(RECOVER_DATA_MARKER).is_file());
        assert!(!data_dir.join(FRESH_START_MARKER).exists());
        finish_pending_fresh_start_with_profile(&data_dir, None).unwrap();
        let request = fs::read_to_string(data_dir.join("salvage-source.json")).unwrap();
        assert!(request.contains(".moved-"), "{request}");
        assert!(!data_dir.join(RECOVER_DATA_MARKER).exists());
    }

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
        let moved = move_path_aside(&data, MOVED_AT).unwrap();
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

        let moved = move_path_aside(&data_dir, MOVED_AT).unwrap();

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

        let moved = move_path_aside(&data_dir, MOVED_AT).unwrap();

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
            let moved = move_path_aside(&data_dir, MOVED_AT).unwrap();
            assert!(hub_app::is_moved_aside_name(
                data_dir.file_name().unwrap(),
                moved.file_name().unwrap()
            ));
        }
    }

    #[test]
    fn a_pending_fresh_start_moves_the_logs_and_the_webview_profile_aside() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        fs::create_dir_all(data_dir.join("logs")).unwrap();
        fs::write(data_dir.join("logs").join("app.log"), b"line").unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(profile.join("IndexedDB")).unwrap();
        fs::write(
            profile.join("IndexedDB").join("yappers-device-inbox"),
            b"who",
        )
        .unwrap();
        fs::write(data_dir.join(FRESH_START_MARKER), []).unwrap();

        finish_pending_fresh_start_with_profile(&data_dir, Some(&profile)).unwrap();

        assert!(!data_dir.exists());
        let moved = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains(".moved-")
            })
            .unwrap();
        assert!(moved.join("logs").join("app.log").is_file());
        let staged = staged_profiles(&moved);
        assert_eq!(staged.len(), 1);
        assert!(
            staged[0]
                .join("IndexedDB")
                .join("yappers-device-inbox")
                .is_file()
        );
        assert!(!profile.exists());
    }

    /// D12 (never-brick): a root Start fresh marker whose WebView profile cannot move must
    /// still finish (as the interactive Start fresh does), leaving the profile for the next
    /// start, instead of failing every start with the marker in place.
    #[cfg(windows)]
    #[test]
    fn a_pending_fresh_start_finishes_when_the_profile_cannot_move_yet() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        fs::create_dir_all(&data_dir).unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(&profile).unwrap();
        fs::write(data_dir.join(FRESH_START_MARKER), []).unwrap();
        // An open file inside the folder keeps Windows from renaming it.
        let held = fs::File::create(profile.join("held")).unwrap();

        finish_pending_fresh_start_with_profile(&data_dir, Some(&profile)).unwrap();
        assert!(!data_dir.exists(), "the data folder moved aside");
        assert!(profile.exists(), "the held profile stayed");
        assert!(webview_pending_path(&data_dir).unwrap().is_file());

        drop(held);
        prepare_webview_before_windows(&data_dir, Some(&profile));
        assert!(!profile.exists(), "the next start moves the profile");
        let moved = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains(".moved-")
            })
            .unwrap();
        assert_eq!(staged_profiles(&moved).len(), 1);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn the_window_free_step_stages_the_profile_before_a_pending_fresh_start() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        fs::create_dir_all(&data_dir).unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(profile.join("Local Storage")).unwrap();
        fs::write(profile.join("Local Storage").join("recents"), b"who").unwrap();
        fs::write(data_dir.join(FRESH_START_MARKER), []).unwrap();

        prepare_webview_before_windows(&data_dir, Some(&profile));

        assert!(!profile.exists());
        assert_eq!(staged_profiles(&data_dir).len(), 1);
        finish_pending_fresh_start_with_profile(&data_dir, Some(&profile)).unwrap();
        assert!(!data_dir.exists());
        let moved = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains(".moved-")
            })
            .unwrap();
        assert_eq!(staged_profiles(&moved).len(), 1);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn a_normal_start_leaves_the_webview_profile_alone() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        fs::create_dir_all(&data_dir).unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(&profile).unwrap();

        prepare_webview_before_windows(&data_dir, Some(&profile));

        assert!(profile.exists());
        assert!(staged_profiles(&data_dir).is_empty());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// A wipe that could not take the profile leaves its own marker; the next
    /// start, before any window, takes and deletes the profile and never the store.
    #[test]
    fn a_profile_left_by_a_failed_wipe_is_taken_before_any_window_and_never_the_store() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        fs::create_dir_all(&data_dir).unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(profile.join("IndexedDB")).unwrap();
        fs::write(
            profile.join("IndexedDB").join("yappers-device-inbox"),
            b"who",
        )
        .unwrap();
        fs::write(data_dir.join(hub_app::WEBVIEW_PROFILE_PENDING_FILE), []).unwrap();
        // A store the person made after the wipe survives the pre-window retry.
        fs::write(data_dir.join("hub.redb"), b"new store").unwrap();

        prepare_webview_before_windows(&data_dir, Some(&profile));

        assert!(!profile.exists());
        assert!(
            !data_dir
                .join(hub_app::WEBVIEW_PROFILE_PENDING_FILE)
                .exists()
        );
        assert_eq!(fs::read(data_dir.join("hub.redb")).unwrap(), b"new store");
        assert!(staged_profiles(&data_dir).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_profile_the_window_still_holds_moves_at_the_next_start() {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_WRITE: u32 = 0x0000_0002;

        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("yappers");
        fs::create_dir_all(&data_dir).unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(&profile).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open({
                let file = profile.join("IndexedDB");
                fs::write(&file, b"who").unwrap();
                file
            })
            .unwrap();

        let moved =
            move_aside_for_fresh_start_with_profile(&data_dir, MOVED_AT, Some(&profile)).unwrap();

        assert!(profile.exists(), "the window still holds the profile");
        let marker = root.path().join("yappers.webview-pending");
        assert!(marker.is_file());
        drop(held);
        finish_webview_pending_move(&data_dir, &profile).unwrap();
        assert!(!profile.exists());
        assert!(!marker.exists());
        let staged = staged_profiles(&moved);
        assert_eq!(staged.len(), 1);
        assert!(staged[0].join("IndexedDB").is_file());
    }

    #[cfg(windows)]
    #[test]
    fn a_profile_a_whole_device_wipe_cannot_take_is_recorded_and_retried_before_the_next_window() {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_WRITE: u32 = 0x0000_0002;

        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("store");
        let slot = data_dir.join("accounts").join("0001020304050607");
        fs::create_dir_all(&slot).unwrap();
        fs::write(data_dir.join(WHOLE_DEVICE_WIPE_FILE), b"HUBWIPE1").unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(&profile).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open({
                let file = profile.join("IndexedDB");
                fs::write(&file, b"who").unwrap();
                file
            })
            .unwrap();

        prepare_webview_before_windows(&data_dir, Some(&profile));

        assert!(profile.exists(), "the held profile could not move");
        assert!(
            data_dir
                .join(hub_app::WEBVIEW_PROFILE_PENDING_FILE)
                .is_file()
        );
        drop(held);
        prepare_webview_before_windows(&data_dir, Some(&profile));
        assert!(!profile.exists());
        assert!(
            !data_dir
                .join(hub_app::WEBVIEW_PROFILE_PENDING_FILE)
                .exists()
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Finding 1: a slot's own wipe takes that slot's store and its page keys; the one shared
    /// WebView profile (every other account's page storage) stays.
    #[test]
    fn a_slot_wipe_never_takes_the_shared_webview_profile() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("store");
        let slot = data_dir.join("accounts").join("0001020304050607");
        fs::create_dir_all(&slot).unwrap();
        fs::write(slot.join("deadhand.wipe"), b"HUBWIPE1").unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(&profile).unwrap();

        prepare_webview_before_windows(&data_dir, Some(&profile));

        assert!(profile.exists(), "the shared profile stays");
        assert!(staged_profiles(&data_dir).is_empty());
        assert!(staged_profiles(&slot).is_empty());
    }

    /// Finding 1: a slot Start fresh moves only that slot's folder aside; the shared profile
    /// (the other accounts' page storage) is not staged into it.
    #[test]
    fn a_slot_fresh_start_never_takes_the_shared_webview_profile() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("store");
        let slot = data_dir.join("accounts").join("0001020304050607");
        fs::create_dir_all(&slot).unwrap();
        fs::write(slot.join("hub.redb"), b"old slot").unwrap();
        fs::write(slot.join(FRESH_START_MARKER), []).unwrap();
        let profile = root.path().join("webview-profile-live");
        fs::create_dir_all(&profile).unwrap();

        finish_pending_fresh_start_with_profile(&slot, Some(&profile)).unwrap();

        assert!(profile.exists(), "the shared profile stays");
        assert!(!slot.exists());
        let moved = fs::read_dir(slot.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains(".moved-")
            })
            .unwrap();
        assert!(moved.join("hub.redb").is_file());
        assert!(staged_profiles(&moved).is_empty());
    }

    /// A slot Start fresh records the slot in the root page-storage purge list before the move.
    #[test]
    fn a_slot_fresh_start_marks_its_page_storage_for_purge() {
        let root = tempfile::tempdir().unwrap();
        let slot = root.path().join("accounts").join("0001020304050607");
        fs::create_dir_all(&slot).unwrap();
        fs::write(slot.join("hub.redb"), b"old slot").unwrap();
        fs::write(slot.join(FRESH_START_MARKER), []).unwrap();

        finish_pending_fresh_start_with_profile(&slot, None).unwrap();

        let list =
            fs::read_to_string(root.path().join("web-storage-purge.json")).unwrap_or_default();
        assert!(
            list.contains("0001020304050607"),
            "no purge recorded in {list:?}"
        );
    }

    /// A root Start fresh sends the whole WebView profile, so it records no slot purge.
    #[test]
    fn a_root_fresh_start_does_not_mark_page_storage_for_purge() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("store");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join(FRESH_START_MARKER), []).unwrap();

        finish_pending_fresh_start_with_profile(&data, None).unwrap();

        assert!(!root.path().join("web-storage-purge.json").exists());
    }

    #[test]
    fn a_missing_data_folder_is_not_moved() {
        let root = tempfile::tempdir().unwrap();
        let error = move_path_aside(&root.path().join("yappers"), MOVED_AT).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
