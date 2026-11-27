//! Operating-system protection for verified received files, before publication.
//! This code saves and marks a file; it never executes one.

use hub_core::ids::AccountId;
use std::{collections::VecDeque, path::PathBuf, sync::Mutex};
use std::{io, path::Path};

static SAVED_ATTACHMENTS: Mutex<VecDeque<(AccountId, PathBuf)>> = Mutex::new(VecDeque::new());

/// Forgets which files the last account saved; the next account starts with none.
pub(crate) fn forget_process_state() {
    SAVED_ATTACHMENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

#[cfg(test)]
pub(crate) fn saved_attachments_empty_for_test() -> bool {
    SAVED_ATTACHMENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_empty()
}

/// A fresh private destination for a mobile document/share handoff. The existing
/// authenticated export writes here; the trusted native engine owns OS access.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn mobile_export_destination(
    app: &tauri::AppHandle,
) -> Result<PathBuf, crate::state::DesktopStateError> {
    use tauri::Manager;
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|_| crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable)?;
    staging_folder(cache.join("mobile-exports"))
}

// iOS Application Support and Caches are siblings; its private export cache is outside the store.
#[cfg(target_os = "ios")]
pub(crate) fn mobile_backup_export_destination(
    app: &tauri::AppHandle,
) -> Result<PathBuf, crate::state::DesktopStateError> {
    mobile_export_destination(app)
}

/// The same handoff in the app's own external cache (`Android/data/<app>/cache`), outside the
/// data folder: an account backup export may not be written inside the data folder it backs
/// up (`hub_store::admit_account_export_destination`). Only ciphertext is staged there.
#[cfg(target_os = "android")]
pub(crate) fn mobile_backup_export_destination(
    app: &tauri::AppHandle,
) -> Result<PathBuf, crate::state::DesktopStateError> {
    use tauri::Manager;
    let cache = app
        .path()
        .cache_dir()
        .map_err(|_| crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable)?;
    staging_folder(cache.join("mobile-exports"))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn staging_folder(root: PathBuf) -> Result<PathBuf, crate::state::DesktopStateError> {
    use hub_crypto::{EntropySource, OsEntropy};
    std::fs::create_dir_all(&root)
        .map_err(|_| crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable)?;
    let root = root
        .canonicalize()
        .map_err(|_| crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable)?;
    let mut nonce = [0u8; 16];
    OsEntropy
        .fill(&mut nonce)
        .map_err(|_| crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable)?;
    if nonce == [0; 16] {
        return Err(crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable);
    }
    let folder = root.join(data_encoding::HEXLOWER.encode(&nonce));
    std::fs::create_dir(&folder)
        .map_err(|_| crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable)?;
    Ok(folder)
}

/// The copy of a document the user opened on Android (`files.open` in `AndroidFileEngine.kt`):
/// accepted only as a regular file directly in a `<32 hex>` folder of `<cache>/mobile-imports`,
/// so the webview can name no other file. `None` for anything else.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn mobile_import_file(app: &tauri::AppHandle, path: &str) -> Option<PathBuf> {
    use tauri::Manager;
    let root = app.path().app_cache_dir().ok()?.join("mobile-imports");
    checked_import(&root.canonicalize().ok()?, Path::new(path))
}

#[cfg(any(target_os = "android", target_os = "ios", test))]
fn checked_import(root: &Path, path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    let file = path.canonicalize().ok()?;
    let folder = file.parent()?;
    let hex = folder.file_name()?.to_str()?;
    let named = hex.len() == 32
        && hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    (named && folder.parent()? == root).then_some(file)
}

/// Deletes an opened document's copy and its folder once it was read; best effort, as the next
/// start clears the folder anyway.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn remove_mobile_import(file: &Path) {
    let _ = std::fs::remove_file(file);
    if let Some(folder) = file.parent() {
        let _ = std::fs::remove_dir(folder);
    }
}

/// The deadhand wipe's share of the mobile caches: the opened-document copies and the
/// export handoffs live outside the data folder, so the wipe deletes them here. Best effort; a
/// wipe begun runs it again at the next start.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn wipe_mobile_caches(app: &tauri::AppHandle) {
    use tauri::Manager;
    let mut folders = Vec::new();
    if let Ok(cache) = app.path().app_cache_dir() {
        folders.push(cache.join("mobile-imports"));
        folders.push(cache.join("mobile-exports"));
    }
    // The account backup handoff sits in the external cache (`mobile_backup_export_destination`).
    #[cfg(target_os = "android")]
    if let Ok(cache) = app.path().cache_dir() {
        folders.push(cache.join("mobile-exports"));
    }
    if let Err(error) = remove_cache_folders(&folders) {
        tracing::warn!(%error, "the deadhand wipe left a mobile cache behind");
    }
}

