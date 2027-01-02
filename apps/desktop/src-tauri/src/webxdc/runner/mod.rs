//! The runner: one isolated native web view over the host's app area, created
//! without Tauri in it. This shared part owns the bridge, the host status and
//! the update delivery; the view module owns the native view (a raw
//! `wry::WebView` child on desktop, a native web view through the mobile host
//! on Android and iOS) and the engine configuration that isolates it.

use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};
#[cfg(any(test, feature = "runtime-e2e"))]
use std::time::Duration;

use hub_app::webxdc::WebxdcUpdateNotice;
use hub_core::ids::AccountId;
use hub_crypto::WebxdcStorageKey;
use tauri::AppHandle;

use crate::{
    command_error::CommandError,
    state::{DesktopState, webxdc::WEBXDC_DELIVERY_BATCH},
    webxdc::{
        OpenInput, WebxdcContext, WebxdcStatus,
        archive::XdcArchive,
        bridge::{self, BridgeScope, BridgeState, DeliveredUpdate},
        js,
        realtime::RealtimeLink,
    },
};

#[cfg(desktop)]
mod desktop;
#[cfg(desktop)]
use desktop as view;

#[cfg(mobile)]
mod mobile;
#[cfg(mobile)]
use mobile as view;
#[cfg(target_os = "android")]
pub(crate) use mobile::init;
#[cfg(any(mobile, test))]
mod native_view;

mod self_test;

use view::VIEW_ORIGIN;

const MAX_RECORDED_URLS: usize = 64;

/// Distinguishes one opened native view from a replacement with the same instance metadata.
static NEXT_VIEW_GENERATION: AtomicU64 = AtomicU64::new(1);

/// The block-all rule list the macOS and iOS views compile before they load
/// the app: every load is refused except the app's own `xdc:` scheme. The test
/// reads the same JSON on every platform.
#[cfg(any(target_os = "macos", target_os = "ios", test))]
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

/// The WebKit content rule list is compiled asynchronously; these are the
/// states the host status reports while the view waits for it.
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
const RULES_PENDING: u8 = 0;
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
const RULES_INSTALLED: u8 = 1;
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
const RULES_FAILED: u8 = 2;

/// Whether this platform can carry the runner, the ship-rule reason when it
/// cannot, and a stable code for the one reason the user can fix themselves.
pub(crate) struct Availability {
    pub(crate) available: bool,
    pub(crate) reason: Option<&'static str>,
    pub(crate) code: Option<&'static str>,
}

/// Android: the system WebView lacks a feature the view needs (`mobile.rs`);
/// updating Android System WebView from Google Play fixes it.
pub(crate) const WEBVIEW_OUTDATED: &str = "webview_outdated";

/// The engine self-test found WebRTC, capture or network hints reachable in the
/// app view: Yapps stay off until Yappers restarts (`self_test.rs`).
pub(crate) const ENGINE_CHECK_FAILED: &str = "engine_check_failed";

/// Android: the system is older than Android 11, which a Yapp's out-of-process view needs
/// (`WebxdcRunnerPlugin.kt`); nothing the person can update in an app store fixes it.
pub(crate) const ANDROID_OUTDATED: &str = "android_outdated";

impl Availability {
    pub(super) const fn yes() -> Self {
        Self {
            available: true,
            reason: None,
            code: None,
        }
    }

    pub(super) const fn no(reason: &'static str) -> Self {
        Self {
            available: false,
            reason: Some(reason),
            code: None,
        }
    }

    /// The error an open answers while the runner is unavailable.
    pub(crate) fn open_error(&self) -> CommandError {
        match self.code {
            Some(WEBVIEW_OUTDATED) => CommandError::from_code("webxdc_webview_outdated"),
            Some(ANDROID_OUTDATED) => CommandError::from_code("webxdc_android_outdated"),
            Some(ENGINE_CHECK_FAILED) => CommandError::from_code("webxdc_engine_check_failed"),
            _ => CommandError::from_code("webxdc_unavailable"),
        }
    }
}

/// The platform gate, closed for the rest of the process once the engine
/// self-test found WebRTC or capture reachable.
pub(crate) fn availability() -> Availability {
    let platform = view::availability();
    if platform.available && self_test::failed() {
        return Availability {
            code: Some(ENGINE_CHECK_FAILED),
            ..Availability::no(self_test::FAILED_REASON)
        };
    }
    platform
}

/// Why the last open could not start the Yapp's view, in the engine's own
/// words, for the pane to show under its error (owner bug 2026-12-04: a
/// failed start said only "not available on this platform"). Cleared by an
/// open that succeeds.
static LAST_FAILURE: Mutex<Option<String>> = Mutex::new(None);

fn note_failure(detail: Option<String>) {
    *LAST_FAILURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = detail;
}

/// The last open's failure detail: the self-test's finished verdict when it
/// failed, else what the last open met.
pub(crate) fn failure_detail() -> Option<String> {
    self_test::failed_reason().or_else(|| {
        LAST_FAILURE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    })
}

/// Whether the engine self-test passed in this process; `None` before the
/// first open runs it.
pub(crate) fn self_test_passed() -> Option<bool> {
    self_test::passed()
}

/// The engine-level network block this platform installs, in one line for the
/// status the host chrome reads.
pub(crate) fn network_block() -> &'static str {
    view::NETWORK_BLOCK
}

