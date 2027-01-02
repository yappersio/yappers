//! Mini apps on every host (note 33, S2/S3). The view is a native web view
//! Tauri never builds (a raw `wry::WebView` child on desktop, a native view
//! through the mobile host on Android and iOS); this module owns its commands,
//! the platform gate and the status the host chrome reads. The scheme handler,
//! bridge and runner live in the sibling modules; each runner view module owns
//! only its engine configuration.

mod js;

mod archive;
mod bridge;
pub(crate) mod bridge_durability;
mod hints;
mod realtime;
pub(crate) mod reminders;
mod runner;
pub(crate) mod setup;
pub(crate) mod theme;
mod video;

/// Android's mini app view host (`WebxdcRunnerPlugin.kt`).
#[cfg(target_os = "android")]
pub(crate) use runner::init as android_runner_plugin;

use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::AppHandle;

use crate::account_host::Active;
use crate::command_error::CommandError;

/// The largest compressed Yapp archive the host accepts.
pub(crate) const MAX_BUNDLE_BYTES: usize = archive::MAX_ARCHIVE_BYTES;

/// The navigation allowlist: only the app's own origin and the blank document
/// the engine may start with.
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
    #[allow(dead_code, reason = "S4 reads the stored context")]
    fn parse(value: &str) -> Option<Self> {
        match value {
            "dm" => Some(Self::Dm),
            "group" => Some(Self::Group),
            "room" => Some(Self::Room),
            _ => None,
        }
    }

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
    /// A stable code for a reason the user can fix (`webview_outdated`).
    pub(crate) reason_code: Option<&'static str>,
    /// Why the last open could not start the view (the self-test's reason, or
    /// the engine's error), shown under the pane's error; `None` once one opens.
    pub(crate) failure_detail: Option<String>,
    /// The engine-level block this platform installs, in one line.
    pub(crate) network_block: &'static str,
    pub(crate) open: bool,
    pub(crate) visible: bool,
    pub(crate) native_visible: bool,
    pub(crate) instance: Option<String>,
    pub(crate) account: Option<String>,
    pub(crate) peer_account: Option<String>,
    pub(crate) context: Option<String>,
    pub(crate) can_write: bool,
    pub(crate) manifest_name: Option<String>,
    pub(crate) view_url: Option<String>,
    pub(crate) bridge_messages: u64,
    pub(crate) dropped: u64,
    pub(crate) last_dropped: String,
    pub(crate) rate_limited: u64,
    pub(crate) updates: u64,
    pub(crate) last_serial: u64,
    pub(crate) last_seen_serial: u64,
    /// Note 33, S7: the open view joined its realtime channel.
    pub(crate) realtime: bool,
    pub(crate) heartbeats: u64,
    pub(crate) storage_bytes: usize,
    pub(crate) storage_error: bool,
    pub(crate) proxy_port: Option<u16>,
    pub(crate) proxy_connections: u64,
    /// Mobile: the loads the view's request filter refused.
    pub(crate) blocked_loads: u64,
    pub(crate) data_dir_removed: Option<bool>,
    pub(crate) in_private: Option<bool>,
    /// macOS and iOS: whether the block-all content rule list is installed;
    /// `None` while it compiles and on every other platform.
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
    /// The status before the platform gate and any view are read.
    fn closed() -> Self {
        Self {
            available: false,
            platform: platform_name(),
            reason: None,
            reason_code: None,
            failure_detail: None,
            network_block: "none",
            open: false,
            visible: false,
            native_visible: false,
            instance: None,
            account: None,
            peer_account: None,
            context: None,
            can_write: false,
            manifest_name: None,
            view_url: None,
            bridge_messages: 0,
            dropped: 0,
            last_dropped: String::new(),
            rate_limited: 0,
            updates: 0,
            last_serial: 0,
            last_seen_serial: 0,
            realtime: false,
            heartbeats: 0,
            storage_bytes: 0,
            storage_error: false,
            proxy_port: None,
            proxy_connections: 0,
            blocked_loads: 0,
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

/// The status with no view open: whether this platform can run mini apps, the
/// ship-rule reason when it cannot, and the one-line network block.
pub(crate) fn base_status() -> WebxdcStatus {
    let mut status = WebxdcStatus::closed();
    let availability = runner::availability();
    status.available = availability.available;
    status.reason = availability.reason;
    status.reason_code = availability.code;
    status.failure_detail = runner::failure_detail();
    status.self_test = runner::self_test_passed();
    status.network_block = if availability.available {
        runner::network_block()
    } else {
        "none"
    };
    status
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

/// Each phone session owns a native view and an independent bridge. Desktop
/// still has one slot. Never hold the registry lock across a native call.
#[derive(Default)]
struct StatusSlot {
    runner: runner::RunnerSlot,
}

static SLOTS: Mutex<Vec<(String, Arc<StatusSlot>)>> = Mutex::new(Vec::new());

fn slots() -> std::sync::MutexGuard<'static, Vec<(String, Arc<StatusSlot>)>> {
    SLOTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn reserve_slot(instance: &str) -> Result<Arc<StatusSlot>, CommandError> {
    let mut live = slots();
    // Android has four isolated service processes. Never evict a running app.
    let full = if cfg!(target_os = "android") {
        live.len() >= 4
    } else {
        cfg!(desktop) && !live.is_empty()
    };
    if full && cfg!(target_os = "android") {
        return Err(CommandError::from_code("webxdc_session_limit"));
    }
    if full || live.iter().any(|(id, _)| id == instance) {
        return Err(CommandError::from_code("webxdc_busy"));
    }
    let slot = Arc::new(StatusSlot::default());
    live.push((instance.to_owned(), slot.clone()));
    Ok(slot)
}

fn slot_for(instance: Option<&str>) -> Result<Arc<StatusSlot>, CommandError> {
    slots()
        .iter()
        .rev()
        .find(|(id, _)| instance.is_none_or(|wanted| wanted == id))
        .map(|(_, slot)| slot.clone())
        .ok_or_else(|| CommandError::from_code("webxdc_not_open"))
}

fn status_slot() -> Arc<StatusSlot> {
    slot_for(None).unwrap_or_default()
}

fn release_slot(slot: &Arc<StatusSlot>) {
    slots().retain(|(_, live)| !Arc::ptr_eq(live, slot));
}

async fn close_slot(app: &AppHandle, slot: &Arc<StatusSlot>) -> WebxdcStatus {
    let status = slot.runner.close(app).await;
    release_slot(slot);
    status
}

/// What the main window shows of itself: whether it is visible, and whether it is minimized.
/// `None` when it cannot be read.
pub(crate) type MainWindowState = Option<(bool, bool)>;

/// The main window's state now, read from the window itself.
///
/// Desktop only: on mobile the OS window is the whole app and tao cannot report it (Android's
/// `is_visible` is always false, iOS's `is_minimized` too), so a phone answers "shown" and
/// relies on the runner's own per-view visibility (`set_visible`, driven by the page and the app
/// lifecycle) in [`view_visible`]. Reading the window there would refuse every mobile Yapp.
#[cfg(desktop)]
pub(crate) fn main_window_state(app: Option<&AppHandle>) -> MainWindowState {
    use tauri::Manager;
    let window = app?.get_webview_window("main")?;
    Some((window.is_visible().ok()?, window.is_minimized().ok()?))
}

/// See the desktop version: a phone's window is always the shown app.
#[cfg(mobile)]
pub(crate) fn main_window_state(app: Option<&AppHandle>) -> MainWindowState {
    app.map(|_| (true, false))
}

/// Whether the main window is shown and not minimized; an unreadable state is not.
pub(crate) const fn window_shown(window: MainWindowState) -> bool {
    matches!(window, Some((true, false)))
}

/// Whether the open view shows `instance`, is visible, and sits in a main window that is shown
/// and not minimized; false for anything else, and for a window state that cannot be read (fail
/// closed): a Yapp's host calls run only while the person can see it.
pub(crate) fn view_visible(instance: &str, window: MainWindowState) -> bool {
    window_shown(window)
        && slot_for(Some(instance))
            .ok()
            .and_then(|slot| slot.runner.watch(instance))
            .is_some_and(|watch| watch.visible)
}

/// The open view's page set its listener `listener` and asked for the updates after `after`:
/// deliver that tail, in pages, on the account's runtime. An ask from a view no longer open does
/// nothing.
pub(crate) fn replay_open_view(
    app: &AppHandle,
    state: &std::sync::Arc<crate::state::DesktopState>,
    account: hub_core::ids::AccountId,
    instance: &str,
    after: u64,
    listener: u64,
) {
    let Ok(slot) = slot_for(Some(instance)) else {
        return;
    };
    let Some(runtime) = crate::account_host::current_runtime(app) else {
        return;
    };
    if !slot.runner.start_replay(account, instance, after, listener) {
        return;
    }
    let app = app.clone();
    let state = std::sync::Arc::clone(state);
    runtime.spawn("webxdc-replay", async move {
        if let Err(error) = slot.runner.replay(&app, &state).await {
            tracing::warn!(%error, "the mini app tail could not be delivered");
        }
    });
}

/// Only the host pane can attach a session or return a typed playback observation.
#[tauri::command]
pub(crate) async fn webxdc_video_event(
    app: AppHandle,
    instance: String,
    session: String,
    event: video::Event,
) -> Result<(), CommandError> {
    let attach = matches!(event, video::Event::Ready {});
    if session.len() != 32
        || !session.bytes().all(|b| b.is_ascii_hexdigit())
        || !slot_for(Some(&instance))?
            .runner
            .video_session(&instance, &session, attach)
    {
        return Err(CommandError::from_code("webxdc_not_open"));
    }
    runner::evaluate_in_view(&app, instance, event.script())
        .await
        .map_err(|_| CommandError::from_code("webxdc_not_open"))
}

#[tauri::command]
pub(crate) fn webxdc_platform_status() -> WebxdcStatus {
    platform_status()
}

fn platform_status() -> WebxdcStatus {
    status_slot().runner.status()
}

#[tauri::command]
pub(crate) fn webxdc_status() -> WebxdcStatus {
    platform_status()
}

/// One open request from the host chrome. The instance is the opaque handle of
/// note 33's instance record; its bundle, salt and update snapshot come from
/// the store, never from the page or the caller.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcOpenRequest {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) instance: String,
    pub(crate) self_name: String,
    /// The display name of the person (or bot) who sent this Yapp, as the chat shows it: the
    /// `webxdc.yappers.deployerName` a hosted Yapp names when its host is away (ADR 0069).
    #[serde(default)]
    pub(crate) deployer_name: String,
    /// The plaintext app hash the UI trusted before this open. Another row hash is refused.
    pub(crate) expected_bundle_hash: String,
}

/// One app the host chrome lists or shows.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcInstanceDto {
    pub(crate) instance: String,
    pub(crate) peer_account_id: String,
    pub(crate) created_by: String,
    pub(crate) context: String,
    pub(crate) manifest_name: String,
    pub(crate) icon_hash: Option<String>,
    /// BLAKE3 of the plaintext `.xdc` bytes: the same hash an app room pin names,
    /// and what the UI's trust gate keys an app by across chats.
    pub(crate) bundle_hash: String,
    pub(crate) delivery_id: String,
    pub(crate) bundle_content_id: String,
    pub(crate) bundle_file_name: String,
    pub(crate) bundle_bytes: u64,
    pub(crate) last_serial: u64,
    pub(crate) last_seen_serial: u64,
    /// The newest update's summary line, shown as plain text on the card;
    /// `None` when that update set none or no update exists.
    pub(crate) summary: Option<String>,
    /// Forward behaviour: a newer Yappers wrote this Yapp (a mode, field or update this build
    /// does not run); the card shows "needs a newer version" with Update and never opens it.
    pub(crate) needs_newer: bool,
}

impl WebxdcInstanceDto {
    /// `None` for a channel instance: this DTO names a DM's peer and delivery.
    fn of(record: &hub_store::WebxdcInstance, summary: Option<String>) -> Option<Self> {
        let (peer, delivery) = (record.dm_peer()?, record.dm_delivery()?);
        Some(Self {
            instance: record.instance_hex(),
            peer_account_id: crate::state::encode_id(peer.as_bytes()),
            created_by: crate::state::encode_id(record.created_by.as_bytes()),
            context: record.context().as_str().to_owned(),
            manifest_name: plain_manifest_name(&record.manifest_name),
            icon_hash: record
                .icon_hash
                .map(|hash| data_encoding::HEXLOWER.encode(&hash)),
            bundle_hash: data_encoding::HEXLOWER.encode(&record.bundle_hash),
            delivery_id: crate::state::encode_id(delivery.as_bytes()),
            bundle_content_id: crate::state::encode_id(record.bundle.content_id.as_bytes()),
            bundle_file_name: record.bundle.file_name.clone(),
            bundle_bytes: record.bundle.plaintext_bytes,
            last_serial: record.next_serial.saturating_sub(1),
            last_seen_serial: record.last_seen_serial,
            summary,
            needs_newer: !record.runs_in_this_build(),
        })
    }
}

/// The summary of the instance's newest update: one row read, so the card
/// line costs the same whatever the instance's history. Without the device's
/// key (the device would not unlock) the card shows no summary, and none comes
/// from a blocked author (a block raises no notice from a Yapp).
fn latest_summary(
    state: &Active,
    key: Option<&hub_crypto::WebxdcStorageKey>,
    record: &hub_store::WebxdcInstance,
) -> Option<String> {
    card_summary(&state.webxdc_latest_summary(key?, record)?)
}

/// The card shows the summary as one clipped plain-text line: control and
/// bidirectional formatting characters become spaces, so app text can neither
/// break the card's line nor reorder the host's text around it.
fn card_summary(summary: &str) -> Option<String> {
    const CARD_SUMMARY_CHARS: usize = 160;
    let line: String = summary
        .chars()
        .map(|character| {
            if !shown_in_a_name(character) {
                ' '
            } else {
                character
            }
        })
        .take(CARD_SUMMARY_CHARS)
        .collect();
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// A peer-chosen manifest name as the host shows it (review M4): control and
/// bidirectional formatting characters are removed, so the name can neither
/// break a line nor reorder the host text around it ("Remove <name>?").
pub(super) fn plain_manifest_name(name: &str) -> String {
    name.chars()
        .filter(|character| shown_in_a_name(*character))
        .collect::<String>()
        .trim()
        .to_owned()
}

use crate::yapp_notify::shown_in_a_name;

/// Every mini app instance of the current account, optionally one
/// conversation's.
#[tauri::command]
pub(crate) async fn webxdc_instances(
    state: Active,
    peer_account_id: Option<String>,
) -> Result<Vec<WebxdcInstanceDto>, CommandError> {
    let peer = peer_account_id
        .as_deref()
        .map(crate::state::parse_account_id)
        .transpose()
        .map_err(|_| CommandError::from_code("webxdc_invalid_request"))?;
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("webxdc_unavailable"))?;
    let mut instances = state
        .webxdc_instances(account)
        .map_err(|_| CommandError::from_code("webxdc_unavailable"))?;
    // A channel's apps are listed with their channel's messages, not here.
    instances.retain(|record| record.dm_peer().is_some());
    if let Some(peer) = peer {
        instances.retain(|record| record.dm_peer() == Some(peer));
    }
    // A locked chat is hidden from the list as the conversation itself is.
    instances.retain(|record| {
        record
            .dm_peer()
            .is_some_and(|peer| !state.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer)))
    });
    instances.sort_by(|left, right| {
        left.created_at_ms
            .cmp(&right.created_at_ms)
            .then_with(|| left.instance.cmp(&right.instance))
    });
    let key = state.webxdc_device_key().await.ok();
    Ok(instances
        .iter()
        .filter_map(|record| {
            WebxdcInstanceDto::of(record, latest_summary(&state, key.as_ref(), record))
        })
        .collect())
}