/// Deletes each of these literal paths: a folder with all it holds, a symlink or a file by
/// itself (a link is never followed). Goes on past a failure and reports the first one.
#[cfg(any(target_os = "android", target_os = "ios", all(test, windows)))]
fn remove_cache_folders(folders: &[PathBuf]) -> io::Result<()> {
    let mut failure = None;
    for folder in folders {
        let removed = match std::fs::symlink_metadata(folder) {
            Ok(metadata) if metadata.file_type().is_dir() => std::fs::remove_dir_all(folder),
            Ok(_) => std::fs::remove_file(folder),
            Err(error) => Err(error),
        };
        match removed {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

pub(crate) fn record_saved_attachment(
    account: AccountId,
    destination: &Path,
) -> Result<(), crate::state::DesktopStateError> {
    let mut saved = SAVED_ATTACHMENTS
        .lock()
        .map_err(|_| crate::state::DesktopStateError::StateUnavailable)?;
    saved.retain(|(owner, path)| *owner != account || path != destination);
    saved.push_back((account, destination.to_path_buf()));
    while saved.len() > 128 {
        saved.pop_front();
    }
    Ok(())
}

pub(crate) fn saved_attachment_path(
    account: AccountId,
    destination: &str,
) -> Result<PathBuf, crate::state::DesktopStateError> {
    let saved = SAVED_ATTACHMENTS
        .lock()
        .map_err(|_| crate::state::DesktopStateError::StateUnavailable)?;
    let path = Path::new(destination);
    saved
        .iter()
        .find(|(owner, held)| *owner == account && held == path)
        .map(|(_, held)| held.clone())
        .ok_or(crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable)
}

/// A stable origin for Hub's peer-to-peer attachments. No contact identity,
/// message id, content hash or fabricated web address is disclosed to the OS.
#[cfg(target_os = "windows")]
const RECEIVED_SOURCE: &str = "hub://received-attachment";

pub(crate) fn protect_received_file(staging: &Path, destination: &Path) -> io::Result<()> {
    protect_platform(staging, destination)
}

pub(crate) fn export_protection_hook() -> (
    hub_app::AttachmentExportProtection,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    export_protection_hook_with(protect_received_file)
}

fn export_protection_hook_with(
    protect: impl FnOnce(&Path, &Path) -> io::Result<()> + Send + 'static,
) -> (
    hub_app::AttachmentExportProtection,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let failed = Arc::new(AtomicBool::new(false));
    let from_hook = Arc::clone(&failed);
    let hook = Box::new(move |staging: &Path, destination: &Path| {
        let result = protect(staging, destination);
        if result.is_err() {
            from_hook.store(true, Ordering::Release);
        }
        result
    });
    (hook, failed)
}

pub(crate) fn export_error(
    protection_failed: &std::sync::atomic::AtomicBool,
    ordinary_error: crate::state::DesktopStateError,
) -> crate::state::DesktopStateError {
    if protection_failed.load(std::sync::atomic::Ordering::Acquire) {
        crate::state::DesktopStateError::AttachmentProtectionFailed
    } else {
        ordinary_error
    }
}

#[cfg(target_os = "windows")]
fn protect_platform(staging: &Path, destination: &Path) -> io::Result<()> {
    protect_windows_file_with(
        staging,
        destination,
        windows_named_streams_supported,
        windows_write_origin_zone,
        save_on_attachment_sta,
    )
}

/// How long a caller waits for the shared STA, queueing included. Generous
/// enough for an antivirus scan of a large file; past it the file is not
/// published, and the worker drops the late reply.
#[cfg(target_os = "windows")]
const ATTACHMENT_STA_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The one process-wide Attachment Services apartment. A per-file apartment
/// let deferred shell/antivirus work queued during Save call into a torn-down
/// apartment in combase, so the apartment now lives as long as the process.
#[cfg(target_os = "windows")]
enum AttachmentSta {
    /// Not started yet; one failed start earns exactly one retry.
    Unstarted {
        failed_once: bool,
    },
    Running(AttachmentStaHandle),
    /// Init failed twice, or the worker stopped: every request fails closed.
    Dead,
}

#[cfg(target_os = "windows")]
static ATTACHMENT_STA: Mutex<AttachmentSta> =
    Mutex::new(AttachmentSta::Unstarted { failed_once: false });

/// The threads that served Attachment Services requests, for the tests.
#[cfg(all(test, target_os = "windows"))]
static ATTACHMENT_STA_THREADS: Mutex<Vec<std::thread::ThreadId>> = Mutex::new(Vec::new());

#[cfg(target_os = "windows")]
#[derive(Clone)]
struct AttachmentStaHandle {
    requests: std::sync::mpsc::Sender<AttachmentStaRequest>,
    wake: WakeEvent,
}

#[cfg(target_os = "windows")]
struct AttachmentStaRequest {
    staging: PathBuf,
    destination: PathBuf,
    /// Capacity one: the worker's reply never blocks, even after a timeout.
    reply: std::sync::mpsc::SyncSender<io::Result<()>>,
}

/// An auto-reset event, created once and never closed while the worker runs.
#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
struct WakeEvent(windows::Win32::Foundation::HANDLE);

// SAFETY: a kernel event handle may be signalled and waited on from any thread.
#[cfg(target_os = "windows")]
unsafe impl Send for WakeEvent {}
#[cfg(target_os = "windows")]
unsafe impl Sync for WakeEvent {}

#[cfg(target_os = "windows")]
fn os_error(error: windows::core::Error) -> io::Error {
    io::Error::other(error.to_string())
}

/// Hands one Save to the shared STA and waits, bounded, for its verdict.
/// Attachment Services is apartment-threaded, and a Tokio blocking worker can
/// already be MTA; the caller's own apartment is never used.
#[cfg(target_os = "windows")]
fn save_on_attachment_sta(staging: &Path, destination: &Path) -> io::Result<()> {
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    use windows::Win32::System::Threading::SetEvent;

    let worker = attachment_sta()?;
    let (reply, response) = sync_channel(1);
    let request = AttachmentStaRequest {
        staging: staging.to_path_buf(),
        destination: destination.to_path_buf(),
        reply,
    };
    if worker.requests.send(request).is_err() {
        return Err(retire_attachment_sta());
    }
    // Queue first, then signal: a wake can never precede its request.
    unsafe { SetEvent(worker.wake.0) }.map_err(os_error)?;
    match response.recv_timeout(ATTACHMENT_STA_TIMEOUT) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "attachment protection timed out",
        )),
        // Only a worker that unwound drops a reply unanswered.
        Err(RecvTimeoutError::Disconnected) => Err(retire_attachment_sta()),
    }
}