/// One session and the state the host reads. The lock guards only scalars and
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
    /// A replay pass is asked for and has not begun: a page that sets listeners in a loop never
    /// has more than one waiting.
    replay_waits: AtomicBool,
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
    proxy_port: Option<u16>,
    proxy_connections: Option<Arc<AtomicU64>>,
    /// Mobile: the loads the view's request filter refused (anything not the
    /// app's own files).
    blocked_loads: u64,
    visible: bool,
    /// When the view last became visible (or opened): the watchdog's clock starts here, since a
    /// hidden page's timers are throttled and its beats may pause.
    shown_at: std::time::Instant,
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
    /// The page's newest listener, which every delivery names: the page drops one that was on
    /// its way for an earlier listener.
    listener: u64,
    /// How many times a page of the view asked for a replay. A page the app navigates to counts
    /// its listeners from one again, so a pass under way is told by this, not by `listener`.
    asked: u64,
    /// The view's one storage writer.
    save: Arc<bridge::SaveSchedule>,
    /// The pin an app room's page was opened under; none elsewhere.
    pin: Option<hub_core::ids::RoomOperationId>,
    /// Note 33, S7: the view's realtime channel, left when the view closes.
    realtime: Arc<RealtimeLink>,
    /// This open view's identity: delivery stops if the view is replaced.
    generation: u64,
    /// The chat whose lock stops update delivery as well as writes.
    chat_lock: hub_store::ChatLockTarget,
}

fn lock_host(host: &Mutex<HostState>) -> MutexGuard<'_, HostState> {
    host.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The engine reported the view's renderer gone (crashed, killed or unresponsive): the watchdog
/// closes the view on its next check.
#[cfg(windows)]
fn mark_renderer_gone(host: &Mutex<HostState>) {
    let host = lock_host(host);
    lock_bridge(&host.bridge).renderer_gone = true;
}

