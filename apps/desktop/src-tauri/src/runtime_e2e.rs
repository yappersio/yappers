//! Plaintext delivery capture and off-screen clients for explicit, unsigned runtime-e2e builds.
use std::{
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock},
};
use tauri::utils::config::WindowConfig;

pub(crate) const NOTICE_SINK_MARKER: &str = "YAPPERS_RUNTIME_E2E_NOTICE_SINK_V1";
/// Set to `1` by the runtime harness; it also checks that a binary holds this name.
const BACKGROUND_ENV: &str = "HUB_E2E_BACKGROUND";
const OFFSCREEN: f64 = -32_000.0;

/// A harness client that stays off every screen and never takes the owner's focus.
pub(crate) fn background() -> bool {
    static BACKGROUND: OnceLock<bool> = OnceLock::new();
    *BACKGROUND.get_or_init(|| std::env::var_os(BACKGROUND_ENV).is_some_and(|value| value == "1"))
}

/// Android: an app process takes no environment from `adb`, so the harness
/// writes the variables it would set into `files/yappers-e2e.env` of the app's
/// own data folder (`run-as`), one `NAME=value` per line, and this loads them
/// before anything reads the environment. Only an unsigned runtime-e2e build
/// has it; a missing file changes nothing.
#[cfg(target_os = "android")]
pub(crate) fn load_android_env() {
    let Ok(command_line) = std::fs::read("/proc/self/cmdline") else {
        return;
    };
    let Some(package) = android_package(&command_line) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(format!("/data/data/{package}/files/yappers-e2e.env"))
    else {
        return;
    };
    for (name, value) in env_lines(&text) {
        // SAFETY: called first thing in `run`, before the runtime or any other
        // thread of this library exists.
        unsafe { std::env::set_var(name, value) };
    }
}

/// The package of an Android process from its command line (`io.yappers.app`
/// or `io.yappers.app:service`).
#[cfg(any(target_os = "android", test))]
fn android_package(command_line: &[u8]) -> Option<String> {
    let name = command_line.split(|byte| *byte == 0).next()?;
    let name = std::str::from_utf8(name).ok()?.split(':').next()?;
    let plain = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'_');
    plain.then(|| name.to_owned())
}

/// The `NAME=value` lines of the harness file; only `HUB_` names count.
#[cfg(any(target_os = "android", test))]
fn env_lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| {
        let (name, value) = line.trim_end_matches('\r').split_once('=')?;
        let plain = name.starts_with("HUB_")
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
        plain.then_some((name, value))
    })
}

/// H1: the harness owns restarts when this is `1`; the app exits with
/// [`RESTART_EXIT_CODE`] instead of re-execing outside the harness's job.
#[cfg(feature = "runtime-e2e")]
const RESTART_EXITS_ENV: &str = "HUB_E2E_RESTART_EXITS";
/// H1: the process exit a harness restart produces, distinct from a crash.
#[cfg(feature = "runtime-e2e")]
pub(crate) const RESTART_EXIT_CODE: i32 = 75;

/// H1: whether a harness restart should exit instead of re-execing.
#[cfg(feature = "runtime-e2e")]
pub(crate) fn restart_exits() -> bool {
    restart_exits_value(std::env::var_os(RESTART_EXITS_ENV).as_deref())
}

#[cfg(feature = "runtime-e2e")]
fn restart_exits_value(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| value == "1")
}

/// H1: ends this process with the harness restart code (the harness then
/// starts the same client on the same data dir).
#[cfg(feature = "runtime-e2e")]
pub(crate) fn exit_for_restart() -> ! {
    std::process::exit(RESTART_EXIT_CODE);
}

/// Opens a window unfocused, unfocusable, outside the taskbar and off every screen. Its first
/// show then does not activate it, and it stays shown: WebView2 can stop producing frames for a
/// hidden or minimised window.
pub(crate) fn place_in_background(window: &mut WindowConfig) {
    window.focus = false;
    window.focusable = false;
    window.skip_taskbar = true;
    window.center = false;
    window.x = Some(OFFSCREEN);
    window.y = Some(OFFSCREEN);
}

/// BKP-03: set by the runtime harness to one directory for every client of a run; the clients
/// publish and look up short codes and restore locators there instead of a pkarr relay, which
/// local-only mode never reaches.
const REGISTRY_ENV: &str = "HUB_E2E_REGISTRY_DIR";

