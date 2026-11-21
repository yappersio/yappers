//! The closed bridge between one mini app and its host (note 33, S2/S3): three
//! message kinds, bounded bodies, a per-instance token bucket, an ordered
//! outbound queue that authors real updates through the store, and a storage
//! map that persists through the encrypted host row. Nothing here reaches
//! Tauri's command table; wry calls this closure directly.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use hub_app::webxdc::{WebxdcDeliveredUpdate, WebxdcSeenUpdate};
use hub_core::ids::AccountId;
use hub_crypto::WebxdcStorageKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::AppHandle;
use wry::http::Request;

use crate::webxdc::{
    js,
    realtime::{self, RealtimeLink},
};
use crate::{
    account_host,
    state::{DesktopState, webxdc::storage_bytes},
};

/// One bridge body may be 512 KiB: a 64 KiB storage value can grow sixfold
/// under JSON escaping, and an update is capped at 16,000 bytes of payload.
pub(crate) const MAX_BRIDGE_MESSAGE_BYTES: usize = 512 * 1024;
pub(crate) const MAX_UPDATE_BYTES: usize = 16_000;
const MAX_SUMMARY_BYTES: usize = 4_000;
const MAX_STORAGE_KEY_BYTES: usize = 256;
const MAX_STORAGE_VALUE_BYTES: usize = 65_536;
const MAX_DROPPED_LABEL_BYTES: usize = 64;
/// The most sends one view queues while the one worker drains them, so a page
/// that ignores its own pacing cannot grow host memory without bound.
const MAX_QUEUED_SENDS: usize = 200;
/// A burst large enough for normal batch sends, then one update a second.
const RATE_BURST: f64 = 20.0;

/// HUNT-apps-2: the main window event an update the host refused to author sends, so the
/// pane tells the user (a write past the app's pace, a conflict, a lock).
pub(crate) const SEND_REFUSED_EVENT: &str = "webxdc-send-refused";

/// What the pane learns of a refused update: its app and the refusal's command code.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendRefused {
    instance: String,
    code: String,
}
const RATE_PER_SECOND: f64 = 1.0;

/// The bridge's closed message set. An unknown kind or field is a drop.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum BridgeMessage {
    SendUpdate {
        payload: Value,
        #[serde(default)]
        summary: String,
    },
    Storage {
        op: StorageOperation,
        #[serde(default)]
        key: String,
        #[serde(default)]
        value: String,
    },
    Heartbeat,
    /// Note 33, S7: `joinRealtimeChannel()`.
    RealtimeJoin,
    /// Note 33, S7: one channel `send`, its bytes as base64.
    RealtimeSend {
        data: String,
    },
    /// Note 33, S7: the channel's `leave()`.
    RealtimeLeave,
    /// The page's first `setUpdateListener(listener, serial)`: deliver the stored
    /// updates after `after` (cost item, hunt 2026-11-21).
    Replay {
        after: u64,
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
///
/// In an app room in ledger mode (webxdc S6) `ledger.time` is the update's
/// signed time: every member orders the room's updates the same strict way
/// by (`ledger.time`, `sender.addr`, `sender.device`, `sequence`). The host
/// refuses an update whose payload claims a top-level `yappers` field there.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OrderMetadata {
    pub(crate) sender: VerifiedSender,
    pub(crate) sequence: u64,
    pub(crate) seen: Vec<SeenUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ledger: Option<LedgerOrder>,
}

/// Ledger mode's order key beyond the sender and sequence.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LedgerOrder {
    pub(crate) time: u64,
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
                ledger: update.ledger_time_ms.map(|time| LedgerOrder { time }),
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

/// One update the app asked to send, in the order the bridge accepted it.
struct PendingSend {
    payload: Value,
    summary: String,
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
    limiter: RateLimiter,
}

impl BridgeState {
    /// The storage bytes the quota counts.
    pub(crate) fn storage_bytes(&self) -> usize {
        storage_bytes(&self.storage)
    }

    pub(crate) fn drop_message(&mut self, reason: &str) {
        self.dropped += 1;
        self.last_dropped = reason.chars().take(MAX_DROPPED_LABEL_BYTES).collect();
    }