/// The event a Yapp update tells the window with: "My Yapps" may have changed (the window
/// debounces it and reads again only while the list shows).
pub(crate) const MY_YAPPS_CHANGED_EVENT: &str = "my-yapps-changed";

/// Where a "My Yapps" session lives (`MyYappPlaceDto`).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub(crate) enum MyYappPlaceDto {
    #[serde(rename_all = "camelCase")]
    Dm { peer_account_id: String },
    #[serde(rename_all = "camelCase")]
    Channel {
        room_id: String,
        channel_id: String,
        space_name: String,
        channel_name: Option<String>,
        app_room: bool,
    },
}

/// One session of the "My Yapps" list.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyYappSessionDto {
    pub(crate) instance: String,
    pub(crate) manifest_name: String,
    pub(crate) icon_hash: Option<String>,
    pub(crate) created_by: String,
    pub(crate) place: MyYappPlaceDto,
    /// The message that carries the Yapp, to scroll its chat to: a DM's delivery id or a
    /// channel's create operation; none for an app room (the room is the Yapp).
    pub(crate) message_id: Option<String>,
    pub(crate) last_activity_ms: u64,
    pub(crate) is_host: bool,
    pub(crate) has_unseen: bool,
    pub(crate) needs_newer: bool,
}

/// One page of the "My Yapps" list.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyYappsPageDto {
    pub(crate) sessions: Vec<MyYappSessionDto>,
    pub(crate) next: Option<String>,
}

/// The cursor text: `<last activity ms>:<instance hex>`.
fn encode_my_yapps_cursor(cursor: &hub_store::WebxdcActivityCursor) -> String {
    format!(
        "{}:{}",
        cursor.at_ms,
        hub_app::webxdc::encode_instance_hex(&cursor.instance)
    )
}

fn parse_my_yapps_cursor(text: &str) -> Option<hub_store::WebxdcActivityCursor> {
    let (at_ms, instance) = text.split_once(':')?;
    Some(hub_store::WebxdcActivityCursor {
        at_ms: at_ms.parse().ok()?,
        instance: hub_app::webxdc::decode_instance_hex(instance)?,
    })
}

fn my_yapp_session_dto(session: hub_app::MyYappSession) -> MyYappSessionDto {
    let record = &session.record;
    MyYappSessionDto {
        instance: record.instance_hex(),
        manifest_name: plain_manifest_name(&record.manifest_name),
        icon_hash: record
            .icon_hash
            .map(|hash| data_encoding::HEXLOWER.encode(&hash)),
        created_by: crate::state::encode_id(record.created_by.as_bytes()),
        place: match &session.place {
            hub_app::MyYappPlace::Dm { peer } => MyYappPlaceDto::Dm {
                peer_account_id: crate::state::encode_id(peer.as_bytes()),
            },
            hub_app::MyYappPlace::Channel {
                room_id,
                channel_id,
                space_name,
                channel_name,
                app_room,
            } => MyYappPlaceDto::Channel {
                room_id: crate::state::encode_id(room_id.as_bytes()),
                channel_id: crate::state::encode_id(channel_id.as_bytes()),
                space_name: space_name.clone(),
                channel_name: channel_name.clone(),
                app_room: *app_room,
            },
        },
        message_id: match record.place {
            hub_store::WebxdcPlace::Dm {
                message_delivery_id,
                ..
            } => Some(crate::state::encode_id(message_delivery_id.as_bytes())),
            hub_store::WebxdcPlace::Channel {
                create_operation_id,
                ..
            } => Some(crate::state::encode_id(create_operation_id.as_bytes())),
            hub_store::WebxdcPlace::AppRoom { .. } => None,
        },
        last_activity_ms: session.last_activity_ms,
        is_host: session.is_host,
        has_unseen: session.has_unseen,
        needs_newer: !record.runs_in_this_build(),
    }
}