/// Points `app`'s short codes and restore locators at the harness's shared directory, when the
/// harness set one.
pub(crate) fn install_registry(app: &hub_app::HubApp) {
    let Some(directory) = std::env::var_os(REGISTRY_ENV) else {
        return;
    };
    match hub_net::short_code_registry::file::FileShortCodeRegistry::new(directory) {
        Ok(registry) => app
            .short_codes()
            .use_registry(std::sync::Arc::new(registry)),
        Err(error) => tracing::warn!(%error, "runtime-e2e: the shared registry is unavailable"),
    }
}

/// The release gate's read-only view of the persisted rows. Nothing here exposes a key or a
/// value: the full and user-data fingerprints, their counts, and the synthetic migration marker.
#[cfg(feature = "runtime-e2e")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RuntimeE2eStoreFingerprint {
    schema_version: u64,
    table_count: usize,
    row_count: u64,
    digest: String,
    data_table_count: usize,
    data_row_count: u64,
    data_digest: String,
    data_table_names: Vec<String>,
    operational_table_names: Vec<String>,
    migration_marker: Option<u64>,
    table_digests: std::collections::BTreeMap<String, String>,
}

#[cfg(feature = "runtime-e2e")]
#[tauri::command]
pub(crate) fn runtime_e2e_store_fingerprint(
    state: crate::account_host::Active,
) -> Result<RuntimeE2eStoreFingerprint, crate::commands::CommandError> {
    let store = state.runtime_e2e_store();
    let unavailable = || crate::commands::CommandError::from_code("store_unavailable");
    let full = store
        .persisted_rows_fingerprint()
        .map_err(|_| unavailable())?;
    let data = store
        .persisted_data_fingerprint()
        .map_err(|_| unavailable())?;
    Ok(RuntimeE2eStoreFingerprint {
        schema_version: store.schema_version().map_err(|_| unavailable())?,
        table_count: full.table_count,
        row_count: full.row_count,
        digest: data_encoding::HEXLOWER.encode(&full.digest),
        data_table_count: data.table_count,
        data_row_count: data.row_count,
        data_digest: data_encoding::HEXLOWER.encode(&data.digest),
        data_table_names: store
            .persisted_data_table_names()
            .map_err(|_| unavailable())?,
        operational_table_names: store
            .persisted_operational_table_names()
            .map_err(|_| unavailable())?,
        migration_marker: store
            .diagnostic_meta_u64(hub_store::UPDATER_GATE_MIGRATION_KEY)
            .map_err(|_| unavailable())?,
        table_digests: store.persisted_table_digests().map_err(|_| unavailable())?,
    })
}

/// The path the next backup export/import/stage command answers for its native dialog, set by
/// the runtime harness over CDP. One path is consumed per command, so a run can import several
/// files without a dialog ever opening; a product build does not compile this module.
static BACKUP_PATH: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// Sets (or clears, with `None`) the path the next backup dialog would pick.
#[tauri::command]
pub(crate) fn runtime_e2e_set_backup_path(path: Option<String>) {
    *BACKUP_PATH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = path.map(std::path::PathBuf::from);
}

/// Takes the queued dialog path, if the harness set one.
pub(crate) fn take_backup_path() -> Option<std::path::PathBuf> {
    BACKUP_PATH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

/// Drops `paths` on the window at `x`,`y` (physical pixels of the window) as Explorer would. A
/// harness cannot move the owner's mouse to drag a real file, so on Windows the shell's own data
/// object for the files is handed to the drop target registered on the webview's window, on the
/// window's thread (a sync command runs there): the same OLE calls, the same native handler and
/// the same Tauri events and drop grant a real drag makes. Elsewhere the events are emitted.
#[tauri::command]
pub(crate) fn runtime_e2e_drop_files(
    window: tauri::Window,
    paths: Vec<std::path::PathBuf>,
    x: f64,
    y: f64,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        let origin = window.inner_position().map_err(|error| error.to_string())?;
        let hwnd = window.hwnd().map_err(|error| error.to_string())?;
        ole_drop::drop_files(
            hwnd.0 as isize,
            &paths,
            origin.x + x as i32,
            origin.y + y as i32,
        )
    }
    #[cfg(not(windows))]
    emit_drop(window, paths, x, y)
}

