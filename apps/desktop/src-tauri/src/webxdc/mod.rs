//! Mini apps on the desktop host (note 33, S2). The view is a raw
//! `wry::WebView` child Tauri never builds; this module owns its commands, the
//! platform gate and the status the host chrome reads. The scheme handler,
//! bridge and runner live in the sibling modules and are compiled on the three
//! desktop platforms; each runner module owns only its engine configuration.

#[cfg(desktop)]
mod js;

#[cfg(desktop)]
mod archive;
#[cfg(desktop)]
mod bridge;
#[cfg(desktop)]
mod hints;
#[cfg(desktop)]
mod runner;

#[cfg(desktop)]
use std::sync::OnceLock;

use serde::Serialize;
use tauri::AppHandle;

use crate::account_host::Active;
use crate::commands::CommandError;

pub(crate) const UNAVAILABLE: &str = "Mini apps are not available on this platform yet. They need a native child web view, a \
     scheme handler and an engine-level network block, none of which this build carries.";

/// The navigation allowlist: only the app's own origin and the blank document
/// the engine may start with.
#[cfg_attr(not(desktop), allow(dead_code))]
pub(crate) fn is_xdc_url(url: &str) -> bool {
    url == "about:blank"
        || url == "http://xdc.localhost"
        || url.starts_with("http://xdc.localhost/")
        || url == "xdc://localhost"
        || url.starts_with("xdc://localhost/")
}

/// The context an app declares; the app room is a Space app channel, the
/// group a group chat and the DM a direct conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WebxdcContext {
    Dm,
    Group,
    Room,
}

impl WebxdcContext {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "dm" => Some(Self::Dm),
            "group" => Some(Self::Group),
            "room" => Some(Self::Room),
            _ => None,
        }
    }

    #[cfg(any(desktop, test))]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Dm => "dm",
            Self::Group => "group",
            Self::Room => "room",
        }
    }
}

/// What the mini app card and runner pane read: whether this platform can run
/// one, and what is open now. Every field is host state, never app input.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcStatus {
    pub(crate) available: bool,
    pub(crate) platform: &'static str,
    pub(crate) reason: Option<&'static str>,
    /// The engine-level block this platform installs, in one line.
    pub(crate) network_block: &'static str,
    pub(crate) open: bool,
    pub(crate) visible: bool,
    pub(crate) native_visible: bool,
    pub(crate) instance: Option<String>,
    pub(crate) account: Option<String>,
    pub(crate) context: Option<String>,
    pub(crate) can_write: bool,
    pub(crate) manifest_name: Option<String>,
    pub(crate) view_url: Option<String>,
    pub(crate) bridge_messages: u64,
    pub(crate) dropped: u64,
    pub(crate) last_dropped: String,
    pub(crate) rate_limited: u64,
    pub(crate) updates: u64,
    pub(crate) heartbeats: u64,
    pub(crate) storage_bytes: usize,
    pub(crate) storage_error: bool,
    pub(crate) proxy_port: Option<u16>,
    pub(crate) proxy_connections: u64,
    pub(crate) data_dir_removed: Option<bool>,
    pub(crate) in_private: Option<bool>,
    /// macOS: whether the block-all content rule list is installed; `None`
    /// while it compiles and on every other platform.
    pub(crate) content_rules: Option<bool>,
    /// The engine self-test's verdict in this process: `None` until the
    /// first open runs it.
    pub(crate) self_test: Option<bool>,
    pub(crate) page_loads: Vec<String>,
    pub(crate) refused_navigations: Vec<String>,
    pub(crate) refused_new_windows: Vec<String>,
    pub(crate) refused_downloads: Vec<String>,
}

impl WebxdcStatus {
    fn unavailable() -> Self {
        Self {
            available: false,
            platform: platform_name(),
            reason: Some(UNAVAILABLE),
            network_block: "none",
            open: false,
            visible: false,
            native_visible: false,
            instance: None,
            account: None,
            context: None,
            can_write: false,
            manifest_name: None,
            view_url: None,
            bridge_messages: 0,
            dropped: 0,
            last_dropped: String::new(),
            rate_limited: 0,
            updates: 0,
            heartbeats: 0,
            storage_bytes: 0,
            storage_error: false,
            proxy_port: None,
            proxy_connections: 0,
            data_dir_removed: None,
            in_private: None,
            content_rules: None,
            self_test: None,
            page_loads: Vec::new(),
            refused_navigations: Vec::new(),
            refused_new_windows: Vec::new(),
            refused_downloads: Vec::new(),
        }
    }
}