/// "My Yapps": the Yapp sessions this account is part of in its DMs, groups and Space channels,
/// most recently active first, one page at a time (`cursor` is the last page's `next`).
#[tauri::command]
pub(crate) async fn my_yapp_sessions(
    state: Active,
    cursor: Option<String>,
) -> Result<MyYappsPageDto, CommandError> {
    let after = match cursor.as_deref() {
        None => None,
        Some(text) => Some(
            parse_my_yapps_cursor(text)
                .ok_or_else(|| CommandError::from_code("webxdc_invalid_request"))?,
        ),
    };
    let page = state
        .webxdc_my_sessions(after.as_ref(), hub_app::MY_YAPPS_PAGE)
        .map_err(|_| CommandError::from_code("webxdc_unavailable"))?;
    Ok(MyYappsPageDto {
        sessions: page.sessions.into_iter().map(my_yapp_session_dto).collect(),
        next: page.next.as_ref().map(encode_my_yapps_cursor),
    })
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WebxdcManifestRequest {
    pub(crate) instance: String,
    pub(crate) expected_bundle_hash: String,
}

/// The self-description inside a Yapp's manifest, for the trust card. The
/// bundle is read from this device and hash-checked as an open checks it, so the
/// card describes the bytes this device would actually run. Nothing is written:
/// the Yapp's state and storage are an open's to touch.
#[tauri::command]
pub(crate) async fn webxdc_manifest(
    state: Active,
    request: WebxdcManifestRequest,
) -> Result<archive::ManifestMetadata, CommandError> {
    let expected = parse_bundle_hash(&request.expected_bundle_hash)?;
    // The trust card of a locked chat's Yapp is the chat's content: the same refusal as an open.
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("webxdc_unavailable"))?;
    let record = state
        .webxdc_instance(account, &request.instance)
        .map_err(|_| CommandError::from_code("webxdc_unavailable"))?
        .ok_or_else(|| CommandError::from_code("webxdc_instance_missing"))?;
    if state.chat_lock_blocks(crate::state::webxdc::webxdc_lock_target(&record)) {
        return Err(CommandError::from_code("chat_locked"));
    }
    if !record.runs_in_this_build() {
        return Err(CommandError::from_code("webxdc_needs_newer_app"));
    }
    let bundle = Box::pin(state.webxdc_instance_bundle(&request.instance))
        .await
        .map_err(|error| match error {
            crate::state::webxdc::WebxdcHostError::BundleUnavailable => {
                CommandError::from_code("webxdc_bundle_missing")
            }
            crate::state::webxdc::WebxdcHostError::BundleMismatch => {
                CommandError::from_code("webxdc_bundle_mismatch")
            }
            crate::state::webxdc::WebxdcHostError::InstanceUnavailable => {
                CommandError::from_code("webxdc_instance_missing")
            }
            _ => CommandError::from_code("webxdc_storage_unavailable"),
        })?;
    if hub_core::webxdc::app_bundle_hash(&bundle) != expected {
        return Err(CommandError::from_code("webxdc_bundle_changed"));
    }
    archive::XdcArchive::summary(&bundle)
        .map(|summary| summary.metadata)
        .map_err(|_| CommandError::from_code("webxdc_invalid_bundle"))
}

/// Which Yapp's icon a list row, card or chip asks for.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum WebxdcIconRequest {
    /// An official Yapp or one in My Yapps, by bundle hash.
    Held { id: String },
    /// A Yapp message's instance.
    Instance { instance: String },
}

/// A Yapp's icon picture, for an `<img>` data URL.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcIconDto {
    mime: &'static str,
    base64: String,
}

impl WebxdcIconDto {
    fn of(icon: archive::YappIcon) -> Self {
        Self {
            mime: icon.mime,
            base64: data_encoding::BASE64.encode(&icon.bytes),
        }
    }
}

/// The icon picture of a Yapp's bundle for the lists, cards and chips that show it, or `None`
/// when the bundle has no usable icon (the UI keeps its generic mark). An instance's icon is read
/// from the bundle this device would run and must be the one the instance message claimed. A
/// locked chat's Yapp is the chat's content: refused as an open is.
#[tauri::command]
pub(crate) async fn webxdc_icon(
    state: Active,
    request: WebxdcIconRequest,
) -> Result<Option<WebxdcIconDto>, CommandError> {
    let (bundle, claimed) = match request {
        WebxdcIconRequest::Held { id } => {
            parse_bundle_hash(&id)?;
            let Some(bundle) = crate::my_yapps::held_bundle(&state, &id) else {
                return Ok(None);
            };
            (bundle, None)
        }
        WebxdcIconRequest::Instance { instance } => {
            let account = state
                .event_account_id()
                .ok_or_else(|| CommandError::from_code("webxdc_unavailable"))?;
            let record = state
                .webxdc_instance(account, &instance)
                .map_err(|_| CommandError::from_code("webxdc_unavailable"))?
                .ok_or_else(|| CommandError::from_code("webxdc_instance_missing"))?;
            if state.chat_lock_blocks(crate::state::webxdc::webxdc_lock_target(&record)) {
                return Err(CommandError::from_code("chat_locked"));
            }
            let Some(claimed) = record.icon_hash else {
                return Ok(None);
            };
            let bundle =
                Box::pin(instance_icon_bundle(&state, &instance, &record.bundle_hash)).await?;
            (bundle, Some(claimed))
        }
    };
    let icon = archive::XdcArchive::icon(&bundle)
        .map_err(|_| CommandError::from_code("webxdc_invalid_bundle"))?;
    Ok(icon
        .filter(|icon| claimed.is_none_or(|claimed| claimed == icon.hash))
        .map(WebxdcIconDto::of))
}

/// An installed Yapp has its own local bundle even when the chat's attachment is absent.
/// Select it by the exact bundle hash, never the display name. Chat-only apps use their
/// local attachment. Neither source opens the app or downloads anything.
async fn instance_icon_bundle(
    state: &crate::state::DesktopState,
    instance: &str,
    bundle_hash: &[u8; 32],
) -> Result<Vec<u8>, CommandError> {
    let id = data_encoding::HEXLOWER.encode(bundle_hash);
    match crate::my_yapps::held_bundle(state, &id) {
        Some(bundle) => Ok(bundle),
        None => state
            .webxdc_instance_bundle(instance)
            .await
            .map_err(|_| CommandError::from_code("webxdc_bundle_missing")),
    }
}

/// Webxdc S5: one group or Space text channel message's mini app, as its card shows it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcChannelInstanceDto {
    pub(crate) instance: String,
    pub(crate) room_id: String,
    pub(crate) channel_id: String,
    /// The create of the message that carries the app.
    pub(crate) operation_id: String,
    pub(crate) created_by: String,
    pub(crate) context: String,
    pub(crate) manifest_name: String,
    pub(crate) icon_hash: Option<String>,
    /// BLAKE3 of the plaintext `.xdc` bytes: the same hash an app room pin names,
    /// and what the UI's trust gate keys an app by across chats.
    pub(crate) bundle_hash: String,
    /// The bundle file's attachment origin, what a download of it names.
    pub(crate) bundle_origin_id: String,
    pub(crate) bundle_file_name: String,
    pub(crate) bundle_bytes: u64,
    pub(crate) last_serial: u64,
    pub(crate) last_seen_serial: u64,
    pub(crate) summary: Option<String>,
    /// Forward behaviour: a newer Yappers wrote this Yapp (a mode, field or update this build
    /// does not run); the card shows "needs a newer version" with Update and never opens it.
    pub(crate) needs_newer: bool,
}

