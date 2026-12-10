//! The desktop view: one raw `wry::WebView` child over the host's app area,
//! created without Tauri in it. This module owns the native view on the UI
//! thread, the proxy trap and the private data directory; each platform module
//! owns only the engine configuration that isolates the view there.

use std::{
    cell::RefCell,
    io,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};

use tauri::{AppHandle, Manager};
use wry::{
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
};

use super::{Availability, Bounds, HostState, ViewFacts, ViewIpc, push_unique, record};
#[cfg(target_os = "macos")]
use super::{CONTENT_RULE_LIST, RULES_FAILED, RULES_INSTALLED, RULES_PENDING};
use crate::webxdc::{
    archive::{self, XdcArchive},
    bridge,
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

/// wry serves a Windows custom scheme as `http://<scheme>.localhost`; the two
/// native engines serve it as `<scheme>://localhost`.
#[cfg(windows)]
pub(super) const VIEW_ORIGIN: &str = "http://xdc.localhost";
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) const VIEW_ORIGIN: &str = "xdc://localhost";

pub(super) const NETWORK_BLOCK: &str = platform::NETWORK_BLOCK;

pub(super) fn availability() -> Availability {
    platform::availability()
}

/// What a platform build gets: the shared request, plus the private data
/// directory and the proxy trap only the desktop engines use.
struct ViewRequest {
    bounds: Rect,
    /// The instance the view shows; empty for the engine self-test.
    instance: String,
    data_dir: PathBuf,
    view_url: String,
    archive: Arc<XdcArchive>,
    host: Arc<Mutex<HostState>>,
    ipc: ViewIpc,
    proxy: ProxyTrap,
}

/// The raw child view and its context. Both live on the UI thread only;
/// dropping this closes the view and the proxy trap.
struct OpenView {
    view: WebView,
    /// The instance this view shows: a delivery script for any other is refused.
    instance: String,
    _context: WebContext,
    data_dir: PathBuf,
    _proxy: ProxyTrap,
    native_visible: bool,
    in_private: Option<bool>,
    content_rules: Option<Arc<AtomicU8>>,
}

/// The host-owned listener on the proxy port. It stays bound for the whole
/// life of the view and closes every connection at once, so no local process
/// can take the port and become the app's proxy. The count is a probe signal.
struct ProxyTrap {
    port: u16,
    connections: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl ProxyTrap {
    fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let connections = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_connections = Arc::clone(&connections);
        let thread_stop = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("webxdc-proxy-trap".to_owned())
            .spawn(move || {
                while !thread_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            thread_connections.fetch_add(1, Ordering::Relaxed);
                            drop(stream);
                        }
                        // Any accept error (would-block, a reset, a transient
                        // descriptor limit) keeps the port held: leaving the
                        // loop would free it for another local process while
                        // the view still points its proxy at it.
                        Err(_) => std::thread::sleep(Duration::from_millis(10)),
                    }
                }
            })?;
        Ok(Self {
            port,
            connections,
            stop,
        })
    }
}

impl Drop for ProxyTrap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

thread_local! {
    static OPEN_VIEW: RefCell<Option<OpenView>> = const { RefCell::new(None) };
    static SELF_TEST_VIEW: RefCell<Option<OpenView>> = const { RefCell::new(None) };
}

/// Run one closure on Tauri's UI thread and wait for its result.
async fn on_ui_thread<T, F>(app: &AppHandle, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = sender.send(work());
    })
    .map_err(|error| error.to_string())?;
    tokio::time::timeout(Duration::from_secs(30), receiver)
        .await
        .map_err(|_| "the mini app view UI-thread task timed out".to_owned())?
        .map_err(|_| "the mini app view UI-thread task was dropped".to_owned())?
}

fn rect(bounds: Bounds) -> Rect {
    Rect {
        position: LogicalPosition::new(bounds.x, bounds.y).into(),
        size: LogicalSize::new(bounds.width, bounds.height).into(),
    }
}

/// Reserve the data directory and the proxy trap one view needs.
fn engine_request(app: &AppHandle, request: super::ViewRequest) -> Result<ViewRequest, String> {
    let data_dir = view_data_directory(app);
    std::fs::create_dir_all(&data_dir).map_err(|error| {
        format!("the mini app view data directory could not be created: {error}")
    })?;
    let proxy = ProxyTrap::bind()
        .map_err(|error| format!("the mini app view proxy port could not be reserved: {error}"))?;
    Ok(ViewRequest {
        bounds: rect(request.bounds),
        instance: request.instance,
        data_dir,
        view_url: request.view_url,
        archive: request.archive,
        host: request.host,
        ipc: request.ipc,
        proxy,
    })
}