#[cfg(not(windows))]
fn emit_drop(
    window: tauri::Window,
    paths: Vec<std::path::PathBuf>,
    x: f64,
    y: f64,
) -> Result<(), String> {
    use tauri::{Emitter, EventTarget, Manager};
    let position = serde_json::json!({ "x": x, "y": y });
    let target = EventTarget::window(window.label());
    let emit = |event: &str, payload: serde_json::Value| {
        window
            .emit_to(target.clone(), event, payload)
            .map_err(|error| error.to_string())
    };
    emit(
        "tauri://drag-enter",
        serde_json::json!({ "paths": paths, "position": position }),
    )?;
    emit(
        "tauri://drag-over",
        serde_json::json!({ "position": position }),
    )?;
    if let Some(state) = crate::account_host::current(window.app_handle()) {
        state.grant_dropped_paths(&paths);
    }
    emit(
        "tauri://drag-drop",
        serde_json::json!({ "paths": paths, "position": position }),
    )
}

/// With `HUB_E2E_SYNTHETIC_VOICE` naming a stats file, voice runs on the swarm's synthetic audio
/// (a speaker's burst signal, no device): a harness client joins a call without the owner's
/// microphone or speakers.
#[cfg(feature = "swarm-hooks")]
pub(crate) fn install_synthetic_voice(state: &crate::state::DesktopState) {
    static VOICE: OnceLock<crate::swarm_hooks::SyntheticVoice> = OnceLock::new();
    if let Some(path) = std::env::var_os("HUB_E2E_SYNTHETIC_VOICE") {
        let voice = crate::swarm_hooks::SyntheticVoice::install(state, path.into());
        voice.set_speaker(true);
        let _ = VOICE.set(voice);
    }
}