impl WebxdcChannelInstanceDto {
    /// `None` for a DM instance.
    fn of(record: &hub_store::WebxdcInstance, summary: Option<String>) -> Option<Self> {
        let hub_store::WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id,
            bundle_origin,
        } = record.place
        else {
            return None;
        };
        Some(Self {
            instance: record.instance_hex(),
            room_id: crate::state::encode_id(room_id.as_bytes()),
            channel_id: crate::state::encode_id(channel_id.as_bytes()),
            operation_id: crate::state::encode_id(create_operation_id.as_bytes()),
            created_by: crate::state::encode_id(record.created_by.as_bytes()),
            context: WebxdcContext::Group.as_str().to_owned(),
            manifest_name: plain_manifest_name(&record.manifest_name),
            icon_hash: record
                .icon_hash
                .map(|hash| data_encoding::HEXLOWER.encode(&hash)),
            bundle_hash: data_encoding::HEXLOWER.encode(&record.bundle_hash),
            bundle_origin_id: crate::state::encode_id(bundle_origin.as_bytes()),
            bundle_file_name: record.bundle.file_name.clone(),
            bundle_bytes: record.bundle.plaintext_bytes,
            last_serial: record.next_serial.saturating_sub(1),
            last_seen_serial: record.last_seen_serial,
            summary,
            needs_newer: !record.runs_in_this_build(),
        })
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcChannelInstanceRequest {
    pub(crate) room_id: String,
    pub(crate) channel_id: String,
    pub(crate) operation_id: String,
}

/// Webxdc S5: the mini app a group or Space text channel message starts, written on this
/// device the first time a card asks; `None` when the message starts no app (its `.xdc`
/// shows as a plain file). The chat lock guard refuses a locked Space before this runs.
#[tauri::command]
pub(crate) async fn webxdc_channel_instance(
    state: Active,
    request: WebxdcChannelInstanceRequest,
) -> Result<Option<WebxdcChannelInstanceDto>, CommandError> {
    let Some(record) = state
        .webxdc_channel_instance(&request.room_id, &request.channel_id, &request.operation_id)
        .await
        .map_err(CommandError::from)?
    else {
        return Ok(None);
    };
    let key = state.webxdc_device_key().await.ok();
    let summary = latest_summary(&state, key.as_ref(), &record);
    Ok(WebxdcChannelInstanceDto::of(&record, summary))
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcSendChannelInstanceRequest {
    pub(crate) room_id: String,
    pub(crate) channel_id: String,
    pub(crate) file_name: String,
    /// The sender's setup values (ADR 0069), for a Yapp that declares setup fields.
    #[serde(default)]
    pub(crate) setup: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Webxdc S5: send one `.xdc` into a group or Space text channel as a mini app message.
/// The bundle is verified by the runner's reader before it is staged, as in a DM. A Yapp with
/// setup fields has its values checked first and sent as the sender's first update.
#[tauri::command]
pub(crate) async fn webxdc_send_channel_instance(
    request: tauri::ipc::Request<'_>,
    state: Active,
) -> Result<crate::state::ScopedSendAttachmentsResponse, CommandError> {
    let (request, bundle) = crate::ipc_binary::parse_binary_request::<
        WebxdcSendChannelInstanceRequest,
    >(&request, MAX_BUNDLE_BYTES)
    .ok_or_else(|| CommandError::from_code("webxdc_invalid_bundle"))?;
    let summary = archive::XdcArchive::summary(&bundle)
        .map_err(|_| CommandError::from_code("webxdc_invalid_bundle"))?;
    let setup = checked_setup(&summary, request.setup.as_ref())?;
    let manifest_name = clip_manifest_name(summary.manifest_name.unwrap_or_default());
    let (room_id, channel_id) = setup_channel(&request.room_id, &request.channel_id)?;
    let owed = state
        .webxdc_owe_setup(
            hub_store::WebxdcSetupPlace::Channel {
                room_id,
                channel_id,
            },
            summary.bundle_hash,
            setup,
        )
        .await
        .map_err(CommandError::from)?;
    let sent = state
        .scoped_send_app(
            &request.room_id,
            &request.channel_id,
            request.file_name,
            bundle,
            Some((manifest_name, summary.icon_hash, summary.bundle_hash)),
        )
        .await
        .map_err(|error| unpublished(&state, &owed, error))?;
    let instance = state
        .webxdc_channel_instance(&request.room_id, &request.channel_id, &sent.operation_id)
        .await;
    published(&state, &owed, instance).await;
    Ok(sent)
}

/// The setup fields of a picked bundle (ADR 0069), for the picker's form. A declaration this
/// host cannot read whole answers `webxdc_needs_newer_app`.
#[tauri::command]
pub(crate) fn webxdc_bundle_setup(
    request: tauri::ipc::Request<'_>,
) -> Result<Vec<setup::SetupField>, CommandError> {
    let (_, bundle) = crate::ipc_binary::binary_payload(&request, MAX_BUNDLE_BYTES)
        .ok_or_else(|| CommandError::from_code("webxdc_invalid_bundle"))?;
    archive::XdcArchive::summary(&bundle)
        .map_err(|_| CommandError::from_code("webxdc_invalid_bundle"))?
        .setup
        .map_err(|_| CommandError::from_code("webxdc_needs_newer_app"))
}

/// The setup update's payload, or `None` for a Yapp without setup fields. Checked before
/// anything is sent, so a refused value sends nothing.
fn checked_setup(
    summary: &archive::XdcSummary,
    values: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Result<Option<String>, CommandError> {
    let fields = summary
        .setup
        .as_ref()
        .map_err(|_| CommandError::from_code("webxdc_needs_newer_app"))?;
    if fields.is_empty() {
        return if values.is_some_and(|values| !values.is_empty()) {
            Err(CommandError::from_code("webxdc_setup_invalid"))
        } else {
            Ok(None)
        };
    }
    let empty = serde_json::Map::new();
    setup::setup_payload(fields, values.unwrap_or(&empty))
        .map(Some)
        .map_err(|error| CommandError::from_code(error.code()))
}

/// The Space and channel a setup is kept for, as the UI names them.
fn setup_channel(
    room_id: &str,
    channel_id: &str,
) -> Result<(hub_core::ids::RoomId, hub_core::ids::RoomChannelId), CommandError> {
    crate::state::webxdc::parse_setup_channel(room_id, channel_id).map_err(CommandError::from)
}

/// A publication failed before it committed: nothing is owed for it, and the command fails.
fn unpublished(
    state: &Active,
    owed: &hub_store::WebxdcOwedSetup,
    error: crate::state::DesktopStateError,
) -> CommandError {
    state.webxdc_forget_setup(owed);
    CommandError::from(error)
}

/// The Yapp is published, so the command succeeds whatever follows: this device's hosting mark
/// (ADR 0069) and the setup values, the sender's first signed update, are settled now when
/// `instance` is here, else by the account's worker, also after a restart.
async fn published(
    state: &Active,
    owed: &hub_store::WebxdcOwedSetup,
    instance: Result<Option<hub_store::WebxdcInstance>, crate::state::DesktopStateError>,
) {
    let record = instance.unwrap_or_else(|error| {
        tracing::warn!(?error, "a published Yapp's instance could not be read yet");
        None
    });
    state
        .webxdc_setup_published(owed, record.as_ref().map(|record| &record.instance))
        .await;
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcAppRoomRequest {
    pub(crate) room_id: String,
    pub(crate) channel_id: String,
}

/// Webxdc S6: what an app room shows: whether the reader may set its app, and
/// its current pin, if any.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcAppRoomDto {
    pub(crate) can_install: bool,
    pub(crate) pin: Option<WebxdcAppRoomPinDto>,
}

/// Webxdc S6: an app room's current pin: the app, its version (the bundle
/// hash), who pinned it when, and -- once the pinned bundle's message is on
/// this device -- the instance the runner opens and the bundle file to fetch.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcAppRoomPinDto {
    pub(crate) name: String,
    pub(crate) bundle_hash: String,
    pub(crate) bundle_bytes: u64,
    pub(crate) state_epoch: u32,
    /// Forward behaviour: the pin names a mode this build does not run, or its instance
    /// needs a newer Yappers.
    pub(crate) needs_newer: bool,
    pub(crate) pinned_by: String,
    pub(crate) pinned_at_ms: u64,
    pub(crate) instance: Option<String>,
    /// The create of the message carrying the bundle, and its attachment origin.
    pub(crate) bundle_operation_id: Option<String>,
    pub(crate) bundle_origin_id: Option<String>,
    /// The bundle file as its message names it, what a download checks.
    pub(crate) bundle_file_name: Option<String>,
    pub(crate) bundle_media_type: Option<String>,
    pub(crate) bundle_ciphertext_bytes: Option<u64>,
}

impl WebxdcAppRoomPinDto {
    fn of(pin: &hub_app::ChannelAppPin, record: Option<&hub_store::WebxdcInstance>) -> Self {
        let bundle = record.and_then(|record| match record.place {
            hub_store::WebxdcPlace::AppRoom {
                bundle_create,
                bundle_origin,
                ..
            } => Some((record.instance_hex(), bundle_create, bundle_origin)),
            _ => None,
        });
        Self {
            name: plain_manifest_name(&pin.name),
            bundle_hash: data_encoding::HEXLOWER.encode(&pin.bundle_hash),
            bundle_bytes: pin.size,
            state_epoch: pin.state_epoch,
            needs_newer: !pin.mode.is_supported()
                || record.is_some_and(|record| !record.runs_in_this_build()),
            pinned_by: crate::state::encode_id(pin.pinned_by.as_bytes()),
            pinned_at_ms: pin.pinned_at_ms,
            instance: bundle.as_ref().map(|(instance, _, _)| instance.clone()),
            bundle_operation_id: bundle
                .as_ref()
                .map(|(_, create, _)| crate::state::encode_id(create.as_bytes())),
            bundle_origin_id: bundle
                .as_ref()
                .map(|(_, _, origin)| crate::state::encode_id(origin.as_bytes())),
            bundle_file_name: bundle
                .as_ref()
                .and(record)
                .map(|record| record.bundle.file_name.clone()),
            bundle_media_type: bundle
                .as_ref()
                .and(record)
                .map(|record| record.bundle.media_type.clone()),
            bundle_ciphertext_bytes: bundle
                .as_ref()
                .and(record)
                .map(|record| record.bundle.ciphertext_bytes),
        }
    }
}

/// Webxdc S6: an app room's pin and instance, as the channel view opens it. The
/// instance row is written (or upgraded within its state epoch) here, the first time
/// this device sees the pin with its bundle's message. The chat lock guard refuses a
/// locked Space before this runs.
#[tauri::command]
pub(crate) async fn webxdc_app_room(
    state: Active,
    request: WebxdcAppRoomRequest,
) -> Result<WebxdcAppRoomDto, CommandError> {
    let room = state
        .webxdc_app_room(&request.room_id, &request.channel_id)
        .await
        .map_err(CommandError::from)?;
    Ok(WebxdcAppRoomDto {
        can_install: room.can_install,
        pin: room
            .pin
            .as_ref()
            .map(|pin| WebxdcAppRoomPinDto::of(pin, room.instance.as_ref())),
    })
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcSetChannelAppRequest {
    pub(crate) room_id: String,
    pub(crate) channel_id: String,
    pub(crate) file_name: String,
    /// Start empty state (a new epoch) instead of keeping the room's.
    pub(crate) reset_state: bool,
    /// The sender's setup values (ADR 0069), for a Yapp that declares setup fields.
    #[serde(default)]
    pub(crate) setup: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Webxdc S6: set or change an app room's app: the bundle, verified by the runner's
/// reader, is published as a file in the room, then pinned by its hash. Needs
/// `install_app`; refused for a pin of the current epoch in a mode this build does not run.
#[tauri::command]
pub(crate) async fn webxdc_set_channel_app(
    request: tauri::ipc::Request<'_>,
    state: Active,
) -> Result<String, CommandError> {
    let (request, bundle) = crate::ipc_binary::parse_binary_request::<WebxdcSetChannelAppRequest>(
        &request,
        MAX_BUNDLE_BYTES,
    )
    .ok_or_else(|| CommandError::from_code("webxdc_invalid_bundle"))?;
    let summary = archive::XdcArchive::summary(&bundle)
        .map_err(|_| CommandError::from_code("webxdc_invalid_bundle"))?;
    let setup = checked_setup(&summary, request.setup.as_ref())?;
    let name = clip_manifest_name(summary.manifest_name.unwrap_or_default());
    let name = if name.trim().is_empty() {
        request.file_name.trim_end_matches(".xdc").to_owned()
    } else {
        name
    };
    let (room_id, channel_id) = setup_channel(&request.room_id, &request.channel_id)?;
    let owed = state
        .webxdc_owe_setup(
            hub_store::WebxdcSetupPlace::AppRoom {
                room_id,
                channel_id,
                previous_pin: state
                    .webxdc_pin_operation(room_id, channel_id)
                    .map_err(CommandError::from)?,
            },
            summary.bundle_hash,
            setup,
        )
        .await
        .map_err(CommandError::from)?;
    let pin = state
        .webxdc_set_channel_app(crate::state::webxdc::ChannelAppChange {
            room_id: &request.room_id,
            channel_id: &request.channel_id,
            file_name: request.file_name.clone(),
            bundle,
            name,
            icon_hash: summary.icon_hash,
            reset_state: request.reset_state,
        })
        .await
        .map_err(|error| unpublished(&state, &owed, error))?;
    let instance = state
        .webxdc_app_room(&request.room_id, &request.channel_id)
        .await
        .map(|room| room.instance);
    published(&state, &owed, instance).await;
    Ok(pin)
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcSendInstanceRequest {
    pub(crate) peer_account_id: String,
    pub(crate) file_name: String,
    /// The sender's setup values (ADR 0069), for a Yapp that declares setup fields.
    #[serde(default)]
    pub(crate) setup: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcSendInstanceResponse {
    pub(crate) instance: String,
    pub(crate) delivery_id: String,
    pub(crate) packet_id: String,
}

/// Send one `.xdc` as a mini app instance in a DM (note 33, S3). The bundle is
/// verified by the same reader the runner uses before any file is staged.
#[tauri::command]
pub(crate) async fn webxdc_send_instance(
    request: tauri::ipc::Request<'_>,
    state: Active,
) -> Result<WebxdcSendInstanceResponse, CommandError> {
    let (request, bundle) = crate::ipc_binary::parse_binary_request::<WebxdcSendInstanceRequest>(
        &request,
        MAX_BUNDLE_BYTES,
    )
    .ok_or_else(|| CommandError::from_code("webxdc_invalid_bundle"))?;
    let summary = archive::XdcArchive::summary(&bundle)
        .map_err(|_| CommandError::from_code("webxdc_invalid_bundle"))?;
    let setup = checked_setup(&summary, request.setup.as_ref())?;
    let manifest_name = clip_manifest_name(summary.manifest_name.unwrap_or_default());
    let owed = state
        .webxdc_owe_setup(
            hub_store::WebxdcSetupPlace::Dm {
                peer: crate::state::parse_account_id(&request.peer_account_id)
                    .map_err(CommandError::from)?,
            },
            summary.bundle_hash,
            setup,
        )
        .await
        .map_err(CommandError::from)?;
    let (instance, delivery) = state
        .dm_send_app(
            request.peer_account_id,
            request.file_name,
            bundle,
            manifest_name,
            summary.icon_hash,
            summary.bundle_hash,
        )
        .await
        .map_err(|error| unpublished(&state, &owed, error))?;
    state
        .webxdc_setup_published(
            &owed,
            hub_app::webxdc::decode_instance_hex(&instance).as_ref(),
        )
        .await;
    Ok(WebxdcSendInstanceResponse {
        instance,
        delivery_id: delivery.delivery_id().to_owned(),
        packet_id: delivery.packet_id().to_owned(),
    })
}

/// The instance message carries at most 80 bytes of manifest name.
fn clip_manifest_name(name: String) -> String {
    let mut clipped = String::with_capacity(hub_core::webxdc::WEBXDC_MAX_MANIFEST_NAME_BYTES);
    for character in name.chars() {
        if clipped.len() + character.len_utf8() > hub_core::webxdc::WEBXDC_MAX_MANIFEST_NAME_BYTES {
            break;
        }
        if shown_in_a_name(character) {
            clipped.push(character);
        }
    }
    clipped
}

/// Open one `.xdc` in the native view. The bundle is read from the instance's
/// DM, verified completely before the view exists; the account and instance are
/// captured for its life.
#[tauri::command]
pub(crate) async fn webxdc_open(
    app: AppHandle,
    state: Active,
    request: WebxdcOpenRequest,
) -> Result<WebxdcStatus, CommandError> {
    validate_rect(request.x, request.y, request.width, request.height)?;
    validate_self_name(&request.self_name)?;
    validate_self_name(&request.deployer_name)?;
    let expected_bundle_hash = parse_bundle_hash(&request.expected_bundle_hash)?;
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("webxdc_unavailable"))?;
    if let Some(record) = state
        .webxdc_instance(account, &request.instance)
        .map_err(|_| CommandError::from_code("webxdc_unavailable"))?
        && state.chat_lock_blocks(crate::state::webxdc::webxdc_lock_target(&record))
    {
        return Err(CommandError::from_code("chat_locked"));
    }
    let input = Box::pin(open_input(&state, request, expected_bundle_hash)).await?;
    Box::pin(open_impl(&app, input)).await
}

/// Load the instance, its bundle and its update snapshot from the store.
async fn open_input(
    state: &crate::state::DesktopState,
    request: WebxdcOpenRequest,
    expected_bundle_hash: [u8; 32],
) -> Result<OpenInput, CommandError> {
    let prepared =
        Box::pin(state.webxdc_storage_open(&request.instance, Some(expected_bundle_hash)))
            .await
            .map_err(|error| {
                tracing::warn!(%error, "mini app instance could not be opened");
                match error {
                    crate::state::webxdc::WebxdcHostError::BundleUnavailable => {
                        CommandError::from_code("webxdc_bundle_missing")
                    }
                    crate::state::webxdc::WebxdcHostError::BundleMismatch => {
                        CommandError::from_code("webxdc_bundle_mismatch")
                    }
                    crate::state::webxdc::WebxdcHostError::BundleChanged => {
                        CommandError::from_code("webxdc_bundle_changed")
                    }
                    crate::state::webxdc::WebxdcHostError::BundleTooLarge => {
                        CommandError::from_code("webxdc_bundle_too_large")
                    }
                    crate::state::webxdc::WebxdcHostError::InstanceUnavailable => {
                        CommandError::from_code("webxdc_instance_missing")
                    }
                    crate::state::webxdc::WebxdcHostError::WaitingForState => {
                        CommandError::from_code("webxdc_waiting_for_state")
                    }
                    crate::state::webxdc::WebxdcHostError::NeedsNewerApp => {
                        CommandError::from_code("webxdc_needs_newer_app")
                    }
                    _ => CommandError::from_code("webxdc_storage_unavailable"),
                }
            })?;
    state.webxdc_mark_opened(&prepared.record);
    // A text channel's app runs as a group's (`webxdc.yappers.context`), an app room's as a room's.
    let context = match prepared.record.context() {
        hub_store::WebxdcContext::Dm => WebxdcContext::Dm,
        hub_store::WebxdcContext::Channel => WebxdcContext::Group,
        hub_store::WebxdcContext::AppRoom => WebxdcContext::Room,
    };
    Ok(OpenInput {
        x: request.x,
        y: request.y,
        width: request.width,
        height: request.height,
        instance: prepared.record.instance_hex(),
        self_name: request.self_name,
        deployer_name: request.deployer_name,
        is_host: state.webxdc_is_host(&prepared.record),
        deployer_is_bot: state.webxdc_deployer_is_bot(&prepared.record),
        context,
        can_write: prepared.can_write,
        batch: prepared,
        probe: None,
    })
}

#[tauri::command]
pub(crate) async fn webxdc_close(app: AppHandle, instance: Option<String>) -> WebxdcStatus {
    match slot_for(instance.as_deref()) {
        Ok(slot) => close_slot(&app, &slot).await,
        Err(_) => platform_status(),
    }
}

/// Show or hide the native view. The host calls this whenever a modal, menu or
/// lock screen covers the app area, because DOM cannot draw over a native
/// child. Showing while the app is locked is forced off.
#[tauri::command]
pub(crate) async fn webxdc_set_visible(
    app: AppHandle,
    instance: Option<String>,
    visible: bool,
) -> Result<WebxdcStatus, CommandError> {
    if !runner::availability().available {
        return Err(CommandError::from_code("webxdc_unavailable"));
    }
    let visible =
        visible && !crate::account_host::current(&app).is_some_and(|state| state.app_ui_locked());
    slot_for(instance.as_deref())?
        .runner
        .set_visible(&app, visible)
        .await
}

/// Where the pane's content box is now, in the main window's CSS pixels.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcBoundsRequest {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// Move the native view to the pane's content box. The host chrome calls
/// this whenever the box moves or resizes, so the view never covers it.
#[tauri::command]
pub(crate) async fn webxdc_set_bounds(
    app: AppHandle,
    instance: Option<String>,
    request: WebxdcBoundsRequest,
) -> Result<WebxdcStatus, CommandError> {
    validate_rect(request.x, request.y, request.width, request.height)?;
    if !runner::availability().available {
        return Err(CommandError::from_code("webxdc_unavailable"));
    }
    slot_for(instance.as_deref())?
        .runner
        .set_bounds(&app, request.x, request.y, request.width, request.height)
        .await
}

/// Remove one instance from this device: close its view when it is the one
/// running, then delete the instance, its updates and its storage. The
/// conversation's other devices and the peer keep theirs.
#[tauri::command]
pub(crate) async fn webxdc_remove_instance(
    app: AppHandle,
    state: Active,
    instance: String,
) -> Result<(), CommandError> {
    validate_instance(&instance)?;
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("webxdc_unavailable"))?;
    let record = state
        .webxdc_instance(account, &instance)
        .map_err(|_| CommandError::from_code("webxdc_unavailable"))?
        .ok_or_else(|| CommandError::from_code("webxdc_instance_missing"))?;
    if state.chat_lock_blocks(crate::state::webxdc::webxdc_lock_target(&record)) {
        return Err(CommandError::from_code("chat_locked"));
    }
    // Review 5.8: an app room's Yapp follows its pin and is never removed from one device.
    if matches!(record.place, hub_store::WebxdcPlace::AppRoom { .. }) {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    }
    if let Ok(slot) = slot_for(Some(&instance)) {
        close_slot(&app, &slot).await;
    }
    state
        .webxdc_remove_instance(account, &record.instance)
        .map_err(|error| {
            tracing::warn!(?error, "mini app instance could not be removed");
            CommandError::from_code("webxdc_storage_unavailable")
        })?;
    // Its reminders go with it (`notify.rs`).
    state.yapp_notify().change(|document| {
        let removed = document.forget_instance(&instance);
        ((), removed > 0)
    });
    Ok(())
}

/// Settings > Storage "Delete data": clears the local data of the listed Yapps (or, with `all`,
/// of every Yapp of an unlocked chat) on this device. A Yapp whose view is open is closed first,
/// so the view never writes back what was cleared. The messages stay; reopening starts from the
/// shared state again.
#[tauri::command]
pub(crate) async fn storage_yapp_delete(
    app: AppHandle,
    state: Active,
    input: crate::state::StorageYappDeleteInput,
) -> Result<crate::state::StorageYappDeleteResponse, CommandError> {
    if input.all != input.instances.is_empty() || input.instances.len() > 1_000 {
        return Err(CommandError::from_code("storage_invalid_selection"));
    }
    let instances = if input.all {
        state.storage_yapp_all().map_err(CommandError::from_code)?
    } else {
        let mut ids = Vec::with_capacity(input.instances.len());
        for instance in &input.instances {
            validate_instance(instance)?;
            ids.push(
                hub_app::webxdc::decode_instance_hex(instance)
                    .ok_or_else(|| CommandError::from_code("storage_invalid_selection"))?,
            );
        }
        ids
    };
    for id in &instances {
        if let Ok(slot) = slot_for(Some(&hub_app::webxdc::encode_instance_hex(id))) {
            close_slot(&app, &slot).await;
        }
    }
    let result = state.storage_yapp_delete(&instances);
    crate::commands::emit_revision(&app, &state, state.revision());
    result.map_err(CommandError::from_code)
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

fn validate_self_name(name: &str) -> Result<(), CommandError> {
    if name.len() <= 128 && !name.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(CommandError::from_code("webxdc_invalid_request"))
    }
}

/// A checked Yapp's manifest name, icon hash and bundle hash.
pub(crate) type CheckedYapp = (String, Option<[u8; 32]>, [u8; 32]);

/// A Yapp checked as the app checks one it imports and one it opens (the archive, its
/// manifest, its sizes, and the host version it asks for): its manifest name, icon hash and
/// bundle hash. A bot's AI agent's `create_yapp` and `send_yapp` go through this.
pub(crate) fn checked_yapp(file_name: &str, bundle: &[u8]) -> Result<CheckedYapp, CommandError> {
    let summary = yapp_summary(file_name, bundle)?;
    let initial = js::InitialData::new(
        String::new(),
        String::new(),
        "dm".to_owned(),
        false,
        Default::default(),
    );
    match archive::XdcArchive::load(bundle, initial) {
        Ok(_) => {}
        Err(archive::XdcError::NeedsNewerApp) => {
            return Err(CommandError::from_code("webxdc_needs_newer_app"));
        }
        Err(_) => return Err(CommandError::from_code("webxdc_invalid_bundle")),
    }
    let full = archive::XdcArchive::summary(bundle)
        .map_err(|_| CommandError::from_code("webxdc_invalid_bundle"))?;
    Ok((
        clip_manifest_name(summary.name),
        full.icon_hash,
        full.bundle_hash,
    ))
}

/// Harness only: the manifest name, icon hash and plaintext hash a probe's
/// send carries, from the same reader.
#[cfg(feature = "swarm-hooks")]
pub(crate) type ProbeBundleSummary = (String, Option<[u8; 32]>, [u8; 32]);

#[cfg(feature = "swarm-hooks")]
pub(crate) fn probe_summary(bundle: &[u8]) -> Result<ProbeBundleSummary, String> {
    let summary =
        archive::XdcArchive::summary(bundle).map_err(|_| "webxdc_invalid_bundle".to_owned())?;
    Ok((
        clip_manifest_name(summary.manifest_name.unwrap_or_default()),
        summary.icon_hash,
        summary.bundle_hash,
    ))
}

/// Harness only: run the bundle reader every open runs, so a probe sees the
/// same `webxdc_needs_newer_app` refusal without a webview.
#[cfg(feature = "swarm-hooks")]
pub(crate) fn probe_verify_bundle(bundle: &[u8]) -> Result<(), &'static str> {
    let initial = js::InitialData::new(
        String::new(),
        String::new(),
        "dm".to_owned(),
        false,
        Default::default(),
    );
    match archive::XdcArchive::load(bundle, initial) {
        Ok(_) => Ok(()),
        Err(archive::XdcError::NeedsNewerApp) => Err("webxdc_needs_newer_app"),
        Err(_) => Err("webxdc_invalid_bundle"),
    }
}

/// The plaintext app hash the gate trusted, as 64 lowercase hex characters.
fn parse_bundle_hash(value: &str) -> Result<[u8; 32], CommandError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| CommandError::from_code("webxdc_invalid_request"))?;
    bytes
        .try_into()
        .map_err(|_| CommandError::from_code("webxdc_invalid_request"))
}

pub(crate) struct OpenInput {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) instance: String,
    pub(crate) self_name: String,
    pub(crate) deployer_name: String,
    /// ADR 0069: this device sent the instance and hosts it.
    pub(crate) is_host: bool,
    /// ADR 0069: the deployer's signed profile, as this device holds it, marks a bot account.
    pub(crate) deployer_is_bot: bool,
    pub(crate) context: WebxdcContext,
    pub(crate) can_write: bool,
    pub(crate) batch: crate::state::webxdc::WebxdcPreparedStorage,
    pub(crate) probe: Option<String>,
}

async fn open_impl(app: &AppHandle, mut input: OpenInput) -> Result<WebxdcStatus, CommandError> {
    let availability = runner::availability();
    if !availability.available {
        return Err(availability.open_error());
    }
    let slot = reserve_slot(&input.instance)?;
    let account = input.batch.account;
    // Read with the slot taken: the view before wrote its last map, and a delete from here on
    // closes this view first.
    let local = crate::account_host::current(app)
        .ok_or_else(|| CommandError::from_code("webxdc_open_failed"))
        .and_then(|state| {
            hub_app::run_store_work(|| {
                state.webxdc_storage_load(account, &input.instance, &input.batch.key)
            })
            .map_err(|_| CommandError::from_code("webxdc_storage_unavailable"))
        });
    let result = match local {
        Ok(local) => {
            input.batch.local = local;
            Box::pin(slot.runner.open(app, input)).await
        }
        Err(error) => Err(error),
    };
    if result.is_ok()
        && crate::account_host::current(app).and_then(|state| state.event_account_id())
            != Some(account)
    {
        // The account changed while the view was building; never leave its
        // native child over the next account's page.
        close_slot(app, &slot).await;
        return Err(CommandError::from_code("account_switching"));
    }
    match &result {
        Ok(status) => {
            if let Some(instance) = status.instance.clone() {
                watch_open_view(app, instance, slot.clone());
            }
        }
        Err(error) => {
            release_slot(&slot);
            tracing::warn!(?error, "mini app view could not be opened");
        }
    }
    result
}

/// What My Yapps keeps of a bundle: its identity (BLAKE3, lowercase hex), its name (the
/// manifest's, else the file name) and what it says about itself.
pub(crate) struct YappSummary {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) author: Option<String>,
}