/// The running worker, started on first use. A failed start is retried once,
/// on the next request; after that, or once the worker stops, never again.
#[cfg(target_os = "windows")]
fn attachment_sta() -> io::Result<AttachmentStaHandle> {
    let mut state = ATTACHMENT_STA
        .lock()
        .map_err(|_| io::Error::other("attachment protection worker unavailable"))?;
    let failed_once = match &*state {
        AttachmentSta::Running(worker) => return Ok(worker.clone()),
        AttachmentSta::Dead => {
            return Err(io::Error::other("attachment protection worker unavailable"));
        }
        AttachmentSta::Unstarted { failed_once } => *failed_once,
    };
    match start_attachment_sta() {
        Ok(worker) => {
            *state = AttachmentSta::Running(worker.clone());
            Ok(worker)
        }
        Err(error) => {
            *state = if failed_once {
                AttachmentSta::Dead
            } else {
                AttachmentSta::Unstarted { failed_once: true }
            };
            Err(error)
        }
    }
}

#[cfg(target_os = "windows")]
fn retire_attachment_sta() -> io::Error {
    *ATTACHMENT_STA
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = AttachmentSta::Dead;
    io::Error::other("attachment protection worker stopped")
}

#[cfg(target_os = "windows")]
fn start_attachment_sta() -> io::Result<AttachmentStaHandle> {
    use windows::{
        Win32::{Foundation::CloseHandle, System::Threading::CreateEventW},
        core::PCWSTR,
    };
    // Auto-reset: one signal wakes the worker once, and it then drains every
    // queued request before it waits again.
    let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map_err(os_error)?;
    let wake = WakeEvent(event);
    let (requests, queue) = std::sync::mpsc::channel();
    let (ready, started) = std::sync::mpsc::sync_channel(1);
    let init = std::thread::Builder::new()
        .name("yappers-attachment-sta".into())
        .spawn(move || run_attachment_sta(queue, wake, ready))
        .and_then(|_| {
            started
                .recv()
                .unwrap_or_else(|_| Err(io::Error::other("attachment protection worker failed")))
        });
    match init {
        Ok(()) => Ok(AttachmentStaHandle { requests, wake }),
        Err(error) => {
            // The worker never waits on the event after a failed start.
            let _ = unsafe { CloseHandle(event) };
            Err(error)
        }
    }
}

