//! The closed bridge between one Yapp and its host (note 33, S2/S3): a
//! bounded message set, updates handed in order to the account's outgoing worker
//! (`state/yapp_outgoing.rs`), a storage map that persists through the encrypted
//! host row by one ordered writer, and the local `sendToChat` and
//! `importFiles` requests. Nothing here reaches Tauri's command table; wry
//! calls this closure directly.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use data_encoding::BASE64;
use hub_app::webxdc::{WebxdcDeliveredUpdate, WebxdcSeenUpdate};
use hub_core::ids::AccountId;
use hub_crypto::WebxdcStorageKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::AppHandle;
use tauri::http::Request;

use crate::webxdc::{
    js,
    realtime::{self, RealtimeLink},
};
use crate::{
    account_host,
    command_error::CommandError,
    state::{
        DesktopState, PasteProgress, PastedPiece, PastedTarget,
        webxdc::{WebxdcDraftTarget, WebxdcHostError, storage_bytes},
    },
};

/// One bridge body may be 512 KiB: a 64 KiB storage value can grow sixfold
/// under JSON escaping, and an update is capped at 16,000 bytes of payload.
pub(crate) const MAX_BRIDGE_MESSAGE_BYTES: usize = 512 * 1024;
pub(crate) const MAX_UPDATE_BYTES: usize = 16_000;
/// An update's description, as the store and the wire bound it.
const MAX_SUMMARY_BYTES: usize = hub_core::webxdc::WEBXDC_MAX_SUMMARY_BYTES;
const MAX_STORAGE_KEY_BYTES: usize = 256;
const MAX_STORAGE_VALUE_BYTES: usize = 65_536;
const MAX_DROPPED_LABEL_BYTES: usize = 64;
/// One `sendToChat` file may hold what a pasted attachment may hold.
const MAX_CHAT_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CHAT_TEXT_BYTES: usize = 16_000;
const MAX_CHAT_FILE_NAME_BYTES: usize = 255;
/// Only one app file may be arriving at a time; a newer one ends the oldest.
const MAX_CHAT_DRAFTS: usize = 1;
/// `importFiles` picks at most this many files.
const MAX_IMPORT_FILES: usize = 8;
/// A phone's picks pass through the main window's memory: they stay small.
const MAX_IMPORT_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMPORT_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
/// A desktop streams its picks into the view in chunks (`stream_import`), never holding more
/// than one chunk: a film of several gigabytes fits.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const MAX_DESKTOP_IMPORT_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const MAX_DESKTOP_IMPORT_TOTAL_BYTES: u64 = 32 * 1024 * 1024 * 1024;
/// One streamed piece: the view turns each into a `Blob` part at once, so neither side holds
/// the whole file.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const IMPORT_CHUNK_BYTES: usize = 512 * 1024;
/// A phone's piece: its script fits one Android transaction (`YappIpc.INLINE_SCRIPT_CHARS`).
#[cfg(any(target_os = "android", target_os = "ios"))]
const IMPORT_CHUNK_BYTES: usize = 64 * 1024;
const MAX_IMPORT_FILTERS: usize = 32;
const CHAT_DRAFT_EVENT: &str = "webxdc-draft";
/// Mobile `importFiles`: the main window shows the request, the person picks there.
pub(crate) const IMPORT_REQUEST_EVENT: &str = "webxdc-import-request";
/// `sendToChat` and `importFiles` are a person's actions, never a stream: a few at once, then
/// one every two seconds, so a looping Yapp cannot bury the composer or the screen in pickers.
const CHAT_RATE_BURST: f64 = 4.0;
const CHAT_RATE_PER_SECOND: f64 = 0.5;
/// Every message a Yapp posts is read on the host's UI thread, so its intake is bounded before
/// anything is parsed: a burst that carries a whole 32 MiB `sendToChat` file, then a steady pace.
/// A flood past it is dropped for that Yapp alone; the host and every other view never wait on it.
const INTAKE_BURST_MESSAGES: f64 = 1_024.0;
const INTAKE_MESSAGES_PER_SECOND: f64 = 256.0;
const INTAKE_BURST_BYTES: f64 = 48.0 * 1024.0 * 1024.0;
const INTAKE_BYTES_PER_SECOND: f64 = 16.0 * 1024.0 * 1024.0;
/// `webxdc.notifications` calls each write the sealed reminders file: a few at once, then two a
/// second, so a looping Yapp cannot keep the disk busy.
const NOTIFY_RATE_BURST: f64 = 16.0;
const NOTIFY_RATE_PER_SECOND: f64 = 2.0;
/// The stable refusal a Yapp's `sendToChat`/`importFiles` gets past its pace.
const RATE_LIMITED_CODE: &str = "webxdc_rate_limited";
/// The refusal while this Yapp's previous draft or picker is still open.
const BUSY_CODE: &str = "webxdc_busy";

/// A refused update is told at most once a second, so a page cannot flood the main window.
const REFUSALS_TOLD_PER_SECOND: f64 = 1.0;

/// HUNT-apps-2: the main window event an update the host refused to author sends, so the
/// pane tells the user (too many waiting, a conflict, a lock).
pub(crate) const SEND_REFUSED_EVENT: &str = "webxdc-send-refused";

/// What the pane learns of a refused update: its app and the refusal's command code.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendRefused {
    instance: String,
    code: String,
}

/// Tells the pane that an accepted update of `instance` was given up.
pub(crate) fn emit_send_refused(
    app: &AppHandle,
    state: &DesktopState,
    instance: String,
    code: &str,
) {
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        SEND_REFUSED_EVENT,
        SendRefused {
            instance,
            code: code.to_owned(),
        },
    );
}

/// The bridge's closed message set. An unknown kind or field is a drop.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum BridgeMessage {
    SendUpdate {
        payload: Value,
        #[serde(default)]
        summary: String,
        /// `webxdc.yappers.sendCheckpoint`: the update is a checkpoint of this device
        /// (`hub_core::webxdc::WEBXDC_UPDATE_EXT_CHECKPOINT`).
        #[serde(default)]
        checkpoint: bool,
    },
    Storage {
        op: StorageOperation,
        #[serde(default)]
        key: String,
        #[serde(default)]
        value: String,
    },
    Heartbeat,
    /// Yapps compaction: one piece of the page's `exportState()` (`bridge_durability`).
    ExportState {
        id: u64,
        seq: u32,
        last: bool,
        #[serde(default)]
        data: String,
        #[serde(default)]
        missing: bool,
    },
    /// Note 33, S7: `joinRealtimeChannel()`.
    RealtimeJoin,
    /// Note 33, S7: one channel `send`, its bytes as base64.
    RealtimeSend {
        data: String,
    },
    /// Note 33, S7: the channel's `leave()`.
    RealtimeLeave,
    /// The page's `setUpdateListener(listener, serial)`: deliver the stored updates after
    /// `after`, and every later one, to the listener `id`.
    Replay {
        after: u64,
        #[serde(default)]
        id: u64,
    },
    /// Standard webxdc `sendToChat`: text and/or one file, staged as this
    /// conversation's draft. A file arrives in base64 pieces of one `size`.
    SendToChat {
        id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        size: u64,
        #[serde(default)]
        data: String,
    },
    /// `webxdc.host.call(method, params)`: a call to the bot that deployed this Yapp
    /// (docs/design/bot-accounts.md, "Yapp host calls"); `params` is the JSON text.
    HostCall {
        id: String,
        method: String,
        #[serde(default)]
        params: String,
    },
    /// `webxdc.notifications.schedule`: one device-local reminder (`notify.rs`). `at` is a JSON
    /// number checked again by the host.
    NotifySchedule {
        id: String,
        nid: String,
        at: f64,
        #[serde(default)]
        title: String,
        #[serde(default)]
        body: String,
    },
    /// `webxdc.notifications.cancel(id)`.
    NotifyCancel {
        id: String,
        nid: String,
    },
    /// `webxdc.notifications.list()`.
    NotifyList {
        id: String,
    },
    ImportAck {
        id: String,
        index: usize,
        received: u64,
    },
    LinkVideo {
        id: u32,
        command: super::video::Command,
    },
    /// Standard webxdc `importFiles`: the system picker, filtered as asked.
    ImportFiles {
        id: String,
        #[serde(default, rename = "mimeTypes")]
        mime_types: Vec<String>,
        #[serde(default)]
        extensions: Vec<String>,
        #[serde(default)]
        multiple: bool,
    },
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StorageOperation {
    Set,
    Delete,
    Clear,
}

/// One verified author, as the host knows it; the app cannot choose it. Both
/// values are per-instance keyed digests, never raw ids.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VerifiedSender {
    pub(crate) addr: String,
    pub(crate) device: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeenUpdate {
    pub(crate) addr: String,
    pub(crate) device: String,
    pub(crate) sequence: u64,
}

/// Host-verified order metadata on every delivered update (note 33 owner
/// addition). The app receives it as `update.yappers` and cannot forge it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OrderMetadata {
    pub(crate) sender: VerifiedSender,
    pub(crate) sequence: u64,
    pub(crate) seen: Vec<SeenUpdate>,
    /// The instance's first update, its carried state (compaction).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) carry: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) struct UpdateInfo {
    serial: u64,
    max_serial: u64,
    document: String,
    summary: String,
    deletion: bool,
}

/// One update the host hands to the app, standard fields plus `yappers`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeliveredUpdate {
    payload: Value,
    info: UpdateInfo,
    pub(crate) serial: u64,
    max_serial: u64,
    yappers: OrderMetadata,
}

impl DeliveredUpdate {
    /// The update a stored row delivers: the payload is the page's JSON, the
    /// serial is the local arrival order, and the author and causal set are the
    /// store's verified metadata.
    pub(crate) fn from_stored(update: &WebxdcDeliveredUpdate) -> Result<Self, serde_json::Error> {
        let payload = serde_json::from_slice(update.payload.as_slice())?;
        let info = UpdateInfo {
            serial: update.serial,
            max_serial: update.max_serial,
            document: String::new(),
            summary: update.summary.clone(),
            deletion: false,
        };
        Ok(Self {
            payload,
            info,
            serial: update.serial,
            max_serial: update.max_serial,
            yappers: OrderMetadata {
                sender: VerifiedSender {
                    addr: update.sender.addr.clone(),
                    device: update.sender.device.clone(),
                },
                sequence: update.sequence,
                seen: update.seen.iter().map(seen_update).collect(),
                carry: update.carry,
            },
        })
    }
}

fn seen_update(update: &WebxdcSeenUpdate) -> SeenUpdate {
    SeenUpdate {
        addr: update.addr.clone(),
        device: update.device.clone(),
        sequence: update.sequence,
    }
}

/// One `sendToChat` file still arriving as base64 pieces. Its text is kept
/// until the whole file is here, so the draft lands as one piece of work.
struct PendingChatDraft {
    text: String,
    name: String,
    size: u64,
    bytes: Vec<u8>,
}

/// The draft event the frontend places in the conversation's composer.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WebxdcDraftEvent {
    instance: String,
    target: WebxdcDraftTargetDto,
    text: String,
    selection: Option<crate::state::PickSpaceAttachmentsResponse>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum WebxdcDraftTargetDto {
    Dm {
        peer_account_id: String,
    },
    Space {
        space_id: String,
        channel_id: String,
    },
}

impl WebxdcDraftTargetDto {
    fn of(target: &WebxdcDraftTarget) -> Self {
        match target {
            WebxdcDraftTarget::Dm(peer) => Self::Dm {
                peer_account_id: peer.clone(),
            },
            WebxdcDraftTarget::Space {
                space_id,
                channel_id,
            } => Self::Space {
                space_id: space_id.clone(),
                channel_id: channel_id.clone(),
            },
        }
    }
}

/// The bridge's in-memory state. The storage map here is authoritative while
/// the view is open; every change schedules the encrypted row.
#[derive(Default)]
pub(crate) struct BridgeState {
    pub(crate) messages: u64,
    pub(crate) dropped: u64,
    pub(crate) last_dropped: String,
    pub(crate) rate_limited: u64,
    pub(crate) delivered: u64,
    pub(crate) storage: BTreeMap<String, String>,
    pub(crate) heartbeats: u64,
    pub(crate) last_heartbeat: Option<Instant>,
    /// Messages dropped unread because the Yapp posted past its intake bound.
    pub(crate) flooded: u64,
    /// The view's renderer process is gone (crashed or killed by the system).
    pub(crate) renderer_gone: bool,
    chat_drafts: BTreeMap<String, PendingChatDraft>,
    refusal_limiter: RateLimiter,
    chat_limiter: RateLimiter,
    intake_messages: RateLimiter,
    intake_bytes: RateLimiter,
    /// One `sendToChat` draft is being placed at a time.
    drafting: bool,
    /// The one open `importFiles` request (its id), if any.
    importing: Option<String>,
    import_picker_deadline: Option<Instant>,
    import_ack: Option<(usize, u64, tokio::sync::oneshot::Sender<()>)>,
    /// `webxdc.host.call` requests waiting for the bot's answer.
    host_calls: usize,
    notify_limiter: RateLimiter,
    pub(crate) link_video: bool,
    pub(crate) video_session: Option<String>,
    video_limiter: RateLimiter,
    video_load_limiter: RateLimiter,
}

impl BridgeState {
    /// The storage bytes the quota counts.
    pub(crate) fn storage_bytes(&self) -> usize {
        storage_bytes(&self.storage)
    }

    /// The bytes the map would hold with `value` under `key`: an existing key counts once.
    /// `webxdc.js` counts the same way.
    fn storage_bytes_with(&self, key: &str, value: &str) -> usize {
        let replaced = self
            .storage
            .get(key)
            .map_or(0, |held| key.len().saturating_add(held.len()));
        self.storage_bytes()
            .saturating_sub(replaced)
            .saturating_add(key.len())
            .saturating_add(value.len())
    }

    /// Whether one more message of `bytes` fits this Yapp's intake bound.
    pub(crate) fn admit(&mut self, now: Instant, bytes: usize) -> bool {
        let fits =
            self.intake_messages
                .take(now, INTAKE_BURST_MESSAGES, INTAKE_MESSAGES_PER_SECOND, 1.0)
                && self.intake_bytes.take(
                    now,
                    INTAKE_BURST_BYTES,
                    INTAKE_BYTES_PER_SECOND,
                    bytes as f64,
                );
        if !fits {
            self.flooded = self.flooded.saturating_add(1);
        }
        fits
    }