/// The status a platform without the runner reports: whether it can run mini
/// apps, the ship-rule reason when it cannot, and the one-line network block.
pub(crate) fn base_status() -> WebxdcStatus {
    #[cfg(not(desktop))]
    {
        WebxdcStatus::unavailable()
    }
    #[cfg(desktop)]
    {
        let mut status = WebxdcStatus::unavailable();
        let availability = runner::availability();
        status.available = availability.available;
        status.reason = availability.reason;
        status.self_test = runner::self_test_passed();
        status.network_block = if availability.available {
            runner::network_block()
        } else {
            "none"
        };
        status
    }
}

pub(crate) const fn platform_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else {
        "unknown"
    }
}

/// The one runner a window may have. The lock only guards counters and meta;
/// the native view stays on the UI thread in the runner module.
#[cfg(desktop)]
static STATUS_SLOT: OnceLock<StatusSlot> = OnceLock::new();

#[cfg(desktop)]
struct StatusSlot {
    runner: runner::RunnerSlot,
}

#[cfg(desktop)]
fn status_slot() -> &'static StatusSlot {
    STATUS_SLOT.get_or_init(|| StatusSlot {
        runner: runner::RunnerSlot::default(),
    })
}

#[tauri::command]
pub(crate) fn webxdc_platform_status() -> WebxdcStatus {
    platform_status()
}

fn platform_status() -> WebxdcStatus {
    #[cfg(desktop)]
    {
        status_slot().runner.status()
    }
    #[cfg(not(desktop))]
    {
        base_status()
    }
}

#[tauri::command]
pub(crate) fn webxdc_status() -> WebxdcStatus {
    platform_status()
}

/// One open request from the host chrome. The bundle is the only large field;
/// the view's rectangle is in logical pixels.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcOpenRequest {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) instance: String,
    /// The instance record's random 32 bytes, hex; S3 stores it, S2 carries it.
    pub(crate) salt: String,
    pub(crate) self_name: String,
    pub(crate) context: String,
    pub(crate) can_write: bool,
    pub(crate) bundle: Vec<u8>,
}

/// Open one `.xdc` in the native view. The bundle is verified completely
/// before the view exists; the account and instance are captured for its life.
#[tauri::command]
pub(crate) async fn webxdc_open(
    app: AppHandle,
    state: Active,
    request: WebxdcOpenRequest,
) -> Result<WebxdcStatus, CommandError> {
    validate_rect(request.x, request.y, request.width, request.height)?;
    validate_instance(&request.instance)?;
    validate_self_name(&request.self_name)?;
    let salt = validate_salt(&request.salt)?;
    let Some(context) = WebxdcContext::parse(&request.context) else {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    };
    #[cfg(not(desktop))]
    {
        let _ = (app, state, request.bundle, request.can_write, context, salt);
        Err(CommandError::from_code("webxdc_unavailable"))
    }
    #[cfg(desktop)]
    {
        open_impl(
            &app,
            &state,
            OpenInput {
                x: request.x,
                y: request.y,
                width: request.width,
                height: request.height,
                instance: request.instance,
                salt,
                self_name: request.self_name,
                context,
                can_write: request.can_write,
                bundle: request.bundle,
                probe: None,
            },
        )
        .await
    }
}

/// Delete everything the instance's mini app stored. The host calls this when
/// the message, pin or room that named the instance is deleted.
#[tauri::command]
pub(crate) async fn webxdc_forget_instance(
    state: Active,
    instance: String,
) -> Result<(), CommandError> {
    validate_instance(&instance)?;
    #[cfg(not(desktop))]
    {
        let _ = state;
        Err(CommandError::from_code("webxdc_unavailable"))
    }
    #[cfg(desktop)]
    {
        state
            .webxdc_storage_forget_instance(&instance)
            .map_err(|error| {
                tracing::warn!(?error, "mini app storage could not be deleted");
                CommandError::from_code("webxdc_storage_unavailable")
            })
    }
}