/// Check `bytes` as a Yapp bundle (the archive and manifest rules every open applies) and
/// summarise it.
pub(crate) fn yapp_summary(file_name: &str, bytes: &[u8]) -> Result<YappSummary, CommandError> {
    let summary = archive::XdcArchive::summary(bytes)
        .map_err(|_| CommandError::from_code("webxdc_invalid_bundle"))?;
    let stem = file_name.strip_suffix(".xdc").unwrap_or(file_name);
    Ok(YappSummary {
        id: data_encoding::HEXLOWER.encode(&summary.bundle_hash),
        name: summary
            .manifest_name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| stem.to_owned()),
        description: summary.metadata.description,
        author: summary.metadata.author,
    })
}

/// The main window event when the open Yapp stopped responding (a loop, a crash, its renderer
/// gone): the host already closed it and let go of what it waited on; the pane offers Reload.
pub(crate) const UNRESPONSIVE_EVENT: &str = "webxdc-unresponsive";

/// The payload of the unresponsive event: the instance it names.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct UnresponsiveEvent {
    instance: String,
}

const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(1);
/// How often an open Yapp is noted as opened again.
const NOTE_OPEN_EVERY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

fn note_still_open(app: &AppHandle, instance: &str) {
    let Some(state) = crate::account_host::current(app) else {
        return;
    };
    if let Some(record) = state
        .event_account_id()
        .and_then(|account| state.webxdc_instance(account, instance).ok().flatten())
    {
        state.webxdc_mark_opened(&record);
    }
}