    /// Everything the Yapp was waiting on is let go: a hung or crashed view answers nothing.
    pub(crate) fn abandon_pending(&mut self) {
        self.chat_drafts.clear();
        self.drafting = false;
        self.importing = None;
        self.import_picker_deadline = None;
        self.import_ack = None;
    }

    /// Claim the picker answer once, retaining the reservation until delivery ends.
    pub(crate) fn start_delivery(&mut self, id: &str) -> bool {
        if self.importing.as_deref() != Some(id) {
            return false;
        }
        let Some(deadline) = self.import_picker_deadline.take() else {
            return false;
        };
        if Instant::now() >= deadline {
            self.take_import(id);
            return false;
        }
        true
    }

    /// The open import request `id`, taken once: a second answer finds nothing.
    pub(crate) fn take_import(&mut self, id: &str) -> bool {
        if self.importing.as_deref() == Some(id) {
            self.importing = None;
            self.import_picker_deadline = None;
            self.import_ack = None;
            return true;
        }
        false
    }

    pub(crate) fn drop_message(&mut self, reason: &str) {
        self.dropped += 1;
        self.last_dropped = reason.chars().take(MAX_DROPPED_LABEL_BYTES).collect();
    }

    /// A delivered update as the script `evaluate_script` runs in the app view, for the
    /// page's listener `listener`.
    pub(crate) fn delivery_script(update: &DeliveredUpdate, listener: u64) -> String {
        format!(
            "window.__webxdcReceiveUpdate({}, {listener});",
            js::json_for_script(update)
        )
    }
}

/// A token bucket.
#[derive(Default)]
struct RateLimiter {
    tokens: f64,
    last: Option<Instant>,
}

impl RateLimiter {
    /// Take `cost` tokens from a bucket of `burst` that refills at `per_second`.
    fn take(&mut self, now: Instant, burst: f64, per_second: f64, cost: f64) -> bool {
        let tokens = match self.last {
            Some(last) => {
                let elapsed = now.saturating_duration_since(last).as_secs_f64();
                (self.tokens + elapsed * per_second).min(burst)
            }
            None => burst,
        };
        self.last = Some(now);
        if tokens < cost {
            self.tokens = tokens;
            return false;
        }
        self.tokens = tokens - cost;
        true
    }
}

/// What one accepted message changed, so the caller can schedule a save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    Nothing,
    Storage,
}

/// Everything the bridge is bound to. It is created once, with the view, and a
/// message can never choose another account or instance.
pub(crate) struct BridgeScope {
    pub(crate) account: AccountId,
    pub(crate) instance: String,
    /// The chat whose lock covers the app's writes too.
    pub(crate) lock: hub_store::ChatLockTarget,
    pub(crate) can_write: bool,
    /// The app's bundle hash, whose storage quota the person agreed to binds the map the bridge
    /// keeps, so what it accepts is always saveable.
    pub(crate) bundle_hash: [u8; 32],
    pub(crate) key: Arc<WebxdcStorageKey>,
    pub(crate) state: Arc<DesktopState>,
    /// `None` only in the bridge's pure unit tests, which never consult it.
    pub(crate) app: Option<AppHandle>,
    pub(crate) bridge: Arc<Mutex<BridgeState>>,
    pub(crate) save: Arc<SaveSchedule>,
    /// Note 33, S7: the view's realtime channel.
    pub(crate) realtime: Arc<RealtimeLink>,
    /// The Yapp's identity, name and conversation, for its permissions and reminders.
    pub(crate) yapp: Arc<crate::webxdc::reminders::YappFacts>,
}

/// The one writer of a view's storage row. `generation` marks every change, `pending` keeps a
/// second debounced task from spawning, and a snapshot is taken only under `row`, so saves reach
/// the row in order and memory holds at most one copy of the map.
#[derive(Default)]
pub(crate) struct SaveSchedule {
    generation: AtomicU64,
    pending: AtomicBool,
    snapshots: AtomicU64,
    row: Mutex<SavedRow>,
    /// Holds a debounced save between its debounce and its row in a test.
    #[cfg(test)]
    before_save: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
}

#[derive(Default)]
struct SavedRow {
    /// The last generation the row holds.
    saved: u64,
    /// The view is closed: nothing of it is written any more.
    retired: bool,
}

/// What one save found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowSave {
    /// The row holds every change made before the save.
    Saved,
    /// The view is closed.
    Retired,
}

/// What a save of one view's map writes.
#[derive(Clone)]
pub(crate) struct StorageRow {
    pub(crate) save: Arc<SaveSchedule>,
    pub(crate) bridge: Arc<Mutex<BridgeState>>,
    pub(crate) state: Arc<DesktopState>,
    pub(crate) key: Arc<WebxdcStorageKey>,
    pub(crate) account: AccountId,
    pub(crate) instance: String,
}

impl StorageRow {
    /// Writes the map as it is now, unless the row holds it already. One save at a time; none
    /// after [`Self::close`].
    fn write(&self) -> Result<RowSave, WebxdcHostError> {
        let mut row = self
            .save
            .row
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.write_held(&mut row)
    }

    fn write_held(&self, row: &mut SavedRow) -> Result<RowSave, WebxdcHostError> {
        if row.retired {
            return Ok(RowSave::Retired);
        }
        let target = self.save.generation.load(Ordering::SeqCst);
        if target != row.saved {
            let snapshot = lock_bridge(&self.bridge).storage.clone();
            self.save.snapshots.fetch_add(1, Ordering::SeqCst);
            self.state
                .webxdc_storage_save(self.account, &self.instance, &self.key, &snapshot)?;
            row.saved = target;
        }
        Ok(RowSave::Saved)
    }

    /// The view is gone: writes its last map, trying a few times, and ends the writer, so no
    /// save that was under way or waiting can reach the row after this returns. False when the
    /// last map could not be written.
    pub(crate) fn close(&self) -> bool {
        let mut row = self
            .save
            .row
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut written = false;
        for rest in CLOSE_SAVE_RESTS {
            std::thread::sleep(rest);
            written = self.write_held(&mut row).is_ok();
            if written {
                break;
            }
        }
        row.retired = true;
        written
    }
}

/// The rests before each try of a closed view's last save.
const CLOSE_SAVE_RESTS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(100),
    Duration::from_millis(400),
];
/// The rest after a failed save, doubled for each one in a row up to the longest.
const SAVE_RETRY: Duration = Duration::from_secs(1);
const SAVE_RETRY_MAX: Duration = Duration::from_secs(60);
const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);
/// An app that writes without pause still reaches the row at least this often.
const SAVE_MAX_WAIT: Duration = Duration::from_secs(2);

fn lock_bridge(bridge: &Mutex<BridgeState>) -> MutexGuard<'_, BridgeState> {
    bridge
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One IPC message from the app view. The source must be the xdc document, the
/// body is bounded, and only the known kinds are parsed.
pub(crate) fn handle(scope: &BridgeScope, request: Request<String>) {
    // Bounded before anything else is read: a flood costs the host one counter per message.
    if !lock_bridge(&scope.bridge).admit(Instant::now(), request.body().len()) {
        return;
    }
    if !crate::webxdc::is_xdc_url(&request.uri().to_string()) {
        lock_bridge(&scope.bridge).drop_message("foreign-source");
        return;
    }
    let body = request.body();
    if body.len() > MAX_BRIDGE_MESSAGE_BYTES {
        lock_bridge(&scope.bridge).drop_message("oversize");
        return;
    }
    let value: Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(_) => {
            lock_bridge(&scope.bridge).drop_message("invalid-json");
            return;
        }
    };
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        lock_bridge(&scope.bridge).drop_message("no-type");
        return;
    };
    // Under the app lock a page does nothing, but it goes on keeping its own device-local map:
    // what its storage shows is what the next open finds.
    if kind != "storage"
        && scope.app.as_ref().is_some_and(|app| {
            account_host::current(app).is_some_and(|state| state.app_ui_locked())
        })
    {
        lock_bridge(&scope.bridge).drop_message("locked");
        return;
    }
    if !matches!(
        kind,
        "send-update"
            | "storage"
            | "heartbeat"
            | "realtime-join"
            | "realtime-send"
            | "realtime-leave"
            | "replay"
            | "send-to-chat"
            | "link-video"
            | "import-files"
            | "import-ack"
            | "host-call"
            | "export-state"
            | "notify-schedule"
            | "notify-cancel"
            | "notify-list"
    ) {
        let mut bridge = lock_bridge(&scope.bridge);
        bridge.drop_message(kind);
        return;
    }
    if !has_only_fields(&value, kind) {
        lock_bridge(&scope.bridge).drop_message("unknown-field");
        return;
    }
    let message: BridgeMessage = match serde_json::from_value(value) {
        Ok(message) => message,
        Err(_) => {
            lock_bridge(&scope.bridge).drop_message("invalid-shape");
            return;
        }
    };
    let applied = apply(scope, message, Instant::now());
    if applied == Applied::Storage {
        schedule_save(scope);
    }
}

/// The closed field set of each kind. An extra field (a forged Tauri shape, a
/// stale probe field) drops the whole message.
fn has_only_fields(value: &Value, kind: &str) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    let allowed: &[&str] = match kind {
        "send-update" => &["type", "payload", "summary", "checkpoint"],
        "storage" => &["type", "op", "key", "value"],
        "heartbeat" | "realtime-join" | "realtime-leave" => &["type"],
        "realtime-send" => &["type", "data"],
        "replay" => &["type", "after", "id"],
        "send-to-chat" => &["type", "id", "text", "name", "size", "data"],
        "import-ack" => &["type", "id", "index", "received"],
        "link-video" => &["type", "id", "command"],
        "import-files" => &["type", "id", "mimeTypes", "extensions", "multiple"],
        "host-call" => &["type", "id", "method", "params"],
        "export-state" => &["type", "id", "seq", "last", "data", "missing"],
        "notify-schedule" => &["type", "id", "nid", "at", "title", "body"],
        "notify-cancel" => &["type", "id", "nid"],
        "notify-list" => &["type", "id"],
        _ => return false,
    };
    object.keys().all(|key| allowed.contains(&key.as_str()))
}