/// A file drop through OLE, in this process, without the mouse (see [`runtime_e2e_drop_files`]).
#[cfg(windows)]
mod ole_drop {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, path::PathBuf, ptr};

    type Hresult = i32;
    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    const IID_IDATA_OBJECT: Guid = Guid(0x0000_010e, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: i32,
        y: i32,
    }
    /// `IDropTarget`'s vtable, after `IUnknown`'s three.
    #[repr(C)]
    struct DropTargetVtbl {
        _query_interface: usize,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        drag_enter:
            unsafe extern "system" fn(*mut c_void, *mut c_void, u32, Point, *mut u32) -> Hresult,
        drag_over: unsafe extern "system" fn(*mut c_void, u32, Point, *mut u32) -> Hresult,
        _drag_leave: usize,
        drop: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, Point, *mut u32) -> Hresult,
    }
    #[repr(C)]
    struct UnknownVtbl {
        _query_interface: usize,
        _add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumChildWindows(
            parent: isize,
            callback: unsafe extern "system" fn(isize, isize) -> i32,
            param: isize,
        ) -> i32;
        fn GetPropW(hwnd: isize, name: *const u16) -> *mut c_void;
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHParseDisplayName(
            name: *const u16,
            bind: *mut c_void,
            pidl: *mut *mut c_void,
            want: u32,
            got: *mut u32,
        ) -> Hresult;
        fn SHCreateDataObject(
            folder: *mut c_void,
            count: u32,
            items: *const *const c_void,
            inner: *mut c_void,
            riid: *const Guid,
            out: *mut *mut c_void,
        ) -> Hresult;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ILClone(pidl: *const c_void) -> *mut c_void;
        fn ILRemoveLastID(pidl: *mut c_void) -> i32;
        fn ILFindLastID(pidl: *const c_void) -> *mut c_void;
        fn ILFree(pidl: *mut c_void);
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    #[repr(C)]
    struct MemoryInfo {
        base: usize,
        allocation_base: usize,
        allocation_protect: u32,
        region_size: usize,
        state: u32,
        protect: u32,
        kind: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualQuery(address: *const c_void, info: *mut MemoryInfo, length: usize) -> usize;
        fn GetModuleHandleW(name: *const u16) -> isize;
        fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut isize) -> i32;
    }

    /// Whether `target`, a window's drop target pointer, is an object of this program: readable
    /// here, with its vtable in this executable. wry registers its target, from this process, on
    /// the webview's windows, also on those WebView2's browser process owns.
    unsafe fn ours(target: *mut c_void) -> bool {
        const COMMITTED: u32 = 0x1000;
        const READABLE: u32 = 0x02 | 0x04 | 0x20 | 0x40;
        const FROM_ADDRESS_UNCHANGED: u32 = 0x4 | 0x2;
        // SAFETY: the pointer is only read after the query says its page is committed and
        // readable here; the module lookups only compare addresses.
        unsafe {
            let mut info = std::mem::zeroed::<MemoryInfo>();
            if VirtualQuery(target, &mut info, std::mem::size_of::<MemoryInfo>()) == 0
                || info.state != COMMITTED
                || info.protect & READABLE == 0
            {
                return false;
            }
            let vtable = *(target as *const *const c_void);
            let mut module = 0;
            GetModuleHandleExW(FROM_ADDRESS_UNCHANGED, vtable, &mut module) != 0
                && module == GetModuleHandleW(ptr::null())
        }
    }

    unsafe extern "system" fn find_target(hwnd: isize, found: isize) -> i32 {
        let name = wide("OleDropTargetInterface".as_ref());
        // SAFETY: `found` is the `*mut Vec<isize>` `drop_files` passes; the property read is a
        // plain window query.
        unsafe {
            let target = GetPropW(hwnd, name.as_ptr());
            if !target.is_null() && ours(target) {
                (*(found as *mut Vec<isize>)).push(hwnd);
            }
        }
        1
    }

    pub(super) fn drop_files(
        window: isize,
        paths: &[PathBuf],
        x: i32,
        y: i32,
    ) -> Result<(), String> {
        let mut children: Vec<isize> = Vec::new();
        // SAFETY: every pointer handed to Win32 below lives for the call; the drop target and data
        // object are COM objects used on the thread that registered the target, each released once.
        unsafe {
            EnumChildWindows(
                window,
                find_target,
                &mut children as *mut Vec<isize> as isize,
            );
            // The deepest webview window, the one a real drag over the page meets.
            let target_window = *children.last().ok_or("no registered drop target")?;
            let name = wide("OleDropTargetInterface".as_ref());
            let target = GetPropW(target_window, name.as_ptr());
            let vtbl = &**(target as *mut *const DropTargetVtbl);
            (vtbl.add_ref)(target);
            // The shell's data object for files of one folder, as Explorer hands it over: the
            // folder's item list and each file's item under it.
            let mut full = Vec::with_capacity(paths.len());
            for path in paths {
                let mut pidl = ptr::null_mut();
                let name = wide(path.as_os_str());
                if SHParseDisplayName(
                    name.as_ptr(),
                    ptr::null_mut(),
                    &mut pidl,
                    0,
                    ptr::null_mut(),
                ) < 0
                {
                    full.iter().for_each(|pidl| ILFree(*pidl));
                    (vtbl.release)(target);
                    return Err(format!("unparsable path {}", path.display()));
                }
                full.push(pidl);
            }
            let folder = ILClone(full[0]);
            ILRemoveLastID(folder);
            let items: Vec<*const c_void> = full
                .iter()
                .map(|pidl| ILFindLastID(*pidl) as *const c_void)
                .collect();
            let mut data = ptr::null_mut();
            let created = SHCreateDataObject(
                folder,
                items.len() as u32,
                items.as_ptr(),
                ptr::null_mut(),
                &IID_IDATA_OBJECT,
                &mut data,
            );
            full.iter().for_each(|pidl| ILFree(*pidl));
            ILFree(folder);
            if created < 0 || data.is_null() {
                (vtbl.release)(target);
                return Err(format!("no data object: {created:#x}"));
            }
            let point = Point { x, y };
            const LEFT_BUTTON: u32 = 1;
            let mut effect = 7_u32;
            let mut result = (vtbl.drag_enter)(target, data, LEFT_BUTTON, point, &mut effect);
            if result >= 0 && effect == 0 {
                ((**(data as *mut *const UnknownVtbl)).release)(data);
                (vtbl.release)(target);
                return Err("the drop target took no files from the data object".into());
            }
            for _ in 0..3 {
                if result < 0 {
                    break;
                }
                effect = 7;
                result = (vtbl.drag_over)(target, LEFT_BUTTON, point, &mut effect);
            }
            if result >= 0 {
                effect = 7;
                result = (vtbl.drop)(target, data, 0, point, &mut effect);
            }
            ((**(data as *mut *const UnknownVtbl)).release)(data);
            (vtbl.release)(target);
            if result < 0 {
                return Err(format!("drop refused: {result:#x}"));
            }
        }
        Ok(())
    }
}

/// A link fetch that is about to leave the host, as one JSON line in the file
/// `HUB_E2E_OUTBOUND_LOG` names. Nothing is recorded before the preview gates or URL checks, so
/// a Private-mode run that dials nothing leaves the log empty.
pub(crate) fn capture_outbound(kind: &str, url: &str) {
    static LOG: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    let Some(path) = LOG.get_or_init(|| std::env::var_os(OUTBOUND_LOG_ENV).map(Into::into)) else {
        return;
    };
    let Ok(at_ms) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
        return;
    };
    if let Err(error) = append_outbound(path, kind, url, at_ms.as_millis()) {
        tracing::warn!(%error, "runtime-e2e outbound request capture failed");
    }
}