    /// A delivered update as the script `evaluate_script` runs in the app view.
    pub(crate) fn delivery_script(update: &DeliveredUpdate) -> String {
        format!(
            "window.__webxdcReceiveUpdate({});",
            js::json_for_script(update)
        )
    }
}

/// The token bucket: `RATE_BURST` updates at once, then one a second.
#[derive(Default)]
struct RateLimiter {
    tokens: f64,
    last: Option<Instant>,
}

impl RateLimiter {
    fn allow(&mut self, now: Instant) -> bool {
        let tokens = match self.last {
            Some(last) => {
                let elapsed = now.saturating_duration_since(last).as_secs_f64();
                (self.tokens + elapsed * RATE_PER_SECOND).min(RATE_BURST)
            }
            None => RATE_BURST,
        };
        self.last = Some(now);
        if tokens < 1.0 {
            self.tokens = tokens;
            return false;
        }
        self.tokens = tokens - 1.0;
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
    /// Webxdc S6: the app room is in ledger mode, where the `yappers` payload
    /// field is the host's.
    pub(crate) ledger: bool,
    pub(crate) key: Arc<WebxdcStorageKey>,
    pub(crate) state: Arc<DesktopState>,
    /// `None` only in the bridge's pure unit tests, which never consult it.
    pub(crate) app: Option<AppHandle>,
    pub(crate) bridge: Arc<Mutex<BridgeState>>,
    pub(crate) save: Arc<SaveSchedule>,
    pub(crate) sends: Arc<SendQueue>,
    /// Note 33, S7: the view's realtime channel.
    pub(crate) realtime: Arc<RealtimeLink>,
}

/// The ordered outbound updates of one view and the one worker that drains
/// them. A sequence is allocated only when the worker authors the update, so
/// the store order is the page's send order.
#[derive(Default)]
pub(crate) struct SendQueue {
    queue: Mutex<VecDeque<PendingSend>>,
    running: AtomicBool,
}

impl SendQueue {
    fn push(&self, send: PendingSend) -> Result<(), ()> {
        let mut queue = self.queue.lock().map_err(|_| ())?;
        if queue.len() >= MAX_QUEUED_SENDS {
            return Err(());
        }
        queue.push_back(send);
        Ok(())
    }

    fn pop(&self) -> Option<PendingSend> {
        self.queue.lock().ok()?.pop_front()
    }

    fn is_empty(&self) -> bool {
        self.queue
            .lock()
            .map(|queue| queue.is_empty())
            .unwrap_or(true)
    }

    fn start_running(&self) -> bool {
        !self.running.swap(true, Ordering::SeqCst)
    }

    fn stop_running(&self) -> bool {
        self.running.store(false, Ordering::SeqCst);
        // A push between the last `pop` and this store saw `running` true and
        // started no worker: take the queue again if anything is waiting.
        if self.is_empty() {
            return false;
        }
        if !self.running.swap(true, Ordering::SeqCst) {
            return true;
        }
        false
    }
}

/// The one debounced save task an instance may have. `generation` marks every
/// change, `pending` keeps a second task from spawning, and a snapshot is taken
/// only after the debounce, so memory holds at most one copy of the map.
#[derive(Default)]
pub(crate) struct SaveSchedule {
    generation: AtomicU64,
    pending: AtomicBool,
    snapshots: AtomicU64,
}

const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);
/// An app that writes without pause still reaches the row at least this often.
const SAVE_MAX_WAIT: Duration = Duration::from_secs(2);