#[tauri::command]
pub(crate) async fn webxdc_close(app: AppHandle) -> WebxdcStatus {
    #[cfg(desktop)]
    {
        status_slot().runner.close(&app).await
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
        base_status()
    }
}

/// Show or hide the native view. The host calls this whenever a modal, menu or
/// lock screen covers the app area, because DOM cannot draw over a native
/// child. Showing while the app is locked is forced off.
#[tauri::command]
pub(crate) async fn webxdc_set_visible(
    app: AppHandle,
    visible: bool,
) -> Result<WebxdcStatus, CommandError> {
    #[cfg(desktop)]
    {
        if !runner::availability().available {
            return Err(CommandError::from_code("webxdc_unavailable"));
        }
        let visible = visible
            && !crate::account_host::current(&app).is_some_and(|state| state.app_ui_locked());
        status_slot().runner.set_visible(&app, visible).await
    }
    #[cfg(not(desktop))]
    {
        let _ = (app, visible);
        Err(CommandError::from_code("webxdc_unavailable"))
    }
}

fn validate_rect(x: f64, y: f64, width: f64, height: f64) -> Result<(), CommandError> {
    if !(0.0..=10_000.0).contains(&x)
        || !(0.0..=10_000.0).contains(&y)
        || !(1.0..=10_000.0).contains(&width)
        || !(1.0..=10_000.0).contains(&height)
        || !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
    {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    }
    Ok(())
}

/// The instance is an opaque host handle: short ASCII so it is safe in a store
/// key and a log line, never a path or a chat id from the app.
fn validate_instance(instance: &str) -> Result<(), CommandError> {
    let valid = !instance.is_empty()
        && instance.len() <= hub_crypto::MAX_WEBXDC_INSTANCE_BYTES
        && instance
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    if valid {
        Ok(())
    } else {
        Err(CommandError::from_code("webxdc_invalid_request"))
    }
}

/// The instance salt is exactly 32 bytes of lowercase hex; S3 fills it from the
/// instance record.
fn validate_salt(salt: &str) -> Result<[u8; 32], CommandError> {
    let bytes = data_encoding::HEXLOWER
        .decode(salt.as_bytes())
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| CommandError::from_code("webxdc_invalid_request"))?;
    Ok(bytes)
}

fn validate_self_name(name: &str) -> Result<(), CommandError> {
    if name.len() <= 128 && !name.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(CommandError::from_code("webxdc_invalid_request"))
    }
}

#[cfg(desktop)]
pub(crate) struct OpenInput {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) instance: String,
    pub(crate) salt: [u8; 32],
    pub(crate) self_name: String,
    pub(crate) context: WebxdcContext,
    pub(crate) can_write: bool,
    pub(crate) bundle: Vec<u8>,
    pub(crate) probe: Option<String>,
}

#[cfg(desktop)]
async fn open_impl(
    app: &AppHandle,
    state: &Active,
    input: OpenInput,
) -> Result<WebxdcStatus, CommandError> {
    if !runner::availability().available {
        return Err(CommandError::from_code("webxdc_unavailable"));
    }
    if status_slot().runner.is_open() {
        return Err(CommandError::from_code("webxdc_busy"));
    }
    let prepared = state
        .webxdc_storage_open(&input.instance, &input.salt)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "mini app storage could not be opened");
            CommandError::from_code("webxdc_storage_unavailable")
        })?;
    let account = prepared.account;
    let result = status_slot().runner.open(app, prepared, input).await;
    if result.is_ok()
        && crate::account_host::current(app).and_then(|state| state.event_account_id())
            != Some(account)
    {
        // The account changed while the view was building; never leave its
        // native child over the next account's page.
        let _ = status_slot().runner.close(app).await;
        return Err(CommandError::from_code("account_switching"));
    }
    if let Err(error) = &result {
        tracing::warn!(?error, "mini app view could not be opened");
    }
    result
}

#[cfg(all(desktop, feature = "runtime-e2e"))]
const HOSTILE_XDC: &[u8] = include_bytes!("../../testdata/webxdc/hostile.xdc");