const OUTBOUND_LOG_ENV: &str = "HUB_E2E_OUTBOUND_LOG";
const OUTBOUND_MARKER: &str = "YAPPERS_RUNTIME_E2E_OUTBOUND_V1";

fn append_outbound(path: &Path, kind: &str, url: &str, at_ms: u128) -> std::io::Result<()> {
    static WRITE: Mutex<()> = Mutex::new(());
    let _guard = WRITE
        .lock()
        .map_err(|_| std::io::Error::other("outbound capture lock poisoned"))?;
    let mut line = serde_json::to_vec(&serde_json::json!({
        "runtimeE2e": OUTBOUND_MARKER,
        "atMs": at_ms, "kind": kind, "url": url,
    }))?;
    line.push(b'\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}

pub(crate) fn capture_notice(
    path: &Path,
    title: &str,
    body: &str,
    target: Option<&str>,
) -> std::io::Result<()> {
    static WRITE: Mutex<()> = Mutex::new(());
    let _guard = WRITE
        .lock()
        .map_err(|_| std::io::Error::other("notice capture lock poisoned"))?;
    let at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(std::io::Error::other)?
        .as_millis();
    let mut line = serde_json::to_vec(&serde_json::json!({
        "runtimeE2e": NOTICE_SINK_MARKER,
        "atMs": at_ms, "pid": std::process::id(), "title": title, "body": body, "target": target,
    }))?;
    line.push(b'\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_android_harness_file_sets_only_hub_variables_of_its_own_package() {
        assert_eq!(
            android_package(b"io.yappers.app\0\0"),
            Some("io.yappers.app".to_owned())
        );
        assert_eq!(
            android_package(b"io.yappers.app:xdc\0"),
            Some("io.yappers.app".to_owned())
        );
        assert_eq!(android_package(b"../etc\0"), None);
        assert_eq!(android_package(b"\0"), None);
        let lines: Vec<_> = env_lines(
            "HUB_DATA_DIR=/data/data/io.yappers.app/files/e2e\r\nPATH=/x\nhub_lower=1\n\
             HUB_WEBXDC_E2E_PROBE_ORIGIN=http://127.0.0.1:4100\nnoise\n",
        )
        .collect();
        assert_eq!(
            lines,
            vec![
                ("HUB_DATA_DIR", "/data/data/io.yappers.app/files/e2e"),
                ("HUB_WEBXDC_E2E_PROBE_ORIGIN", "http://127.0.0.1:4100"),
            ]
        );
    }

    use super::*;

    #[cfg(feature = "runtime-e2e")]
    #[test]
    fn only_the_value_one_owns_a_restart() {
        assert!(restart_exits_value(Some(std::ffi::OsStr::new("1"))));
        assert!(!restart_exits_value(Some(std::ffi::OsStr::new("0"))));
        assert!(!restart_exits_value(None));
        assert_eq!(RESTART_EXIT_CODE, 75);
    }

    #[test]
    fn a_backup_path_is_consumed_once_and_can_be_cleared() {
        runtime_e2e_set_backup_path(Some("first.yabk".into()));
        assert_eq!(
            take_backup_path(),
            Some(std::path::PathBuf::from("first.yabk"))
        );
        assert_eq!(take_backup_path(), None);
        runtime_e2e_set_backup_path(Some("second.yabk".into()));
        runtime_e2e_set_backup_path(None);
        assert_eq!(take_backup_path(), None);
    }

    #[test]
    fn captures_outbound_link_fetches_as_json_lines() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("outbound.jsonl");
        append_outbound(&file, "image", "https://catalogue.example/a.png", 7).unwrap();
        append_outbound(&file, "document", "https://catalogue.example/page", 8).unwrap();
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(file)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["runtimeE2e"], OUTBOUND_MARKER);
        assert_eq!(lines[0]["kind"], "image");
        assert_eq!(lines[0]["url"], "https://catalogue.example/a.png");
        assert_eq!(lines[1]["atMs"], 8);
    }

    #[test]
    fn captures_complete_json_lines_with_the_feature_marker() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notices.jsonl");
        capture_notice(&file, "first", "line\nbreak", Some("target")).unwrap();
        capture_notice(&file, "second", "body", None).unwrap();
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(file)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["runtimeE2e"], NOTICE_SINK_MARKER);
        assert_eq!(lines[0]["body"], "line\nbreak");
        assert_eq!(lines[0]["target"], "target");
        assert!(lines[1]["target"].is_null());
    }
}