/// Build the app view and call `installed` on the UI thread right after the
/// view is in its slot, so a close queued behind the build sees the view and
/// its metadata together.
pub(super) async fn build(
    app: &AppHandle,
    request: super::ViewRequest,
    installed: Box<dyn FnOnce(ViewFacts) + Send>,
) -> Result<(), String> {
    let request = engine_request(app, request)?;
    let ui_app = app.clone();
    on_ui_thread(app, move || {
        OPEN_VIEW.with(|slot| {
            if slot.borrow().is_some() {
                return Err("the mini app view is already open".to_owned());
            }
            let host = Arc::clone(&request.host);
            super::lock_host(&host).pending_events.clear();
            let open = match platform::build(&ui_app, request) {
                Ok(built) => built,
                Err(error) => {
                    super::lock_host(&host).pending_events.clear();
                    return Err(error);
                }
            };
            let facts = ViewFacts {
                native_visible: open.native_visible,
                in_private: open.in_private,
                content_rules: open.content_rules.clone(),
                proxy_port: Some(open._proxy.port),
                proxy_connections: Some(Arc::clone(&open._proxy.connections)),
            };
            *slot.borrow_mut() = Some(open);
            installed(facts);
            Ok(())
        })
    })
    .await
}

/// Close the app view. `None` when no view was open; otherwise whether its
/// private data directory is gone.
pub(super) async fn close(app: &AppHandle) -> Option<bool> {
    let data_dir = on_ui_thread(app, || {
        OPEN_VIEW.with(|slot| Ok(slot.borrow_mut().take().map(|open| open.data_dir)))
    })
    .await
    .ok()
    .flatten()?;
    Some(remove_data_directory(&data_dir).await)
}

/// Run `script` in the open view while it still shows `instance`; another
/// instance's view never receives it.
pub(super) async fn evaluate(
    app: &AppHandle,
    instance: String,
    script: String,
) -> Result<(), String> {
    on_ui_thread(app, move || {
        OPEN_VIEW.with(|slot| {
            let slot = slot.borrow();
            let Some(open) = slot.as_ref() else {
                return Err("the mini app view is not open".to_owned());
            };
            // The view may have been replaced since the caller read its
            // instance: another instance never receives this one's script.
            if open.instance != instance {
                return Err("another mini app view is open".to_owned());
            }
            open.view
                .evaluate_script(&script)
                .map_err(|error| format!("the mini app frame could not be delivered: {error}"))
        })
    })
    .await
}

/// Set the native view's visibility and answer what took effect: the
/// requested value and the engine's own answer.
pub(super) async fn set_visible(app: &AppHandle, visible: bool) -> Result<(bool, bool), String> {
    let ui_app = app.clone();
    on_ui_thread(app, move || {
        // The lock can go up between the command's own check and this
        // closure; the UI thread's answer is the one that counts.
        let locked =
            crate::account_host::current(&ui_app).is_some_and(|state| state.app_ui_locked());
        OPEN_VIEW.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(open) = slot.as_mut() else {
                return Err("the mini app view is not open".to_owned());
            };
            let visible = super::effective_visible(visible, locked);
            open.view
                .set_visible(visible)
                .map_err(|error| format!("the mini app view visibility failed: {error}"))?;
            open.native_visible = platform::native_visible(&open.view).unwrap_or(visible);
            Ok((visible, open.native_visible))
        })
    })
    .await
}

/// Move the native view to the host chrome's content box.
pub(super) async fn set_bounds(app: &AppHandle, bounds: Bounds) -> Result<(), String> {
    on_ui_thread(app, move || {
        OPEN_VIEW.with(|slot| {
            let slot = slot.borrow();
            let Some(open) = slot.as_ref() else {
                return Err("the mini app view is not open".to_owned());
            };
            open.view
                .set_bounds(rect(bounds))
                .map_err(|error| format!("the mini app view could not be moved: {error}"))
        })
    })
    .await
}

/// Build the engine self-test's throwaway view.
pub(super) async fn build_self_test(
    app: &AppHandle,
    request: super::ViewRequest,
) -> Result<(), String> {
    let request = engine_request(app, request)?;
    let ui_app = app.clone();
    on_ui_thread(app, move || {
        SELF_TEST_VIEW.with(|slot| {
            let open = platform::build(&ui_app, request)?;
            *slot.borrow_mut() = Some(open);
            Ok(())
        })
    })
    .await
}

/// Close the self-test view whatever happened, then drop its profile.
pub(super) async fn close_self_test(app: &AppHandle) {
    let data_dir = on_ui_thread(app, || {
        SELF_TEST_VIEW.with(|slot| Ok(slot.borrow_mut().take().map(|open| open.data_dir)))
    })
    .await
    .ok()
    .flatten();
    if let Some(data_dir) = data_dir
        && !remove_data_directory(&data_dir).await
    {
        tracing::warn!("the mini app self-test data directory could not be removed");
    }
}

