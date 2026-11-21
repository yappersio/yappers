//! The desktop runner: one raw `wry::WebView` child over the host's app area,
//! created without Tauri in it. The shared part owns the one view, the bridge,
//! the proxy trap and the host status; each platform module owns only the
//! engine configuration that isolates the view there.

use std::{
    cell::RefCell,
    io,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_app::webxdc::WebxdcUpdateNotice;
use hub_core::ids::AccountId;
use hub_crypto::WebxdcStorageKey;
use tauri::{AppHandle, Manager};
use wry::{
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
};

use crate::{
    commands::CommandError,
    state::{DesktopState, webxdc::WEBXDC_DELIVERY_BATCH},
    webxdc::{
        OpenInput, WebxdcContext, WebxdcStatus,
        archive::{self, XdcArchive},
        bridge::{self, BridgeScope, BridgeState, DeliveredUpdate},
        js,
        realtime::RealtimeLink,
    },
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

mod self_test;

/// wry serves a Windows custom scheme as `http://<scheme>.localhost`; the two
/// native engines serve it as `<scheme>://localhost`.
#[cfg(windows)]
const VIEW_ORIGIN: &str = "http://xdc.localhost";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const VIEW_ORIGIN: &str = "xdc://localhost";

const MAX_RECORDED_URLS: usize = 64;

/// The block-all rule list the macOS view compiles before it loads the app:
/// every load is refused except the app's own `xdc:` scheme. The test reads
/// the same JSON on every platform.
#[cfg(any(target_os = "macos", test))]
const CONTENT_RULE_LIST: &str = r#"[
  {
    "trigger": { "url-filter": ".*" },
    "action": { "type": "block" }
  },
  {
    "trigger": { "url-filter": "^xdc:" },
    "action": { "type": "ignore-previous-rules" }
  }
]"#;

/// The macOS content rule list is compiled asynchronously; these are the
/// states the host status reports while the view waits for it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const RULES_PENDING: u8 = 0;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const RULES_INSTALLED: u8 = 1;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const RULES_FAILED: u8 = 2;

/// Whether this platform can carry the runner, and the ship-rule reason when
/// it cannot.
pub(crate) struct Availability {
    pub(crate) available: bool,
    pub(crate) reason: Option<&'static str>,
}

impl Availability {
    pub(super) const fn yes() -> Self {
        Self {
            available: true,
            reason: None,
        }
    }

    pub(super) const fn no(reason: &'static str) -> Self {
        Self {
            available: false,
            reason: Some(reason),
        }
    }
}

/// The platform gate, closed for the rest of the process once the engine
/// self-test found WebRTC or capture reachable.
pub(crate) fn availability() -> Availability {
    let platform = platform::availability();
    if platform.available && self_test::failed() {
        return Availability::no(self_test::FAILED_REASON);
    }
    platform
}

/// Whether the engine self-test passed in this process; `None` before the
/// first open runs it.
pub(crate) fn self_test_passed() -> Option<bool> {
    self_test::passed()
}

/// The engine-level network block this platform installs, in one line for the
/// status the host chrome reads.
pub(crate) fn network_block() -> &'static str {
    platform::NETWORK_BLOCK
}

/// The one view and the state the host reads. The lock guards only scalars and
/// lists; the native view stays on the UI thread.
#[derive(Default)]
pub(crate) struct RunnerSlot {
    host: Arc<Mutex<HostState>>,
    /// One operation at a time: an open's build, a close's flush and a
    /// visibility change must not interleave their view and metadata steps.
    operation: tokio::sync::Mutex<()>,
    /// One delivery pass at a time (review M1): the forwarder's pass and the
    /// post-open drain read and advance the same delivered serial, so two
    /// passes never hand the page the same update.
    delivery: tokio::sync::Mutex<()>,
}

/// An event handler waiting for the view metadata to exist.
type PendingEvent = Box<dyn FnOnce(&mut OpenMeta) + Send>;

#[derive(Default)]
struct HostState {
    bridge: Arc<Mutex<BridgeState>>,
    meta: Option<OpenMeta>,
    /// Events the engine fires during the build, before the metadata and view
    /// are installed: merged into the metadata instead of dropped.
    pending_events: Vec<PendingEvent>,
}

struct OpenMeta {
    account: AccountId,
    instance: String,
    peer: Option<AccountId>,
    context: WebxdcContext,
    can_write: bool,
    manifest_name: Option<String>,
    key: Arc<WebxdcStorageKey>,
    state: Arc<DesktopState>,
    proxy_port: u16,
    proxy_connections: Arc<AtomicU64>,
    visible: bool,
    native_visible: bool,
    data_dir_removed: Option<bool>,
    in_private: Option<bool>,
    content_rules: Option<Arc<AtomicU8>>,
    view_url: String,
    page_loads: Vec<String>,
    refused_navigations: Vec<String>,
    refused_new_windows: Vec<String>,
    refused_downloads: Vec<String>,
    /// The newest local serial delivered to the app view. Persisted on close
    /// as the instance's unread mark only.
    last_serial: u64,
    /// Whether the page asked for its tail yet (`start_replay`): nothing is
    /// delivered before, so the tail and every live update after it arrive in
    /// serial order.
    replaying: bool,
    /// Note 33, S7: the view's realtime channel, left when the view closes.
    realtime: Arc<RealtimeLink>,
}