#[cfg(target_os = "windows")]
fn run_attachment_sta(
    queue: std::sync::mpsc::Receiver<AttachmentStaRequest>,
    wake: WakeEvent,
    ready: std::sync::mpsc::SyncSender<io::Result<()>>,
) {
    use windows::Win32::System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoWaitForMultipleHandles},
        Threading::INFINITE,
    };
    // Deliberately never balanced by CoUninitialize: deferred shell or
    // antivirus work queued during a Save may run at any later time, so this
    // apartment stays alive for the whole process.
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .map_err(os_error);
    let initialized = init.is_ok();
    if ready.send(init).is_err() || !initialized {
        return;
    }
    // COM's own STA wait: while blocked on the wake event it runs the COM
    // modal loop, which in an STA pumps the messages COM needs and dispatches
    // incoming COM calls, so callbacks into this apartment are served between
    // requests with no polling. The default flags: a classic STA refuses
    // COWAIT_DISPATCH_WINDOW_MESSAGES with CO_E_NOT_SUPPORTED.
    let flags = 0;
    loop {
        while let Ok(request) = queue.try_recv() {
            #[cfg(test)]
            if let Ok(mut threads) = ATTACHMENT_STA_THREADS.lock() {
                let current = std::thread::current().id();
                if !threads.contains(&current) {
                    threads.push(current);
                }
            }
            let result = save_with_attachment_services(&request.staging, &request.destination);
            // A caller that timed out has dropped its receiver: drop the reply.
            let _ = request.reply.try_send(result);
        }
        // A wait failure stops the worker; its dropped queue fails every
        // later request closed instead of respawning.
        let woke = unsafe { CoWaitForMultipleHandles(flags, INFINITE, &[wake.0]) };
        if woke.is_err() {
            return;
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn protect_windows_file_with(
    staging: &Path,
    destination: &Path,
    named_streams: impl FnOnce(&Path) -> io::Result<bool>,
    mut stamp: impl FnMut(&Path) -> io::Result<()>,
    scan: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    require_regular_staging(staging)?;
    let supports_named_streams = named_streams(staging)?;
    if supports_named_streams {
        // Explicitly mark internet origin before the policy/scan even though
        // Hub's scheme has no guaranteed URL-zone mapping.
        stamp(staging)?;
    }
    // FAT/exFAT cannot retain a Mark of the Web, but policy and antivirus
    // still run. No scanner/permission failure is treated as a volume fallback.
    scan(staging, destination)?;
    // Attachment trust services can delete or alter a file, even when the
    // call succeeds. Never re-create a deleted base through an ADS write.
    require_regular_staging(staging)?;
    if supports_named_streams {
        stamp(staging)?;
    }
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
fn require_regular_staging(staging: &Path) -> io::Result<()> {
    let metadata = std::fs::symlink_metadata(staging)?;
    if metadata.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "received staging is no longer a regular file",
        ))
    }
}

#[cfg(target_os = "windows")]
fn windows_named_streams_supported(staging: &Path) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE, Storage::FileSystem::GetVolumeInformationByHandleW,
        System::SystemServices::FILE_NAMED_STREAMS,
    };
    let file = std::fs::File::open(staging)?;
    let mut flags = 0;
    // Query the volume of this exact staging file, including mount points.
    // The borrowed handle stays alive throughout the synchronous query and
    // is closed before Attachment Services may delete or alter its file.
    unsafe {
        GetVolumeInformationByHandleW(
            HANDLE(file.as_raw_handle()),
            None,
            None,
            None,
            Some(&mut flags),
            None,
        )
    }
    .map_err(|error| io::Error::other(error.to_string()))?;
    Ok(flags & FILE_NAMED_STREAMS != 0)
}

#[cfg(target_os = "windows")]
fn windows_write_origin_zone(staging: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    // Open an existing base without delete sharing before creating its stream.
    // If a scanner removed it, this open fails; a later deletion cannot make
    // the stream write accidentally create an empty replacement base file.
    let base = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .open(staging)?;
    if !base.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "received staging is no longer a regular file",
        ));
    }
    let mut zone_path = staging.as_os_str().to_os_string();
    zone_path.push(":Zone.Identifier");
    std::fs::write(
        zone_path,
        format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={RECEIVED_SOURCE}\r\n"),
    )
}