/// The hostile fixture's `window.__WEBXDC_PROBE__`, for the platform smoke
/// that cannot attach a debugger to the native view.
#[cfg(feature = "runtime-e2e")]
pub(super) async fn probe_snapshot(app: &AppHandle) -> Result<String, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(sender)));
    on_ui_thread(app, move || {
        OPEN_VIEW.with(|slot| {
            let slot = slot.borrow();
            let Some(open) = slot.as_ref() else {
                return Err("the mini app view is not open".to_owned());
            };
            let sender = Arc::clone(&sender);
            open.view
                .evaluate_script_with_callback(
                    "JSON.stringify(window.__WEBXDC_PROBE__ ?? null)",
                    move |value| {
                        if let Some(sender) = sender
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .take()
                        {
                            let _ = sender.send(value);
                        }
                    },
                )
                .map_err(|error| format!("the mini app probe snapshot failed: {error}"))
        })
    })
    .await?;
    tokio::time::timeout(Duration::from_secs(10), receiver)
        .await
        .map_err(|_| "the mini app probe snapshot timed out".to_owned())?
        .map_err(|_| "the mini app probe snapshot was dropped".to_owned())
}

/// The builder every platform shares: the isolation handlers and the `xdc`
/// scheme, with no URL yet so a platform can apply its engine block first.
fn webview_builder<'a>(
    bounds: Rect,
    host: &Arc<Mutex<HostState>>,
    ipc: ViewIpc,
    archive: &Arc<XdcArchive>,
    context: &'a mut WebContext,
) -> WebViewBuilder<'a> {
    let navigation_host = Arc::clone(host);
    let new_window_host = Arc::clone(host);
    let download_host = Arc::clone(host);
    let page_load_host = Arc::clone(host);
    let protocol_archive = Arc::clone(archive);
    let navigation_archive = Arc::clone(archive);
    WebViewBuilder::new_with_web_context(context)
        .with_bounds(bounds)
        .with_visible(true)
        .with_focused(false)
        .with_incognito(true)
        // Every frame, not just the main document: a src-less iframe's first
        // about:blank realm never passes the navigation handler, so only an
        // engine-injected script reaches it before its own code runs.
        .with_initialization_script_for_main_only(archive.prelude(), false)
        .with_asynchronous_custom_protocol(
            archive::SCHEME.to_owned(),
            move |_id, request, responder| {
                responder.respond(archive::serve(&protocol_archive, request));
            },
        )
        .with_ipc_handler(move |request| match &ipc {
            ViewIpc::App(scope) => bridge::handle(scope, request),
            ViewIpc::SelfTest(report) => report.deliver(request),
        })
        .with_navigation_handler(move |url| {
            let allowed = archive::navigable(&navigation_archive, &url);
            if !allowed {
                record(&navigation_host, move |meta| {
                    push_unique(&mut meta.refused_navigations, url);
                });
            }
            allowed
        })
        .with_new_window_req_handler(move |url, _features| {
            record(&new_window_host, move |meta| {
                push_unique(&mut meta.refused_new_windows, url);
            });
            NewWindowResponse::Deny
        })
        .with_download_started_handler(move |url, _path| {
            record(&download_host, move |meta| {
                push_unique(&mut meta.refused_downloads, url);
            });
            false
        })
        .with_on_page_load_handler(move |event, url| {
            let label = match event {
                PageLoadEvent::Started => "started",
                PageLoadEvent::Finished => "finished",
            };
            record(&page_load_host, move |meta| {
                push_unique(&mut meta.page_loads, format!("{label}:{url}"));
            });
        })
}

fn view_data_directory(app: &AppHandle) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    static SWEPT: AtomicBool = AtomicBool::new(false);
    let root = view_data_root(
        std::env::var_os(hub_store::HUB_DATA_DIR_ENV).map(PathBuf::from),
        app.path().app_data_dir().ok(),
    )
    .join("webxdc-view");
    // A profile is removed when its view closes; one left by a process that ended without
    // closing it (a crash, a power cut) goes before this process makes its first.
    if !SWEPT.swap(true, Ordering::AcqRel) {
        let removed = remove_stale_profiles(&root, std::process::id());
        if removed > 0 {
            tracing::debug!(removed, "stale mini app view profiles removed");
        }
    }
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    root.join(format!("run-{}-{sequence}", std::process::id()))
}