fn apply(scope: &BridgeScope, message: BridgeMessage, now: Instant) -> Applied {
    // view_visible reads RunnerSlot::watch, which locks this same bridge.
    // Take the visibility snapshot before entering the non-reentrant mutex.
    let visible = matches!(
        &message,
        BridgeMessage::ImportFiles { .. }
            | BridgeMessage::SendToChat { .. }
            | BridgeMessage::HostCall { .. }
            | BridgeMessage::LinkVideo { .. }
    ) && shown(scope);
    let mut bridge = lock_bridge(&scope.bridge);
    bridge.messages += 1;
    match message {
        BridgeMessage::SendUpdate {
            payload,
            summary,
            checkpoint,
        } => {
            if !scope.can_write {
                bridge.drop_message("read-only");
                return Applied::Nothing;
            }
            if scope.state.chat_lock_blocks(scope.lock) {
                bridge.drop_message("chat-locked");
                return Applied::Nothing;
            }
            let encoded = match serde_json::to_string(&payload) {
                Ok(encoded) => encoded,
                Err(_) => {
                    bridge.drop_message("invalid-payload");
                    return Applied::Nothing;
                }
            };
            let refused = if encoded.len() > MAX_UPDATE_BYTES {
                bridge.drop_message("update-too-large");
                Some("webxdc_invalid_update")
            } else {
                let accepted =
                    hub_app::webxdc::decode_instance_hex(&scope.instance).is_some_and(|instance| {
                        scope.state.yapp_accept_update(
                            scope.account,
                            instance,
                            &scope.key,
                            hub_store::WebxdcAcceptedUpdate {
                                payload: encoded,
                                summary: one_line(&summary),
                                checkpoint,
                            },
                        )
                    });
                if accepted {
                    None
                } else {
                    bridge.drop_message("update-queue-full");
                    Some("webxdc_too_fast")
                }
            };
            if let Some(code) = refused
                && bridge
                    .refusal_limiter
                    .take(now, 1.0, REFUSALS_TOLD_PER_SECOND, 1.0)
                && let Some(app) = scope.app.as_ref()
            {
                emit_send_refused(app, &scope.state, scope.instance.clone(), code);
            }
            Applied::Nothing
        }
        BridgeMessage::Storage { op, key, value } => {
            let refused = match op {
                StorageOperation::Set => {
                    if key.len() > MAX_STORAGE_KEY_BYTES {
                        Some("invalid-key")
                    } else if value.len() > MAX_STORAGE_VALUE_BYTES {
                        Some("invalid-value")
                    } else if bridge.storage_bytes_with(&key, &value) as u64
                        > scope.state.yapp_storage_quota(&scope.bundle_hash)
                    {
                        Some("storage-quota")
                    } else {
                        bridge.storage.insert(key.clone(), value);
                        None
                    }
                }
                StorageOperation::Delete if value.is_empty() => {
                    bridge.storage.remove(&key);
                    None
                }
                StorageOperation::Clear if key.is_empty() && value.is_empty() => {
                    bridge.storage.clear();
                    None
                }
                StorageOperation::Delete | StorageOperation::Clear => {
                    Some("invalid-storage-operation")
                }
            };
            let Some(reason) = refused else {
                return Applied::Storage;
            };
            bridge.drop_message(reason);
            // The page shows a write as saved the moment it makes it: put back what is kept.
            if key.len() <= MAX_STORAGE_KEY_BYTES
                && let Some(app) = scope.app.as_ref()
            {
                let script = storage_kept_script(&key, bridge.storage.get(&key));
                drop(bridge);
                answer_view(app, &scope.instance, script);
            }
            Applied::Nothing
        }
        BridgeMessage::ExportState {
            id,
            seq,
            last,
            data,
            missing,
        } => {
            super::bridge_durability::piece(&scope.instance, id, seq, last, &data, missing);
            Applied::Nothing
        }
        BridgeMessage::Heartbeat => {
            bridge.heartbeats = bridge.heartbeats.saturating_add(1);
            bridge.last_heartbeat = Some(now);
            Applied::Nothing
        }
        BridgeMessage::RealtimeJoin => {
            // Under the chat lock nothing is joined (note 33, S7); the app
            // learns it as "unavailable", never which chat is locked.
            if scope.state.chat_lock_blocks(scope.lock) {
                bridge.drop_message("chat-locked");
                if let Some(app) = scope.app.as_ref() {
                    realtime::refuse_now(
                        app,
                        &scope.instance,
                        crate::state::webxdc::RealtimeRefusal::Unavailable,
                    );
                }
                return Applied::Nothing;
            }
            drop(bridge);
            if let Err(dropped) = scope.realtime.join(
                &scope.state,
                scope.app.as_ref(),
                scope.account,
                &scope.instance,
                scope.lock,
            ) {
                lock_bridge(&scope.bridge).drop_message(dropped.label());
            }
            Applied::Nothing
        }
        BridgeMessage::RealtimeSend { data } => {
            if !scope.can_write {
                bridge.drop_message("read-only");
                return Applied::Nothing;
            }
            if scope.state.chat_lock_blocks(scope.lock) {
                drop(bridge);
                scope.realtime.leave();
                lock_bridge(&scope.bridge).drop_message("chat-locked");
                return Applied::Nothing;
            }
            let sent = realtime::decode_frame(&data).and_then(|frame| scope.realtime.send(frame));
            if let Err(dropped) = sent {
                bridge.drop_message(dropped.label());
            }
            Applied::Nothing
        }
        BridgeMessage::RealtimeLeave => {
            drop(bridge);
            scope.realtime.leave();
            Applied::Nothing
        }
        BridgeMessage::Replay { after, id } => {
            drop(bridge);
            if let Some(app) = scope.app.as_ref() {
                crate::webxdc::replay_open_view(
                    app,
                    &scope.state,
                    scope.account,
                    &scope.instance,
                    after,
                    id,
                );
            }
            Applied::Nothing
        }
        BridgeMessage::SendToChat {
            id,
            text,
            name,
            size,
            data,
        } => {
            if scope.state.chat_lock_blocks(scope.lock) {
                drop(bridge);
                answer_chat(scope, &id, Some("chat_locked"));
                return Applied::Nothing;
            }
            if !valid_request_id(&id) {
                bridge.drop_message("invalid-request-id");
                return Applied::Nothing;
            }
            // A new draft (not the next piece of a file already arriving) is a person's action:
            // only from a view the person sees, paced, and one at a time.
            if !bridge.chat_drafts.contains_key(&id) {
                if !visible {
                    bridge.drop_message("send-to-chat-hidden");
                    drop(bridge);
                    answer_chat(scope, &id, Some("host_unavailable"));
                    return Applied::Nothing;
                }
                if bridge.drafting {
                    drop(bridge);
                    answer_chat(scope, &id, Some(BUSY_CODE));
                    return Applied::Nothing;
                }
                if !bridge
                    .chat_limiter
                    .take(now, CHAT_RATE_BURST, CHAT_RATE_PER_SECOND, 1.0)
                {
                    bridge.rate_limited += 1;
                    bridge.drop_message("chat-rate-limited");
                    drop(bridge);
                    answer_chat(scope, &id, Some(RATE_LIMITED_CODE));
                    return Applied::Nothing;
                }
            }
            if text.len() > MAX_CHAT_TEXT_BYTES || has_forbidden_control(&text) {
                bridge.drop_message("invalid-chat-text");
                drop(bridge);
                answer_chat(scope, &id, Some("webxdc_send_to_chat_invalid"));
                return Applied::Nothing;
            }
            if name.is_empty() {
                if size != 0 || !data.is_empty() || text.is_empty() {
                    bridge.drop_message("invalid-chat-draft");
                    drop(bridge);
                    answer_chat(scope, &id, Some("webxdc_send_to_chat_invalid"));
                    return Applied::Nothing;
                }
                let target = match scope
                    .state
                    .webxdc_draft_target(scope.account, &scope.instance)
                {
                    Ok(target) => target,
                    Err(error) => {
                        drop(bridge);
                        answer_chat(scope, &id, Some(host_error_code(error)));
                        return Applied::Nothing;
                    }
                };
                bridge.drafting = true;
                drop(bridge);
                deliver_chat_draft(scope, id, target, text, None);
                return Applied::Nothing;
            }
            if name.len() > MAX_CHAT_FILE_NAME_BYTES
                || name.chars().any(char::is_control)
                || size > MAX_CHAT_FILE_BYTES
            {
                bridge.drop_message("invalid-chat-file");
                drop(bridge);
                answer_chat(scope, &id, Some("space_attachment_paste_too_large"));
                return Applied::Nothing;
            }
            let chunk = match BASE64.decode(data.as_bytes()) {
                Ok(chunk) => chunk,
                Err(_) => {
                    bridge.drop_message("invalid-chat-file-data");
                    drop(bridge);
                    answer_chat(scope, &id, Some("webxdc_send_to_chat_invalid"));
                    return Applied::Nothing;
                }
            };
            while bridge.chat_drafts.len() >= MAX_CHAT_DRAFTS
                && !bridge.chat_drafts.contains_key(&id)
            {
                let Some(oldest) = bridge.chat_drafts.keys().next().cloned() else {
                    break;
                };
                bridge.chat_drafts.remove(&oldest);
            }
            let completed = {
                let draft =
                    bridge
                        .chat_drafts
                        .entry(id.clone())
                        .or_insert_with(|| PendingChatDraft {
                            text: text.clone(),
                            name: name.clone(),
                            size,
                            bytes: Vec::new(),
                        });
                if draft.name != name
                    || draft.size != size
                    || draft.bytes.len() as u64 + chunk.len() as u64 > size
                {
                    Some(false)
                } else {
                    draft.bytes.extend_from_slice(&chunk);
                    (draft.bytes.len() as u64 >= size).then_some(true)
                }
            };
            match completed {
                Some(true) => {}
                Some(false) => {
                    bridge.chat_drafts.remove(&id);
                    bridge.drop_message("invalid-chat-file");
                    drop(bridge);
                    answer_chat(scope, &id, Some("webxdc_send_to_chat_invalid"));
                    return Applied::Nothing;
                }
                None => return Applied::Nothing,
            }
            let draft = bridge
                .chat_drafts
                .remove(&id)
                .expect("the completing piece is in the map");
            let target = match scope
                .state
                .webxdc_draft_target(scope.account, &scope.instance)
            {
                Ok(target) => target,
                Err(error) => {
                    drop(bridge);
                    answer_chat(scope, &id, Some(host_error_code(error)));
                    return Applied::Nothing;
                }
            };
            bridge.drafting = true;
            drop(bridge);
            let text = draft.text.clone();
            deliver_chat_draft(scope, id, target, text, Some(draft));
            Applied::Nothing
        }
        BridgeMessage::HostCall { id, method, params } => {
            if !valid_request_id(&id) {
                bridge.drop_message("invalid-request-id");
                return Applied::Nothing;
            }
            if !visible {
                // A hidden view never calls: no background call loops.
                bridge.drop_message("host-call-hidden");
                drop(bridge);
                answer_host_call(scope, &id, Err("host_unavailable"));
                return Applied::Nothing;
            }
            if bridge.host_calls >= MAX_HOST_CALLS {
                drop(bridge);
                answer_host_call(scope, &id, Err("rate_limited"));
                return Applied::Nothing;
            }
            bridge.host_calls += 1;
            drop(bridge);
            start_host_call(scope, id, method, params);
            Applied::Nothing
        }
        BridgeMessage::NotifySchedule {
            id,
            nid,
            at,
            title,
            body,
        } => {
            let paced = notify_paced(&mut bridge, &id, now);
            drop(bridge);
            let Some(paced) = paced else {
                return Applied::Nothing;
            };
            let answer = paced.and_then(|()| {
                notify_schedule(
                    scope,
                    crate::yapp_notify::ScheduleRequest {
                        id: nid,
                        at,
                        title,
                        body,
                    },
                )
            });
            answer_notify(scope, &id, answer.map(|()| Value::Null));
            Applied::Nothing
        }
        BridgeMessage::NotifyCancel { id, nid } => {
            let paced = notify_paced(&mut bridge, &id, now);
            drop(bridge);
            let Some(paced) = paced else {
                return Applied::Nothing;
            };
            let answer = paced.and_then(|()| notify_gate(scope)).map(|()| {
                let removed = scope.state.yapp_notify().change(|document| {
                    let removed = document.cancel(&scope.instance, &nid);
                    (removed, removed)
                });
                Value::Bool(removed)
            });
            answer_notify(scope, &id, answer);
            Applied::Nothing
        }
        BridgeMessage::NotifyList { id } => {
            let paced = notify_paced(&mut bridge, &id, now);
            drop(bridge);
            let Some(paced) = paced else {
                return Applied::Nothing;
            };
            let answer = paced.and_then(|()| notify_gate(scope)).map(|()| {
                let listed = scope
                    .state
                    .yapp_notify()
                    .read(|document| document.list(&scope.instance));
                serde_json::to_value(listed).unwrap_or(Value::Null)
            });
            answer_notify(scope, &id, answer);
            Applied::Nothing
        }
        BridgeMessage::LinkVideo { id, command } => {
            use super::video::{Command, Event, Request};
            if !bridge.link_video
                || !visible
                || scope.state.chat_lock_blocks(scope.lock)
                || !command.valid()
            {
                bridge.drop_message("video-refused");
                return Applied::Nothing;
            }
            let (Some(session), Some(app)) = (bridge.video_session.clone(), scope.app.as_ref())
            else {
                return Applied::Nothing;
            };
            if !bridge.video_limiter.take(now, 16.0, 8.0, 1.0)
                || (matches!(command, Command::Load { .. })
                    && !bridge.video_load_limiter.take(now, 3.0, 0.5, 1.0))
            {
                bridge.rate_limited += 1;
                return Applied::Nothing;
            }
            drop(bridge);
            if matches!(command, Command::Connect {}) {
                answer_view(app, &scope.instance, Event::Ready {}.script());
            } else {
                crate::account_events::emit_account(
                    app,
                    scope.state.event_session_id(),
                    "webxdc-link-video",
                    Request {
                        instance: scope.instance.clone(),
                        session,
                        id,
                        command,
                    },
                );
            }
            Applied::Nothing
        }
        BridgeMessage::ImportAck {
            id,
            index,
            received,
        } => {
            if bridge.importing.as_deref() == Some(id.as_str())
                && bridge
                    .import_ack
                    .as_ref()
                    .is_some_and(|(file, end, _)| (*file, *end) == (index, received))
                && let Some((_, _, ack)) = bridge.import_ack.take()
            {
                let _ = ack.send(());
            }
            Applied::Nothing
        }
        BridgeMessage::ImportFiles {
            id,
            mime_types,
            extensions,
            multiple,
        } => {
            if !valid_request_id(&id) {
                bridge.drop_message("invalid-request-id");
                return Applied::Nothing;
            }
            if mime_types.len() > MAX_IMPORT_FILTERS
                || extensions.len() > MAX_IMPORT_FILTERS
                || !mime_types.iter().all(|value| valid_mime_type(value))
                || !extensions.iter().all(|value| valid_extension(value))
            {
                bridge.drop_message("invalid-import-filter");
                drop(bridge);
                answer_import(scope, &id, Err("webxdc_import_invalid"));
                return Applied::Nothing;
            }
            // A picker is a person's action, as a chat draft is: never under
            // the chat lock, never from a view nobody sees.
            if scope.state.chat_lock_blocks(scope.lock) {
                bridge.drop_message("chat-locked");
                drop(bridge);
                answer_import(scope, &id, Err("chat_locked"));
                return Applied::Nothing;
            }
            if !visible {
                bridge.drop_message("import-hidden");
                drop(bridge);
                answer_import(scope, &id, Err("host_unavailable"));
                return Applied::Nothing;
            }
            if bridge.import_picker_deadline.is_some_and(|end| now >= end) {
                bridge.importing = None;
                bridge.import_picker_deadline = None;
            }
            if bridge.importing.is_some() {
                drop(bridge);
                answer_import(scope, &id, Err(BUSY_CODE));
                return Applied::Nothing;
            }
            if !bridge
                .chat_limiter
                .take(now, CHAT_RATE_BURST, CHAT_RATE_PER_SECOND, 1.0)
            {
                bridge.rate_limited += 1;
                bridge.drop_message("import-rate-limited");
                drop(bridge);
                answer_import(scope, &id, Err(RATE_LIMITED_CODE));
                return Applied::Nothing;
            }
            bridge.importing = Some(id.clone());
            bridge.import_picker_deadline = Some(now + Duration::from_secs(600));
            drop(bridge);
            start_import(scope, id, extensions, mime_types, multiple);
            Applied::Nothing
        }
    }
}

/// A notifications request against its id and pace: `None` drops a request with an invalid id
/// (nothing can answer it), `Some(Err)` answers `rate_limited`.
fn notify_paced(
    bridge: &mut BridgeState,
    id: &str,
    now: Instant,
) -> Option<Result<(), &'static str>> {
    if !valid_request_id(id) {
        bridge.drop_message("invalid-request-id");
        return None;
    }
    if !bridge
        .notify_limiter
        .take(now, NOTIFY_RATE_BURST, NOTIFY_RATE_PER_SECOND, 1.0)
    {
        bridge.rate_limited += 1;
        bridge.drop_message("notify-rate-limited");
        return Some(Err("rate_limited"));
    }
    Some(Ok(()))
}

/// Whether this Yapp may use `webxdc.notifications` now: it declared the permission, the
/// Settings switch is on and the person allowed it. Checked on every call, so a revoke or the
/// switch takes effect in an open view at once.
fn notify_gate(scope: &BridgeScope) -> Result<(), &'static str> {
    use crate::yapp_notify::{PermissionState, Refusal};
    if !scope.yapp.wants_notifications {
        return Err(Refusal::NotGranted.code());
    }
    match scope.state.yapp_notify().read(|document| {
        document.state(
            &scope.yapp.identity,
            &scope.yapp.hash,
            crate::yapp_notify::YappPermission::Notifications,
        )
    }) {
        PermissionState::Granted => Ok(()),
        PermissionState::Off => Err(Refusal::NotificationsOff.code()),
        PermissionState::Denied | PermissionState::Prompt => Err(Refusal::NotGranted.code()),
    }
}