/// Watch the view just opened for `instance` until it closes. The Yapp runs in its own engine
/// process on desktop; this watchdog runs on the account's runtime, never on the UI thread or in
/// the Yapp's renderer, so a stuck Yapp cannot stop it.
fn watch_open_view(app: &AppHandle, instance: String, slot: Arc<StatusSlot>) {
    let Some(runtime) = crate::account_host::current_runtime(app) else {
        return;
    };
    let app = app.clone();
    runtime.spawn("webxdc-watchdog", async move {
        let mut storage_told = hub_store::WebxdcShareState::Open;
        let mut noted = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(WATCH_EVERY).await;
            let Some(watch) = slot.runner.watch(&instance) else {
                return;
            };
            // A Yapp left open for weeks is in use: the stale cleanup counts from its last
            // opened time and would hand the open page its updates under new serials.
            if noted.elapsed() >= NOTE_OPEN_EVERY {
                noted = tokio::time::Instant::now();
                note_still_open(&app, &instance);
            }
            storage_told = tell_storage_state(&app, &instance, storage_told).await;
            if !runner::unresponsive(&watch, std::time::Instant::now()) {
                continue;
            }
            tracing::warn!(
                renderer_gone = watch.renderer_gone,
                "a Yapp stopped responding and was closed"
            );
            slot.runner.abandon_pending();
            // Only the view of this instance is closed; one opened meanwhile is left alone.
            if slot.runner.watch(&instance).is_some() {
                close_slot(&app, &slot).await;
            }
            if let Some(state) = crate::account_host::current(&app) {
                crate::account_events::emit_account(
                    &app,
                    state.event_session_id(),
                    UNRESPONSIVE_EVENT,
                    UnresponsiveEvent { instance },
                );
            }
            return;
        }
    });
}

/// The main window event when this device's share of the open Yapp changes state (YI-2):
/// `nearly_full` before any update is refused, `full` once new updates other than a checkpoint
/// are no longer saved, `open` again after a checkpoint freed it. Other members write on their
/// own shares.
pub(crate) const STORAGE_STATE_EVENT: &str = "webxdc-storage-state";

/// The payload of the storage state event.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageStateEvent {
    instance: String,
    state: &'static str,
}

/// Tell the pane and the app when the share's state moved from `told`. Answers the state now
/// told.
async fn tell_storage_state(
    app: &AppHandle,
    instance: &str,
    told: hub_store::WebxdcShareState,
) -> hub_store::WebxdcShareState {
    let Some(state) = crate::account_host::current(app) else {
        return told;
    };
    let Some(account) = state.event_account_id() else {
        return told;
    };
    let Some(now) = state.webxdc_storage_state(account, instance) else {
        return told;
    };
    if now == told {
        return told;
    }
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        STORAGE_STATE_EVENT,
        StorageStateEvent {
            instance: instance.to_owned(),
            state: now.as_str(),
        },
    );
    // The state is one of three fixed words, never page or peer text.
    let _ = runner::evaluate_in_view(
        app,
        instance.to_owned(),
        format!(
            "window.__webxdcStorageState && window.__webxdcStorageState({:?});",
            now.as_str()
        ),
    )
    .await;
    now
}