fn lock_bridge(bridge: &Mutex<BridgeState>) -> MutexGuard<'_, BridgeState> {
    bridge
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Note 33, S7: run `script` in the open view while it still shows
/// `instance`; another instance's view never receives it.
pub(crate) async fn evaluate_in_view(
    app: &AppHandle,
    instance: String,
    script: String,
) -> Result<(), String> {
    view::evaluate(app, instance, script).await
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
        let operation = self.operation.lock().await;
        let available = availability();
        if !available.available {
            return Err(available.open_error());
        }
        if self.is_open() {
            return Err(CommandError::from_code("webxdc_busy"));
        }
        // Fail closed: no app opens in this process until a throwaway view of
        // the same configuration proved WebRTC and capture unreachable.
        if let Err(failure) = self_test::ensure(app).await {
            tracing::warn!(reason = %failure.reason, "a mini app was refused: the engine self-test did not pass");
            note_failure(Some(failure.reason));
            return Err(CommandError::from_code(if failure.definitive {
                "webxdc_engine_check_failed"
            } else {
                "webxdc_engine_check_unfinished"
            }));
        }
        let view_url = view_url(&input);
        let prepared = input.batch;
        let state = crate::account_host::current(app)
            .ok_or_else(|| CommandError::from_code("webxdc_open_failed"))?;
        let deployer_addr = hub_crypto::WebxdcAddressKey::for_instance_salt(&prepared.record.salt)
            .account_addr(prepared.record.created_by);
        let initial = js::InitialData::new(
            prepared.self_addr.clone(),
            input.self_name.clone(),
            input.context.as_str().to_owned(),
            input.can_write,
            prepared.local.clone(),
        )
        .with_storage_quota(state.yapp_storage_quota(&prepared.record.bundle_hash))
        .with_deployer(
            deployer_addr,
            input.deployer_name.clone(),
            input.is_host,
            input.deployer_is_bot,
        );
        // Cost item (hunt 2026-11-21): nothing of the update log is read at open. The page
        // asks for the tail after the serial its app passes to `setUpdateListener` (its own
        // snapshot, kept in its storage, makes that the newest it has applied; 0 replays
        // everything), and the host delivers that tail in pages (`start_replay`).
        let mut archive = XdcArchive::load(&prepared.bundle, initial).map_err(|error| {
            tracing::warn!(%error, "the mini app bundle was refused");
            if matches!(error, crate::webxdc::archive::XdcError::NeedsNewerApp) {
                CommandError::from_code("webxdc_needs_newer_app")
            } else {
                CommandError::from_code("webxdc_invalid_bundle")
            }
        })?;
        let manifest_name = archive.manifest_name();
        // Permissions (`notify.rs`): the page learns of `webxdc.notifications` only when its
        // manifest asks, with the permission it has now; the bridge checks every call again.
        let yapp = Arc::new(crate::webxdc::reminders::yapp_facts(
            &state,
            &prepared.record,
            manifest_name
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&prepared.record.manifest_name),
            archive.permissions(),
        ));
        archive.set_notifications(crate::webxdc::reminders::initial_notifications(
            &state, &yapp,
        ));
        if archive.wants_theme() {
            archive.set_theme(crate::webxdc::theme::current());
        }
        let host = Arc::clone(&self.host);
        // A new run starts with the persisted map and fresh counters; the
        // previous run's status stays readable only until this point.
        let bridge = Arc::new(Mutex::new(BridgeState::default()));
        {
            let mut bridge_state = lock_bridge(&bridge);
            bridge_state.storage = prepared.local.clone();
            bridge_state.link_video = archive.link_video();
        }
        let key = Arc::new(prepared.key);
        let drain_state = Arc::clone(&state);
        let realtime = Arc::new(RealtimeLink::default());
        let chat_lock = prepared.lock;
        let save = Arc::new(bridge::SaveSchedule::default());
        let scope = BridgeScope {
            account: prepared.account,
            instance: input.instance.clone(),
            lock: chat_lock,
            can_write: input.can_write,
            bundle_hash: prepared.record.bundle_hash,
            key: Arc::clone(&key),
            state: Arc::clone(&state),
            app: Some(app.clone()),
            bridge: Arc::clone(&bridge),
            save: Arc::clone(&save),
            realtime: Arc::clone(&realtime),
            yapp,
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
            realtime,
            chat_lock,
            save,
            pin: match prepared.record.place {
                hub_store::WebxdcPlace::AppRoom {
                    pin_operation_id, ..
                } => Some(pin_operation_id),
                _ => None,
            },
        };
        let request = ViewRequest {
            bounds: Bounds {
                x: input.x,
                y: input.y,
                width: input.width,
                height: input.height,
            },
            instance,
            view_url,
            archive: Arc::new(archive),
            host: Arc::clone(&host),
            ipc: ViewIpc::App(Box::new(scope)),
        };
        // Install the metadata as soon as the view is in its slot, so a close
        // queued behind the build sees the view and can flush the storage.
        let installed: Box<dyn FnOnce(ViewFacts) + Send> = Box::new(move |facts| {
            install_meta(&host, bridge, open_meta(meta, facts));
        });
        view::build(app, request, installed)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "the mini app view could not be built");
                note_failure(Some(error));
                CommandError::from_code("webxdc_open_failed")
            })?;
        note_failure(None);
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
            // A lock never resumes a realtime session: clear any join intent and keep the
            // link hidden until a later intentional show.
            self.leave_realtime();
            let realtime = lock_host(&self.host)
                .meta
                .as_ref()
                .map(|meta| Arc::clone(&meta.realtime));
            if let Some(realtime) = realtime {
                realtime.pause();
            }
        }
        // Catch-up never holds the open/visibility gate: a lock or close must be able to hide
        // or tear down the native view while a backlog drains.
        drop(operation);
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
        self.close_locked(app).await
    }

    /// Ends the closed view's storage writer with its last map, keeps the updates its page sent
    /// last and saves its last-seen serial; true when the map could not be saved.
    async fn flush_storage(&self) -> bool {
        let flush = {
            let host = lock_host(&self.host);
            host.meta.as_ref().map(|meta| {
                (
                    bridge::StorageRow {
                        save: Arc::clone(&meta.save),
                        bridge: Arc::clone(&host.bridge),
                        state: Arc::clone(&meta.state),
                        key: Arc::clone(&meta.key),
                        account: meta.account,
                        instance: meta.instance.clone(),
                    },
                    meta.last_serial,
                )
            })
        };
        let Some((row, last_serial)) = flush else {
            return false;
        };
        if row
            .state
            .webxdc_mark_seen(row.account, &row.instance, last_serial)
            .is_err()
        {
            tracing::warn!("mini app last seen serial could not be saved");
        }
        tokio::task::spawn_blocking(move || {
            if row.state.yapp_store_accepted().is_err() {
                tracing::warn!("a closed Yapp's last updates wait in memory");
            }
            !row.close()
        })
        .await
        .unwrap_or(true)
    }

    async fn close_locked(&self, app: &AppHandle) -> WebxdcStatus {
        // A second close can arrive from a pane cleanup after the old slot
        // has been released. Never close its replacement's desktop view.
        if !self.is_open() {
            return self.status();
        }
        // Closing the pane leaves the realtime session first (note 33, S7).
        self.leave_realtime();
        #[cfg(mobile)]
        let closed = view::close(app, &self.host).await;
        #[cfg(desktop)]
        let closed = view::close(app).await;
        // Stop the view before the final row is written: no bridge message can
        // change the map after the native child is gone.
        let storage_error = self.flush_storage().await;
        // No view taken means this close removed nothing; saying the data is
        // gone would let the smoke pass without the action.
        let (took_view, removed) = close_outcome(closed);
        finish_close(&self.host, took_view);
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
        let catch_up = {
            let _operation = self.operation.lock().await;
            if !self.is_open() {
                return Err(CommandError::from_code("webxdc_not_open"));
            }
            let (visible, native) = self.apply_visibility(app, visible).await.map_err(|error| {
                tracing::warn!(%error, "the mini app view visibility could not be changed");
                CommandError::from_code("webxdc_not_open")
            })?;
            self.record_visibility(visible, native);
            // A hidden view (minimized to a bubble, covered by a layer or locked) pauses its
            // realtime channel; showing it again rejoins for the same intent. Lock and close
            // teardown call `leave_realtime` first, which clears that intent.
            let realtime = lock_host(&self.host)
                .meta
                .as_ref()
                .map(|meta| Arc::clone(&meta.realtime));
            if let Some(realtime) = realtime {
                if visible {
                    realtime.resume();
                } else {
                    realtime.pause();
                }
            }
            if visible {
                lock_host(&self.host)
                    .meta
                    .as_ref()
                    .map(|meta| Arc::clone(&meta.state))
            } else {
                None
            }
            // Drop the visibility operation gate before awaiting any catch-up evaluation so a
            // lock or hide never waits for a backlog drain.
        };
        if let Some(state) = catch_up
            && let Err(error) = self.deliver_all_pending(app, &state).await
        {
            tracing::warn!(%error, "mini app updates could not be caught up after show");
        }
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
        let bounds = Bounds {
            x,
            y,
            width,
            height,
        };
        #[cfg(mobile)]
        let result = view::set_bounds(app, &self.host, bounds).await;
        #[cfg(desktop)]
        let result = view::set_bounds(app, bounds).await;
        result.map_err(|error| {
            tracing::warn!(%error, "the mini app view bounds could not be changed");
            CommandError::from_code("webxdc_not_open")
        })?;
        Ok(self.status())
    }

    /// Keep the host status in step with the native view.
    fn record_visibility(&self, visible: bool, native: bool) {
        let mut host = lock_host(&self.host);
        if let Some(meta) = host.meta.as_mut() {
            if visible && !meta.visible {
                meta.shown_at = std::time::Instant::now();
            }
            meta.visible = visible;
            meta.native_visible = native;
        }
    }

    /// The view open for `instance`, an app room's, and the pin its page runs.
    pub(crate) fn open_pin(&self, instance: &str) -> Option<OpenPin> {
        let host = lock_host(&self.host);
        let meta = host
            .meta
            .as_ref()
            .filter(|meta| meta.instance == instance)?;
        Some(OpenPin {
            generation: meta.generation,
            pin_operation_id: meta.pin?,
        })
    }

    /// What the watchdog reads of the view open for `instance`, or `None` once another view or
    /// none is open.
    pub(crate) fn watch(&self, instance: &str) -> Option<WatchState> {
        let host = lock_host(&self.host);
        let meta = host
            .meta
            .as_ref()
            .filter(|meta| meta.instance == instance)?;
        let bridge = lock_bridge(&host.bridge);
        Some(WatchState {
            visible: meta.visible,
            shown_at: meta.shown_at,
            last_beat: bridge.last_heartbeat,
            renderer_gone: bridge.renderer_gone,
        })
    }

    /// A hung or crashed view: let go of everything its page was waiting on.
    pub(crate) fn abandon_pending(&self) {
        let host = lock_host(&self.host);
        lock_bridge(&host.bridge).abandon_pending();
    }

    pub(crate) fn video_session(&self, instance: &str, session: &str, attach: bool) -> bool {
        let host = lock_host(&self.host);
        let Some(meta) = host.meta.as_ref() else {
            return false;
        };
        if meta.instance != instance || meta.state.app_ui_locked() {
            return false;
        }
        let mut bridge = lock_bridge(&host.bridge);
        if !bridge.link_video {
            return false;
        }
        if attach {
            bridge.video_session = Some(session.to_owned());
        }
        bridge.video_session.as_deref() == Some(session)
    }

    /// Keep the phone picker reserved through decoding and delivery.
    pub(crate) fn import_delivery(&self, instance: &str, id: &str) -> Option<ImportDelivery> {
        let host = lock_host(&self.host);
        if host.meta.as_ref()?.instance != instance || !lock_bridge(&host.bridge).start_delivery(id)
        {
            return None;
        }
        Some(ImportDelivery {
            bridge: Arc::clone(&host.bridge),
            id: id.to_owned(),
        })
    }

    /// Set the native view's visibility and answer what took effect: the
    /// requested value and the engine's own answer.
    async fn apply_visibility(
        &self,
        app: &AppHandle,
        visible: bool,
    ) -> Result<(bool, bool), String> {
        #[cfg(mobile)]
        {
            view::set_visible(app, &self.host, visible).await
        }
        #[cfg(desktop)]
        {
            view::set_visible(app, visible).await
        }
    }

    /// Deliver every stored update after the view's last delivered serial for
    /// the instance a notice names. Notices for another account or instance are
    /// ignored, and a hidden view holds its delivery cursor so its updates catch
    /// up when shown again.
    pub(crate) async fn deliver_pending(
        &self,
        app: &AppHandle,
        state: &Arc<DesktopState>,
        notice: WebxdcUpdateNotice,
    ) -> Result<(), String> {
        let app = app.clone();
        let instance_hex = hub_app::webxdc::encode_instance_hex(&notice.instance);
        self.deliver_pending_with(state, notice, move |script| {
            let app = app.clone();
            let instance_hex = instance_hex.clone();
            async move { view::evaluate(&app, instance_hex, script).await }
        })
        .await
    }

    async fn deliver_pending_with<F, Fut>(
        &self,
        state: &Arc<DesktopState>,
        notice: WebxdcUpdateNotice,
        mut evaluate: F,
    ) -> Result<(), String>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = Result<(), String>>,
    {
        let instance = hub_app::webxdc::encode_instance_hex(&notice.instance);
        let _delivery = self.delivery.lock().await;
        let mut generation: Option<u64> = None;
        loop {
            let (scripts, last, asked) = {
                let host = lock_host(&self.host);
                let Some(meta) = host.meta.as_ref() else {
                    return Ok(());
                };
                if generation.is_some_and(|current| current != meta.generation)
                    || !delivery_ready(meta, notice.account, &instance)
                {
                    return Ok(());
                }
                generation = Some(meta.generation);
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
                let (listener, meta_asked) = (meta.listener, meta.asked);
                let scripts = delivered
                    .iter()
                    .map(|update| BridgeState::delivery_script(update, listener))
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
                (scripts, last, meta_asked)
            };
            // A batch of only malformed rows still advances past them.
            if last.is_none() {
                return Ok(());
            }
            let Some(current_generation) = generation else {
                return Ok(());
            };
            for script in scripts {
                if !self.delivery_allowed(notice.account, &instance, current_generation) {
                    return Ok(());
                }
                if self.replays_asked() != Some(asked) {
                    break;
                }
                evaluate(script).await?;
                if !self.delivery_allowed(notice.account, &instance, current_generation) {
                    return Ok(());
                }
            }
            if let Some(last) = last {
                let mut host = lock_host(&self.host);
                let Some(meta) = host.meta.as_mut() else {
                    return Ok(());
                };
                if meta.generation != current_generation
                    || !delivery_ready(meta, notice.account, &instance)
                {
                    return Ok(());
                }
                // A newer listener asked from a serial of its own: go on from there.
                if meta.asked != asked {
                    continue;
                }
                meta.last_serial = last;
                let account = meta.account;
                let instance = meta.instance.clone();
                lock_bridge(&host.bridge).delivered = last;
                drop(host);
                let _ = state.webxdc_mark_seen(account, &instance, last);
            }
        }
    }

    /// Whether the same live view may still receive stored updates right now.
    fn delivery_allowed(&self, account: AccountId, instance: &str, generation: u64) -> bool {
        let host = lock_host(&self.host);
        host.meta.as_ref().is_some_and(|meta| {
            meta.generation == generation && delivery_ready(meta, account, instance)
        })
    }

    /// How many times the open view's pages asked for a replay.
    fn replays_asked(&self) -> Option<u64> {
        lock_host(&self.host).meta.as_ref().map(|meta| meta.asked)
    }

    /// The page of the open view set the listener `listener` and asked for the updates after
    /// `after`: delivery goes on from there, for that listener alone. An ask for another view
    /// changes nothing. Returns whether a delivery pass should start; one that has not begun yet
    /// takes this ask too.
    pub(crate) fn start_replay(
        &self,
        account: AccountId,
        instance: &str,
        after: u64,
        listener: u64,
    ) -> bool {
        let mut host = lock_host(&self.host);
        match host.meta.as_mut() {
            Some(meta) if meta.account == account && meta.instance == instance => {
                meta.replaying = true;
                meta.last_serial = after;
                meta.listener = listener;
                meta.asked += 1;
                !self.replay_waits.swap(true, Ordering::SeqCst)
            }
            _ => false,
        }
    }

    /// Runs the delivery pass [`Self::start_replay`] asked for.
    pub(crate) async fn replay(
        &self,
        app: &AppHandle,
        state: &Arc<DesktopState>,
    ) -> Result<(), String> {
        self.replay_waits.store(false, Ordering::SeqCst);
        self.deliver_all_pending(app, state).await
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
        view::probe_snapshot(app).await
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
            match (meta.proxy_port, meta.proxy_connections.as_ref()) {
                (Some(port), Some(connections)) => (port, Arc::clone(connections)),
                _ => return Err("this platform's view has no proxy trap".to_owned()),
            }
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
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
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
            status.proxy_port = meta.proxy_port;
            status.proxy_connections = meta
                .proxy_connections
                .as_ref()
                .map_or(0, |connections| connections.load(Ordering::Relaxed));
            status.blocked_loads = meta.blocked_loads;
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

/// Whether the WebKit block-all rule list is still pending, installed or
/// failed; a platform without a rule list reports `None`.
fn content_rules_status(state: Option<&Arc<AtomicU8>>) -> Option<bool> {
    state.and_then(|state| match state.load(Ordering::Relaxed) {
        RULES_INSTALLED => Some(true),
        RULES_FAILED => Some(false),
        _ => None,
    })
}

/// The view's box in the main window's CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Everything a view build needs besides its own engine configuration.
/// The app view and the engine self-test build through the same request, so
/// the self-test proves the configuration every app gets.
struct ViewRequest {
    bounds: Bounds,
    /// The instance the view shows; empty for the engine self-test.
    instance: String,
    view_url: String,
    archive: Arc<XdcArchive>,
    host: Arc<Mutex<HostState>>,
    ipc: ViewIpc,
}

/// What the engine answered about a built view.
struct ViewFacts {
    native_visible: bool,
    in_private: Option<bool>,
    content_rules: Option<Arc<AtomicU8>>,
    /// The desktop engines' closed loopback proxy; the mobile views have none.
    proxy_port: Option<u16>,
    proxy_connections: Option<Arc<AtomicU64>>,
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
    realtime: Arc<RealtimeLink>,
    chat_lock: hub_store::ChatLockTarget,
    save: Arc<bridge::SaveSchedule>,
    pin: Option<hub_core::ids::RoomOperationId>,
}

/// The host metadata for one view, from the request and the engine's answers.
fn open_meta(meta: BuildMeta, facts: ViewFacts) -> OpenMeta {
    OpenMeta {
        account: meta.account,
        instance: meta.instance,
        peer: meta.peer,
        context: meta.context,
        can_write: meta.can_write,
        manifest_name: meta.manifest_name,
        key: meta.key,
        state: meta.state,
        proxy_port: facts.proxy_port,
        proxy_connections: facts.proxy_connections,
        blocked_loads: 0,
        visible: true,
        shown_at: std::time::Instant::now(),
        native_visible: facts.native_visible,
        data_dir_removed: None,
        in_private: facts.in_private,
        content_rules: facts.content_rules,
        view_url: meta.view_url,
        page_loads: Vec::new(),
        refused_navigations: Vec::new(),
        refused_new_windows: Vec::new(),
        refused_downloads: Vec::new(),
        last_serial: 0,
        replaying: false,
        listener: 0,
        asked: 0,
        save: meta.save,
        pin: meta.pin,
        realtime: meta.realtime,
        generation: NEXT_VIEW_GENERATION.fetch_add(1, Ordering::Relaxed),
        chat_lock: meta.chat_lock,
    }
}

/// Whether an update notice may be delivered to this view right now: same account and
/// instance, replay started, visible, and neither the app nor its chat locked.
fn delivery_ready(meta: &OpenMeta, account: AccountId, instance: &str) -> bool {
    meta.account == account
        && meta.instance == instance
        && meta.replaying
        && meta.visible
        && !meta.state.app_ui_locked()
        && !meta.state.chat_lock_blocks(meta.chat_lock)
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

/// One open view of an app room and the pin it was opened under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpenPin {
    generation: u64,
    pub(crate) pin_operation_id: hub_core::ids::RoomOperationId,
}

/// One claimed `importFiles` answer: the request stays reserved until this is dropped.
pub(crate) struct ImportDelivery {
    pub(crate) bridge: Arc<Mutex<BridgeState>>,
    id: String,
}

impl Drop for ImportDelivery {
    fn drop(&mut self) {
        lock_bridge(&self.bridge).take_import(&self.id);
    }
}

/// The watchdog's view of one open Yapp.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WatchState {
    pub(crate) visible: bool,
    pub(crate) shown_at: std::time::Instant,
    pub(crate) last_beat: Option<std::time::Instant>,
    pub(crate) renderer_gone: bool,
}