/// One `schedule`: the gate, the chat lock (a locked chat's Yapp writes nothing), then the
/// document's own checks.
fn notify_schedule(
    scope: &BridgeScope,
    request: crate::yapp_notify::ScheduleRequest,
) -> Result<(), &'static str> {
    notify_gate(scope)?;
    if scope.state.chat_lock_blocks(scope.lock) {
        return Err("unavailable");
    }
    let now = hub_core::time::unix_now_ms().map_err(|_| "unavailable")?;
    scope.state.yapp_notify().change(|document| {
        let answer = document
            .schedule(
                request,
                &scope.instance,
                &scope.yapp.identity,
                &scope.yapp.hash,
                &scope.yapp.name,
                &scope.yapp.target,
                now,
            )
            .map_err(crate::yapp_notify::Refusal::code);
        let changed = answer.is_ok();
        (answer, changed)
    })
}

/// The script that settles one `webxdc.notifications` promise: its JSON value, or a code.
fn notify_script(id: &str, answer: Result<&Value, &str>) -> String {
    let id = js::json_for_script(&id.to_owned());
    match answer {
        Ok(value) => format!(
            "window.__webxdcNotificationsResult && window.__webxdcNotificationsResult({id}, true, {});",
            js::json_for_script(value)
        ),
        Err(code) => format!(
            "window.__webxdcNotificationsResult && window.__webxdcNotificationsResult({id}, false, {});",
            js::json_for_script(&code.to_owned())
        ),
    }
}

fn answer_notify(scope: &BridgeScope, id: &str, answer: Result<Value, &str>) {
    if let Some(app) = scope.app.as_ref() {
        let script = notify_script(id, answer.as_ref().map_err(|code| *code));
        answer_view(app, &scope.instance, script);
    }
}

/// Whether the person can see the view now ([`super::view_visible`]).
fn shown(scope: &BridgeScope) -> bool {
    #[cfg(test)]
    if let Some(shown) = tests::SHOWN.with(std::cell::Cell::get) {
        // The real watchdog takes this lock. Detect recursion without hanging the test.
        assert!(scope.bridge.try_lock().is_ok());
        return shown;
    }
    super::view_visible(
        &scope.instance,
        super::main_window_state(scope.app.as_ref()),
    )
}

/// An update's description as one line of plain text: a run of control characters or line
/// breaks is one space, and what is past the bound is cut.
fn one_line(summary: &str) -> String {
    let mut line = String::with_capacity(summary.len().min(MAX_SUMMARY_BYTES));
    let mut gap = false;
    for character in summary.chars() {
        if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') {
            gap = true;
            continue;
        }
        let space = usize::from(gap && !line.is_empty());
        if line.len() + space + character.len_utf8() > MAX_SUMMARY_BYTES {
            break;
        }
        if space == 1 {
            line.push(' ');
        }
        gap = false;
        line.push(character);
    }
    line
}

/// The script that puts `key` back to what the host keeps of it.
fn storage_kept_script(key: &str, kept: Option<&String>) -> String {
    format!(
        "window.__webxdcStorageKept && window.__webxdcStorageKept({}, {});",
        js::json_for_script(&key),
        js::json_for_script(&kept)
    )
}

/// Debounce the encrypted row. Every change bumps a generation; only the first
/// change spawns the view's one worker, which waits for 250 ms of quiet and
/// saves the map as it is then. A change during the debounce resets the wait; a
/// change during the save loops once more, and so does a failed save, after a rest.
fn schedule_save(scope: &BridgeScope) {
    scope.save.generation.fetch_add(1, Ordering::SeqCst);
    if scope.save.pending.swap(true, Ordering::SeqCst) {
        return;
    }
    let row = StorageRow {
        save: Arc::clone(&scope.save),
        bridge: Arc::clone(&scope.bridge),
        state: Arc::clone(&scope.state),
        key: Arc::clone(&scope.key),
        account: scope.account,
        instance: scope.instance.clone(),
    };
    let task = save_worker(row);
    // An account task: it starts through the account's runtime, so an account
    // switch aborts it and the drain never waits on its `DesktopState` handle.
    match scope.app.as_ref().and_then(account_host::current_runtime) {
        Some(runtime) => runtime.spawn("webxdc-storage-save", task),
        #[cfg(test)]
        None => {
            // The bridge's pure unit tests run without an app or account host.
            tokio::spawn(task);
        }
        #[cfg(not(test))]
        None => {
            // No open account: nothing may write its store; allow a later retry.
            drop(task);
            scope.save.pending.store(false, Ordering::SeqCst);
        }
    }
}

/// The one debounced save task of a view.
async fn save_worker(row: StorageRow) {
    let save = Arc::clone(&row.save);
    let mut failures = 0_u32;
    loop {
        // Debounce: sleep until 250 ms pass with no newer generation, but never
        // longer than `SAVE_MAX_WAIT`, so constant writes cannot starve the row.
        let mut target = save.generation.load(Ordering::SeqCst);
        let started = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(SAVE_DEBOUNCE).await;
            let current = save.generation.load(Ordering::SeqCst);
            if current == target || started.elapsed() >= SAVE_MAX_WAIT {
                break;
            }
            target = current;
        }
        #[cfg(test)]
        {
            let gate = save
                .before_save
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some(gate) = gate {
                gate.acquire()
                    .await
                    .expect("the save gate is open")
                    .forget();
            }
        }
        let write = row.clone();
        match tokio::task::spawn_blocking(move || write.write()).await {
            Ok(Ok(RowSave::Retired)) => return,
            Ok(Ok(RowSave::Saved)) => failures = 0,
            Ok(Err(_)) | Err(_) => {
                tracing::warn!("mini app storage could not be saved yet");
                let rest = SAVE_RETRY
                    .saturating_mul(1 << failures.min(6))
                    .min(SAVE_RETRY_MAX);
                failures = failures.saturating_add(1);
                tokio::time::sleep(rest).await;
                continue;
            }
        }
        // A change after the release starts a worker of its own; one before it is seen here.
        save.pending.store(false, Ordering::SeqCst);
        let saved = save
            .row
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .saved;
        if save.generation.load(Ordering::SeqCst) == saved
            || save.pending.swap(true, Ordering::SeqCst)
        {
            return;
        }
    }
}

fn has_forbidden_control(text: &str) -> bool {
    text.chars()
        .any(|character| character.is_control() && !matches!(character, '\t' | '\n' | '\r'))
}

fn valid_request_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_extension(value: &str) -> bool {
    let Some(extension) = value.strip_prefix('.') else {
        return false;
    };
    !extension.is_empty()
        && extension.len() <= 16
        && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn valid_mime_type(value: &str) -> bool {
    let Some((kind, subtype)) = value.split_once('/') else {
        return false;
    };
    !kind.is_empty()
        && !subtype.is_empty()
        && value.len() <= 100
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'+' | b'-' | b'*')
        })
}

fn host_error_code(error: WebxdcHostError) -> &'static str {
    match error {
        WebxdcHostError::NoChat => "webxdc_draft_no_chat",
        _ => "webxdc_unavailable",
    }
}

fn chat_answer_script(id: &str, error: Option<&str>) -> String {
    let id = js::json_for_script(&id.to_owned());
    let error = error.map_or_else(
        || "null".to_owned(),
        |error| js::json_for_script(&error.to_owned()),
    );
    format!("window.__webxdcSendToChatResult && window.__webxdcSendToChatResult({id}, {error});")
}

/// An `importFiles` answer without files: the person cancelled (an empty list), or the refusal the
/// app's promise rejects with. Picked files are streamed ([`deliver_import`]).
pub(crate) fn import_answer_script(id: &str, answer: Result<(), &str>) -> String {
    let error = answer.err().map_or_else(
        || "null".to_owned(),
        |code| js::json_for_script(&code.to_owned()),
    );
    format!(
        "window.__webxdcImportFilesResult && window.__webxdcImportFilesResult({}, {error});",
        js::json_for_script(&id.to_owned())
    )
}

/// Tell the app view an answer, in a task of the account's runtime. With no
/// view there is nobody to tell.
fn answer_view(app: &AppHandle, instance: &str, script: String) {
    let Some(runtime) = account_host::current_runtime(app) else {
        return;
    };
    let app = app.clone();
    let instance = instance.to_owned();
    runtime.spawn("webxdc-bridge-answer", async move {
        let _ = crate::webxdc::runner::evaluate_in_view(&app, instance, script).await;
    });
}

/// The most `webxdc.host.call` requests one view keeps waiting.
const MAX_HOST_CALLS: usize = 16;

/// The script that settles one `webxdc.host.call` promise: its JSON result, or a code of the
/// closed set.
fn host_call_script(id: &str, answer: Result<&Value, &str>) -> String {
    let id = js::json_for_script(&id.to_owned());
    match answer {
        Ok(value) => format!(
            "window.__webxdcHostCallResult && window.__webxdcHostCallResult({id}, true, {});",
            js::json_for_script(value)
        ),
        Err(code) => format!(
            "window.__webxdcHostCallResult && window.__webxdcHostCallResult({id}, false, {});",
            js::json_for_script(&code.to_owned())
        ),
    }
}

fn answer_host_call(scope: &BridgeScope, id: &str, answer: Result<&Value, &str>) {
    if let Some(app) = scope.app.as_ref() {
        answer_view(app, &scope.instance, host_call_script(id, answer));
    }
}

/// Runs one host call in the account's runtime and settles the page's promise.
fn start_host_call(scope: &BridgeScope, id: String, method: String, params: String) {
    let Some(app) = scope.app.clone() else {
        lock_bridge(&scope.bridge).host_calls -= 1;
        return;
    };
    let Some(runtime) = account_host::current_runtime(&app) else {
        lock_bridge(&scope.bridge).host_calls -= 1;
        return;
    };
    let state = Arc::clone(&scope.state);
    let bridge = Arc::clone(&scope.bridge);
    let account = scope.account;
    let instance = scope.instance.clone();
    let blocked = state.chat_lock_blocks(scope.lock);
    runtime.spawn("webxdc-host-call", async move {
        let answer = match hub_app::webxdc::decode_instance_hex(&instance) {
            Some(_) if blocked => Err("host_unavailable"),
            Some(decoded) => {
                state
                    .webxdc_host_call(account, decoded, method, params)
                    .await
            }
            None => Err("host_unavailable"),
        };
        {
            let mut held = lock_bridge(&bridge);
            held.host_calls = held.host_calls.saturating_sub(1);
        }
        let script = host_call_script(&id, answer.as_ref().map_err(|code| *code));
        answer_now(&app, instance, script).await;
    });
}

fn answer_chat(scope: &BridgeScope, id: &str, error: Option<&str>) {
    if let Some(app) = scope.app.as_ref() {
        answer_view(app, &scope.instance, chat_answer_script(id, error));
    }
}

fn answer_import(scope: &BridgeScope, id: &str, answer: Result<(), &str>) {
    if let Some(app) = scope.app.as_ref() {
        answer_view(app, &scope.instance, import_answer_script(id, answer));
    }
}

/// Emit the draft for the frontend composer, and stage a file first when the
/// app attached one. The app's promise settles only after both the backend
/// selection (for a file) and the draft event are placed.
fn deliver_chat_draft(
    scope: &BridgeScope,
    id: String,
    target: WebxdcDraftTarget,
    text: String,
    file: Option<PendingChatDraft>,
) {
    let bridge = Arc::clone(&scope.bridge);
    let Some(app) = scope.app.clone() else {
        lock_bridge(&bridge).drafting = false;
        return;
    };
    let instance = scope.instance.clone();
    let target_dto = WebxdcDraftTargetDto::of(&target);
    let Some(runtime) = account_host::current_runtime(&app) else {
        lock_bridge(&bridge).drafting = false;
        return;
    };
    let state = Arc::clone(&scope.state);
    runtime.spawn("webxdc-send-to-chat", async move {
        // The next draft may start once this one is placed or refused, whichever way it ends.
        let _done = DraftDone(Arc::clone(&bridge));
        let selection = match file {
            None => None,
            Some(file) => {
                let pasted_target = match &target {
                    WebxdcDraftTarget::Dm(peer) => PastedTarget::Dm {
                        peer_account_id: peer.clone(),
                    },
                    WebxdcDraftTarget::Space {
                        space_id,
                        channel_id,
                    } => PastedTarget::Space {
                        space_id: space_id.clone(),
                        channel_id: channel_id.clone(),
                    },
                };
                let piece = PastedPiece::webxdc(pasted_target, file.name, file.size, None);
                match state.stage_pasted(piece, &file.bytes) {
                    Ok(PasteProgress::Done { selection }) => Some(selection),
                    Ok(PasteProgress::Partial { .. }) => {
                        answer_view(
                            &app,
                            &instance,
                            chat_answer_script(&id, Some("webxdc_send_to_chat_invalid")),
                        );
                        return;
                    }
                    Err(error) => {
                        let code = CommandError::from(error).code().to_owned();
                        answer_view(&app, &instance, chat_answer_script(&id, Some(&code)));
                        return;
                    }
                }
            }
        };
        crate::account_events::emit_account(
            &app,
            state.event_session_id(),
            CHAT_DRAFT_EVENT,
            WebxdcDraftEvent {
                instance: instance.clone(),
                target: target_dto,
                text,
                selection,
            },
        );
        answer_view(&app, &instance, chat_answer_script(&id, None));
    });
}

/// Clears the one-draft-at-a-time mark when a draft task ends.
struct DraftDone(Arc<Mutex<BridgeState>>);

impl Drop for DraftDone {
    fn drop(&mut self) {
        lock_bridge(&self.0).drafting = false;
    }
}

/// The request the main window shows on a phone, where the person picks the files.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportRequestEvent {
    pub(crate) instance: String,
    pub(crate) id: String,
    /// The `accept` value of the system file input: extensions and MIME types.
    pub(crate) accept: Vec<String>,
    pub(crate) multiple: bool,
    pub(crate) max_files: usize,
    pub(crate) max_file_bytes: u64,
    pub(crate) max_total_bytes: u64,
}