fn lock_host(host: &Mutex<HostState>) -> MutexGuard<'_, HostState> {
    host.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn lock_bridge(bridge: &Mutex<BridgeState>) -> MutexGuard<'_, BridgeState> {
    bridge
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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

/// Note 33, S7: run `script` in the open view while it still shows
/// `instance`; another instance's view never receives it.
pub(crate) async fn evaluate_in_view(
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

impl RunnerSlot {
    pub(crate) fn is_open(&self) -> bool {
        lock_host(&self.host).meta.is_some()
    }

    pub(crate) async fn open(
        &self,
        app: &AppHandle,
        input: OpenInput,
    ) -> Result<WebxdcStatus, CommandError> {
        let _operation = self.operation.lock().await;
        if !platform::availability().available {
            return Err(CommandError::from_code("webxdc_unavailable"));
        }
        if self.is_open() {
            return Err(CommandError::from_code("webxdc_busy"));
        }
        // Fail closed: no app opens in this process until a throwaway view of
        // the same configuration proved WebRTC and capture unreachable.
        if let Err(reason) = self_test::ensure(app).await {
            tracing::warn!(%reason, "a mini app was refused: the engine self-test failed in this process");
            return Err(CommandError::from_code("webxdc_unavailable"));
        }
        let view_url = view_url(&input);
        let prepared = input.batch;
        let initial = js::InitialData::new(
            prepared.self_addr.clone(),
            input.self_name.clone(),
            input.context.as_str().to_owned(),
            input.can_write,
            prepared.record.is_ledger(),
            prepared.local.clone(),
        );
        // Cost item (hunt 2026-11-21): nothing of the update log is read at open. The page
        // asks for the tail after the serial its app passes to `setUpdateListener` (its own
        // snapshot, kept in its storage, makes that the newest it has applied; 0 replays
        // everything), and the host delivers that tail in pages (`start_replay`).
        let archive = XdcArchive::load(&prepared.bundle, initial).map_err(|error| {
            tracing::warn!(%error, "the mini app bundle was refused");
            CommandError::from_code("webxdc_invalid_bundle")
        })?;
        let manifest_name = archive.manifest_name();
        let data_dir = view_data_directory(app);
        std::fs::create_dir_all(&data_dir).map_err(|error| {
            tracing::warn!(%error, "the mini app view data directory could not be created");
            CommandError::from_code("webxdc_open_failed")
        })?;
        let proxy = ProxyTrap::bind().map_err(|error| {
            tracing::warn!(%error, "the mini app view proxy port could not be reserved");
            CommandError::from_code("webxdc_open_failed")
        })?;
        let proxy_connections = Arc::clone(&proxy.connections);
        let proxy_port = proxy.port;
        let host = Arc::clone(&self.host);
        // A new run starts with the persisted map and fresh counters; the
        // previous run's status stays readable only until this point.
        let bridge = Arc::new(Mutex::new(BridgeState::default()));
        {
            let mut bridge_state = lock_bridge(&bridge);
            bridge_state.storage = prepared.local.clone();
        }
        let key = Arc::new(prepared.key);
        let state = crate::account_host::current(app)
            .ok_or_else(|| CommandError::from_code("webxdc_open_failed"))?;
        let drain_state = Arc::clone(&state);
        let realtime = Arc::new(RealtimeLink::default());
        let scope = BridgeScope {
            account: prepared.account,
            instance: input.instance.clone(),
            lock: prepared.lock,
            can_write: input.can_write,
            ledger: prepared.record.is_ledger(),
            key: Arc::clone(&key),
            state: Arc::clone(&state),
            app: Some(app.clone()),
            bridge: Arc::clone(&bridge),
            save: Arc::new(bridge::SaveSchedule::default()),
            sends: Arc::new(bridge::SendQueue::default()),
            realtime: Arc::clone(&realtime),
        };
        let instance = prepared.record.instance_hex();
        let meta = BuildMeta {
            instance: instance.clone(),
            peer: prepared.peer,
            context: input.context,
            can_write: input.can_write,
            manifest_name,
            account: prepared.account,
            key,
            state,
            view_url: view_url.clone(),
            proxy_port,
            realtime,
        };
        let request = ViewRequest {
            bounds: Rect {
                position: LogicalPosition::new(input.x, input.y).into(),
                size: LogicalSize::new(input.width, input.height).into(),
            },
            instance,
            data_dir,
            view_url,
            archive: Arc::new(archive),
            host: Arc::clone(&host),
            ipc: ViewIpc::App(Box::new(scope)),
            proxy,
        };
        let build_host = Arc::clone(&host);
        let build_bridge = Arc::clone(&bridge);
        let ui_app = app.clone();
        on_ui_thread(app, move || {
            OPEN_VIEW.with(|slot| {
                if slot.borrow().is_some() {
                    return Err("the mini app view is already open".to_owned());
                }
                lock_host(&build_host).pending_events.clear();
                let open = match platform::build(&ui_app, request) {
                    Ok(built) => built,
                    Err(error) => {
                        lock_host(&build_host).pending_events.clear();
                        return Err(error);
                    }
                };
                let native_visible = open.native_visible;
                let in_private = open.in_private;
                let content_rules = open.content_rules.clone();
                *slot.borrow_mut() = Some(open);
                // Install the metadata before this closure returns, so a close
                // queued behind it sees the view and can flush the storage.
                install_meta(
                    &build_host,
                    build_bridge,
                    open_meta(
                        meta,
                        proxy_connections,
                        native_visible,
                        in_private,
                        content_rules,
                    ),
                );
                Ok(())
            })
        })
        .await
        .map_err(|error| {
            tracing::warn!(%error, "the mini app view UI-thread task failed");
            CommandError::from_code("webxdc_open_failed")
        })?;
        // The lock can fire while the build runs. The operation gate keeps its
        // hide behind this open, so hide before answering instead of leaving
        // the child over the lock screen.
        if crate::account_host::current(app).is_some_and(|state| state.app_ui_locked()) {
            match self.apply_visibility(app, false).await {
                Ok((visible, native)) => self.record_visibility(visible, native),
                Err(error) => {
                    tracing::warn!(%error, "the mini app view could not be hidden after the lock")
                }
            }
        }
        // An update that landed while the view was building had its notice
        // consumed before the metadata existed; drain everything after the
        // snapshot now, so no update waits for another notice or a reopen.
        if let Err(error) = self.deliver_all_pending(app, &drain_state).await {
            tracing::warn!(%error, "mini app updates could not be drained after open");
        }
        Ok(self.status())
    }

    pub(crate) async fn close(&self, app: &AppHandle) -> WebxdcStatus {
        let _operation = self.operation.lock().await;
        // Closing the pane leaves the realtime session first (note 33, S7).
        self.leave_realtime();
        let data_dir = on_ui_thread(app, || {
            OPEN_VIEW.with(|slot| Ok(slot.borrow_mut().take().map(|open| open.data_dir)))
        })
        .await
        .ok()
        .flatten();
        // Stop the view before the final row is written: no bridge message can
        // change the map after the native child is gone.
        let flush = {
            let host = lock_host(&self.host);
            host.meta.as_ref().map(|meta| {
                (
                    meta.account,
                    meta.instance.clone(),
                    Arc::clone(&meta.key),
                    Arc::clone(&meta.state),
                    lock_bridge(&host.bridge).storage.clone(),
                    meta.last_serial,
                )
            })
        };
        let storage_error = match flush {
            Some((account, instance, key, state, local, last_serial)) => {
                if state
                    .webxdc_mark_seen(account, &instance, last_serial)
                    .is_err()
                {
                    tracing::warn!("mini app last seen serial could not be saved");
                }
                tokio::task::spawn_blocking(move || {
                    state.webxdc_storage_save(account, &instance, &key, &local)
                })
                .await
                .map(|saved| saved.is_err())
                .unwrap_or(true)
            }
            None => false,
        };
        let removed = match data_dir.as_deref() {
            Some(path) => {
                close_reports_data_dir_removed(Some(path), remove_data_directory(path).await)
            }
            // No view was taken, so this close removed nothing; saying the
            // directory is gone would let the smoke pass without the action.
            None => false,
        };
        finish_close(&self.host, data_dir.is_some());
        let mut status = self.status();
        status.data_dir_removed = Some(removed);
        status.storage_error = storage_error;
        status
    }

    pub(crate) async fn set_visible(
        &self,
        app: &AppHandle,
        visible: bool,
    ) -> Result<WebxdcStatus, CommandError> {
        let _operation = self.operation.lock().await;
        if !self.is_open() {
            return Err(CommandError::from_code("webxdc_not_open"));
        }
        let (visible, native) = self.apply_visibility(app, visible).await.map_err(|error| {
            tracing::warn!(%error, "the mini app view visibility could not be changed");
            CommandError::from_code("webxdc_not_open")
        })?;
        self.record_visibility(visible, native);
        Ok(self.status())
    }

    /// Note 33, S7: leave the open view's realtime channel, if it joined one.
    pub(crate) fn leave_realtime(&self) {
        let realtime = lock_host(&self.host)
            .meta
            .as_ref()
            .map(|meta| Arc::clone(&meta.realtime));
        if let Some(realtime) = realtime {
            realtime.leave();
        }
    }

    /// Move the native view to the host chrome's content box.
    pub(crate) async fn set_bounds(
        &self,
        app: &AppHandle,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<WebxdcStatus, CommandError> {
        let _operation = self.operation.lock().await;
        if !self.is_open() {
            return Err(CommandError::from_code("webxdc_not_open"));
        }
        on_ui_thread(app, move || {
            OPEN_VIEW.with(|slot| {
                let slot = slot.borrow();
                let Some(open) = slot.as_ref() else {
                    return Err("the mini app view is not open".to_owned());
                };
                open.view
                    .set_bounds(Rect {
                        position: LogicalPosition::new(x, y).into(),
                        size: LogicalSize::new(width, height).into(),
                    })
                    .map_err(|error| format!("the mini app view could not be moved: {error}"))
            })
        })
        .await
        .map_err(|error| {
            tracing::warn!(%error, "the mini app view bounds could not be changed");
            CommandError::from_code("webxdc_not_open")
        })?;
        Ok(self.status())
    }

    /// Keep the host status in step with the native view.
    fn record_visibility(&self, visible: bool, native: bool) {
        let mut host = lock_host(&self.host);
        if let Some(meta) = host.meta.as_mut() {
            meta.visible = visible;
            meta.native_visible = native;
        }
    }

    /// Set the native view's visibility and answer what took effect: the
    /// requested value and the engine's own answer.
    async fn apply_visibility(
        &self,
        app: &AppHandle,
        visible: bool,
    ) -> Result<(bool, bool), String> {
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
                let visible = effective_visible(visible, locked);
                open.view
                    .set_visible(visible)
                    .map_err(|error| format!("the mini app view visibility failed: {error}"))?;
                open.native_visible = platform::native_visible(&open.view).unwrap_or(visible);
                Ok((visible, open.native_visible))
            })
        })
        .await
    }

    /// Deliver every stored update after the view's last delivered serial for
    /// the instance a notice names. Notices for another account or instance are
    /// ignored.
    pub(crate) async fn deliver_pending(
        &self,
        app: &AppHandle,
        state: &Arc<DesktopState>,
        notice: WebxdcUpdateNotice,
    ) -> Result<(), String> {
        let instance = hub_app::webxdc::encode_instance_hex(&notice.instance);
        let _delivery = self.delivery.lock().await;
        loop {
            let scripts = {
                let host = lock_host(&self.host);
                let Some(meta) = host.meta.as_ref() else {
                    return Ok(());
                };
                if meta.account != notice.account || meta.instance != instance || !meta.replaying {
                    return Ok(());
                }
                let updates = state
                    .webxdc_updates_after(
                        meta.account,
                        &meta.instance,
                        &meta.key,
                        meta.last_serial,
                        WEBXDC_DELIVERY_BATCH,
                    )
                    .map_err(|error| format!("{error:?}"))?;
                // One stored row that is not JSON must not wedge every later
                // update: skip it, count it and move past it.
                let (delivered, skipped) = deliverable_updates(&updates);
                let scripts = delivered
                    .iter()
                    .map(BridgeState::delivery_script)
                    .collect::<Vec<_>>();
                if skipped > 0 {
                    let mut bridge = lock_bridge(&host.bridge);
                    for _ in 0..skipped {
                        bridge.drop_message("stored-update-not-json");
                    }
                }
                let last = updates
                    .last()
                    .map(|update| update.serial)
                    .filter(|last| *last > meta.last_serial);
                drop(host);
                (scripts, last)
            };
            let (scripts, last) = scripts;
            // A batch of only malformed rows still advances past them.
            if last.is_none() {
                return Ok(());
            }
            for script in scripts {
                let target = instance.clone();
                on_ui_thread(app, move || {
                    OPEN_VIEW.with(|slot| {
                        let slot = slot.borrow();
                        let Some(open) = slot.as_ref() else {
                            return Err("the mini app view is not open".to_owned());
                        };
                        // The view may have been replaced since this pass read its
                        // batch: another instance never receives this one's update.
                        if open.instance != target {
                            return Err("another mini app view is open".to_owned());
                        }
                        open.view.evaluate_script(&script).map_err(|error| {
                            format!("the mini app update could not be delivered: {error}")
                        })
                    })
                })
                .await?;
            }
            if let Some(last) = last {
                let mut host = lock_host(&self.host);
                let mut marked = None;
                if let Some(meta) = host.meta.as_mut()
                    && meta.instance == instance
                    && meta.account == notice.account
                {
                    meta.last_serial = last;
                    marked = Some((meta.account, meta.instance.clone()));
                }
                if let Some((account, instance)) = marked {
                    lock_bridge(&host.bridge).delivered = last;
                    drop(host);
                    let _ = state.webxdc_mark_seen(account, &instance, last);
                }
            }
        }
    }

    /// The page of the open view asked for its tail after `after` (its first
    /// `setUpdateListener`). Only the first ask counts; a later one, or one for
    /// another view, changes nothing. Returns whether delivery should start.
    pub(crate) fn start_replay(&self, account: AccountId, instance: &str, after: u64) -> bool {
        let mut host = lock_host(&self.host);
        match host.meta.as_mut() {
            Some(meta)
                if meta.account == account && meta.instance == instance && !meta.replaying =>
            {
                meta.replaying = true;
                meta.last_serial = after;
                true
            }
            _ => false,
        }
    }

    /// After a lagged notice: deliver for whichever instance is open.
    pub(crate) async fn deliver_all_pending(
        &self,
        app: &AppHandle,
        state: &Arc<DesktopState>,
    ) -> Result<(), String> {
        let Some((account, instance)) = lock_host(&self.host).meta.as_ref().map(|meta| {
            (
                meta.account,
                hub_app::webxdc::decode_instance_hex(&meta.instance),
            )
        }) else {
            return Ok(());
        };
        if let Some(instance) = instance {
            self.deliver_pending(app, state, WebxdcUpdateNotice { account, instance })
                .await?;
        }
        Ok(())
    }

    /// The account, instance handle and sealing key of the open view, for the
    /// runtime-e2e probe's incoming update.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn open_instance(&self) -> Option<(AccountId, String, Arc<WebxdcStorageKey>)> {
        lock_host(&self.host)
            .meta
            .as_ref()
            .map(|meta| (meta.account, meta.instance.clone(), Arc::clone(&meta.key)))
    }

    /// The update payloads of the open instance, in local arrival order, for
    /// the runtime-e2e probe's order check.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn update_payloads(&self, state: &DesktopState) -> Vec<serde_json::Value> {
        let host = lock_host(&self.host);
        let Some(meta) = host.meta.as_ref() else {
            return Vec::new();
        };
        state.webxdc_probe_payloads(meta.account, &meta.instance, &meta.key)
    }

    /// The hostile fixture's `window.__WEBXDC_PROBE__`, for the platform smoke
    /// that cannot attach a debugger to the native view.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) async fn probe_snapshot(&self, app: &AppHandle) -> Result<String, String> {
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

    /// Connect to the live proxy trap from the host side, require the
    /// immediate close the view depends on, and return the new count. The
    /// platform smoke has no debugger to run this while the view is open.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn probe_proxy(&self) -> Result<u64, String> {
        use std::io::Read;

        let (port, connections) = {
            let host = lock_host(&self.host);
            let meta = host
                .meta
                .as_ref()
                .ok_or_else(|| "the mini app view is not open".to_owned())?;
            (meta.proxy_port, Arc::clone(&meta.proxy_connections))
        };
        let before = connections.load(Ordering::Relaxed);
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
            .map_err(|error| format!("the proxy trap refused its own port: {error}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|error| format!("the proxy trap read timeout failed: {error}"))?;
        let mut byte = [0_u8; 1];
        match stream.read(&mut byte) {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                ) => {}
            other => {
                return Err(format!(
                    "the proxy trap did not close the connection: {other:?}"
                ));
            }
        }
        wait_for_connection_after(&connections, before, Duration::from_secs(2))
    }

    pub(crate) fn status(&self) -> WebxdcStatus {
        let host = lock_host(&self.host);
        let bridge = lock_bridge(&host.bridge);
        let mut status = crate::webxdc::base_status();
        status.bridge_messages = bridge.messages;
        status.dropped = bridge.dropped;
        status.last_dropped = bridge.last_dropped.clone();
        status.rate_limited = bridge.rate_limited;
        status.updates = bridge.delivered;
        status.heartbeats = bridge.heartbeats;
        status.storage_bytes = bridge.storage_bytes();
        if let Some(meta) = host.meta.as_ref() {
            status.proxy_port = Some(meta.proxy_port);
            status.proxy_connections = meta.proxy_connections.load(Ordering::Relaxed);
            status.open = true;
            status.visible = meta.visible;
            status.native_visible = meta.native_visible;
            status.instance = Some(meta.instance.clone());
            status.account = Some(crate::state::encode_id(meta.account.as_bytes()));
            status.peer_account = meta
                .peer
                .map(|peer| crate::state::encode_id(peer.as_bytes()));
            status.context = Some(meta.context.as_str().to_owned());
            status.can_write = meta.can_write;
            status.manifest_name = meta.manifest_name.clone();
            status.view_url = Some(meta.view_url.clone());
            status.data_dir_removed = meta.data_dir_removed;
            status.in_private = meta.in_private;
            status.last_serial = meta.last_serial;
            status.realtime = meta.realtime.is_live();
            status.last_seen_serial = meta.last_serial;
            status.content_rules = content_rules_status(meta.content_rules.as_ref());
            status.page_loads = meta.page_loads.clone();
            status.refused_navigations = meta.refused_navigations.clone();
            status.refused_new_windows = meta.refused_new_windows.clone();
            status.refused_downloads = meta.refused_downloads.clone();
        }
        status
    }
}