/// A page gets this long after it shows to send its first beat (a cold engine, a big bundle).
pub(crate) const FIRST_BEAT_WITHIN: std::time::Duration = std::time::Duration::from_secs(20);
/// A page that beat once and then stays silent this long while shown is stuck.
pub(crate) const HANG_AFTER: std::time::Duration = std::time::Duration::from_secs(6);

/// Whether the shown Yapp stopped responding: its renderer is gone, or its beats stopped. A hidden
/// view is never judged (its timers are throttled); its clock restarts when it shows again.
pub(crate) fn unresponsive(watch: &WatchState, now: std::time::Instant) -> bool {
    if watch.renderer_gone {
        return true;
    }
    if !watch.visible {
        return false;
    }
    let (since, limit) = match watch.last_beat {
        Some(beat) if beat >= watch.shown_at => (beat, HANG_AFTER),
        Some(_) => (watch.shown_at, HANG_AFTER),
        None => (watch.shown_at, FIRST_BEAT_WITHIN),
    };
    now.saturating_duration_since(since) > limit
}

/// What a close did: whether it took a view, and whether that view's private
/// data is gone. A close that took no view removed nothing.
fn close_outcome(closed: Option<bool>) -> (bool, bool) {
    (closed.is_some(), closed.unwrap_or(false))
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

/// The most bytes of one URL the host keeps: a Yapp chose it, and every status answer carries it.
const MAX_RECORDED_URL_BYTES: usize = 512;

fn push_unique(slot: &mut Vec<String>, mut url: String) {
    if url.len() > MAX_RECORDED_URL_BYTES {
        let mut end = MAX_RECORDED_URL_BYTES;
        while !url.is_char_boundary(end) {
            end -= 1;
        }
        url.truncate(end);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
            carry: false,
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

    pub(super) fn test_open_meta() -> (OpenMeta, tempfile::TempDir) {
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
                proxy_port: Some(9),
                proxy_connections: Some(Arc::new(AtomicU64::new(0))),
                blocked_loads: 0,
                visible: true,
                shown_at: std::time::Instant::now(),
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
                listener: 0,
                asked: 0,
                save: Arc::default(),
                pin: None,
                realtime: Arc::new(RealtimeLink::default()),
                generation: 1,
                chat_lock: hub_store::ChatLockTarget::dm(AccountId::from_bytes([8; 32])),
            },
            directory,
        )
    }

    /// Updates that arrive while the view is hidden wait in the store without advancing its
    /// delivery cursor or seen serial; showing it again catches up from the stored serial.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn updates_arriving_while_minimized_wait_and_catch_up_on_show() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        let account = AccountId::from_bytes([7; 32]);
        let peer = AccountId::from_bytes([8; 32]);
        let salt = [9_u8; 32];
        let instance = hub_core::webxdc::dm_instance_id(account, peer, &salt);
        let key = Arc::new(WebxdcStorageKey::for_device(
            &hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
        ));
        let store = state.store_for_test();
        store
            .webxdc_state()
            .insert_instance(
                &key,
                &hub_store::WebxdcInstance {
                    account,
                    instance,
                    created_by: account,
                    place: hub_store::WebxdcPlace::Dm {
                        peer,
                        message_delivery_id: hub_core::ids::DeliveryId::from_bytes([0x12; 16]),
                    },
                    salt,
                    manifest_name: "Test app".to_owned(),
                    icon_hash: None,
                    bundle_hash: [0x15; 32],
                    bundle: hub_store::WebxdcBundleRef {
                        content_id: hub_core::ids::ContentId::from_bytes([0x13; 32]),
                        ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes(
                            [0x14; 32],
                        ),
                        ciphertext_bytes: 2,
                        plaintext_bytes: 1,
                        file_name: "app.xdc".to_owned(),
                        media_type: "application/x-webxdc".to_owned(),
                    },
                    next_sequence: 1,
                    next_serial: 1,
                    dropped_updates: 0,
                    last_seen_serial: 0,
                    created_at_ms: 1,
                    mode: Default::default(),
                },
            )
            .unwrap();
        let author_device = hub_core::ids::DeviceId::from_bytes([0x21; 32]);
        store
            .webxdc_state()
            .append_update(
                &key,
                account,
                &instance,
                peer,
                author_device,
                1,
                br#"{"n":1}"#.to_vec(),
                String::new(),
                Vec::new(),
                1_000,
                Some(1_000),
            )
            .unwrap();
        let host = Arc::new(Mutex::new(HostState::default()));
        let bridge = Arc::new(Mutex::new(BridgeState::default()));
        let meta = OpenMeta {
            account,
            instance: hub_app::webxdc::encode_instance_hex(&instance),
            peer: Some(peer),
            context: WebxdcContext::Dm,
            can_write: true,
            manifest_name: None,
            key: Arc::clone(&key),
            state: Arc::clone(&state),
            proxy_port: None,
            proxy_connections: None,
            blocked_loads: 0,
            visible: false,
            shown_at: std::time::Instant::now(),
            native_visible: false,
            data_dir_removed: None,
            in_private: Some(true),
            content_rules: None,
            view_url: "xdc://localhost/index.html".to_owned(),
            page_loads: Vec::new(),
            refused_navigations: Vec::new(),
            refused_new_windows: Vec::new(),
            refused_downloads: Vec::new(),
            last_serial: 0,
            replaying: true,
            listener: 0,
            asked: 0,
            save: Arc::default(),
            pin: None,
            realtime: Arc::new(RealtimeLink::default()),
            generation: 2,
            chat_lock: hub_store::ChatLockTarget::dm(peer),
        };
        install_meta(&host, Arc::clone(&bridge), meta);
        let slot = RunnerSlot {
            host,
            ..Default::default()
        };
        let notice = WebxdcUpdateNotice { account, instance };
        let mut seen = Vec::new();
        slot.deliver_pending_with(&state, notice.clone(), |script| {
            seen.push(script);
            async { Ok::<(), String>(()) }
        })
        .await
        .unwrap();
        assert!(seen.is_empty(), "a hidden view receives no update");
        {
            let host = lock_host(&slot.host);
            let meta = host.meta.as_ref().unwrap();
            assert_eq!(meta.last_serial, 0, "the delivery cursor does not advance");
            assert_eq!(lock_bridge(&host.bridge).delivered, 0);
            assert_eq!(
                store
                    .webxdc_state()
                    .instance(account, &instance)
                    .unwrap()
                    .unwrap()
                    .last_seen_serial,
                0
            );
        }

        lock_host(&slot.host).meta.as_mut().unwrap().visible = true;
        slot.deliver_pending_with(&state, notice, |script| {
            seen.push(script);
            async { Ok::<(), String>(()) }
        })
        .await
        .unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].starts_with("window.__webxdcReceiveUpdate("));
        assert!(seen[0].contains("1"));
        {
            let host = lock_host(&slot.host);
            let meta = host.meta.as_ref().unwrap();
            assert_eq!(
                meta.last_serial, 1,
                "the caught-up update advances the cursor once"
            );
            assert_eq!(lock_bridge(&host.bridge).delivered, 1);
        }
    }

    /// A page that sets its listener again gets the stored updates after its own serial, in order
    /// and once, even while a pass for the listener before is under way; every delivery names the
    /// listener it is for, so the page drops what was on its way.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_later_listener_replays_from_its_own_serial() {
        let (mut meta, _directory) = test_open_meta();
        let state = Arc::clone(&meta.state);
        let (account, peer) = (meta.account, AccountId::from_bytes([8; 32]));
        let salt = [9_u8; 32];
        let instance = hub_core::webxdc::dm_instance_id(account, peer, &salt);
        meta.instance = hub_app::webxdc::encode_instance_hex(&instance);
        let record = hub_store::WebxdcInstance {
            account,
            instance,
            created_by: account,
            place: hub_store::WebxdcPlace::Dm {
                peer,
                message_delivery_id: hub_core::ids::DeliveryId::from_bytes([0x12; 16]),
            },
            salt,
            manifest_name: "Test app".to_owned(),
            icon_hash: None,
            bundle_hash: [0x15; 32],
            bundle: hub_store::WebxdcBundleRef {
                content_id: hub_core::ids::ContentId::from_bytes([0x13; 32]),
                ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([0x14; 32]),
                ciphertext_bytes: 2,
                plaintext_bytes: 1,
                file_name: "app.xdc".to_owned(),
                media_type: "application/x-webxdc".to_owned(),
            },
            next_sequence: 1,
            next_serial: 1,
            dropped_updates: 0,
            last_seen_serial: 0,
            created_at_ms: 1,
            mode: Default::default(),
        };
        let store = state.store_for_test();
        store
            .webxdc_state()
            .insert_instance(&meta.key, &record)
            .unwrap();
        for serial in 1..=3_u64 {
            store
                .webxdc_state()
                .append_update(
                    &meta.key,
                    account,
                    &instance,
                    peer,
                    hub_core::ids::DeviceId::from_bytes([0x21; 32]),
                    serial,
                    format!(r#"{{"n":{serial}}}"#).into_bytes(),
                    String::new(),
                    Vec::new(),
                    1_000 + serial,
                    Some(1_000 + serial),
                )
                .unwrap();
        }
        let hex = meta.instance.clone();
        let slot = RunnerSlot::default();
        install_meta(
            &slot.host,
            Arc::new(Mutex::new(BridgeState::default())),
            meta,
        );
        assert!(slot.start_replay(account, &hex, 0, 1));
        let scripts = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        slot.deliver_pending_with(&state, WebxdcUpdateNotice { account, instance }, |script| {
            let (body, listener) = script
                .trim_end_matches(");")
                .rsplit_once(", ")
                .expect("a delivery names its listener");
            let update: serde_json::Value =
                serde_json::from_str(body.split_once('(').unwrap().1).unwrap();
            let serial = update["serial"].as_u64().unwrap();
            let mut scripts = scripts.lock().unwrap();
            scripts.push((listener.parse().unwrap(), serial));
            // The page sets a second listener after the first update reached it.
            if scripts.len() == 1 {
                assert!(
                    !slot.start_replay(account, &hex, 1, 2),
                    "the pass asked for before has not begun and takes this ask"
                );
            }
            async { Ok::<(), String>(()) }
        })
        .await
        .unwrap();
        assert_eq!(*scripts.lock().unwrap(), vec![(1, 1), (2, 2), (2, 3)]);
        assert_eq!(slot.status().last_serial, 3);
    }

    /// A blocked native evaluation must not keep delivering once the view is hidden or its
    /// chat locks; the cursor stays put so the next show catches up.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delivery_stops_when_hidden_or_locked_mid_backlog() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        state.create_account().await.unwrap();
        let account = state.event_account_id().unwrap();
        let peer = AccountId::from_bytes([8; 32]);
        let salt = [9_u8; 32];
        let instance = hub_core::webxdc::dm_instance_id(account, peer, &salt);
        let key = Arc::new(WebxdcStorageKey::for_device(
            &hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
        ));
        let store = state.store_for_test();
        store
            .webxdc_state()
            .insert_instance(
                &key,
                &hub_store::WebxdcInstance {
                    account,
                    instance,
                    created_by: account,
                    place: hub_store::WebxdcPlace::Dm {
                        peer,
                        message_delivery_id: hub_core::ids::DeliveryId::from_bytes([0x12; 16]),
                    },
                    salt,
                    manifest_name: "Test app".to_owned(),
                    icon_hash: None,
                    bundle_hash: [0x15; 32],
                    bundle: hub_store::WebxdcBundleRef {
                        content_id: hub_core::ids::ContentId::from_bytes([0x13; 32]),
                        ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes(
                            [0x14; 32],
                        ),
                        ciphertext_bytes: 2,
                        plaintext_bytes: 1,
                        file_name: "app.xdc".to_owned(),
                        media_type: "application/x-webxdc".to_owned(),
                    },
                    next_sequence: 1,
                    next_serial: 1,
                    dropped_updates: 0,
                    last_seen_serial: 0,
                    created_at_ms: 1,
                    mode: Default::default(),
                },
            )
            .unwrap();
        let author_device = hub_core::ids::DeviceId::from_bytes([0x21; 32]);
        for serial in 1..=2_u64 {
            store
                .webxdc_state()
                .append_update(
                    &key,
                    account,
                    &instance,
                    peer,
                    author_device,
                    serial,
                    format!(r#"{{"n":{serial}}}"#).into_bytes(),
                    String::new(),
                    Vec::new(),
                    1_000 + serial,
                    Some(1_000 + serial),
                )
                .unwrap();
        }
        let host = Arc::new(Mutex::new(HostState::default()));
        let bridge = Arc::new(Mutex::new(BridgeState::default()));
        install_meta(
            &host,
            Arc::clone(&bridge),
            OpenMeta {
                account,
                instance: hub_app::webxdc::encode_instance_hex(&instance),
                peer: Some(peer),
                context: WebxdcContext::Dm,
                can_write: true,
                manifest_name: None,
                key: Arc::clone(&key),
                state: Arc::clone(&state),
                proxy_port: None,
                proxy_connections: None,
                blocked_loads: 0,
                visible: true,
                shown_at: std::time::Instant::now(),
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
                replaying: true,
                listener: 0,
                asked: 0,
                save: Arc::default(),
                pin: None,
                realtime: Arc::new(RealtimeLink::default()),
                generation: 3,
                chat_lock: hub_store::ChatLockTarget::dm(peer),
            },
        );
        let slot = RunnerSlot {
            host,
            ..Default::default()
        };
        let notice = WebxdcUpdateNotice { account, instance };

        // Hide while the first evaluated script is blocked.
        let scripts = Arc::new(Mutex::new(Vec::<String>::new()));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let evaluate = {
            let recorded = Arc::clone(&scripts);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            move |script: String| {
                let first = {
                    let mut list = recorded
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    list.push(script);
                    list.len() == 1
                };
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                async move {
                    if first {
                        entered.notify_one();
                        release.notified().await;
                    }
                    Ok::<(), String>(())
                }
            }
        };
        let delivery = slot.deliver_pending_with(&state, notice.clone(), evaluate);
        let hide = async {
            entered.notified().await;
            lock_host(&slot.host).meta.as_mut().unwrap().visible = false;
            release.notify_one();
        };
        let (result, ()) = tokio::join!(delivery, hide);
        result.unwrap();
        assert_eq!(scripts.lock().unwrap().len(), 1, "no script ran after hide");
        {
            let host = lock_host(&slot.host);
            let meta = host.meta.as_ref().unwrap();
            assert_eq!(meta.last_serial, 0);
            assert_eq!(lock_bridge(&host.bridge).delivered, 0);
        }

        // Show again, then lock its chat while the first script is blocked.
        lock_host(&slot.host).meta.as_mut().unwrap().visible = true;
        let scripts = Arc::new(Mutex::new(Vec::<String>::new()));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let evaluate = {
            let recorded = Arc::clone(&scripts);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            move |script: String| {
                let first = {
                    let mut list = recorded
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    list.push(script);
                    list.len() == 1
                };
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                async move {
                    if first {
                        entered.notify_one();
                        release.notified().await;
                    }
                    Ok::<(), String>(())
                }
            }
        };
        let delivery = slot.deliver_pending_with(&state, notice, evaluate);
        let lock = async {
            entered.notified().await;
            state.chat_lock_set_session_for_test(true);
            state
                .chat_lock_set(
                    &format!("dm:{}", crate::state::encode_id(peer.as_bytes())),
                    true,
                    crate::state::ChatLockGate {
                        password: None,
                        use_password: true,
                        reason: String::new(),
                    },
                )
                .await
                .unwrap();
            state.chat_lock_set_session_for_test(false);
            release.notify_one();
        };
        let (result, ()) = tokio::join!(delivery, lock);
        result.unwrap();
        assert_eq!(
            scripts.lock().unwrap().len(),
            1,
            "no script ran after the lock"
        );
        {
            let host = lock_host(&slot.host);
            let meta = host.meta.as_ref().unwrap();
            assert_eq!(meta.last_serial, 0);
            assert_eq!(lock_bridge(&host.bridge).delivered, 0);
        }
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
        assert_eq!(close_outcome(None), (false, false));
        assert_eq!(close_outcome(Some(true)), (true, true));
        assert_eq!(close_outcome(Some(false)), (true, false));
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
    fn an_outdated_webview_answers_its_own_error_and_anything_else_the_general_one() {
        let outdated = Availability {
            available: false,
            reason: Some("old"),
            code: Some(WEBVIEW_OUTDATED),
        };
        assert_eq!(outdated.open_error().code(), "webxdc_webview_outdated");
        assert_eq!(
            Availability::no("no").open_error().code(),
            "webxdc_unavailable"
        );
    }

    /// Owner bug 2026-12-04: a failed engine check names itself, never "not
    /// available on this platform", and the pane can show what the engine said.
    #[test]
    fn a_failed_engine_check_answers_its_own_error_and_its_detail() {
        let failed = Availability {
            available: false,
            reason: Some(self_test::FAILED_REASON),
            code: Some(ENGINE_CHECK_FAILED),
        };
        assert_eq!(failed.open_error().code(), "webxdc_engine_check_failed");
        note_failure(Some("the self-test page did not report in time".to_owned()));
        if !self_test::failed() {
            assert_eq!(
                failure_detail().as_deref(),
                Some("the self-test page did not report in time")
            );
        }
        note_failure(None);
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
            deployer_name: String::new(),
            is_host: false,
            deployer_is_bot: false,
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
                    bundle_hash: [0x5b; 32],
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
                    mode: Default::default(),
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

    #[test]
    fn a_shown_yapp_that_stops_beating_or_loses_its_renderer_is_unresponsive() {
        let start = std::time::Instant::now();
        let at = |seconds: u64| start + std::time::Duration::from_secs(seconds);
        let mut watch = WatchState {
            visible: true,
            shown_at: start,
            last_beat: None,
            renderer_gone: false,
        };
        // No first beat yet: a cold page has its grace.
        assert!(!unresponsive(&watch, at(10)));
        assert!(unresponsive(&watch, at(21)));
        // Beating: fine until the beats stop for longer than the hang bound (an infinite loop).
        watch.last_beat = Some(at(30));
        assert!(!unresponsive(&watch, at(35)));
        assert!(unresponsive(&watch, at(37)));
        // Hidden, a throttled page is never judged; shown again, its clock restarts.
        watch.visible = false;
        assert!(!unresponsive(&watch, at(100)));
        watch.visible = true;
        watch.shown_at = at(100);
        assert!(!unresponsive(&watch, at(105)));
        assert!(unresponsive(&watch, at(107)));
        // A renderer that is gone is reported at once, shown or not.
        watch.visible = false;
        watch.renderer_gone = true;
        assert!(unresponsive(&watch, at(100)));
    }

    /// YA-13: what a Yapp makes the host record is bounded in bytes, not only in count.
    #[test]
    fn recorded_urls_are_bounded_in_bytes() {
        let mut slot = Vec::new();
        for index in 0..MAX_RECORDED_URLS {
            push_unique(
                &mut slot,
                format!("http://a/{index}/{}", "x".repeat(2 * 1024 * 1024)),
            );
        }
        let held: usize = slot.iter().map(String::len).sum();
        assert!(
            held <= 64 * 1024,
            "the host keeps {held} bytes of URLs a Yapp chose"
        );
    }
}