fn start_import(
    scope: &BridgeScope,
    id: String,
    extensions: Vec<String>,
    mime_types: Vec<String>,
    multiple: bool,
) {
    let bridge = Arc::clone(&scope.bridge);
    let Some(app) = scope.app.clone() else {
        lock_bridge(&bridge).take_import(&id);
        answer_import(scope, &id, Err("host_unavailable"));
        return;
    };
    let instance = scope.instance.clone();
    if cfg!(any(target_os = "android", target_os = "ios")) {
        // A phone has no native picker the host can open from here: the main window shows the
        // request and the system file input there, the one the composers use for attachments.
        let mut accept = extensions;
        accept.extend(mime_types);
        crate::account_events::emit_account(
            &app,
            scope.state.event_session_id(),
            IMPORT_REQUEST_EVENT,
            ImportRequestEvent {
                instance,
                id,
                accept,
                multiple,
                max_files: MAX_IMPORT_FILES,
                max_file_bytes: MAX_IMPORT_FILE_BYTES,
                max_total_bytes: MAX_IMPORT_TOTAL_BYTES,
            },
        );
        return;
    }
    let Some(runtime) = account_host::current_runtime(&app) else {
        lock_bridge(&bridge).take_import(&id);
        answer_import(scope, &id, Err("host_unavailable"));
        return;
    };
    let extensions = import_extension_filter(&extensions, &mime_types);
    runtime.spawn("webxdc-import-files", async move {
        let picker_app = app.clone();
        let picked = tokio::task::spawn_blocking(move || {
            pick_import_files(&picker_app, &extensions, multiple)
        })
        .await
        .unwrap_or(Err("webxdc_import_failed"));
        // A view that was closed or replaced meanwhile no longer waits for this answer.
        if !lock_bridge(&bridge).start_delivery(&id) {
            return;
        }
        deliver_import(&app, &instance, &id, picked, &bridge).await;
        lock_bridge(&bridge).take_import(&id);
    });
}

/// Hands the open view what was picked for its request `id`: the files in pieces, an empty list
/// for a cancelled pick, or a refusal.
pub(crate) async fn deliver_import(
    app: &AppHandle,
    instance: &str,
    id: &str,
    picked: Result<Vec<PickedFile>, &'static str>,
    bridge: &Mutex<BridgeState>,
) {
    let delivery = async {
        match picked {
            Ok(files) if !files.is_empty() => {
                stream_import(app, instance, id, &files, bridge).await;
            }
            // A cancelled pick is an empty list; a refusal rejects the app's promise.
            Ok(_) => {
                answer_now(app, instance.to_owned(), import_answer_script(id, Ok(()))).await;
            }
            Err(code) => {
                answer_now(
                    app,
                    instance.to_owned(),
                    import_answer_script(id, Err(code)),
                )
                .await;
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(600), delivery)
        .await
        .is_err()
    {
        let _ = tokio::time::timeout(
            Duration::from_secs(5),
            answer_now(
                app,
                instance.to_owned(),
                import_end_script(id, Some("webxdc_import_failed")),
            ),
        )
        .await;
    }
}

async fn answer_now(app: &AppHandle, instance: String, script: String) {
    let _ = crate::webxdc::runner::evaluate_in_view(app, instance, script).await;
}

/// One pick: its name, its bytes and the size it had when it was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PickedFile {
    pub(crate) name: String,
    pub(crate) source: PickedSource,
    pub(crate) size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PickedSource {
    /// A desktop pick, read from its file piece by piece.
    #[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
    Path(std::path::PathBuf),
    /// A phone's pick, as the main window read it.
    Bytes(Vec<u8>),
}

impl PickedSource {
    async fn open(&self) -> std::io::Result<Box<dyn tokio::io::AsyncRead + Send + Unpin + '_>> {
        Ok(match self {
            Self::Path(path) => Box::new(tokio::fs::File::open(path).await?),
            Self::Bytes(bytes) => Box::new(bytes.as_slice()),
        })
    }
}

/// The script that starts a streamed answer: the files' names and sizes.
pub(crate) fn import_begin_script(id: &str, files: &[PickedFile]) -> String {
    let files: Vec<Value> = files
        .iter()
        .map(|file| serde_json::json!({ "name": file.name, "size": file.size }))
        .collect();
    format!(
        "window.__webxdcImportBegin && window.__webxdcImportBegin({}, {});",
        js::json_for_script(&id.to_owned()),
        js::json_for_script(&files)
    )
}

/// The script that hands the view one piece of file `index`.
pub(crate) fn import_chunk_script(id: &str, index: usize, bytes: &[u8]) -> String {
    format!(
        "window.__webxdcImportChunk && window.__webxdcImportChunk({}, {index}, \"{}\");",
        js::json_for_script(&id.to_owned()),
        BASE64.encode(bytes)
    )
}

/// The script that ends a streamed answer: the files are complete, or `error` says why not.
pub(crate) fn import_end_script(id: &str, error: Option<&str>) -> String {
    let error = error.map_or_else(
        || "null".to_owned(),
        |error| js::json_for_script(&error.to_owned()),
    );
    format!(
        "window.__webxdcImportEnd && window.__webxdcImportEnd({}, {error});",
        js::json_for_script(&id.to_owned())
    )
}

/// Streams `files` into the view, a chunk at a time, each written only after the view took the
/// last: memory stays one chunk whatever the files weigh. A file that changed size since it was
/// checked, or a read that fails, ends the answer with a refusal; a view that went away ends it
/// quietly.
async fn stream_import(
    app: &AppHandle,
    instance: &str,
    id: &str,
    files: &[PickedFile],
    bridge: &Mutex<BridgeState>,
) {
    use tokio::io::AsyncReadExt;

    let evaluate =
        |script: String| crate::webxdc::runner::evaluate_in_view(app, instance.to_owned(), script);
    if evaluate(import_begin_script(id, files)).await.is_err() {
        let _ = evaluate(import_end_script(id, Some("webxdc_import_failed"))).await;
        return;
    }
    let mut buffer = vec![0_u8; IMPORT_CHUNK_BYTES];
    for (index, file) in files.iter().enumerate() {
        let Ok(mut reader) = file.source.open().await else {
            let _ = evaluate(import_end_script(id, Some("webxdc_import_failed"))).await;
            return;
        };
        let mut sent = 0_u64;
        loop {
            let read = match reader.read(&mut buffer).await {
                Ok(0) => break,
                Ok(read) => read,
                Err(_) => {
                    let _ = evaluate(import_end_script(id, Some("webxdc_import_failed"))).await;
                    return;
                }
            };
            sent += read as u64;
            if sent > file.size {
                let _ = evaluate(import_end_script(id, Some("webxdc_import_failed"))).await;
                return;
            }
            let (ack, consumed) = tokio::sync::oneshot::channel();
            {
                let mut state = lock_bridge(bridge);
                if state.importing.as_deref() != Some(id) {
                    return;
                }
                state.import_ack = Some((index, sent, ack));
            }
            let delivered = tokio::time::timeout(Duration::from_secs(30), async {
                evaluate(import_chunk_script(id, index, &buffer[..read]))
                    .await
                    .ok()?;
                consumed.await.ok()
            })
            .await;
            if !matches!(delivered, Ok(Some(()))) {
                let _ = evaluate(import_end_script(id, Some("webxdc_import_failed"))).await;
                return;
            }
        }
        if sent != file.size {
            let _ = evaluate(import_end_script(id, Some("webxdc_import_failed"))).await;
            return;
        }
    }
    let _ = evaluate(import_end_script(id, None)).await;
}

/// The files a person picked on a phone, checked against the same bounds as the desktop picker.
pub(crate) fn checked_import(
    files: Vec<(String, Vec<u8>)>,
) -> Result<Vec<PickedFile>, &'static str> {
    if files.len() > MAX_IMPORT_FILES {
        return Err("webxdc_import_too_many");
    }
    let mut total = 0_u64;
    for (name, bytes) in &files {
        if name.is_empty()
            || name.len() > MAX_CHAT_FILE_NAME_BYTES
            || name.chars().any(char::is_control)
        {
            return Err("webxdc_import_invalid");
        }
        let size = bytes.len() as u64;
        if size > MAX_IMPORT_FILE_BYTES {
            return Err("webxdc_import_too_large");
        }
        total = total.saturating_add(size);
        if total > MAX_IMPORT_TOTAL_BYTES {
            return Err("webxdc_import_too_large");
        }
    }
    Ok(files
        .into_iter()
        .map(|(name, bytes)| PickedFile {
            name,
            size: bytes.len() as u64,
            source: PickedSource::Bytes(bytes),
        })
        .collect())
}

/// The native pickers filter by extension. The app's explicit extensions come
/// first; common MIME types add their usual extensions, so a Yapp that asks
/// for `text/calendar` still sees `.ics` files. An unknown MIME type adds
/// nothing rather than hiding the person's files.
fn import_extension_filter(extensions: &[String], mime_types: &[String]) -> Vec<String> {
    let mut filter: Vec<String> = extensions
        .iter()
        .filter_map(|extension| extension.strip_prefix('.'))
        .map(str::to_owned)
        .collect();
    for mime in mime_types {
        let mapped: &[&str] = match mime.as_str() {
            "text/calendar" => &["ics"],
            "text/plain" => &["txt", "md"],
            "application/pdf" => &["pdf"],
            "application/zip" => &["zip"],
            "application/json" => &["json"],
            "image/*" => &["png", "jpg", "jpeg", "gif", "webp", "svg"],
            "audio/*" => &["mp3", "wav", "ogg", "m4a"],
            "video/*" => &["mp4", "webm", "mov"],
            _ => &[],
        };
        for extension in mapped {
            if !filter.iter().any(|held| held == extension) {
                filter.push((*extension).to_owned());
            }
        }
    }
    filter
}

/// The system file picker. A cancelled pick is an empty list; a pick past the bounds is a
/// refusal the app can tell apart from a cancel.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn pick_import_files(
    app: &AppHandle,
    extensions: &[String],
    multiple: bool,
) -> Result<Vec<PickedFile>, &'static str> {
    use tauri_plugin_dialog::DialogExt;

    let extensions: Vec<&str> = extensions.iter().map(String::as_str).collect();
    let mut builder = app.dialog().file();
    if !extensions.is_empty() {
        builder = builder.add_filter("Files", &extensions);
    }
    let picked = if multiple {
        builder.blocking_pick_files()
    } else {
        builder.blocking_pick_file().map(|path| vec![path])
    };
    let Some(picked) = picked else {
        return Ok(Vec::new());
    };
    let paths = picked
        .into_iter()
        .map(|path| path.into_path().map_err(|_| "webxdc_import_failed"))
        .collect::<Result<Vec<_>, _>>()?;
    check_import_paths(
        &paths,
        MAX_DESKTOP_IMPORT_FILE_BYTES,
        MAX_DESKTOP_IMPORT_TOTAL_BYTES,
    )
}