/// One file a person picked on a phone for the open Yapp's `importFiles`.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WebxdcImportFile {
    name: String,
    /// The file's bytes, base64.
    data: String,
}

/// Why the main window hands over no files for a pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WebxdcImportRefusal {
    /// Past the bounds the request named.
    TooLarge,
    /// A picked file could not be read.
    Failed,
}

/// The main window's answer to a phone `importFiles` request: the picked files, none when
/// the person cancelled, or a refusal the Yapp's promise rejects with. Only the one open request
/// of the open instance is answered, once.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WebxdcImportAnswerRequest {
    instance: String,
    id: String,
    files: Vec<WebxdcImportFile>,
    #[serde(default)]
    refusal: Option<WebxdcImportRefusal>,
}

#[tauri::command]
pub(crate) async fn webxdc_import_answer(
    app: AppHandle,
    request: WebxdcImportAnswerRequest,
) -> Result<(), CommandError> {
    validate_instance(&request.instance)?;
    let delivery = slot_for(Some(&request.instance))?
        .runner
        .import_delivery(&request.instance, &request.id)
        .ok_or_else(|| CommandError::from_code("webxdc_not_open"))?;
    let refused = request.refusal.map(|refusal| match refusal {
        WebxdcImportRefusal::TooLarge => "webxdc_import_too_large",
        WebxdcImportRefusal::Failed => "webxdc_import_failed",
    });
    let decoded = request
        .files
        .into_iter()
        .map(|file| {
            data_encoding::BASE64
                .decode(file.data.as_bytes())
                .map(|bytes| (file.name, bytes))
        })
        .collect::<Result<Vec<_>, _>>();
    let picked = match (refused, decoded) {
        (Some(code), _) => Err(code),
        (None, Ok(files)) => bridge::checked_import(files),
        (None, Err(_)) => Err("webxdc_import_invalid"),
    };
    bridge::deliver_import(
        &app,
        &request.instance,
        &request.id,
        picked,
        &delivery.bridge,
    )
    .await;
    Ok(())
}

#[cfg(feature = "runtime-e2e")]
const HOSTILE_XDC: &[u8] = include_bytes!("../../testdata/webxdc/hostile.xdc");

/// The hostile probe's salt: fixed, so its instance (the DM id the probe account and
/// this salt derive, HUNT-apps-6) is the same on every run.
#[cfg(feature = "runtime-e2e")]
const PROBE_SALT: [u8; 32] = [0x5a; 32];

#[cfg(feature = "runtime-e2e")]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcE2eOpenRequest {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) probe: String,
}

/// The probe harness's own cleanup between runs: drops the probe instance's stored state. Compiled
/// only into an unsigned runtime-e2e build; the product has no page command that deletes it.
#[cfg(feature = "runtime-e2e")]
#[tauri::command]
pub(crate) async fn webxdc_e2e_forget_instance(
    state: Active,
    instance: String,
) -> Result<(), CommandError> {
    validate_instance(&instance)?;
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("webxdc_unavailable"))?;
    state
        .webxdc_storage_forget(account, &instance)
        .map_err(|_| CommandError::from_code("webxdc_storage_unavailable"))
}

/// The probe harness's only entry: the same product runner, the hostile fixture
/// and a loopback sink in the view URL. Compiled only into an unsigned
/// runtime-e2e build. It seeds one real instance row so the bridge, the store
/// and the delivery pump are the product path.
#[cfg(feature = "runtime-e2e")]
#[tauri::command]
pub(crate) async fn webxdc_e2e_open_hostile(
    app: AppHandle,
    state: Active,
    request: WebxdcE2eOpenRequest,
) -> Result<WebxdcStatus, CommandError> {
    validate_rect(request.x, request.y, request.width, request.height)?;
    let mut prepared = state
        .webxdc_storage_open_probe(&PROBE_SALT)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "the hostile probe instance could not be prepared");
            CommandError::from_code("webxdc_storage_unavailable")
        })?;
    seed_probe_instance(&state, &prepared)?;
    let instance = hub_app::webxdc::encode_instance_hex(&prepared.record.instance);
    prepared.bundle = HOSTILE_XDC.to_vec();
    open_impl(
        &app,
        OpenInput {
            x: request.x,
            y: request.y,
            width: request.width,
            height: request.height,
            instance,
            self_name: "Hostile probe".to_owned(),
            deployer_name: String::new(),
            is_host: false,
            deployer_is_bot: false,
            context: WebxdcContext::Dm,
            can_write: true,
            batch: prepared,
            probe: Some(request.probe),
        },
    )
    .await
}

/// One real instance row for the probe account, so sendUpdate authors through
/// the same store write the product uses.
#[cfg(feature = "runtime-e2e")]
fn seed_probe_instance(
    state: &Active,
    prepared: &crate::state::webxdc::WebxdcPreparedStorage,
) -> Result<(), CommandError> {
    state
        .webxdc_insert_probe_instance(&prepared.key, &prepared.record)
        .map_err(|_| CommandError::from_code("webxdc_storage_unavailable"))?;
    Ok(())
}

/// Store one update from the open probe instance's peer and run the product
/// delivery pass, so the platform probe proves an incoming update reaches the
/// app's listener (review item 8). Only an unsigned runtime-e2e build has it.
#[cfg(feature = "runtime-e2e")]
#[tauri::command]
pub(crate) async fn webxdc_e2e_deliver_update(
    app: AppHandle,
    state: Active,
    payload: String,
    sequence: u64,
) -> Result<WebxdcStatus, CommandError> {
    let payload: serde_json::Value = serde_json::from_str(&payload)
        .map_err(|_| CommandError::from_code("webxdc_invalid_request"))?;
    let encoded = serde_json::to_vec(&payload)
        .map_err(|_| CommandError::from_code("webxdc_invalid_request"))?;
    if encoded.len() > bridge::MAX_UPDATE_BYTES || sequence == 0 {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    }
    let runner = &status_slot().runner;
    let (account, instance, key) = runner
        .open_instance()
        .ok_or_else(|| CommandError::from_code("webxdc_not_open"))?;
    state
        .webxdc_append_probe_peer_update(account, &instance, &key, encoded, sequence)
        .map_err(|_| CommandError::from_code("webxdc_storage_unavailable"))?;
    let current = crate::account_host::current(&app)
        .ok_or_else(|| CommandError::from_code("webxdc_not_open"))?;
    runner
        .deliver_all_pending(&app, &current)
        .await
        .map_err(|_| CommandError::from_code("webxdc_not_open"))?;
    Ok(runner.status())
}

/// The update payloads the store holds for the open instance, in arrival order,
/// so the probe can prove a burst arrives whole and in order.
#[cfg(feature = "runtime-e2e")]
#[tauri::command]
pub(crate) fn webxdc_e2e_updates(state: Active) -> Vec<serde_json::Value> {
    status_slot().runner.update_payloads(&state)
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
#[cfg(feature = "runtime-e2e")]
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
#[cfg(feature = "runtime-e2e")]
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
#[cfg(feature = "runtime-e2e")]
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
#[cfg(feature = "runtime-e2e")]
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
#[cfg(feature = "runtime-e2e")]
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
#[cfg(feature = "runtime-e2e")]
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
    let sessions = slots().clone();
    for (_, slot) in sessions {
        close_slot(app, &slot).await;
    }
}

/// Mobile: the app going to the background removes the running app view
/// (note 33, threat 5), so Start is needed again, as after a lock. The native
/// side has already hidden it on the pause.
#[cfg(mobile)]
pub(crate) fn close_for_background(app: &AppHandle) {
    let app = app.clone();
    crate::crash_capture::spawn_logged(async move {
        close_for_account_change(&app).await;
    });
}

/// Hide the app view while the app lock is up. The DOM lock screen cannot draw
/// over a native child, and a locked bridge refuses every message.
pub(crate) async fn hide_for_lock(app: &AppHandle) {
    // A locked app takes part in no realtime session (note 33, S7).
    let sessions = slots().clone();
    for (_, slot) in sessions {
        slot.runner.leave_realtime();
        if slot.runner.is_open() && slot.runner.set_visible(app, false).await.is_err() {
            close_slot(app, &slot).await;
        }
    }
}

/// Webxdc S5: while a group or Space text channel's app or an app room is open, every change of
/// that channel's content (a member's update admitted by sync, gossip or backfill) re-syncs the
/// app, and the store's notice then reaches the forwarder below. Event-driven: nothing runs
/// while no view is open, and a change elsewhere costs one comparison. After missed events the
/// open ones are each looked at once.
fn spawn_channel_resync(
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
    state: std::sync::Arc<crate::state::DesktopState>,
) {
    let mut invalidations = state.subscribe_state_invalidations();
    runtime.spawn("webxdc-channel-resync", async move {
        loop {
            let changed = match invalidations.recv().await {
                Ok(invalidation) => Changed::Scopes(invalidation),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Changed::Unknown,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            };
            let account = match &changed {
                Changed::Scopes(invalidation) => Some(invalidation.account_id),
                Changed::Unknown => state.event_account_id(),
            };
            let Some(account) = account else {
                continue;
            };
            let sessions = slots().clone();
            for (instance, _) in sessions {
                let Some(record) = state.webxdc_instance(account, &instance).ok().flatten() else {
                    continue;
                };
                if changed.moves(&record)
                    && let Err(error) = state.webxdc_channel_sync(account, &instance).await
                {
                    tracing::debug!(%error, "mini app channel re-sync failed");
                }
            }
        }
    });
}

/// What one event of the account's state says about the open apps.
enum Changed {
    Scopes(hub_app::StateInvalidation),
    /// Events were missed: any channel may have moved.
    Unknown,
}

impl Changed {
    /// Whether updates may wait for `record`, a text channel's app or an app room. A DM's
    /// updates are stored as they arrive.
    fn moves(&self, record: &hub_store::WebxdcInstance) -> bool {
        let (hub_store::WebxdcPlace::Channel {
            room_id,
            channel_id,
            ..
        }
        | hub_store::WebxdcPlace::AppRoom {
            room_id,
            channel_id,
            ..
        }) = record.place
        else {
            return false;
        };
        match self {
            Self::Scopes(invalidation) => invalidation.scopes.as_ref().iter().any(|scope| {
                *scope
                    == hub_app::StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id,
                    }
            }),
            Self::Unknown => true,
        }
    }
}