fn lock_bridge(bridge: &Mutex<BridgeState>) -> MutexGuard<'_, BridgeState> {
    bridge
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One IPC message from the app view. The source must be the xdc document, the
/// body is bounded, and only the three known kinds are parsed.
pub(crate) fn handle(scope: &BridgeScope, request: Request<String>) {
    if !crate::webxdc::is_xdc_url(&request.uri().to_string()) {
        lock_bridge(&scope.bridge).drop_message("foreign-source");
        return;
    }
    if scope
        .app
        .as_ref()
        .is_some_and(|app| account_host::current(app).is_some_and(|state| state.app_ui_locked()))
    {
        lock_bridge(&scope.bridge).drop_message("locked");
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
    if !matches!(
        kind,
        "send-update"
            | "storage"
            | "heartbeat"
            | "realtime-join"
            | "realtime-send"
            | "realtime-leave"
            | "replay"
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
        "send-update" => &["type", "payload", "summary"],
        "storage" => &["type", "op", "key", "value"],
        "heartbeat" | "realtime-join" | "realtime-leave" => &["type"],
        "realtime-send" => &["type", "data"],
        "replay" => &["type", "after"],
        _ => return false,
    };
    object.keys().all(|key| allowed.contains(&key.as_str()))
}

fn apply(scope: &BridgeScope, message: BridgeMessage, now: Instant) -> Applied {
    let mut bridge = lock_bridge(&scope.bridge);
    bridge.messages += 1;
    match message {
        BridgeMessage::SendUpdate { payload, summary } => {
            if !scope.can_write {
                bridge.drop_message("read-only");
                return Applied::Nothing;
            }
            if scope.state.chat_lock_blocks(scope.lock) {
                bridge.drop_message("chat-locked");
                return Applied::Nothing;
            }
            if summary.len() > MAX_SUMMARY_BYTES || summary.chars().any(char::is_control) {
                bridge.drop_message("invalid-summary");
                return Applied::Nothing;
            }
            let encoded = match serde_json::to_string(&payload) {
                Ok(encoded) => encoded,
                Err(_) => {
                    bridge.drop_message("invalid-payload");
                    return Applied::Nothing;
                }
            };
            if encoded.len() > MAX_UPDATE_BYTES {
                bridge.drop_message("update-too-large");
                return Applied::Nothing;
            }
            if scope.ledger
                && payload
                    .as_object()
                    .is_some_and(|object| object.contains_key("yappers"))
            {
                bridge.drop_message("forged-metadata");
                return Applied::Nothing;
            }
            if !bridge.limiter.allow(now) {
                bridge.rate_limited += 1;
                bridge.drop_message("rate-limited");
                return Applied::Nothing;
            }
            match scope.sends.push(PendingSend { payload, summary }) {
                Ok(()) => kick_send_worker(scope),
                Err(()) => bridge.drop_message("update-queue-full"),
            }
            Applied::Nothing
        }
        BridgeMessage::Storage { op, key, value } => {
            if key.len() > MAX_STORAGE_KEY_BYTES {
                bridge.drop_message("invalid-key");
                return Applied::Nothing;
            }
            if value.len() > MAX_STORAGE_VALUE_BYTES {
                bridge.drop_message("invalid-value");
                return Applied::Nothing;
            }
            match op {
                StorageOperation::Set => {
                    if key.is_empty() {
                        bridge.drop_message("invalid-key");
                        return Applied::Nothing;
                    }
                    let replaced = bridge.storage.get(&key).map_or(0, String::len);
                    let next = bridge
                        .storage_bytes()
                        .saturating_sub(replaced)
                        .saturating_add(key.len())
                        .saturating_add(value.len());
                    if next > crate::state::webxdc::WEBXDC_STORAGE_QUOTA_BYTES {
                        bridge.drop_message("storage-quota");
                        return Applied::Nothing;
                    }
                    bridge.storage.insert(key, value);
                }
                StorageOperation::Delete => {
                    if !value.is_empty() {
                        bridge.drop_message("invalid-storage-operation");
                        return Applied::Nothing;
                    }
                    bridge.storage.remove(&key);
                }
                StorageOperation::Clear => {
                    if !key.is_empty() || !value.is_empty() {
                        bridge.drop_message("invalid-storage-operation");
                        return Applied::Nothing;
                    }
                    bridge.storage.clear();
                }
            }
            Applied::Storage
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
        BridgeMessage::Replay { after } => {
            drop(bridge);
            #[cfg(desktop)]
            if let Some(app) = scope.app.as_ref() {
                crate::webxdc::replay_open_view(
                    app,
                    &scope.state,
                    scope.account,
                    &scope.instance,
                    after,
                );
            }
            #[cfg(not(desktop))]
            let _ = after;
            Applied::Nothing
        }
    }
}

/// Start the one send worker if it is not running. The worker authors updates
/// through the store in queue order; the store's notice makes the open view
/// receive its own update on the same path as a peer's.
fn kick_send_worker(scope: &BridgeScope) {
    if !scope.sends.start_running() {
        return;
    }
    let sends = Arc::clone(&scope.sends);
    let state = Arc::clone(&scope.state);
    let instance = scope.instance.clone();
    let key = Arc::clone(&scope.key);
    let app = scope.app.clone();
    let event_app = scope.app.clone();
    let bridge = Arc::clone(&scope.bridge);
    let task = async move {
        loop {
            let Some(send) = sends.pop() else {
                if !sends.stop_running() {
                    return;
                }
                continue;
            };
            let payload = match serde_json::to_string(&send.payload) {
                Ok(payload) => payload,
                Err(_) => continue,
            };
            if let Err(error) = state
                .webxdc_send_update(instance.clone(), &key, payload, send.summary)
                .await
            {
                tracing::warn!(?error, "mini app update could not be sent");
                let code = crate::commands::CommandError::from(error).code().to_owned();
                lock_bridge(&bridge).drop_message(&code);
                if let Some(event_app) = &event_app {
                    crate::account_events::emit_account(
                        event_app,
                        state.event_session_id(),
                        SEND_REFUSED_EVENT,
                        SendRefused {
                            instance: instance.clone(),
                            code,
                        },
                    );
                }
            }
        }
    };
    match app.as_ref().and_then(account_host::current_runtime) {
        Some(runtime) => runtime.spawn("webxdc-update-send", task),
        #[cfg(test)]
        None => {
            // The pure unit tests may run without a runtime; the queue stays
            // for a later worker rather than panicking the test thread.
            if tokio::runtime::Handle::try_current().is_ok() {
                tokio::spawn(task);
            } else {
                scope.sends.stop_running();
            }
        }
        #[cfg(not(test))]
        None => {
            drop(task);
            scope.sends.stop_running();
        }
    }
}

/// Debounce the encrypted row. Every change bumps a generation; only the first
/// change spawns the instance's one worker, which waits for 250 ms of quiet,
/// snapshots the map then, and saves it. A change during the debounce resets
/// the wait; a change during the save loops once more.
fn schedule_save(scope: &BridgeScope) {
    scope.save.generation.fetch_add(1, Ordering::SeqCst);
    if scope.save.pending.swap(true, Ordering::SeqCst) {
        return;
    }
    let save = Arc::clone(&scope.save);
    let bridge = Arc::clone(&scope.bridge);
    let state = Arc::clone(&scope.state);
    let key = Arc::clone(&scope.key);
    let account = scope.account;
    let instance = scope.instance.clone();
    let task = async move {
        save_worker(&save, &bridge, state, key, account, instance).await;
    };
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

/// The one save task. `saved` is the last generation that reached the row.
async fn save_worker(
    save: &SaveSchedule,
    bridge: &Mutex<BridgeState>,
    state: Arc<DesktopState>,
    key: Arc<WebxdcStorageKey>,
    account: AccountId,
    instance: String,
) {
    let mut saved = 0_u64;
    loop {
        // Debounce: sleep until 250 ms pass with no newer generation, but never
        // longer than `SAVE_MAX_WAIT`, so constant writes cannot starve the row.
        let mut target = save.generation.load(Ordering::SeqCst);
        let started = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(SAVE_DEBOUNCE).await;
            let current = save.generation.load(Ordering::SeqCst);
            if current != target && started.elapsed() < SAVE_MAX_WAIT {
                target = current;
                continue;
            }
            target = current;
            break;
        }
        if target == saved {
            save.pending.store(false, Ordering::SeqCst);
            if save.generation.load(Ordering::SeqCst) == saved {
                return;
            }
            // A change raced with the release; continue with this worker
            // unless another one has already taken over.
            if save
                .pending
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return;
            }
            continue;
        }
        // Snapshot only now, after the debounce, and only for the latest
        // generation, so a burst holds one map copy rather than one per message.
        let snapshot = lock_bridge(bridge).storage.clone();
        save.snapshots.fetch_add(1, Ordering::SeqCst);
        let save_state = Arc::clone(&state);
        let save_key = Arc::clone(&key);
        let save_instance = instance.clone();
        let saved_row = tokio::task::spawn_blocking(move || {
            save_state.webxdc_storage_save(account, &save_instance, &save_key, &snapshot)
        })
        .await;
        if !matches!(saved_row, Ok(Ok(()))) {
            tracing::warn!("mini app storage could not be saved");
        }
        saved = target;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_store::{WebxdcInstance, WebxdcPlace};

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
                },
            )
            .unwrap();
        BridgeScope {
            account,
            instance: hub_app::webxdc::encode_instance_hex(&instance),
            lock: hub_store::ChatLockTarget::dm(peer),
            can_write,
            ledger: false,
            key,
            state,
            app: None,
            bridge,
            save: Arc::new(SaveSchedule::default()),
            sends: Arc::new(SendQueue::default()),
            realtime: Arc::new(RealtimeLink::default()),
        }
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

    fn update(payload: &str) -> BridgeMessage {
        BridgeMessage::SendUpdate {
            payload: serde_json::from_str(payload).unwrap(),
            summary: "note".to_owned(),
        }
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

    /// Webxdc S6: in ledger mode an update claiming the host's `yappers` field
    /// is dropped before it is queued; other payloads still go.
    #[test]
    fn a_ledger_room_drops_an_update_that_forges_host_metadata() {
        let bridge = bridge();
        let (mut scope, _directory) = scope(Arc::clone(&bridge), true);
        scope.ledger = true;
        apply_at(
            &scope,
            update(r#"{"points":9,"yappers":{"sender":"x"}}"#),
            Instant::now(),
        );
        assert_eq!(lock_bridge(&bridge).last_dropped, "forged-metadata");
        apply_at(&scope, update(r#"{"points":9}"#), Instant::now());
        assert_eq!(lock_bridge(&bridge).dropped, 1);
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

    #[test]
    fn the_rate_limit_is_a_burst_then_one_a_second() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let start = Instant::now();
        for index in 0..RATE_BURST as usize {
            apply_at(&scope, update(&format!(r#"{{"n":{index}}}"#)), start);
        }
        assert_eq!(
            lock_bridge(&bridge).messages,
            RATE_BURST as u64,
            "the bucket accepts the burst"
        );
        apply_at(&scope, update(r#"{"n":21}"#), start);
        assert_eq!(lock_bridge(&bridge).rate_limited, 1);
        assert_eq!(lock_bridge(&bridge).last_dropped, "rate-limited");
        apply_at(
            &scope,
            update(r#"{"n":22}"#),
            start + Duration::from_secs(1),
        );
        assert_eq!(lock_bridge(&bridge).rate_limited, 1);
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
            ledger_time_ms: None,
        };
        let delivered = DeliveredUpdate::from_stored(&update).unwrap();
        assert_eq!(delivered.serial, 7);
        assert_eq!(delivered.max_serial, 9);
        assert_eq!(delivered.yappers.sender.addr, "a".repeat(64));
        assert_eq!(delivered.yappers.sequence, 7);
        assert_eq!(delivered.yappers.seen[0].sequence, 3);
        let script = BridgeState::delivery_script(&delivered);
        assert!(script.starts_with("window.__webxdcReceiveUpdate("));
        assert!(script.contains("\"yappers\""));
        assert!(script.contains("\"sender\""));
        assert!(
            !script.contains("\"ledger\""),
            "no ledger order outside ledger mode"
        );
        let ledger = DeliveredUpdate::from_stored(&WebxdcDeliveredUpdate {
            ledger_time_ms: Some(1_234),
            ..update
        })
        .unwrap();
        assert!(BridgeState::delivery_script(&ledger).contains("\"ledger\":{\"time\":1234}"));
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
                BridgeState::delivery_script(&DeliveredUpdate::from_stored(update).unwrap());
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
}