/// Checks picked files against the bounds by their metadata, before a byte is read: each a
/// regular file with a usable name, within `max_file` and, all together, `max_total`. The
/// stream then reads no more than the size checked here.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn check_import_paths(
    paths: &[std::path::PathBuf],
    max_file: u64,
    max_total: u64,
) -> Result<Vec<PickedFile>, &'static str> {
    if paths.len() > MAX_IMPORT_FILES {
        return Err("webxdc_import_too_many");
    }
    let mut picked = Vec::with_capacity(paths.len());
    let mut total = 0_u64;
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty() && name.len() <= MAX_CHAT_FILE_NAME_BYTES)
            .ok_or("webxdc_import_invalid")?
            .to_owned();
        let metadata = std::fs::metadata(path).map_err(|_| "webxdc_import_failed")?;
        if !metadata.is_file() {
            return Err("webxdc_import_invalid");
        }
        if metadata.len() > max_file {
            return Err("webxdc_import_too_large");
        }
        total = total.saturating_add(metadata.len());
        if total > max_total {
            return Err("webxdc_import_too_large");
        }
        picked.push(PickedFile {
            name,
            source: PickedSource::Path(path.clone()),
            size: metadata.len(),
        });
    }
    Ok(picked)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn pick_import_files(
    _app: &AppHandle,
    _extensions: &[String],
    _multiple: bool,
) -> Result<Vec<PickedFile>, &'static str> {
    // Never reached: a phone answers through the main window (`IMPORT_REQUEST_EVENT`).
    Err("webxdc_import_failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_store::{WebxdcInstance, WebxdcPlace};

    thread_local! {
        /// Whether a test's view counts as seen; unset, the real window decides.
        pub(super) static SHOWN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    }

    /// Makes this thread's views count as seen or not until dropped.
    struct ShownForTest;

    impl ShownForTest {
        fn set(shown: bool) -> Self {
            SHOWN.with(|cell| cell.set(Some(shown)));
            Self
        }
    }

    impl Drop for ShownForTest {
        fn drop(&mut self) {
            SHOWN.with(|cell| cell.set(None));
        }
    }

    /// The test instance's DM peer.
    const TEST_PEER: AccountId = AccountId::from_bytes([8; 32]);

    fn bridge() -> Arc<Mutex<BridgeState>> {
        Arc::new(Mutex::new(BridgeState::default()))
    }

    fn scope_with_state(
        state: Arc<crate::state::DesktopState>,
        bridge: Arc<Mutex<BridgeState>>,
        can_write: bool,
    ) -> BridgeScope {
        let account = AccountId::from_bytes([7; 32]);
        let peer = TEST_PEER;
        let salt = [9; 32];
        let instance = hub_core::webxdc::dm_instance_id(account, peer, &salt);
        let key = Arc::new(WebxdcStorageKey::for_device(
            &hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
        ));
        state
            .store_for_test()
            .webxdc_state()
            .insert_instance(
                &key,
                &WebxdcInstance {
                    account,
                    instance,
                    created_by: account,
                    place: WebxdcPlace::Dm {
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
        BridgeScope {
            account,
            instance: hub_app::webxdc::encode_instance_hex(&instance),
            lock: hub_store::ChatLockTarget::dm(peer),
            can_write,
            bundle_hash: [0x15; 32],
            key,
            state,
            app: None,
            bridge,
            save: Arc::new(SaveSchedule::default()),
            realtime: Arc::new(RealtimeLink::default()),
            yapp: Arc::new(crate::webxdc::reminders::YappFacts {
                identity: TEST_IDENTITY.to_owned(),
                hash: TEST_HASH.to_owned(),
                name: "Test app".to_owned(),
                wants_notifications: true,
                target: crate::yapp_notify::ReminderTarget::Direct {
                    peer_account_id: crate::state::encode_id(peer.as_bytes()),
                    message: crate::state::encode_id(&[0x12; 16]),
                },
            }),
        }
    }

    const TEST_HASH: &str = "1515151515151515151515151515151515151515151515151515151515151515";
    const TEST_IDENTITY: &str =
        "hash:1515151515151515151515151515151515151515151515151515151515151515";

    fn schedule_message(nid: &str, at: f64) -> BridgeMessage {
        BridgeMessage::NotifySchedule {
            id: "1".repeat(32),
            nid: nid.to_owned(),
            at,
            title: "Board games".to_owned(),
            body: "Sat 17:00".to_owned(),
        }
    }

    fn in_an_hour() -> f64 {
        #[allow(
            clippy::cast_precision_loss,
            reason = "a Unix ms time is far below 2^53"
        )]
        let at = (hub_core::time::unix_now_ms().unwrap() + 3_600_000) as f64;
        at
    }

    fn pending(scope: &BridgeScope) -> Vec<crate::yapp_notify::ListedReminder> {
        scope
            .state
            .yapp_notify()
            .read(|document| document.list(&scope.instance))
    }

    fn answer(scope: &BridgeScope, allow: bool) {
        scope.state.yapp_notify().change(|document| {
            document.answer(
                TEST_IDENTITY,
                TEST_HASH,
                crate::yapp_notify::YappPermission::Notifications,
                allow,
            );
            ((), true)
        });
    }

    #[test]
    fn notifications_need_the_grant_and_the_settings_switch() {
        let (scope, _directory) = scope(bridge(), true);
        // Never asked: refused with the stable code, nothing kept.
        assert_eq!(
            notify_schedule(
                &scope,
                crate::yapp_notify::ScheduleRequest {
                    id: "r".to_owned(),
                    at: in_an_hour(),
                    title: "t".to_owned(),
                    body: String::new(),
                },
            ),
            Err("not_granted")
        );
        apply_at(&scope, schedule_message("r1", in_an_hour()), Instant::now());
        assert!(pending(&scope).is_empty());
        // Granted: kept, listed, cancelled.
        answer(&scope, true);
        assert_eq!(
            notify_schedule(
                &scope,
                crate::yapp_notify::ScheduleRequest {
                    id: "r0".to_owned(),
                    at: in_an_hour(),
                    title: "t".to_owned(),
                    body: String::new(),
                },
            ),
            Ok(())
        );
        assert!(scope.state.yapp_notify().change(|document| {
            let removed = document.cancel(&scope.instance, "r0");
            (removed, removed)
        }));
        apply_at(&scope, schedule_message("r1", in_an_hour()), Instant::now());
        apply_at(&scope, schedule_message("r2", in_an_hour()), Instant::now());
        assert_eq!(pending(&scope).len(), 2);
        apply_at(
            &scope,
            BridgeMessage::NotifyCancel {
                id: "2".repeat(32),
                nid: "r2".to_owned(),
            },
            Instant::now(),
        );
        assert_eq!(pending(&scope).len(), 1);
        // The switch off: refused as off, the reminder kept.
        scope.state.yapp_notify().change(|document| {
            document.set_enabled(false, 0);
            ((), true)
        });
        assert_eq!(notify_gate(&scope), Err("notifications_off"));
        assert_eq!(pending(&scope).len(), 1);
        scope.state.yapp_notify().change(|document| {
            document.set_enabled(true, 0);
            ((), true)
        });
        // A revoke takes effect in the open view at once and deletes the waiting reminder.
        answer(&scope, false);
        assert!(pending(&scope).is_empty());
        assert_eq!(notify_gate(&scope), Err("not_granted"));
    }

    #[test]
    fn a_yapp_that_did_not_declare_notifications_never_gets_them() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        let mut scope = scope_with_state(state, bridge(), true);
        answer(&scope, true);
        let mut facts = (*scope.yapp).clone();
        facts.wants_notifications = false;
        scope.yapp = Arc::new(facts);
        assert_eq!(notify_gate(&scope), Err("not_granted"));
        apply_at(&scope, schedule_message("r1", in_an_hour()), Instant::now());
        assert!(pending(&scope).is_empty());
    }

    #[test]
    fn notification_messages_are_closed_shapes_and_paced() {
        let (scope, _directory) = scope(bridge(), true);
        answer(&scope, true);
        let now = Instant::now();
        // A flood past the pace is refused without touching the file.
        for index in 0..40 {
            apply_at(
                &scope,
                schedule_message(&format!("r{index}"), in_an_hour()),
                now,
            );
        }
        assert_eq!(pending(&scope).len(), 16);
        assert_eq!(
            lock_bridge(&scope.bridge).last_dropped,
            "notify-rate-limited"
        );
        // An extra field is not a message.
        let value = serde_json::json!({"type": "notify-list", "id": "x", "extra": 1});
        assert!(!has_only_fields(&value, "notify-list"));
        let value = serde_json::json!({"type": "notify-schedule", "id": "x", "nid": "r", "at": 1, "title": "t", "body": "b"});
        assert!(has_only_fields(&value, "notify-schedule"));
        assert!(
            notify_script("x", Err("too_many"))
                .contains("__webxdcNotificationsResult(\"x\", false, \"too_many\")")
        );
    }

    fn scope(bridge: Arc<Mutex<BridgeState>>, can_write: bool) -> (BridgeScope, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        let scope = scope_with_state(state, bridge, can_write);
        (scope, directory)
    }

    fn apply_at(scope: &BridgeScope, message: BridgeMessage, now: Instant) -> Applied {
        apply(scope, message, now)
    }

    /// A view in a hidden or minimized main window, or one whose window state cannot be read,
    /// never counts as visible.
    #[test]
    fn a_minimized_or_hidden_main_window_hides_its_view() {
        let instance = "00".repeat(16);
        assert!(super::super::window_shown(Some((true, false))));
        for window in [
            None,
            Some((false, false)),
            Some((true, true)),
            Some((false, true)),
        ] {
            assert!(!super::super::window_shown(window), "{window:?}");
            assert!(!super::super::view_visible(&instance, window), "{window:?}");
        }
    }

    /// A view nobody can see (here: none is open) starts no host call, however many it asks.
    #[test]
    fn a_hidden_view_starts_no_host_call() {
        let bridge = Arc::new(Mutex::new(BridgeState::default()));
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        for index in 0..100_u32 {
            let applied = apply_at(
                &scope,
                BridgeMessage::HostCall {
                    id: format!("{index:032x}"),
                    method: "score.get".to_owned(),
                    params: "null".to_owned(),
                },
                Instant::now(),
            );
            assert_eq!(applied, Applied::Nothing);
        }
        let held = lock_bridge(&bridge);
        assert_eq!(held.host_calls, 0);
        assert_eq!(held.dropped, 100);
        assert_eq!(held.last_dropped, "host-call-hidden");
    }

    fn page_message(body: &str) -> Request<String> {
        Request::builder()
            .uri("xdc://localhost/index.html")
            .body(body.to_owned())
            .unwrap()
    }

    /// Hostile audit YI-1: the page's `export-state` pieces reach the compaction wait through
    /// the real IPC path (`handle`), not only through `piece()`; an extra field still drops it.
    #[test]
    fn export_state_pieces_reach_the_compaction_wait_through_the_bridge() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let (id, mut receiver) = super::super::bridge_durability::begin(&scope.instance);
        handle(
            &scope,
            page_message(&format!(
                r#"{{"type":"export-state","id":{id},"seq":0,"last":false,"data":"{{\"a\":"}}"#
            )),
        );
        handle(
            &scope,
            page_message(&format!(
                r#"{{"type":"export-state","id":{id},"seq":1,"last":true,"data":"1}}"}}"#
            )),
        );
        assert_eq!(receiver.try_recv().unwrap(), Ok(b"{\"a\":1}".to_vec()));
        assert_eq!(lock_bridge(&bridge).dropped, 0);

        let (id, mut receiver) = super::super::bridge_durability::begin(&scope.instance);
        handle(
            &scope,
            page_message(&format!(
                r#"{{"type":"export-state","id":{id},"seq":0,"last":true,"data":"","missing":true}}"#
            )),
        );
        assert_eq!(
            receiver.try_recv().unwrap(),
            Err(super::super::bridge_durability::ExportRefusal::Unsupported)
        );

        handle(
            &scope,
            page_message(&format!(
                r#"{{"type":"export-state","id":{id},"seq":0,"last":true,"data":"","extra":1}}"#
            )),
        );
        assert_eq!(lock_bridge(&bridge).last_dropped, "unknown-field");
    }

    fn update(payload: &str) -> BridgeMessage {
        BridgeMessage::SendUpdate {
            payload: serde_json::from_str(payload).unwrap(),
            summary: "note".to_owned(),
            checkpoint: false,
        }
    }

    #[test]
    fn send_to_chat_accepts_text_and_a_complete_file_and_refuses_bad_shapes() {
        let _shown = ShownForTest::set(true);
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let id = "a".repeat(32);
        assert_eq!(
            apply_at(
                &scope,
                BridgeMessage::SendToChat {
                    id: id.clone(),
                    text: "hello".to_owned(),
                    name: String::new(),
                    size: 0,
                    data: String::new(),
                },
                Instant::now()
            ),
            Applied::Nothing
        );
        assert_eq!(
            apply_at(
                &scope,
                BridgeMessage::SendToChat {
                    id: id.clone(),
                    text: String::new(),
                    name: "hello.txt".to_owned(),
                    size: 5,
                    data: BASE64.encode(b"hello"),
                },
                Instant::now()
            ),
            Applied::Nothing
        );
        {
            let bridge = lock_bridge(&bridge);
            assert_eq!(bridge.dropped, 0);
            assert!(bridge.chat_drafts.is_empty());
        }
        assert_eq!(
            apply_at(
                &scope,
                BridgeMessage::SendToChat {
                    id: "b".repeat(32),
                    text: String::new(),
                    name: "too-big.txt".to_owned(),
                    size: MAX_CHAT_FILE_BYTES + 1,
                    data: String::new(),
                },
                Instant::now()
            ),
            Applied::Nothing
        );
        assert_eq!(lock_bridge(&bridge).chat_drafts.len(), 0);
        let message: Value = serde_json::from_str(
            r#"{"type":"send-to-chat","id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","text":"hi"}"#,
        )
        .unwrap();
        assert!(has_only_fields(&message, "send-to-chat"));
        let message: Value = serde_json::from_str(
            r#"{"type":"import-files","id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","extensions":[".ics"],"mimeTypes":["text/calendar"],"multiple":true}"#,
        )
        .unwrap();
        assert!(has_only_fields(&message, "import-files"));
        assert!(!has_only_fields(
            &serde_json::json!({"type":"import-files","id":"x","path":"C:/secret"}),
            "import-files"
        ));
    }

    #[test]
    fn import_filters_are_the_shape_the_system_picker_takes() {
        for valid in [".ics", ".png", ".tar"] {
            assert!(valid_extension(valid), "{valid}");
        }
        for refused in ["ics", ".", ".png/evil", "", ".pn g"] {
            assert!(!valid_extension(refused), "{refused:?}");
        }
        for valid in ["text/calendar", "image/png", "application/vnd+json"] {
            assert!(valid_mime_type(valid), "{valid}");
        }
        for refused in ["text", "text/", "/plain", "text/plain\n"] {
            assert!(!valid_mime_type(refused), "{refused:?}");
        }
        assert!(!valid_request_id("not-a-request"));
        assert!(valid_request_id(&"a".repeat(32)));
        assert_eq!(
            import_extension_filter(
                &[".ics".to_owned()],
                &["text/calendar".to_owned(), "image/*".to_owned()]
            ),
            ["ics", "png", "jpg", "jpeg", "gif", "webp", "svg"]
        );
    }

    #[test]
    fn the_three_kinds_are_accepted_and_unknown_kinds_are_not_messages() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        assert_eq!(
            apply_at(&scope, update(r#"{"n":1}"#), Instant::now()),
            Applied::Nothing
        );
        assert_eq!(
            apply_at(
                &scope,
                BridgeMessage::Storage {
                    op: StorageOperation::Set,
                    key: "k".to_owned(),
                    value: "v".to_owned(),
                },
                Instant::now()
            ),
            Applied::Storage
        );
        assert_eq!(
            apply_at(&scope, BridgeMessage::Heartbeat, Instant::now()),
            Applied::Nothing
        );
        {
            let bridge = lock_bridge(&bridge);
            assert_eq!(bridge.messages, 3);
            assert_eq!(bridge.storage["k"], "v");
            assert_eq!(bridge.heartbeats, 1);
            assert_eq!(bridge.dropped, 0);
        }
        // Unknown kinds never deserialize into BridgeMessage; unknown fields are
        // refused by `has_only_fields` before deserialization.
        assert!(serde_json::from_str::<BridgeMessage>(r#"{"type":"result","probe":"x"}"#).is_err());
        let stale: Value =
            serde_json::from_str(r#"{"type":"storage","op":"set","area":"local"}"#).unwrap();
        assert!(!has_only_fields(&stale, "storage"));
    }

    #[test]
    fn a_read_only_instance_refuses_updates_but_keeps_storage() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), false);
        apply_at(&scope, update(r#"{"n":1}"#), Instant::now());
        apply_at(
            &scope,
            BridgeMessage::Storage {
                op: StorageOperation::Set,
                key: "k".to_owned(),
                value: "v".to_owned(),
            },
            Instant::now(),
        );
        let bridge = lock_bridge(&bridge);
        assert!(bridge.storage["k"] == "v");
        assert_eq!(bridge.last_dropped, "read-only");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_locked_chat_refuses_the_apps_updates() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        state.create_account().await.unwrap();
        let bridge = bridge();
        let scope = scope_with_state(Arc::clone(&state), Arc::clone(&bridge), true);
        state.chat_lock_set_session_for_test(true);
        state
            .chat_lock_set(
                &format!("dm:{}", crate::state::encode_id(TEST_PEER.as_bytes())),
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

        apply_at(&scope, update(r#"{"n":1}"#), Instant::now());

        let bridge = lock_bridge(&bridge);
        assert_eq!(bridge.last_dropped, "chat-locked");
        assert_eq!(bridge.messages, 1);
    }

    /// Note 33, S7: under the chat lock the app joins no realtime session and
    /// sends nothing on one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_locked_chat_joins_no_realtime_session() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        state.create_account().await.unwrap();
        let bridge = bridge();
        let scope = scope_with_state(Arc::clone(&state), Arc::clone(&bridge), true);
        state.chat_lock_set_session_for_test(true);
        state
            .chat_lock_set(
                &format!("dm:{}", crate::state::encode_id(TEST_PEER.as_bytes())),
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

        apply_at(&scope, BridgeMessage::RealtimeJoin, Instant::now());
        assert_eq!(lock_bridge(&bridge).last_dropped, "chat-locked");
        assert!(!scope.realtime.is_live());
        apply_at(
            &scope,
            BridgeMessage::RealtimeSend {
                data: "aGk=".to_owned(),
            },
            Instant::now(),
        );
        let bridge = lock_bridge(&bridge);
        assert_eq!(bridge.last_dropped, "chat-locked");
        assert_eq!(bridge.dropped, 2);
    }

    fn import_files(id: &str) -> BridgeMessage {
        BridgeMessage::ImportFiles {
            id: id.to_owned(),
            mime_types: Vec::new(),
            extensions: vec![".txt".to_owned()],
            multiple: false,
        }
    }

    #[test]
    fn forged_video_commands_require_the_archive_capability() {
        let (scope, _directory) = scope(bridge(), true);
        let _shown = ShownForTest::set(true);
        let message = BridgeMessage::LinkVideo {
            id: 1,
            command: super::super::video::Command::Play {},
        };
        apply_at(&scope, message, Instant::now());
        assert_eq!(lock_bridge(&scope.bridge).last_dropped, "video-refused");
    }

    #[test]
    fn picker_checks_visibility_outside_the_bridge_lock() {
        let (scope, _directory) = scope(bridge(), true);
        let _shown = ShownForTest::set(false);
        apply_at(&scope, import_files(&"a".repeat(32)), Instant::now());
        assert_eq!(lock_bridge(&scope.bridge).last_dropped, "import-hidden");
    }

    /// Under the chat lock the app opens no file picker, as it sends nothing
    /// to the chat.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_locked_chat_opens_no_import_picker() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        state.create_account().await.unwrap();
        let bridge = bridge();
        let scope = scope_with_state(Arc::clone(&state), Arc::clone(&bridge), true);
        state.chat_lock_set_session_for_test(true);
        state
            .chat_lock_set(
                &format!("dm:{}", crate::state::encode_id(TEST_PEER.as_bytes())),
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

        let _shown = ShownForTest::set(true);
        apply_at(&scope, import_files(&"c".repeat(32)), Instant::now());
        let bridge = lock_bridge(&bridge);
        assert_eq!(bridge.last_dropped, "chat-locked");
        assert_eq!(bridge.dropped, 1);
        assert!(bridge.importing.is_none());
    }

    /// A view nobody can see places no chat draft and opens no file picker:
    /// both are a person's action.
    #[test]
    fn a_hidden_view_sends_nothing_to_chat_and_opens_no_picker() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        apply_at(
            &scope,
            BridgeMessage::SendToChat {
                id: "a".repeat(32),
                text: "hello".to_owned(),
                name: String::new(),
                size: 0,
                data: String::new(),
            },
            Instant::now(),
        );
        assert_eq!(lock_bridge(&bridge).last_dropped, "send-to-chat-hidden");
        apply_at(&scope, import_files(&"b".repeat(32)), Instant::now());
        let held = lock_bridge(&bridge);
        assert_eq!(held.last_dropped, "import-hidden");
        assert_eq!(held.dropped, 2);
        assert!(held.importing.is_none());
        assert!(!held.drafting);
    }

    /// Note 33, S7: the realtime kinds take only their own fields; a send
    /// without a joined channel, from a read-only member, or over the webxdc
    /// size is dropped.
    #[test]
    fn realtime_messages_are_closed_and_dropped_without_a_channel() {
        assert!(has_only_fields(
            &serde_json::json!({"type":"realtime-send","data":"aGk="}),
            "realtime-send"
        ));
        assert!(!has_only_fields(
            &serde_json::json!({"type":"realtime-send","data":"aGk=","to":"x"}),
            "realtime-send"
        ));
        assert!(has_only_fields(
            &serde_json::json!({"type":"realtime-join"}),
            "realtime-join"
        ));
        assert!(!has_only_fields(
            &serde_json::json!({"type":"realtime-leave","instance":"x"}),
            "realtime-leave"
        ));
        let joined = bridge();
        let (writer, _directory) = scope(Arc::clone(&joined), true);
        let send = |data: String| BridgeMessage::RealtimeSend { data };
        apply_at(&writer, send("aGk=".to_owned()), Instant::now());
        assert_eq!(lock_bridge(&joined).last_dropped, "realtime-not-joined");
        let oversized = data_encoding::BASE64.encode(&vec![0; 128_001]);
        apply_at(&writer, send(oversized), Instant::now());
        assert_eq!(lock_bridge(&joined).last_dropped, "realtime-too-large");
        // Without an app handle there is no network: the join is refused.
        apply_at(&writer, BridgeMessage::RealtimeJoin, Instant::now());
        assert_eq!(lock_bridge(&joined).last_dropped, "realtime-unavailable");
        apply_at(&writer, BridgeMessage::RealtimeLeave, Instant::now());

        let read_only = bridge();
        let (reader, _read_directory) = scope(Arc::clone(&read_only), false);
        apply_at(&reader, send("aGk=".to_owned()), Instant::now());
        assert_eq!(lock_bridge(&read_only).last_dropped, "read-only");
    }

    #[test]
    fn update_payloads_are_capped_at_the_standard_size() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let payload = format!(r#"{{"text":"{}"}}"#, "x".repeat(MAX_UPDATE_BYTES));
        assert_eq!(
            apply_at(&scope, update(&payload), Instant::now()),
            Applied::Nothing
        );
        let bridge = lock_bridge(&bridge);
        assert_eq!(bridge.last_dropped, "update-too-large");
    }

    #[test]
    fn storage_keys_values_and_the_quota_are_enforced() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let set = |key: &str, value: &str| BridgeMessage::Storage {
            op: StorageOperation::Set,
            key: key.to_owned(),
            value: value.to_owned(),
        };
        apply_at(
            &scope,
            set(&"k".repeat(MAX_STORAGE_KEY_BYTES + 1), "v"),
            Instant::now(),
        );
        assert_eq!(lock_bridge(&bridge).last_dropped, "invalid-key");
        apply_at(
            &scope,
            set("k", &"v".repeat(MAX_STORAGE_VALUE_BYTES + 1)),
            Instant::now(),
        );
        assert_eq!(lock_bridge(&bridge).last_dropped, "invalid-value");
        let value = "x".repeat(MAX_STORAGE_VALUE_BYTES);
        for index in 0..81 {
            apply_at(&scope, set(&format!("k{index}"), &value), Instant::now());
        }
        assert_eq!(lock_bridge(&bridge).last_dropped, "storage-quota");
        assert!(
            lock_bridge(&bridge).storage_bytes()
                <= crate::state::webxdc::WEBXDC_STORAGE_QUOTA_BYTES
        );
    }

    /// What the page's API accepted is the host's at once: a whole burst is kept in order when
    /// its page closes right after, whatever its pace.
    #[test]
    fn a_burst_past_the_pace_outlives_its_page_in_order() {
        let (scope, _directory) = scope(bridge(), true);
        let now = Instant::now();
        for index in 0..21 {
            apply_at(&scope, update(&format!(r#"{{"n":{index}}}"#)), now);
        }
        apply_at(
            &scope,
            BridgeMessage::SendUpdate {
                payload: serde_json::json!({"n": 21}),
                summary: String::new(),
                checkpoint: true,
            },
            now,
        );
        assert_eq!(lock_bridge(&scope.bridge).dropped, 0);
        // The page is gone; only the account's state and its store are left.
        scope.state.yapp_store_accepted().unwrap();
        let instance = hub_app::webxdc::decode_instance_hex(&scope.instance).unwrap();
        let store = scope.state.store_for_test();
        for index in 0..=21 {
            let waiting = store
                .webxdc_state()
                .next_accepted_update(&scope.key, scope.account, &instance)
                .unwrap()
                .expect("every accepted update waits");
            assert_eq!(waiting.update.payload, format!(r#"{{"n":{index}}}"#));
            assert_eq!(waiting.update.checkpoint, index == 21);
            store
                .webxdc_state()
                .remove_accepted_update(scope.account, &instance, waiting.seq)
                .unwrap();
        }
    }

    #[test]
    fn a_description_becomes_one_line_and_never_costs_the_update() {
        assert_eq!(one_line("two\nlines\tand\r\nmore"), "two lines and more");
        assert_eq!(one_line("\n lead"), " lead");
        assert_eq!(one_line("a\u{2028}b\u{85}c\u{0}"), "a b c");
        assert_eq!(one_line(&"\u{20ac}".repeat(2_000)).len(), 3_999);
        let (scope, _directory) = scope(bridge(), true);
        apply_at(
            &scope,
            BridgeMessage::SendUpdate {
                payload: serde_json::json!({"n": 1}),
                summary: "moved\nthe \u{7}queen".to_owned(),
                checkpoint: false,
            },
            Instant::now(),
        );
        scope.state.yapp_store_accepted().unwrap();
        let instance = hub_app::webxdc::decode_instance_hex(&scope.instance).unwrap();
        let waiting = scope
            .state
            .store_for_test()
            .webxdc_state()
            .next_accepted_update(&scope.key, scope.account, &instance)
            .unwrap()
            .expect("the update is kept");
        assert_eq!(waiting.update.summary, "moved the  queen");
    }

    fn set(key: &str, value: &str) -> BridgeMessage {
        BridgeMessage::Storage {
            op: StorageOperation::Set,
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }

    fn storage_row(scope: &BridgeScope) -> StorageRow {
        StorageRow {
            save: Arc::clone(&scope.save),
            bridge: Arc::clone(&scope.bridge),
            state: Arc::clone(&scope.state),
            key: Arc::clone(&scope.key),
            account: scope.account,
            instance: scope.instance.clone(),
        }
    }

    fn stored(scope: &BridgeScope) -> Option<BTreeMap<String, String>> {
        scope
            .state
            .webxdc_storage_local_for_test(scope.account, &scope.instance, &scope.key)
            .unwrap()
    }

    /// The writer of a closed view is ended: a save that waited behind its debounce writes
    /// nothing after the data was deleted, nor over what a newer view wrote.
    #[tokio::test(start_paused = true)]
    async fn a_late_save_of_a_closed_view_writes_nothing() {
        for newer_view in [false, true] {
            let (scope, _directory) = scope(bridge(), true);
            let gate = Arc::new(tokio::sync::Semaphore::new(0));
            *scope.save.before_save.lock().unwrap() = Some(Arc::clone(&gate));
            lock_bridge(&scope.bridge)
                .storage
                .insert("k".to_owned(), "old".to_owned());
            scope.save.generation.fetch_add(1, Ordering::SeqCst);
            scope.save.pending.store(true, Ordering::SeqCst);
            let worker = tokio::spawn(save_worker(storage_row(&scope)));
            // Past its debounce the save waits just before its write.
            tokio::time::sleep(SAVE_DEBOUNCE * 2).await;
            assert!(storage_row(&scope).close(), "the close writes the last map");
            assert_eq!(stored(&scope).unwrap()["k"], "old");
            scope
                .state
                .store_for_test()
                .webxdc_storage()
                .delete(scope.account, &scope.instance)
                .unwrap();
            if newer_view {
                let newer = BTreeMap::from([("k".to_owned(), "new".to_owned())]);
                scope
                    .state
                    .webxdc_storage_save(scope.account, &scope.instance, &scope.key, &newer)
                    .unwrap();
            }
            gate.add_permits(1);
            worker.await.unwrap();
            assert_eq!(
                stored(&scope).map(|local| local["k"].clone()),
                newer_view.then(|| "new".to_owned())
            );
        }
    }

    /// A save that failed leaves the map unsaved: the next try writes it.
    #[test]
    fn a_failed_save_is_tried_again() {
        let (scope, _directory) = scope(bridge(), true);
        lock_bridge(&scope.bridge)
            .storage
            .insert("k".to_owned(), "v".repeat(64));
        scope.save.generation.fetch_add(1, Ordering::SeqCst);
        // The quota stands in for a store that refuses the row for now.
        let quota = |bytes| {
            scope
                .state
                .answer_yapp_storage_quota(&[0x15; 32], bytes)
                .unwrap();
        };
        quota(8);
        assert!(storage_row(&scope).write().is_err());
        assert!(stored(&scope).is_none());
        quota(1024);
        assert_eq!(storage_row(&scope).write().unwrap(), RowSave::Saved);
        assert_eq!(stored(&scope).unwrap()["k"], "v".repeat(64));
    }

    /// A key counts once when its value is replaced, so a full map still takes a value of the
    /// same size; an empty key is a key as in any `localStorage`.
    #[test]
    fn a_replacement_at_the_quota_is_kept_and_one_byte_more_is_not() {
        let (scope, _directory) = scope(bridge(), true);
        scope
            .state
            .answer_yapp_storage_quota(&[0x15; 32], 1024)
            .unwrap();
        let now = Instant::now();
        assert_eq!(
            apply_at(&scope, set("k", &"a".repeat(1023)), now),
            Applied::Storage
        );
        assert_eq!(
            apply_at(&scope, set("k", &"b".repeat(1023)), now),
            Applied::Storage
        );
        assert_eq!(
            apply_at(&scope, set("k", &"c".repeat(1024)), now),
            Applied::Nothing
        );
        assert_eq!(lock_bridge(&scope.bridge).last_dropped, "storage-quota");
        assert_eq!(lock_bridge(&scope.bridge).storage["k"], "b".repeat(1023));
        assert!(storage_kept_script("k", Some(&"b".to_owned())).ends_with("(\"k\", \"b\");"));
        assert!(storage_kept_script("k", None).ends_with("(\"k\", null);"));
        assert_eq!(apply_at(&scope, set("k", ""), now), Applied::Storage);
        assert_eq!(apply_at(&scope, set("", "v"), now), Applied::Storage);
    }

    #[test]
    fn every_delivered_update_carries_the_host_sender_and_order() {
        use hub_app::webxdc::{WebxdcDeliveredUpdate, WebxdcSeenUpdate, WebxdcSender};
        let update = WebxdcDeliveredUpdate {
            serial: 7,
            max_serial: 9,
            payload: br#"{"n":1}"#.to_vec(),
            summary: "note".to_owned(),
            sender: WebxdcSender {
                addr: "a".repeat(64),
                device: "b".repeat(64),
            },
            sequence: 7,
            seen: vec![WebxdcSeenUpdate {
                addr: "c".repeat(64),
                device: "d".repeat(64),
                sequence: 3,
            }],
            carry: false,
        };
        let delivered = DeliveredUpdate::from_stored(&update).unwrap();
        assert_eq!(delivered.serial, 7);
        assert_eq!(delivered.max_serial, 9);
        assert_eq!(delivered.yappers.sender.addr, "a".repeat(64));
        assert_eq!(delivered.yappers.sequence, 7);
        assert_eq!(delivered.yappers.seen[0].sequence, 3);
        let script = BridgeState::delivery_script(&delivered, 1);
        assert!(script.starts_with("window.__webxdcReceiveUpdate("));
        assert!(script.contains("\"yappers\""));
        assert!(script.contains("\"sender\""));
        assert!(
            !script.contains("\"carry\""),
            "no carry mark on an ordinary update"
        );
        let carry = DeliveredUpdate::from_stored(&WebxdcDeliveredUpdate {
            carry: true,
            ..update
        })
        .unwrap();
        assert!(BridgeState::delivery_script(&carry, 1).contains("\"carry\":true"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ten_thousand_storage_messages_take_one_snapshot_and_save_the_last_state() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let set = |value: &str| BridgeMessage::Storage {
            op: StorageOperation::Set,
            key: "key".to_owned(),
            value: value.to_owned(),
        };
        for index in 0..10_000 {
            apply_at(&scope, set(&index.to_string()), Instant::now());
            schedule_save(&scope);
        }
        let expected = lock_bridge(&bridge).storage.clone();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saved = None;
        while Instant::now() < deadline {
            saved = scope
                .state
                .webxdc_storage_local_for_test(scope.account, &scope.instance, &scope.key)
                .unwrap();
            if saved.as_ref() == Some(&expected) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            scope.save.snapshots.load(Ordering::SeqCst) > 0,
            "the save worker never ran"
        );
        assert_eq!(
            saved.as_ref(),
            Some(&expected),
            "the last state must be saved"
        );
        assert!(
            scope.save.snapshots.load(Ordering::SeqCst) <= 2,
            "a burst must not clone the map per message, snapshots={}",
            scope.save.snapshots.load(Ordering::SeqCst)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn constant_writes_still_reach_the_row_within_the_max_wait() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        // One write every 100 ms keeps the 250 ms debounce from ever settling.
        let started = Instant::now();
        let mut index = 0_u64;
        while started.elapsed() < SAVE_MAX_WAIT + Duration::from_millis(1_500) {
            apply_at(
                &scope,
                BridgeMessage::Storage {
                    op: StorageOperation::Set,
                    key: "key".to_owned(),
                    value: index.to_string(),
                },
                Instant::now(),
            );
            schedule_save(&scope);
            index += 1;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            scope.save.snapshots.load(Ordering::SeqCst) >= 1,
            "a page that never stops writing must still be saved"
        );
        assert!(
            scope
                .state
                .webxdc_storage_local_for_test(scope.account, &scope.instance, &scope.key)
                .unwrap()
                .is_some(),
            "the row must exist while the writes continue"
        );
    }

    #[test]
    fn a_forged_tauri_message_is_not_a_bridge_kind() {
        for body in [
            r#"{"cmd":"get_desktop_build_provenance","callback":1,"payload":{}}"#,
            r#"{"__TAURI_INVOKE_KEY__":"spike-no-key"}"#,
            r#"{"type":"send-update","payload":{},"cmd":"get_desktop_build_provenance"}"#,
        ] {
            let value: Value = serde_json::from_str(body).unwrap();
            let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
            assert!(
                serde_json::from_str::<BridgeMessage>(body).is_err()
                    || !has_only_fields(&value, kind),
                "{body} must not be a bridge message"
            );
        }
        assert!(has_only_fields(
            &serde_json::json!({"type":"heartbeat"}),
            "heartbeat"
        ));
        assert!(!has_only_fields(
            &serde_json::json!({"type":"heartbeat","cmd":"x"}),
            "heartbeat"
        ));
    }

    /// Review item 8: the delivery script built from a stored row carries the
    /// instance's keyed digests only; no raw account or device id of the author,
    /// the peer or the causal set ever reaches the page.
    #[test]
    fn a_delivered_update_never_carries_raw_account_or_device_ids() {
        let (scope, _directory) = scope(bridge(), true);
        let author_device = hub_core::ids::DeviceId::from_bytes([0x21; 32]);
        let instance = hub_app::webxdc::decode_instance_hex(&scope.instance).unwrap();
        let store = scope.state.store_for_test();
        let first = store
            .webxdc_state()
            .append_update(
                &scope.key,
                scope.account,
                &instance,
                TEST_PEER,
                author_device,
                1,
                br#"{"vote":"yes"}"#.to_vec(),
                "voted".to_owned(),
                Vec::new(),
                1_000,
                Some(1_000),
            )
            .unwrap();
        assert!(matches!(
            first,
            hub_store::WebxdcUpdateOutcome::Inserted { .. }
        ));
        let seen = hub_core::webxdc::WebxdcSeen {
            account: TEST_PEER,
            device: author_device,
            serial: 1,
        };
        store
            .webxdc_state()
            .append_update(
                &scope.key,
                scope.account,
                &instance,
                TEST_PEER,
                author_device,
                2,
                br#"{"vote":"no"}"#.to_vec(),
                String::new(),
                vec![seen],
                1_100,
                Some(1_100),
            )
            .unwrap();
        let stored = scope
            .state
            .webxdc_updates_after(scope.account, &scope.instance, &scope.key, 0, 8)
            .unwrap();
        assert_eq!(stored.len(), 2);
        let raw = [
            crate::state::encode_id(scope.account.as_bytes()),
            crate::state::encode_id(TEST_PEER.as_bytes()),
            crate::state::encode_id(author_device.as_bytes()),
        ];
        for update in &stored {
            let script =
                BridgeState::delivery_script(&DeliveredUpdate::from_stored(update).unwrap(), 1);
            for id in &raw {
                assert!(!script.contains(id.as_str()), "a raw id reached the page");
            }
            assert!(
                script.contains(&update.sender.addr),
                "the keyed sender is there"
            );
        }
        assert!(
            stored[1]
                .seen
                .iter()
                .all(|entry| !raw.contains(&entry.addr))
        );
    }

    #[test]
    fn import_file_over_limit_is_refused_before_read() {
        let directory = tempfile::tempdir().unwrap();
        let huge = directory.path().join("huge.mov");
        // Its size is past the bound, and nothing of it is ever read.
        std::fs::File::create(&huge)
            .unwrap()
            .set_len(1_001)
            .unwrap();
        assert_eq!(
            check_import_paths(std::slice::from_ref(&huge), 1_000, 4_000),
            Err("webxdc_import_too_large")
        );
        let small = directory.path().join("note.txt");
        std::fs::write(&small, b"hello").unwrap();
        assert_eq!(
            check_import_paths(std::slice::from_ref(&small), 1_000, 4_000).unwrap(),
            vec![PickedFile {
                name: "note.txt".to_owned(),
                source: PickedSource::Path(small.clone()),
                size: 5,
            }]
        );
        // Three files under the per-file bound but past the total are refused by their sizes too.
        let parts: Vec<_> = (0..3)
            .map(|index| {
                let path = directory.path().join(format!("part{index}.bin"));
                std::fs::File::create(&path)
                    .unwrap()
                    .set_len(1_000)
                    .unwrap();
                path
            })
            .collect();
        assert_eq!(
            check_import_paths(&parts, 1_000, 2_500),
            Err("webxdc_import_too_large")
        );
        // A folder is not a file.
        assert_eq!(
            check_import_paths(&[directory.path().to_path_buf()], 1_000, 4_000),
            Err("webxdc_import_invalid")
        );
        // The desktop bounds take a film of several gigabytes; a phone's stay small.
        const _: () = assert!(MAX_DESKTOP_IMPORT_FILE_BYTES >= 8 * 1024 * 1024 * 1024);
        const _: () = assert!(MAX_IMPORT_FILE_BYTES <= 32 * 1024 * 1024);
    }

    /// Yapps round C: a desktop pick reaches the view in pieces, each a script of its own, so
    /// neither side ever holds the whole file.
    #[test]
    fn delivery_rejects_a_second_answer_until_the_first_is_finished() {
        let mut state = BridgeState {
            importing: Some("pick".into()),
            import_picker_deadline: Some(Instant::now() + Duration::from_secs(600)),
            ..BridgeState::default()
        };
        assert!(state.start_delivery("pick"));
        assert!(!state.start_delivery("pick"));
        assert!(state.importing.is_some());
        assert!(state.take_import("pick"));
        assert!(state.importing.is_none());
        state.importing = Some("late".into());
        state.import_picker_deadline = Some(Instant::now());
        assert!(!state.start_delivery("late"));
        assert!(state.importing.is_none());
    }

    #[test]
    fn only_the_current_file_and_offset_release_the_import() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let id = "c".repeat(32);
        let (send, mut recv) = tokio::sync::oneshot::channel();
        lock_bridge(&bridge).importing = Some(id.clone());
        lock_bridge(&bridge).import_ack = Some((0, 4, send));
        for received in [3, 4] {
            apply_at(
                &scope,
                BridgeMessage::ImportAck {
                    id: id.clone(),
                    index: 0,
                    received,
                },
                Instant::now(),
            );
            assert_eq!(recv.try_recv().is_ok(), received == 4);
        }
        assert!(lock_bridge(&bridge).take_import(&id));
    }

    #[test]
    fn a_streamed_import_is_a_begin_bounded_chunks_and_an_end() {
        let file = PickedFile {
            name: "film \"one\".mp4".to_owned(),
            source: PickedSource::Path(std::path::PathBuf::from("film.mp4")),
            size: 3,
        };
        let begin = import_begin_script("abc", std::slice::from_ref(&file));
        assert!(begin.starts_with("window.__webxdcImportBegin && window.__webxdcImportBegin("));
        assert!(begin.contains("\"size\":3"));
        assert!(
            !begin.contains("film.mp4\""),
            "the path never reaches the view"
        );
        let chunk = import_chunk_script("abc", 0, b"hey");
        assert!(chunk.ends_with("(\"abc\", 0, \"aGV5\");"));
        assert!(
            import_chunk_script("abc", 0, &vec![7; IMPORT_CHUNK_BYTES]).len()
                < IMPORT_CHUNK_BYTES * 4 / 3 + 200
        );
        assert!(import_end_script("abc", None).ends_with("(\"abc\", null);"));
        assert!(
            import_end_script("abc", Some("webxdc_import_failed"))
                .ends_with("(\"abc\", \"webxdc_import_failed\");")
        );
    }

    #[test]
    fn a_bridge_flood_is_bounded_for_that_yapp_alone() {
        let now = Instant::now();
        let mut flooding = BridgeState::default();
        let admitted = (0..100_000).filter(|_| flooding.admit(now, 64)).count();
        assert_eq!(admitted, INTAKE_BURST_MESSAGES as usize);
        assert_eq!(flooding.flooded, 100_000 - INTAKE_BURST_MESSAGES as u64);
        // Bytes are bounded too: 1 MiB messages stop at the byte burst, long before the count.
        let mut heavy = BridgeState::default();
        let admitted = (0..1_000).filter(|_| heavy.admit(now, 1024 * 1024)).count();
        assert_eq!(admitted, 48);
        // The pace refills: a second later the flooding Yapp gets its steady share again.
        let later = now + Duration::from_secs(1);
        let refilled = (0..10_000).filter(|_| flooding.admit(later, 64)).count();
        assert_eq!(refilled, INTAKE_MESSAGES_PER_SECOND as usize);
        // Another Yapp's bridge is untouched by the first one's flood.
        let mut other = BridgeState::default();
        assert!(other.admit(later, 64));
    }

    #[test]
    fn a_draft_flood_is_paced_and_answered_with_a_stable_refusal() {
        let _shown = ShownForTest::set(true);
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let now = Instant::now();
        for index in 0..50_u8 {
            let id = format!("{:032x}", index);
            apply_at(
                &scope,
                BridgeMessage::SendToChat {
                    id,
                    text: "spam".to_owned(),
                    name: String::new(),
                    size: 0,
                    data: String::new(),
                },
                now,
            );
        }
        // Four drafts in the burst; the other 46 are refused, not appended.
        assert_eq!(lock_bridge(&bridge).rate_limited, 46);
        // Pickers share the same pace and only one is open at a time.
        lock_bridge(&bridge).importing = Some("c".repeat(32));
        assert!(!lock_bridge(&bridge).take_import(&"d".repeat(32)));
        assert!(lock_bridge(&bridge).take_import(&"c".repeat(32)));
        assert!(
            !lock_bridge(&bridge).take_import(&"c".repeat(32)),
            "answered once"
        );
    }

    #[test]
    fn an_abandoned_view_lets_go_of_what_its_page_waited_on() {
        let mut state = BridgeState {
            importing: Some("e".repeat(32)),
            drafting: true,
            ..BridgeState::default()
        };
        state.abandon_pending();
        assert!(state.importing.is_none());
        assert!(!state.drafting);
        assert!(state.chat_drafts.is_empty());
    }

    #[test]
    fn a_phone_import_is_checked_against_the_desktop_bounds() {
        assert!(checked_import(vec![("a.txt".to_owned(), b"a".to_vec())]).is_ok());
        assert_eq!(
            checked_import(vec![("a".to_owned(), Vec::new()); MAX_IMPORT_FILES + 1]),
            Err("webxdc_import_too_many")
        );
        assert_eq!(
            checked_import(vec![("bad\u{7}name".to_owned(), Vec::new())]),
            Err("webxdc_import_invalid")
        );
        assert!(import_answer_script("x", Err("webxdc_busy")).contains("\"webxdc_busy\""));
        assert!(import_answer_script("x", Ok(())).ends_with("(\"x\", null);"));
    }

    /// YA-4: what the bridge accepts into the map must be saveable under the same quota.
    #[test]
    fn a_declared_storage_quota_binds_the_bridge_and_the_save_alike() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        // The person agreed to the Yapp's declared 1 KiB (webxdcStore.ts acceptWebxdcQuota).
        scope
            .state
            .answer_yapp_storage_quota(&[0x15; 32], 1024)
            .unwrap();
        let applied = apply_at(
            &scope,
            BridgeMessage::Storage {
                op: StorageOperation::Set,
                key: "k".to_owned(),
                value: "v".repeat(4096),
            },
            Instant::now(),
        );
        let held = lock_bridge(&bridge).storage.clone();
        let saved =
            scope
                .state
                .webxdc_storage_save(scope.account, &scope.instance, &scope.key, &held);
        assert!(
            applied == Applied::Nothing || saved.is_ok(),
            "the bridge kept {} bytes the store refuses to save",
            held.values().map(String::len).sum::<usize>()
        );
    }
}