/// Runs only on the shared STA worker, whose apartment is already initialized.
#[cfg(target_os = "windows")]
fn save_with_attachment_services(staging: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            Foundation::HMODULE,
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            System::LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
                GetModuleHandleExW,
            },
            UI::Shell::{AttachmentServices, IAttachmentExecute},
        },
        core::{GUID, Interface, PCWSTR},
    };

    let wide = |value: &std::ffi::OsStr| -> io::Result<Vec<u16>> {
        let mut value: Vec<u16> = value.encode_wide().collect();
        if value.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid file path",
            ));
        }
        value.push(0);
        Ok(value)
    };
    let local = wide(staging.as_os_str())?;
    let name = wide(destination.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "missing received file name")
    })?)?;
    let source = wide(std::ffi::OsStr::new(RECEIVED_SOURCE))?;
    let title = wide(std::ffi::OsStr::new("Yappers"))?;
    // Each NUL-terminated buffer outlives its synchronous COM calls. Save runs
    // registered attachment policy/antivirus; Execute is deliberately never called.
    unsafe {
        let attachment: IAttachmentExecute =
            CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER).map_err(os_error)?;
        // Deferred shell work may outlive this object. Pin the actual server
        // code before releasing it; FROM_ADDRESS treats this pointer as code.
        let server_method = Interface::vtable(&attachment).Save;
        let mut module = HMODULE::default();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            PCWSTR(server_method as *const () as *const u16),
            &mut module,
        )
        .map_err(os_error)?;
        attachment
            .SetClientGuid(&GUID::from_u128(0x30f0b240_a6e0_41ef_99fb_c8a4fc2f2f69))
            .map_err(os_error)?;
        attachment
            .SetClientTitle(PCWSTR(title.as_ptr()))
            .map_err(os_error)?;
        attachment
            .SetLocalPath(PCWSTR(local.as_ptr()))
            .map_err(os_error)?;
        attachment
            .SetFileName(PCWSTR(name.as_ptr()))
            .map_err(os_error)?;
        attachment
            .SetSource(PCWSTR(source.as_ptr()))
            .map_err(os_error)?;
        attachment.Save().map_err(os_error)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn protect_platform(staging: &Path, _destination: &Path) -> io::Result<()> {
    use std::{
        ffi::CString,
        os::unix::ffi::OsStrExt,
        time::{SystemTime, UNIX_EPOCH},
    };
    let path = CString::new(staging.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid file path"))?;
    let name = c"com.apple.quarantine";
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let quarantine = format!("0083;{seconds:x};Yappers;");
    // The path and attribute buffers remain alive for this synchronous call.
    // No follow-up open/execute is issued; Gatekeeper handles a later user open.
    let result = unsafe {
        libc::setxattr(
            path.as_ptr(),
            name.as_ptr(),
            quarantine.as_ptr().cast(),
            quarantine.len(),
            0,
            0,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn protect_platform(_staging: &Path, _destination: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn the_wipe_removes_the_mobile_caches_and_only_them() {
        let directory = tempfile::tempdir().unwrap();
        let imports = directory.path().join("mobile-imports");
        let exports = directory.path().join("mobile-exports");
        std::fs::create_dir_all(imports.join("0123456789abcdef0123456789abcdef")).unwrap();
        std::fs::write(
            imports
                .join("0123456789abcdef0123456789abcdef")
                .join("doc.pdf"),
            b"opened",
        )
        .unwrap();
        std::fs::create_dir_all(&exports).unwrap();
        std::fs::write(exports.join("photo.jpg"), b"exported").unwrap();
        let kept = directory.path().join("webview");
        std::fs::create_dir_all(&kept).unwrap();

        remove_cache_folders(&[
            imports.clone(),
            exports.clone(),
            directory.path().join("missing"),
        ])
        .unwrap();

        assert!(!imports.exists());
        assert!(!exports.exists());
        assert!(kept.exists());
    }

    #[test]
    fn protected_files_keep_their_mark_when_the_process_outlives_the_sta_calls() {
        let directory = tempfile::tempdir().unwrap();
        let mut saved = Vec::new();
        for index in 0..2 {
            let staged = directory.path().join(format!(".delayed-{index}.tmp"));
            let destination = directory.path().join(format!("received-{index}.txt"));
            let contents = format!("received attachment lifetime fixture {index}\n");
            std::fs::write(&staged, contents.as_bytes()).unwrap();
            protect_received_file(&staged, &destination).unwrap();
            std::fs::rename(&staged, &destination).unwrap();
            saved.push((destination, contents));
        }
        // Keep this process alive after both Saves return. A delayed shell or
        // antivirus callback must not reach an unloaded module or apartment.
        std::thread::sleep(std::time::Duration::from_secs(10));
        for (destination, contents) in saved {
            assert_eq!(std::fs::read(&destination).unwrap(), contents.as_bytes());
            let zone =
                std::fs::read_to_string(format!("{}:Zone.Identifier", destination.display()))
                    .unwrap();
            assert!(zone.contains("ZoneId=3"));
            assert!(zone.contains(RECEIVED_SOURCE));
        }
    }

    #[test]
    fn submitted_to_attachment_services_and_has_internet_zone_before_publication() {
        // Independent worker apartment: no COM initialization from the runner.
        std::thread::spawn(|| {
            let directory = tempfile::tempdir().unwrap();
            let staged = directory.path().join(".received.tmp");
            let destination = directory.path().join("received.txt");
            std::fs::write(&staged, b"received attachment test\n").unwrap();
            protect_received_file(&staged, &destination).unwrap();
            std::fs::rename(&staged, &destination).unwrap();
            let zone =
                std::fs::read_to_string(format!("{}:Zone.Identifier", destination.display()))
                    .unwrap();
            assert!(zone.contains("ZoneId=3"));
            assert!(zone.contains(RECEIVED_SOURCE));
            assert_eq!(
                std::fs::read(&destination).unwrap(),
                b"received attachment test\n"
            );
        })
        .join()
        .unwrap();
    }

    #[test]
    fn received_file_protection_uses_sta_even_from_existing_mta_worker() {
        std::thread::spawn(|| {
            use windows::Win32::System::Com::{
                COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
            };
            struct Mta;
            impl Drop for Mta {
                fn drop(&mut self) {
                    unsafe { CoUninitialize() };
                }
            }
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                .ok()
                .unwrap();
            let _mta = Mta;
            let directory = tempfile::tempdir().unwrap();
            let staged = directory.path().join(".mta-received.tmp");
            let destination = directory.path().join("from-mta.txt");
            std::fs::write(&staged, b"received from an MTA worker").unwrap();
            protect_received_file(&staged, &destination).unwrap();
            std::fs::rename(&staged, &destination).unwrap();
            assert!(
                std::fs::read_to_string(format!("{}:Zone.Identifier", destination.display()))
                    .unwrap()
                    .contains("ZoneId=3")
            );
        })
        .join()
        .unwrap();
    }

    #[test]
    fn concurrent_protections_are_served_by_one_long_lived_sta_thread() {
        let directory = tempfile::tempdir().unwrap();
        let callers: Vec<_> = (0..8)
            .map(|caller| {
                let root = directory.path().to_path_buf();
                std::thread::spawn(move || {
                    for index in 0..4 {
                        let staged = root.join(format!(".concurrent-{caller}-{index}.tmp"));
                        let destination = root.join(format!("concurrent-{caller}-{index}.txt"));
                        let contents = format!("concurrent fixture {caller} {index}\n");
                        std::fs::write(&staged, contents.as_bytes()).unwrap();
                        protect_received_file(&staged, &destination).unwrap();
                        std::fs::rename(&staged, &destination).unwrap();
                        assert_eq!(std::fs::read(&destination).unwrap(), contents.as_bytes());
                    }
                    std::thread::current().id()
                })
            })
            .collect();
        let callers: Vec<_> = callers
            .into_iter()
            .map(|caller| caller.join().unwrap())
            .collect();
        let served = ATTACHMENT_STA_THREADS.lock().unwrap().clone();
        assert_eq!(served.len(), 1, "every Save runs on the one shared STA");
        assert!(!callers.contains(&served[0]));
        for caller in 0..8 {
            for index in 0..4 {
                let zone = std::fs::read_to_string(
                    directory
                        .path()
                        .join(format!("concurrent-{caller}-{index}.txt:Zone.Identifier")),
                )
                .unwrap();
                assert!(zone.contains("ZoneId=3"));
            }
        }
    }
}

#[cfg(test)]
mod volume_tests {
    use super::*;
    use std::{io::Write, sync::Arc};

    fn staging(directory: &Path) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new_in(directory).unwrap();
        file.write_all(b"verified received bytes\n").unwrap();
        file.as_file().sync_all().unwrap();
        file
    }

    fn publish(
        staging: tempfile::NamedTempFile,
        destination: &Path,
        protect: impl FnOnce(&Path, &Path) -> io::Result<()> + Send + 'static,
    ) -> io::Result<()> {
        let (protect, _) = export_protection_hook_with(protect);
        protect(staging.path(), destination)?;
        staging
            .persist_noclobber(destination)
            .map_err(|error| error.error)?;
        Ok(())
    }

    #[test]
    fn a_volume_without_named_streams_still_scans_and_publishes_exact_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("received.txt");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let trace = Arc::clone(&calls);
        publish(
            staging(directory.path()),
            &destination,
            move |staged, intended| {
                protect_windows_file_with(
                    staged,
                    intended,
                    |_| {
                        trace.lock().unwrap().push("volume");
                        Ok(false)
                    },
                    |_| panic!("a no-stream volume must not attempt an ADS write"),
                    |path, intended| {
                        trace.lock().unwrap().push("scan");
                        assert_eq!(intended.file_name().unwrap(), "received.txt");
                        assert_eq!(std::fs::read(path).unwrap(), b"verified received bytes\n");
                        Ok(())
                    },
                )
            },
        )
        .unwrap();
        assert_eq!(*calls.lock().unwrap(), ["volume", "scan"]);
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"verified received bytes\n"
        );
        let mut stream = destination.as_os_str().to_os_string();
        stream.push(":Zone.Identifier");
        assert!(!Path::new(&stream).exists());
    }

    #[test]
    fn a_named_stream_volume_is_stamped_before_and_after_the_scanner() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("received.txt");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let trace = Arc::clone(&calls);
        publish(
            staging(directory.path()),
            &destination,
            move |staged, intended| {
                protect_windows_file_with(
                    staged,
                    intended,
                    |_| {
                        trace.lock().unwrap().push("volume");
                        Ok(true)
                    },
                    |_| {
                        trace.lock().unwrap().push("stamp");
                        Ok(())
                    },
                    |_, _| {
                        trace.lock().unwrap().push("scan");
                        Ok(())
                    },
                )
            },
        )
        .unwrap();
        assert_eq!(*calls.lock().unwrap(), ["volume", "stamp", "scan", "stamp"]);
        assert_eq!(
            std::fs::read(destination).unwrap(),
            b"verified received bytes\n"
        );
    }

    #[test]
    fn marking_errors_on_a_capable_volume_keep_existing_destination_and_drop_staging() {
        for fail_stamp in [1, 2] {
            let directory = tempfile::tempdir().unwrap();
            let destination = directory.path().join("received.txt");
            std::fs::write(&destination, b"previous").unwrap();
            let file = staging(directory.path());
            let staged_path = file.path().to_path_buf();
            let scanned = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let from_scan = Arc::clone(&scanned);
            let result = publish(file, &destination, move |staged, intended| {
                let mut stamps = 0;
                protect_windows_file_with(
                    staged,
                    intended,
                    |_| Ok(true),
                    |_| {
                        stamps += 1;
                        if stamps == fail_stamp {
                            Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "mark refused",
                            ))
                        } else {
                            Ok(())
                        }
                    },
                    |_, _| {
                        from_scan.store(true, std::sync::atomic::Ordering::Release);
                        Ok(())
                    },
                )
            });
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(
                scanned.load(std::sync::atomic::Ordering::Acquire),
                fail_stamp == 2
            );
            assert!(!staged_path.exists());
            assert_eq!(std::fs::read(destination).unwrap(), b"previous");
        }
    }

    #[test]
    fn scanner_refusal_is_preserved_on_both_volume_capabilities() {
        for supported in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let destination = directory.path().join("received.txt");
            let file = staging(directory.path());
            let staged_path = file.path().to_path_buf();
            let result = publish(file, &destination, move |staged, intended| {
                protect_windows_file_with(
                    staged,
                    intended,
                    |_| Ok(supported),
                    |_| Ok(()),
                    |_, _| {
                        Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "scanner refused",
                        ))
                    },
                )
            });
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            assert!(!destination.exists());
            assert!(!staged_path.exists());
        }
    }

    #[test]
    fn a_successful_scanner_that_deletes_staging_cannot_recreate_or_publish_it() {
        for supported in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let destination = directory.path().join("received.txt");
            let file = staging(directory.path());
            let staged_path = file.path().to_path_buf();
            let stamps = Arc::new(Mutex::new(0));
            let from_stamp = Arc::clone(&stamps);
            let result = publish(file, &destination, move |staged, intended| {
                protect_windows_file_with(
                    staged,
                    intended,
                    |_| Ok(supported),
                    |_| {
                        *from_stamp.lock().unwrap() += 1;
                        Ok(())
                    },
                    |path, _| {
                        std::fs::remove_file(path)?;
                        Ok(())
                    },
                )
            });
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
            assert_eq!(*stamps.lock().unwrap(), usize::from(supported));
            assert!(!staged_path.exists());
            assert!(!destination.exists());
        }
    }

    #[test]
    fn unknown_volume_capability_does_not_bypass_protection() {
        let directory = tempfile::tempdir().unwrap();
        let file = staging(directory.path());
        let destination = directory.path().join("received.txt");
        let result = protect_windows_file_with(
            file.path(),
            &destination,
            |_| {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "volume query refused",
                ))
            },
            |_| panic!("volume query failure must stop marking"),
            |_, _| panic!("volume query failure must stop scanning"),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(!destination.exists());
    }
}