/// Runs the account's Yapp sends (`state/yapp_outgoing.rs`); the pane hears of an update given up.
pub(crate) fn spawn_outgoing(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let told = std::sync::Arc::clone(&state);
    runtime.spawn(
        "webxdc-outgoing",
        state.run_yapp_outgoing(move |instance, code| {
            let instance = hub_app::webxdc::encode_instance_hex(instance);
            bridge::emit_send_refused(&app, &told, instance, code);
        }),
    );
}

/// Note 33, S3: follow accepted mini app updates and deliver them to the open
/// view. One task per process; the runner ignores notices for another instance
/// or account.
pub(crate) fn spawn_update_forwarder(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    spawn_channel_resync(runtime, std::sync::Arc::clone(&state));
    let mut notices = state.subscribe_webxdc_updates();
    runtime.spawn("webxdc-updates", async move {
        loop {
            match notices.recv().await {
                Ok(notice) => {
                    let _ = tauri::Emitter::emit(&app, MY_YAPPS_CHANGED_EVENT, ());
                    // A failed evaluation leaves the serial unadvanced, so the
                    // same notice is retried here instead of waiting for the
                    // next update the friend happens to send.
                    let instance = hub_app::webxdc::encode_instance_hex(&notice.instance);
                    let Ok(slot) = slot_for(Some(&instance)) else {
                        continue;
                    };
                    let mut attempt = 0;
                    loop {
                        match slot
                            .runner
                            .deliver_pending(&app, &state, notice.clone())
                            .await
                        {
                            Ok(()) => break,
                            Err(error) if attempt < 2 => {
                                attempt += 1;
                                tracing::warn!(%error, attempt, "mini app update delivery failed");
                                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            }
                            Err(error) => {
                                tracing::warn!(%error, "mini app update delivery failed");
                                break;
                            }
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let _ = tauri::Emitter::emit(&app, MY_YAPPS_CHANGED_EVENT, ());
                    let sessions = slots().clone();
                    for (_, slot) in sessions {
                        let _ = slot.runner.deliver_all_pending(&app, &state).await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bound the actual futures handed to the command runtime, without
    // fabricating a Tauri window or an unlocked account for the test.
    #[test]
    fn open_command_futures_fit_a_small_dispatch_stack() {
        fn size<A, F: std::future::Future>(_: impl FnOnce(A) -> F) -> usize {
            std::mem::size_of::<F>()
        }
        for (command, bytes) in [
            ("my_yapps_list", size(crate::my_yapps::my_yapps_list)),
            (
                "webxdc_icon",
                size(|(state, request)| webxdc_icon(state, request)),
            ),
            (
                "webxdc_manifest",
                size(|(state, request)| webxdc_manifest(state, request)),
            ),
            (
                "webxdc_open",
                size(|(app, state, request)| webxdc_open(app, state, request)),
            ),
        ] {
            assert!(bytes < 16 * 1024, "{command} captured {bytes} bytes");
        }
    }

    #[tokio::test]
    async fn open_preparation_fits_a_256_kib_thread_without_an_account() {
        // Set up the store outside the measured stack. Exercise the real
        // first poll down through the storage and device-binding checks.
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        let runtime = tokio::runtime::Handle::current();
        let request = WebxdcOpenRequest {
            x: 0.0,
            y: 40.0,
            width: 350.0,
            height: 640.0,
            instance: "1".repeat(32),
            self_name: "Player".to_owned(),
            deployer_name: String::new(),
            expected_bundle_hash: "11".repeat(32),
        };
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn_scoped(scope, || {
                    let result =
                        runtime.block_on(Box::pin(open_input(&state, request, [0x11; 32])));
                    assert_eq!(
                        result.err().map(|error| error.code()),
                        Some("webxdc_storage_unavailable")
                    );
                })
                .unwrap()
                .join()
                .unwrap();
        });
    }

    #[tokio::test]
    async fn storage_yapp_icons_use_the_exact_installed_bundle_without_a_chat_attachment() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        let bundles: [&[u8]; 2] = [
            include_bytes!("../../yapps/checklist.xdc"),
            include_bytes!("../../yapps/watch-together.xdc"),
        ];
        for bytes in bundles {
            let summary = archive::XdcArchive::summary(bytes).unwrap();
            let bundle = instance_icon_bundle(&state, &"1".repeat(32), &summary.bundle_hash)
                .await
                .expect("the installed copy is available without an attachment");
            let icon = archive::XdcArchive::icon(&bundle).unwrap().unwrap();
            assert_eq!(Some(icon.hash), summary.icon_hash);
            assert_eq!(icon.mime, "image/png");
        }
    }

    #[test]
    fn a_manifest_name_never_carries_bidi_or_control_characters() {
        assert_eq!(plain_manifest_name("Vote\u{202E}gnal\u{2069}"), "Votegnal");
        assert_eq!(
            plain_manifest_name("\u{2066}Check\nlist\u{200F} "),
            "Checklist"
        );
        assert_eq!(clip_manifest_name("A\u{202A}pp\u{061C}".to_owned()), "App");
    }

    #[test]
    fn the_card_summary_is_one_clipped_plain_line() {
        assert_eq!(card_summary(""), None);
        assert_eq!(
            card_summary(
                "  
	 "
            ),
            None
        );
        assert_eq!(
            card_summary(
                "3 of 5 done
next: milk"
            )
            .as_deref(),
            Some("3 of 5 done next: milk")
        );
        assert_eq!(
            card_summary("a\u{202E}b\u{2066}c").as_deref(),
            Some("a b c")
        );
        let long = "a".repeat(400);
        assert_eq!(
            card_summary(&long).map(|line| line.chars().count()),
            Some(160)
        );
    }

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

    /// An app room's updates wait in its lane queue as a text channel's do: a change of its
    /// channel syncs it, a change elsewhere does not, and after missed events both are looked at.
    #[test]
    fn open_channel_apps_and_app_rooms_follow_their_channel() {
        use hub_core::ids::{
            AccountId, CiphertextBlobHash, ContentId, DeliveryId, RoomChannelId, RoomId,
            RoomOperationId,
        };
        let account = AccountId::from_bytes([1; 32]);
        let room_id = RoomId::from_bytes([2; 32]);
        let channel = |n: u8| RoomChannelId::from_bytes([n; 32]);
        let operation = |n: u8| RoomOperationId::from_bytes([n; 32]);
        let record = |place| hub_store::WebxdcInstance {
            account,
            instance: [3; 16],
            created_by: account,
            place,
            salt: [4; 32],
            manifest_name: "App".to_owned(),
            icon_hash: None,
            bundle_hash: [5; 32],
            bundle: hub_store::WebxdcBundleRef {
                content_id: ContentId::from_bytes([6; 32]),
                ciphertext_blob_hash: CiphertextBlobHash::from_bytes([7; 32]),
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
        let text = record(hub_store::WebxdcPlace::Channel {
            room_id,
            channel_id: channel(8),
            create_operation_id: operation(1),
            bundle_origin: operation(2),
        });
        let app_room = record(hub_store::WebxdcPlace::AppRoom {
            room_id,
            channel_id: channel(9),
            state_epoch: 1,
            lane_id: operation(3),
            pin_operation_id: operation(4),
            bundle_hash: [5; 32],
            bundle_create: operation(5),
            bundle_origin: operation(6),
        });
        let dm = record(hub_store::WebxdcPlace::Dm {
            peer: AccountId::from_bytes([8; 32]),
            message_delivery_id: DeliveryId::from_bytes([9; 16]),
        });
        let moved = |n: u8| {
            Changed::Scopes(hub_app::StateInvalidation {
                sequence: 1,
                account_id: account,
                scopes: hub_app::BoundedInvalidationScopes::try_from_scopes([
                    hub_app::StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id: channel(n),
                    },
                ])
                .unwrap(),
            })
        };
        assert!(moved(8).moves(&text) && !moved(8).moves(&app_room));
        assert!(moved(9).moves(&app_room) && !moved(9).moves(&text));
        for (record, looked_at) in [(&text, true), (&app_room, true), (&dm, false)] {
            assert!(!moved(40).moves(record));
            assert_eq!(Changed::Unknown.moves(record), looked_at);
        }
    }

    /// The trust card and app info read the bundle alone: neither the open's state nor its
    /// storage map is touched.
    #[test]
    fn the_manifest_command_opens_no_storage() {
        let source = include_str!("mod.rs").replace("\r\n", "\n");
        let body = source.split_once("fn webxdc_manifest(").unwrap().1;
        let body = body.split_once("\n}\n").unwrap().0;
        assert!(body.contains("webxdc_instance_bundle"));
        for opening in ["webxdc_storage_open", "webxdc_storage_load"] {
            assert!(!body.contains(opening), "{opening}");
        }
    }

    /// DI-12: every page command that takes a Yapp instance asks the chat lock, and the destructive
    /// forget is not a page command.
    #[test]
    fn instance_commands_ask_the_chat_lock() {
        let source = include_str!("mod.rs").replace("\r\n", "\n");
        assert!(!source.contains(&format!("fn {}(", "webxdc_forget_instance")));
        for command in ["webxdc_manifest", "webxdc_icon"] {
            let body = source.split_once(&format!("fn {command}(")).unwrap().1;
            let body = body.split_once("\n}\n").unwrap().0;
            assert!(
                body.contains("chat_lock_blocks"),
                "{command} never asks the chat lock"
            );
        }
    }
}

#[cfg(test)]
mod my_yapps_tests {
    use super::*;

    #[test]
    fn a_my_yapps_cursor_round_trips_and_refuses_anything_else() {
        let cursor = hub_store::WebxdcActivityCursor {
            at_ms: 1_700_000_000_123,
            instance: [0xab; hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES],
        };
        let text = encode_my_yapps_cursor(&cursor);
        assert_eq!(parse_my_yapps_cursor(&text), Some(cursor));
        for bad in ["", "1", "x:ab", "1:zz", "-1:00", "1:ab:cd"] {
            assert_eq!(parse_my_yapps_cursor(bad), None, "{bad}");
        }
    }
}