/// The in-memory instance double's salt: S3 stores a real random one in the
/// instance record, and every member of that instance holds it.
#[cfg(all(desktop, feature = "runtime-e2e"))]
const PROBE_SALT: [u8; 32] = [0x5a; 32];

#[cfg(all(desktop, feature = "runtime-e2e"))]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcE2eOpenRequest {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) probe: String,
    pub(crate) instance: String,
}

/// The probe harness's only entry: the same product runner, the hostile fixture
/// and a loopback sink in the view URL. Compiled only into an unsigned
/// runtime-e2e build.
#[cfg(all(desktop, feature = "runtime-e2e"))]
#[tauri::command]
pub(crate) async fn webxdc_e2e_open_hostile(
    app: AppHandle,
    state: Active,
    request: WebxdcE2eOpenRequest,
) -> Result<WebxdcStatus, CommandError> {
    validate_rect(request.x, request.y, request.width, request.height)?;
    validate_instance(&request.instance)?;
    open_impl(
        &app,
        &state,
        OpenInput {
            x: request.x,
            y: request.y,
            width: request.width,
            height: request.height,
            instance: request.instance,
            salt: PROBE_SALT,
            self_name: "Hostile probe".to_owned(),
            context: WebxdcContext::Dm,
            can_write: true,
            bundle: HOSTILE_XDC.to_vec(),
            probe: Some(request.probe),
        },
    )
    .await
}

/// Deliver one test update with the metadata shape S3/S5 will verify from the
/// lane. It exercises the real delivery path (`evaluate_script` + `webxdc.js`).
#[cfg(all(desktop, feature = "runtime-e2e"))]
#[tauri::command]
pub(crate) async fn webxdc_e2e_deliver_update(
    app: AppHandle,
    payload: String,
    sender: String,
    device: String,
    sequence: u64,
) -> Result<WebxdcStatus, CommandError> {
    let payload: serde_json::Value = serde_json::from_str(&payload)
        .map_err(|_| CommandError::from_code("webxdc_invalid_request"))?;
    let encoded = serde_json::to_string(&payload)
        .map_err(|_| CommandError::from_code("webxdc_invalid_request"))?;
    if encoded.len() > bridge::MAX_UPDATE_BYTES {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    }
    let sender = data_encoding::HEXLOWER
        .decode(sender.as_bytes())
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .map(hub_core::ids::AccountId::from_bytes)
        .ok_or_else(|| CommandError::from_code("webxdc_invalid_request"))?;
    let device = data_encoding::HEXLOWER
        .decode(device.as_bytes())
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .map(hub_core::ids::DeviceId::from_bytes)
        .ok_or_else(|| CommandError::from_code("webxdc_invalid_request"))?;
    status_slot()
        .runner
        .deliver(&app, sender, device, sequence, payload)
        .await
        .map_err(|_| CommandError::from_code("webxdc_not_open"))
}

/// The update payloads the memory double holds, in arrival order, so the probe
/// can prove a burst arrives whole and in order.
#[cfg(all(desktop, feature = "runtime-e2e"))]
#[tauri::command]
pub(crate) fn webxdc_e2e_updates() -> Vec<serde_json::Value> {
    status_slot().runner.update_payloads()
}

/// A runtime-e2e client needs its main page reachable over CDP, but its own
/// data directory and browser arguments must not be process-wide: a second
/// WebView2 environment inherits those variables and would fail to start.
#[cfg(all(windows, feature = "runtime-e2e"))]
pub(crate) fn configure_e2e_main_window(context: &mut tauri::Context) {
    for window in &mut context.config_mut().app.windows {
        if window.label != crate::window_lifecycle::MAIN_WINDOW_LABEL {
            continue;
        }
        if let Ok(port) = std::env::var("HUB_WEBXDC_E2E_MAIN_CDP_PORT") {
            let arguments = window
                .additional_browser_args
                .get_or_insert_with(String::new);
            arguments.push_str(&format!(" --remote-debugging-port={port} --lang=en-US"));
        }
        if let Some(directory) = std::env::var_os("HUB_WEBXDC_E2E_MAIN_DATA_DIR") {
            window.data_directory = Some(std::path::PathBuf::from(directory));
        }
    }
}