#[cfg(test)]
mod saved_path_tests {
    use super::*;

    #[test]
    fn reveal_requires_a_recorded_save_in_the_same_account() {
        let owner = AccountId::from_bytes([0x3a; 32]);
        let other = AccountId::from_bytes([0x3b; 32]);
        let directory = tempfile::tempdir().unwrap();
        let saved = directory.path().join("received.exe");
        let arbitrary = directory.path().join("arbitrary.exe");
        record_saved_attachment(owner, &saved).unwrap();
        assert_eq!(
            saved_attachment_path(owner, &saved.to_string_lossy()).unwrap(),
            saved
        );
        assert!(saved_attachment_path(other, &saved.to_string_lossy()).is_err());
        assert!(saved_attachment_path(owner, &arbitrary.to_string_lossy()).is_err());
        // There is no executable-open branch: the only admitted action is a
        // reveal of the recorded destination, with the extension preserved.
        assert_eq!(saved.extension().unwrap(), "exe");
    }

    #[test]
    fn only_a_failed_os_protection_hook_has_the_protection_failure_ipc_code() {
        use crate::{command_error::CommandError, state::DesktopStateError};
        let directory = tempfile::tempdir().unwrap();
        let staged = directory.path().join(".received.tmp");
        let destination = directory.path().join("received.txt");
        std::fs::write(&staged, b"verified staging").unwrap();
        for fail in [false, true] {
            let (hook, failure) = export_protection_hook_with(move |staged, intended| {
                assert_eq!(std::fs::read(staged).unwrap(), b"verified staging");
                assert_eq!(intended.file_name().unwrap(), "received.txt");
                if fail {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "injected OS protection refusal",
                    ))
                } else {
                    Ok(())
                }
            });
            assert!(matches!(
                export_error(
                    &failure,
                    DesktopStateError::SpaceAttachmentSourceUnavailable
                ),
                DesktopStateError::SpaceAttachmentSourceUnavailable
            ));
            assert_eq!(hook(&staged, &destination).is_err(), fail);
            let error = export_error(
                &failure,
                DesktopStateError::SpaceAttachmentSourceUnavailable,
            );
            if fail {
                assert!(matches!(
                    error,
                    DesktopStateError::AttachmentProtectionFailed
                ));
            } else {
                assert!(matches!(
                    error,
                    DesktopStateError::SpaceAttachmentSourceUnavailable
                ));
            }
            let json = serde_json::to_value(CommandError::from(error)).unwrap();
            assert_eq!(
                json["code"],
                if fail {
                    "attachment_protection_failed"
                } else {
                    "space_attachment_source_unavailable"
                }
            );
            assert!(!destination.exists());
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod quarantine_tests {
    use super::*;
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    #[test]
    fn received_file_keeps_quarantine_and_contents_after_publication() {
        let directory = tempfile::tempdir().unwrap();
        let staged = directory.path().join(".received.tmp");
        let destination = directory.path().join("received.txt");
        let contents = b"received attachment quarantine test\n";
        std::fs::write(&staged, contents).unwrap();
        protect_received_file(&staged, &destination).unwrap();
        std::fs::rename(&staged, &destination).unwrap();
        let path = CString::new(destination.as_os_str().as_bytes()).unwrap();
        let mut value = [0_u8; 256];
        // The destination and output buffers outlive the synchronous read.
        let length = unsafe {
            libc::getxattr(
                path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        assert!(length > 0, "{}", io::Error::last_os_error());
        let length = usize::try_from(length).unwrap();
        assert!(length <= value.len());
        let attribute = std::str::from_utf8(&value[..length]).unwrap();
        let fields: Vec<_> = attribute.split(';').collect();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0], "0083");
        assert!(u64::from_str_radix(fields[1], 16).is_ok());
        assert_eq!(fields[2], "Yappers");
        assert_eq!(std::fs::read(destination).unwrap(), contents);
    }
}

#[cfg(test)]
mod mobile_import_tests {
    use super::*;