/// Removes every view profile under `root` that another process made (`run-<pid>-<n>` with
/// another pid): the store's lock lets one process use a data folder at a time, so such a
/// profile belongs to a process that is gone. Returns how many went.
fn remove_stale_profiles(root: &Path, own_pid: u32) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let own = format!("run-{own_pid}-");
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("run-") || name.starts_with(&own) {
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && std::fs::remove_dir_all(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Where the views' profiles live: under `HUB_DATA_DIR` when set, else the
/// app's data folder. Always absolute (owner bug 2026-12-04, a bare exe run
/// with `HUB_DATA_DIR`): hub-store resolves a relative one against the working
/// directory, and the engine must get that same folder for the profile this
/// process creates and removes, never its own reading of a relative path.
fn view_data_root(data_dir_env: Option<PathBuf>, app_data: Option<PathBuf>) -> PathBuf {
    let root = data_dir_env
        .filter(|path| !path.as_os_str().is_empty())
        .or(app_data)
        .unwrap_or_else(std::env::temp_dir);
    std::path::absolute(&root).unwrap_or(root)
}

/// Drop the view's private data directory. The engine releases its profile
/// shortly after the view closes, so retry briefly.
async fn remove_data_directory(path: &Path) -> bool {
    for _ in 0..40 {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
    !path.exists()
}

/// The closed-port proxy exists on macOS 14 and newer only.
#[cfg(any(target_os = "macos", test))]
fn macos_supports_proxy(major: isize) -> bool {
    major >= 14
}

/// wry builds a Linux child only from an X11 window handle; a Wayland session
/// has none unless GDK is told to use its X11 backend.
#[cfg(any(target_os = "linux", test))]
fn linux_x11_session(backend: Option<&str>, display: bool, wayland: bool) -> bool {
    match backend
        .and_then(|value| value.split(',').next())
        .map(str::trim)
    {
        Some("x11") => true,
        Some(_) => false,
        None => display && !wayland,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A profile another (gone) process left is removed; this process's own and anything
    /// that is not a view profile stay.
    #[test]
    fn stale_view_profiles_of_other_processes_are_removed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for name in ["run-11-1", "run-11-2", "run-42-1", "keep-me"] {
            std::fs::create_dir_all(root.join(name).join("EBWebView")).unwrap();
            std::fs::write(root.join(name).join("EBWebView").join("Local State"), b"x").unwrap();
        }
        assert_eq!(remove_stale_profiles(root, 42), 2);
        assert!(!root.join("run-11-1").exists() && !root.join("run-11-2").exists());
        assert!(root.join("run-42-1").exists() && root.join("keep-me").exists());
        assert_eq!(remove_stale_profiles(&root.join("missing"), 42), 0);
    }

    #[test]
    fn the_proxy_trap_holds_its_port_and_closes_every_connection() {
        use std::{io::Read, time::Instant};

        let proxy = ProxyTrap::bind().unwrap();
        let port = proxy.port;
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut byte = [0_u8; 1];
        match stream.read(&mut byte) {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                ) => {}
            other => panic!("the proxy trap must close the connection at once: {other:?}"),
        }
        let start = Instant::now();
        while proxy.connections.load(Ordering::Relaxed) == 0
            && start.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            proxy.connections.load(Ordering::Relaxed) >= 1,
            "the accepted connection must be counted"
        );

        drop(proxy);
        let start = Instant::now();
        while let Ok(stream) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            drop(stream);
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "the proxy port must be released with the view"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_view_profile_root_is_always_absolute() {
        let relative = view_data_root(Some(PathBuf::from("bare-exe-data")), None);
        assert!(relative.is_absolute(), "{relative:?}");
        assert!(relative.ends_with("bare-exe-data"));
        let empty = view_data_root(Some(PathBuf::new()), Some(std::env::temp_dir()));
        assert_eq!(empty, std::env::temp_dir());
        let installed = view_data_root(None, Some(std::env::temp_dir().join("io.yappers.app")));
        assert_eq!(installed, std::env::temp_dir().join("io.yappers.app"));
    }

    #[test]
    fn the_macos_proxy_gate_starts_at_14() {
        assert!(!macos_supports_proxy(13));
        assert!(macos_supports_proxy(14));
        assert!(macos_supports_proxy(15));
    }

    #[test]
    fn only_an_x11_linux_session_can_embed_the_child() {
        assert!(linux_x11_session(None, true, false));
        assert!(linux_x11_session(Some("x11"), true, true));
        assert!(!linux_x11_session(None, true, true));
        assert!(!linux_x11_session(None, false, false));
        assert!(!linux_x11_session(Some("wayland"), true, true));
        assert!(!linux_x11_session(Some("wayland,x11"), true, true));
    }
}