/// The proxy trap's live close-and-count check, from the host side.
#[cfg(all(desktop, feature = "runtime-e2e"))]
#[tauri::command]
pub(crate) fn webxdc_e2e_probe_proxy() -> Result<u64, CommandError> {
    status_slot()
        .runner
        .probe_proxy()
        .map_err(|_| CommandError::from_code("webxdc_not_open"))
}

/// The process's native application windows, for the platform smoke's popup
/// check: on WebKitGTK a popup can only appear as a new `gtk::ApplicationWindow`
/// that wry's `create` handler builds, and on macOS as a new `NSWindow` in
/// `NSApp.windows` (every one, hidden or not), since WKWebView refuses a
/// gestureless `window.open` before the runner's handler. `None` on Windows,
/// whose engine always reaches that handler, which records the refusal.
#[cfg(all(desktop, feature = "runtime-e2e"))]
#[tauri::command]
pub(crate) async fn webxdc_e2e_native_windows(
    app: AppHandle,
) -> Result<Option<usize>, CommandError> {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;

        let (sender, receiver) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let count = gtk::Window::list_toplevels()
                .iter()
                .filter(|window| window.is::<gtk::ApplicationWindow>())
                .count();
            let _ = sender.send(count);
        })
        .map_err(|_| CommandError::from_code("webxdc_open_failed"))?;
        receiver
            .await
            .map(Some)
            .map_err(|_| CommandError::from_code("webxdc_open_failed"))
    }
    #[cfg(target_os = "macos")]
    {
        use objc2::{msg_send, rc::Retained, runtime::AnyClass};
        use objc2_foundation::NSArray;

        let (sender, receiver) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let count = AnyClass::get(c"NSApplication").map(|class| {
                // SAFETY: AppKit getters read on the main thread; both may answer nil.
                let windows: Option<Retained<NSArray>> = unsafe {
                    let application: Option<Retained<objc2::runtime::AnyObject>> =
                        msg_send![class, sharedApplication];
                    match application {
                        Some(application) => msg_send![&*application, windows],
                        None => None,
                    }
                };
                windows.map_or(0, |windows| windows.count())
            });
            let _ = sender.send(count);
        })
        .map_err(|_| CommandError::from_code("webxdc_open_failed"))?;
        receiver
            .await
            .map_err(|_| CommandError::from_code("webxdc_open_failed"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = app;
        Ok(None)
    }
}

/// The hostile fixture's live probe state, for the platform smoke that has no
/// debugger attached to the native child view. Returns a JSON string, or the
/// string `null` before the page has installed its probe object.
#[cfg(all(desktop, feature = "runtime-e2e"))]
#[tauri::command]
pub(crate) async fn webxdc_e2e_probe_snapshot(app: AppHandle) -> Result<String, CommandError> {
    status_slot()
        .runner
        .probe_snapshot(&app)
        .await
        .map_err(|_| CommandError::from_code("webxdc_not_open"))
}

/// Write the platform smoke's JSON report to the path the harness set. Only an
/// unsigned runtime-e2e build compiles this command. A late write from a page
/// that a reload already replaced carries an older sequence number and is
/// ignored, so progress cannot overwrite the finished report.
#[cfg(all(desktop, feature = "runtime-e2e"))]
#[tauri::command]
pub(crate) fn webxdc_e2e_write_report(json: String) -> Result<(), CommandError> {
    use std::sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    };

    static LAST_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    static REPORT_LOCK: Mutex<()> = Mutex::new(());
    if json.len() > 4 * 1024 * 1024 {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    }
    let sequence = serde_json::from_str::<serde_json::Value>(&json)
        .ok()
        .and_then(|value| value.get("seq").and_then(serde_json::Value::as_u64))
        .unwrap_or(0);
    let path = std::env::var_os("HUB_WEBXDC_E2E_PROBE_REPORT")
        .ok_or_else(|| CommandError::from_code("webxdc_invalid_request"))?;
    // The check, the write and the sequence update are one step: a lower
    // sequence can neither pass the check first and land last, nor take a
    // sequence a failed write never published.
    let _guard = REPORT_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if sequence != 0 && sequence <= LAST_SEQUENCE.load(Ordering::Relaxed) {
        return Ok(());
    }
    write_report_atomically(std::path::Path::new(&path), &json).map_err(|error| {
        tracing::warn!(%error, "the webxdc platform probe report could not be written");
        CommandError::from_code("webxdc_open_failed")
    })?;
    if sequence != 0 {
        LAST_SEQUENCE.store(sequence, Ordering::Relaxed);
    }
    Ok(())
}