    #[test]
    fn only_a_file_directly_in_an_import_folder_is_accepted() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("mobile-imports");
        let folder = root.join("0123456789abcdef0123456789abcdef");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("yappers-account-backup.yabk");
        std::fs::write(&file, b"backup").unwrap();
        let root = root.canonicalize().unwrap();
        assert_eq!(
            checked_import(&root, &file),
            Some(file.canonicalize().unwrap())
        );

        // A relative path, a folder, a path climbing out and a folder not named by the engine.
        assert_eq!(
            checked_import(&root, Path::new("yappers-account-backup.yabk")),
            None
        );
        assert_eq!(checked_import(&root, &folder), None);
        assert_eq!(
            checked_import(&root, &folder.join("..").join("..").join("x")),
            None
        );
        let odd = root.join("not-a-staging-folder");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join("f"), b"x").unwrap();
        assert_eq!(checked_import(&root, &odd.join("f")), None);
        // The exports root next to it is not the imports root.
        let exports = directory
            .path()
            .join("mobile-exports")
            .join("0123456789abcdef0123456789abcdef");
        std::fs::create_dir_all(&exports).unwrap();
        std::fs::write(exports.join("f"), b"x").unwrap();
        assert_eq!(checked_import(&root, &exports.join("f")), None);
        // A file nested one folder deeper is refused.
        let nested = folder.join("0123456789abcdef0123456789abcdef");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("f"), b"x").unwrap();
        assert_eq!(checked_import(&root, &nested.join("f")), None);
    }
}