/// Whether the macOS block-all rule list is still pending, installed or
/// failed; every other platform has no rule list and reports `None`.
fn content_rules_status(state: Option<&Arc<AtomicU8>>) -> Option<bool> {
    state.and_then(|state| match state.load(Ordering::Relaxed) {
        RULES_INSTALLED => Some(true),
        RULES_FAILED => Some(false),
        _ => None,
    })
}

/// Everything a platform build needs besides its own engine configuration.
/// The app view and the engine self-test build through the same request, so
/// the self-test proves the configuration every app gets.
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

/// Where the view's bridge messages go: the product bridge for an app, or
/// the one-shot report channel of the engine self-test.
enum ViewIpc {
    App(Box<BridgeScope>),
    SelfTest(self_test::ReportSender),
}

/// The host metadata an open app view carries besides the engine's answers.
struct BuildMeta {
    instance: String,
    peer: Option<AccountId>,
    context: WebxdcContext,
    can_write: bool,
    manifest_name: Option<String>,
    account: AccountId,
    key: Arc<WebxdcStorageKey>,
    state: Arc<DesktopState>,
    view_url: String,
    proxy_port: u16,
    realtime: Arc<RealtimeLink>,
}

/// The host metadata for one view, from the request and the engine's answers.
fn open_meta(
    meta: BuildMeta,
    proxy_connections: Arc<AtomicU64>,
    native_visible: bool,
    in_private: Option<bool>,
    content_rules: Option<Arc<AtomicU8>>,
) -> OpenMeta {
    OpenMeta {
        account: meta.account,
        instance: meta.instance,
        peer: meta.peer,
        context: meta.context,
        can_write: meta.can_write,
        manifest_name: meta.manifest_name,
        key: meta.key,
        state: meta.state,
        proxy_port: meta.proxy_port,
        proxy_connections,
        visible: true,
        native_visible,
        data_dir_removed: None,
        in_private,
        content_rules,
        view_url: meta.view_url,
        page_loads: Vec::new(),
        refused_navigations: Vec::new(),
        refused_new_windows: Vec::new(),
        refused_downloads: Vec::new(),
        last_serial: 0,
        replaying: false,
        realtime: meta.realtime,
    }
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

/// The updates one stored batch can deliver, and how many rows were skipped because
/// their payload is not JSON. A skipped row never stops the rows after it.
fn deliverable_updates(
    updates: &[hub_app::webxdc::WebxdcDeliveredUpdate],
) -> (Vec<DeliveredUpdate>, u64) {
    let mut deliverable = Vec::with_capacity(updates.len());
    let mut skipped = 0_u64;
    for update in updates {
        match DeliveredUpdate::from_stored(update) {
            Ok(delivered) => deliverable.push(delivered),
            Err(_) => skipped += 1,
        }
    }
    (deliverable, skipped)
}

fn record(host: &Mutex<HostState>, update: impl FnOnce(&mut OpenMeta) + Send + 'static) {
    let mut host = lock_host(host);
    match host.meta.as_mut() {
        Some(meta) => update(meta),
        None => host.pending_events.push(Box::new(update)),
    }
}

/// Install a built view's metadata and merge the events the engine fired
/// before it existed. The caller runs on the UI thread, so no close can see
/// the view without this metadata.
fn install_meta(host: &Mutex<HostState>, bridge: Arc<Mutex<BridgeState>>, mut meta: OpenMeta) {
    let mut host = lock_host(host);
    host.bridge = bridge;
    for update in host.pending_events.drain(..) {
        update(&mut meta);
    }
    host.meta = Some(meta);
}

fn view_data_directory(app: &AppHandle) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let root = std::env::var_os("HUB_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| app.path().app_data_dir().ok())
        .unwrap_or_else(std::env::temp_dir);
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    root.join("webxdc-view")
        .join(format!("run-{}-{sequence}", std::process::id()))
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

/// A close only reports the directory gone when it took a view and removed it.
fn close_reports_data_dir_removed(data_dir: Option<&Path>, removed: bool) -> bool {
    data_dir.is_some() && removed
}

/// Drop the metadata after a close. The metadata belongs to the view a close
/// took; a close that found none must leave an in-flight open's metadata alone.
fn finish_close(host: &Mutex<HostState>, took_view: bool) {
    if !took_view {
        return;
    }
    let mut host = lock_host(host);
    host.meta = None;
    // A close that took the view also drops events from a build that never
    // installed its metadata.
    host.pending_events.clear();
}

/// Whether a show request survives the app lock. Showing while the lock
/// screen is up would draw the native child over it.
fn effective_visible(requested: bool, locked: bool) -> bool {
    requested && !locked
}

fn push_unique(slot: &mut Vec<String>, url: String) {
    if slot.len() < MAX_RECORDED_URLS && !slot.contains(&url) {
        slot.push(url);
    }
}

/// Wait until the trap accepted one more connection than `before`, so a probe
/// cannot pass on a connection some earlier view traffic already counted.
#[cfg(feature = "runtime-e2e")]
fn wait_for_connection_after(
    connections: &AtomicU64,
    before: u64,
    timeout: Duration,
) -> Result<u64, String> {
    use std::time::Instant;

    let start = Instant::now();
    loop {
        let after = connections.load(Ordering::Relaxed);
        if after > before {
            return Ok(after);
        }
        if start.elapsed() >= timeout {
            return Err("the proxy trap did not count the host's connection".to_owned());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn view_url(input: &OpenInput) -> String {
    let _ = &input.probe;
    #[cfg(feature = "runtime-e2e")]
    if let Some(probe) = input.probe.as_deref() {
        return format!(
            "{VIEW_ORIGIN}/index.html?probe={}",
            encode_query(&probe_origin(probe))
        );
    }
    format!("{VIEW_ORIGIN}/index.html")
}

/// Keep the probe origin to a loopback http origin; anything else gets the
/// inert port 9 so a harness mistake cannot point the app at the network.
#[cfg(feature = "runtime-e2e")]
fn probe_origin(value: &str) -> String {
    let value = value.trim();
    let loopback = value.starts_with("http://127.0.0.1:") || value.starts_with("http://localhost:");
    let plain = value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":/.-_".contains(&byte));
    if loopback && plain {
        value.to_owned()
    } else {
        "http://127.0.0.1:9".to_owned()
    }
}

/// Percent-encode the one query value the view URL carries.
#[cfg(feature = "runtime-e2e")]
fn encode_query(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b':' | b'/') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
            encoded.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
        }
    }
    encoded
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
    fn a_stored_row_that_is_not_json_is_skipped_and_the_rows_after_it_deliver() {
        use hub_app::webxdc::{WebxdcDeliveredUpdate, WebxdcSender};
        let sender = WebxdcSender {
            addr: "a".repeat(64),
            device: "b".repeat(64),
        };
        let update = |serial: u64, payload: &[u8]| WebxdcDeliveredUpdate {
            serial,
            max_serial: 2,
            payload: payload.to_vec(),
            summary: String::new(),
            sender: sender.clone(),
            sequence: serial,
            seen: Vec::new(),
            ledger_time_ms: None,
        };
        let updates = vec![update(1, b"hello"), update(2, br#"{"n":2}"#)];
        let (deliverable, skipped) = deliverable_updates(&updates);
        assert_eq!(skipped, 1, "the non-JSON row is counted as skipped");
        assert_eq!(
            deliverable.len(),
            1,
            "the valid row after it still delivers"
        );
        assert_eq!(deliverable[0].serial, 2);
    }

    fn test_open_meta() -> (OpenMeta, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        (
            OpenMeta {
                account: AccountId::from_bytes([7; 32]),
                instance: "test-instance".to_owned(),
                peer: Some(AccountId::from_bytes([8; 32])),
                context: WebxdcContext::Dm,
                can_write: true,
                manifest_name: None,
                key: Arc::new(WebxdcStorageKey::for_device(&device)),
                state,
                proxy_port: 9,
                proxy_connections: Arc::new(AtomicU64::new(0)),
                visible: true,
                native_visible: true,
                data_dir_removed: None,
                in_private: Some(true),
                content_rules: None,
                view_url: "xdc://localhost/index.html".to_owned(),
                page_loads: Vec::new(),
                refused_navigations: Vec::new(),
                refused_new_windows: Vec::new(),
                refused_downloads: Vec::new(),
                last_serial: 0,
                replaying: false,
                realtime: Arc::new(RealtimeLink::default()),
            },
            directory,
        )
    }

    #[test]
    fn an_event_that_arrives_before_the_metadata_is_not_dropped() {
        let host = Arc::new(Mutex::new(HostState::default()));
        record(&host, |meta| {
            push_unique(
                &mut meta.page_loads,
                "started:xdc://localhost/index.html".to_owned(),
            );
        });
        let (meta, _directory) = test_open_meta();
        install_meta(&host, Arc::new(Mutex::new(BridgeState::default())), meta);
        let slot = RunnerSlot {
            host,
            ..Default::default()
        };
        let status = slot.status();
        assert!(
            status
                .page_loads
                .iter()
                .any(|line| line.contains("/index.html")),
            "the page load that started during the build was dropped: {:?}",
            status.page_loads
        );
    }

    #[test]
    fn a_close_without_a_view_did_not_remove_a_data_directory() {
        assert!(!close_reports_data_dir_removed(None, true));
        assert!(close_reports_data_dir_removed(
            Some(Path::new("webxdc-view/run-1")),
            true
        ));
        assert!(!close_reports_data_dir_removed(
            Some(Path::new("webxdc-view/run-1")),
            false
        ));
    }

    #[test]
    fn a_close_that_took_no_view_keeps_the_metadata_of_an_open_build() {
        let slot = RunnerSlot::default();
        let (meta, _directory) = test_open_meta();
        install_meta(
            &slot.host,
            Arc::new(Mutex::new(BridgeState::default())),
            meta,
        );
        finish_close(&slot.host, false);
        assert!(
            slot.is_open(),
            "a close that took no view must not clear an in-flight open's metadata"
        );
    }

    #[test]
    fn a_close_that_took_the_view_clears_the_metadata() {
        let slot = RunnerSlot::default();
        let (meta, _directory) = test_open_meta();
        install_meta(
            &slot.host,
            Arc::new(Mutex::new(BridgeState::default())),
            meta,
        );
        finish_close(&slot.host, true);
        assert!(!slot.is_open(), "the closed view's metadata must be gone");
    }

    #[test]
    fn a_show_request_while_locked_is_forced_hidden() {
        assert!(
            !effective_visible(true, true),
            "showing over the app lock must be forced off"
        );
        assert!(effective_visible(true, false));
        assert!(!effective_visible(false, false));
    }

    #[tokio::test]
    async fn one_runner_operation_waits_for_the_one_in_flight() {
        let slot = RunnerSlot::default();
        let first = slot.operation.lock().await;
        assert!(
            tokio::time::timeout(Duration::from_millis(50), slot.operation.lock())
                .await
                .is_err(),
            "a second open, close or visibility change must wait for the first"
        );
        drop(first);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), slot.operation.lock())
                .await
                .is_ok(),
            "the gate must release after the operation ends"
        );
    }

    #[cfg(feature = "runtime-e2e")]
    #[test]
    fn the_proxy_probe_waits_for_its_own_connection() {
        let connections = Arc::new(AtomicU64::new(5));
        let increment = Arc::clone(&connections);
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            increment.fetch_add(1, Ordering::Relaxed);
        });
        let after = wait_for_connection_after(&connections, 5, Duration::from_secs(2)).unwrap();
        writer.join().unwrap();
        assert_eq!(after, 6);
        assert!(
            wait_for_connection_after(&connections, 6, Duration::from_millis(100)).is_err(),
            "an uncounted probe connection must fail, not pass on an old count"
        );
    }

    #[test]
    fn the_view_url_is_the_xdc_document() {
        assert_eq!(view_url_of(None), format!("{VIEW_ORIGIN}/index.html"));
    }

    fn view_url_of(probe: Option<&str>) -> String {
        let input = OpenInput {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            instance: "probe".to_owned(),
            self_name: String::new(),
            context: WebxdcContext::Dm,
            can_write: true,
            batch: crate::state::webxdc::WebxdcPreparedStorage {
                account: AccountId::from_bytes([1; 32]),
                key: WebxdcStorageKey::for_device(
                    &hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
                ),
                local: Default::default(),
                self_addr: String::new(),
                peer: Some(AccountId::from_bytes([2; 32])),
                lock: hub_store::ChatLockTarget::dm(AccountId::from_bytes([2; 32])),
                can_write: true,
                record: hub_store::WebxdcInstance {
                    account: AccountId::from_bytes([1; 32]),
                    instance: [0x5b; 16],
                    created_by: AccountId::from_bytes([1; 32]),
                    place: hub_store::WebxdcPlace::Dm {
                        peer: AccountId::from_bytes([2; 32]),
                        message_delivery_id: hub_core::ids::DeliveryId::from_bytes([0; 16]),
                    },
                    salt: [0x5a; 32],
                    manifest_name: String::new(),
                    icon_hash: None,
                    bundle: hub_store::WebxdcBundleRef {
                        content_id: hub_core::ids::ContentId::from_bytes([0; 32]),
                        ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes(
                            [0; 32],
                        ),
                        ciphertext_bytes: 2,
                        plaintext_bytes: 1,
                        file_name: "a.xdc".to_owned(),
                        media_type: "application/x-webxdc".to_owned(),
                    },
                    next_sequence: 1,
                    next_serial: 1,
                    dropped_updates: 0,
                    last_seen_serial: 0,
                    created_at_ms: 1,
                },
                bundle: Vec::new(),
            },
            probe: probe.map(str::to_owned),
        };
        view_url(&input)
    }

    #[test]
    fn the_content_rule_list_blocks_everything_but_the_xdc_scheme() {
        let rules: serde_json::Value =
            serde_json::from_str(CONTENT_RULE_LIST).expect("the rule list is JSON");
        let rules = rules.as_array().expect("the rule list is an array");
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["action"]["type"], "block");
        assert_eq!(rules[0]["trigger"]["url-filter"], ".*");
        assert_eq!(rules[1]["action"]["type"], "ignore-previous-rules");
        assert_eq!(rules[1]["trigger"]["url-filter"], "^xdc:");
    }

    #[test]
    fn the_content_rule_status_reports_pending_then_the_engine_answer() {
        assert_eq!(content_rules_status(None), None);
        let state = Arc::new(AtomicU8::new(RULES_PENDING));
        assert_eq!(content_rules_status(Some(&state)), None);
        state.store(RULES_INSTALLED, Ordering::Relaxed);
        assert_eq!(content_rules_status(Some(&state)), Some(true));
        state.store(RULES_FAILED, Ordering::Relaxed);
        assert_eq!(content_rules_status(Some(&state)), Some(false));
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

    #[cfg(feature = "runtime-e2e")]
    #[test]
    fn the_probe_origin_is_loopback_or_inert_and_the_query_is_encoded() {
        assert_eq!(
            probe_origin("http://127.0.0.1:4123"),
            "http://127.0.0.1:4123"
        );
        assert_eq!(probe_origin("https://example.com"), "http://127.0.0.1:9");
        assert_eq!(encode_query("a&b=c d#e"), "a%26b%3dc%20d%23e");
        assert_eq!(
            view_url_of(Some("http://127.0.0.1:4123")),
            format!("{VIEW_ORIGIN}/index.html?probe=http://127.0.0.1:4123")
        );
    }
}