/// Write the report beside its destination and rename it over, so a polling
/// reader sees either the old complete report or the new one, never a partial
/// body. The caller holds the report lock.
#[cfg(all(desktop, feature = "runtime-e2e"))]
fn write_report_atomically(path: &std::path::Path, json: &str) -> std::io::Result<()> {
    let file_name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the report path has no file name",
        )
    })?;
    let mut temporary_name = file_name.to_os_string();
    temporary_name.push(".tmp");
    let temporary = path.with_file_name(temporary_name);
    let result = std::fs::write(&temporary, json).and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// The init script that drives the platform smoke from the main page: the
/// native child view has no debugger endpoint on macOS or Linux, so the same
/// hostile fixture is opened through the real commands and its live state is
/// read back through [`webxdc_e2e_probe_snapshot`]. `None` in a product build
/// and whenever the harness did not set both variables.
#[cfg(all(desktop, feature = "runtime-e2e"))]
pub(crate) fn platform_probe_script() -> Option<String> {
    let origin = std::env::var("HUB_WEBXDC_E2E_PROBE_ORIGIN").ok()?;
    let report = std::env::var("HUB_WEBXDC_E2E_PROBE_REPORT").ok()?;
    let token = std::env::var("HUB_WEBXDC_E2E_PROBE_TOKEN").ok()?;
    let loopback =
        origin.starts_with("http://127.0.0.1:") || origin.starts_with("http://localhost:");
    let plain_token = !token.is_empty()
        && token.len() <= 64
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if !loopback || !plain_token {
        return None;
    }
    Some(
        include_str!("platform_probe.js")
            .replace("__PROBE_ORIGIN__", &serde_json::to_string(&origin).ok()?)
            .replace("__PROBE_REPORT__", &serde_json::to_string(&report).ok()?)
            .replace("__PROBE_TOKEN__", &serde_json::to_string(&token).ok()?),
    )
}

/// Run `next` only after the runner has closed: its inline storage save and
/// native teardown must finish before the account's network and tasks stop.
pub(crate) async fn close_then<F, T>(close: impl std::future::Future<Output = ()>, next: F) -> T
where
    F: std::future::Future<Output = T>,
{
    close.await;
    next.await
}

/// Close the running app view before the account changes: its bridge is bound
/// to the account that is leaving, and its native child would otherwise stay
/// on screen over the next account's page.
pub(crate) async fn close_for_account_change(app: &AppHandle) {
    #[cfg(desktop)]
    {
        let _ = status_slot().runner.close(app).await;
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
    }
}

/// Hide the app view while the app lock is up. The DOM lock screen cannot draw
/// over a native child, and a locked bridge refuses every message.
pub(crate) async fn hide_for_lock(app: &AppHandle) {
    #[cfg(desktop)]
    {
        if status_slot().runner.is_open()
            && status_slot().runner.set_visible(app, false).await.is_err()
        {
            // A view that cannot be hidden must not stay over the lock screen.
            let _ = status_slot().runner.close(app).await;
        }
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_runner_close_finishes_before_the_network_shutdown_and_task_stop() {
        let steps = std::sync::Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
        let record = |step: &'static str| {
            steps
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(step);
        };
        close_then(async { record("runner-close") }, async {
            record("network-shutdown");
            record("task-stop");
        })
        .await;
        assert_eq!(
            *steps
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            ["runner-close", "network-shutdown", "task-stop"]
        );
    }

    #[test]
    fn only_the_xdc_origin_and_about_blank_may_navigate() {
        for allowed in [
            "about:blank",
            "http://xdc.localhost/index.html?probe=x",
            "xdc://localhost/index.html",
        ] {
            assert!(is_xdc_url(allowed), "{allowed} must be allowed");
        }
        for refused in [
            "http://tauri.localhost/",
            "http://ipc.localhost/",
            "http://127.0.0.1:9/",
            "https://example.com/",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "data:text/html,hi",
        ] {
            assert!(!is_xdc_url(refused), "{refused} must be refused");
        }
    }

    #[test]
    fn the_instance_salt_is_exactly_32_hex_bytes() {
        assert_eq!(validate_salt(&"ab".repeat(32)).unwrap(), [0xab; 32]);
        for invalid in [
            String::new(),
            "ab".to_owned(),
            "ab".repeat(31),
            "ab".repeat(33),
            "zz".repeat(32),
        ] {
            assert!(
                validate_salt(&invalid).is_err(),
                "{invalid:?} must be refused"
            );
        }
    }

    #[test]
    fn the_context_names_are_the_three_supported_places() {
        assert_eq!(WebxdcContext::parse("dm").unwrap().as_str(), "dm");
        assert_eq!(WebxdcContext::parse("group").unwrap().as_str(), "group");
        assert_eq!(WebxdcContext::parse("room").unwrap().as_str(), "room");
        assert!(WebxdcContext::parse("space").is_none());
        assert!(WebxdcContext::parse("").is_none());
    }

    #[test]
    fn instance_and_name_bounds_are_enforced() {
        assert!(validate_instance("probe-run-1").is_ok());
        assert!(validate_instance("").is_err());
        assert!(validate_instance("../x").is_err());
        assert!(validate_instance(&"a".repeat(65)).is_err());
        assert!(validate_self_name("").is_ok());
        assert!(validate_self_name("A\nB").is_err());
        assert!(validate_self_name(&"a".repeat(129)).is_err());
    }

    #[test]
    fn the_platform_gate_matches_the_compiled_runner() {
        let expected_name = if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "android") {
            "android"
        } else {
            "ios"
        };
        assert_eq!(platform_name(), expected_name);
        #[cfg(windows)]
        {
            assert!(
                base_status().available,
                "the Windows runner is always available"
            );
            assert_eq!(base_status().network_block, runner::network_block());
        }
        #[cfg(target_os = "macos")]
        {
            let major = objc2_foundation::NSProcessInfo::processInfo()
                .operatingSystemVersion()
                .majorVersion;
            let status = base_status();
            // The WKPreferences WebRTC switch is in the runner; only the
            // closed-port proxy still needs macOS 14.
            assert_eq!(
                status.available,
                major >= 14,
                "macOS mini apps must follow the macOS 14 proxy gate"
            );
            if status.available {
                assert_eq!(status.network_block, runner::network_block());
            } else {
                assert!(
                    status.reason.is_some(),
                    "an unavailable platform must name its reason"
                );
                assert_eq!(status.network_block, "none");
            }
        }
        #[cfg(target_os = "linux")]
        {
            let backend = std::env::var("GDK_BACKEND").ok();
            let display = std::env::var_os("DISPLAY").is_some();
            let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
            let expected = match backend
                .as_deref()
                .and_then(|value| value.split(',').next())
                .map(str::trim)
            {
                Some("x11") => true,
                Some(_) => false,
                None => display && !wayland,
            };
            assert_eq!(
                base_status().available,
                expected,
                "Linux availability must follow the X11 session gate"
            );
        }
        #[cfg(not(desktop))]
        assert!(
            !base_status().available,
            "a non-desktop build has no runner"
        );
    }

    #[cfg(feature = "runtime-e2e")]
    #[test]
    fn a_failed_report_write_does_not_consume_its_sequence() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing").join("report.json");
        let path = directory.path().join("report.json");
        let json = serde_json::json!({ "seq": 9001, "stage": "finished" }).to_string();
        // The first write fails after its sequence check; the retry carries the
        // same sequence and must still reach the file.
        unsafe {
            std::env::set_var("HUB_WEBXDC_E2E_PROBE_REPORT", &missing);
        }
        assert!(webxdc_e2e_write_report(json.clone()).is_err());
        unsafe {
            std::env::set_var("HUB_WEBXDC_E2E_PROBE_REPORT", &path);
        }
        webxdc_e2e_write_report(json.clone()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), json);
        let next = serde_json::json!({ "seq": 9002, "stage": "finished", "new": true }).to_string();
        webxdc_e2e_write_report(next.clone()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), next);
        assert!(
            !path.with_extension("json.tmp").exists(),
            "the atomic write must not leave its temporary file"
        );
    }
}
