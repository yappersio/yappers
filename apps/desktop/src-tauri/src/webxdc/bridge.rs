//! The closed bridge between one mini app and its host (note 33, S2): exactly
//! three message kinds, bounded bodies, a per-instance token bucket, and a
//! storage map that persists through the encrypted host row. Nothing here
//! reaches Tauri's command table; wry calls this closure directly.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use hub_core::ids::AccountId;
#[cfg(feature = "runtime-e2e")]
use hub_core::ids::DeviceId;
#[cfg(feature = "runtime-e2e")]
use hub_crypto::WebxdcAddressKey;
use hub_crypto::WebxdcStorageKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::AppHandle;
use wry::http::Request;

#[cfg(any(test, feature = "runtime-e2e"))]
use crate::webxdc::js;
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
/// The test double keeps its updates in memory; S3's real store replaces it.
const MAX_MEMORY_UPDATES: usize = 10_000;
/// A burst large enough for normal batch sends, then one update a second.
const RATE_BURST: f64 = 20.0;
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
    serial: u64,
    max_serial: u64,
    yappers: OrderMetadata,
}

/// The bridge's in-memory state. The storage map here is authoritative while
/// the view is open; every change schedules the encrypted row.
#[derive(Default)]
pub(crate) struct BridgeState {
    pub(crate) messages: u64,
    pub(crate) dropped: u64,
    pub(crate) last_dropped: String,
    pub(crate) rate_limited: u64,
    pub(crate) updates: Vec<DeliveredUpdate>,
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

    fn drop_message(&mut self, reason: &str) {
        self.dropped += 1;
        self.last_dropped = reason.chars().take(MAX_DROPPED_LABEL_BYTES).collect();
    }

    /// Apply one accepted update to the memory store.
    fn push_update(&mut self, sender: VerifiedSender, payload: Value, summary: String) -> bool {
        let serial = self.updates.len() as u64 + 1;
        self.push_delivered(sender, serial, payload, summary)
            .is_some()
    }

    /// Append one update with the host-verified author and order.
    fn push_delivered(
        &mut self,
        sender: VerifiedSender,
        sequence: u64,
        payload: Value,
        summary: String,
    ) -> Option<DeliveredUpdate> {
        if self.updates.len() >= MAX_MEMORY_UPDATES {
            return None;
        }
        let serial = self.updates.len() as u64 + 1;
        let info = UpdateInfo {
            serial,
            max_serial: serial,
            document: String::new(),
            summary,
            deletion: false,
        };
        let update = DeliveredUpdate {
            payload,
            info,
            serial,
            max_serial: serial,
            yappers: OrderMetadata {
                sender,
                sequence,
                seen: Vec::new(),
            },
        };
        self.updates.push(update.clone());
        Some(update)
    }

    /// A test-only incoming update with the author metadata the real lane will
    /// verify in S3/S5. Nothing here is a wire identity.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn push_incoming(
        &mut self,
        address_key: &WebxdcAddressKey,
        sender: AccountId,
        device: DeviceId,
        sequence: u64,
        payload: Value,
    ) -> Option<DeliveredUpdate> {
        self.push_delivered(
            VerifiedSender {
                addr: address_key.account_addr(sender),
                device: address_key.device_addr(device),
            },
            sequence,
            payload,
            String::new(),
        )
    }

    /// The payloads the memory store holds, in arrival order.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn payloads(&self) -> Vec<Value> {
        self.updates
            .iter()
            .map(|update| update.payload.clone())
            .collect()
    }

    /// A delivered update as the script `evaluate_script` runs in the app view.
    #[cfg(any(test, feature = "runtime-e2e"))]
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
    pub(crate) self_addr: String,
    pub(crate) device_addr: String,
    pub(crate) instance: String,
    pub(crate) can_write: bool,
    pub(crate) key: Arc<WebxdcStorageKey>,
    pub(crate) state: Arc<DesktopState>,
    /// `None` only in the bridge's pure unit tests, which never consult it.
    pub(crate) app: Option<AppHandle>,
    pub(crate) bridge: Arc<Mutex<BridgeState>>,
    pub(crate) save: Arc<SaveSchedule>,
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
    if !matches!(kind, "send-update" | "storage" | "heartbeat") {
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
        "heartbeat" => &["type"],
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
            if summary.len() > MAX_SUMMARY_BYTES {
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
            if !bridge.limiter.allow(now) {
                bridge.rate_limited += 1;
                bridge.drop_message("rate-limited");
                return Applied::Nothing;
            }
            let sender = VerifiedSender {
                addr: scope.self_addr.clone(),
                device: scope.device_addr.clone(),
            };
            if !bridge.push_update(sender, payload, summary) {
                bridge.drop_message("update-store-full");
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
    use hub_core::ids::DeviceId;
    use hub_crypto::WebxdcAddressKey;

    const TEST_DEVICE: DeviceId = DeviceId::from_bytes([3; 32]);

    fn bridge() -> Arc<Mutex<BridgeState>> {
        Arc::new(Mutex::new(BridgeState::default()))
    }

    fn scope(bridge: Arc<Mutex<BridgeState>>, can_write: bool) -> (BridgeScope, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::state::DesktopState::open(Some(directory.path())).unwrap());
        let account = AccountId::from_bytes([7; 32]);
        let address_key = WebxdcAddressKey::for_instance_salt(&[9; 32]);
        let scope = BridgeScope {
            account,
            self_addr: address_key.account_addr(account),
            device_addr: address_key.device_addr(TEST_DEVICE),
            instance: "instance".to_owned(),
            can_write,
            key: Arc::new(WebxdcStorageKey::for_device(
                &hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
            )),
            state,
            app: None,
            bridge,
            save: Arc::new(SaveSchedule::default()),
        };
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
            assert_eq!(bridge.updates.len(), 1);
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
        assert!(bridge.updates.is_empty());
        assert_eq!(bridge.last_dropped, "read-only");
        assert_eq!(bridge.storage["k"], "v");
    }

    #[test]
    fn update_payloads_are_capped_at_the_standard_size() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        let payload = format!(r#"{{"text":"{}"}}"#, "x".repeat(MAX_UPDATE_BYTES));
        apply_at(&scope, update(&payload), Instant::now());
        let bridge = lock_bridge(&bridge);
        assert!(bridge.updates.is_empty());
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
        assert_eq!(lock_bridge(&bridge).updates.len(), RATE_BURST as usize);
        apply_at(&scope, update(r#"{"n":21}"#), start);
        {
            let bridge = lock_bridge(&bridge);
            assert_eq!(bridge.updates.len(), RATE_BURST as usize);
            assert_eq!(bridge.rate_limited, 1);
            assert_eq!(bridge.last_dropped, "rate-limited");
        }
        apply_at(
            &scope,
            update(r#"{"n":22}"#),
            start + Duration::from_secs(1),
        );
        assert_eq!(lock_bridge(&bridge).updates.len(), RATE_BURST as usize + 1);
    }

    #[test]
    fn every_delivered_update_carries_the_host_sender_and_order() {
        let bridge = bridge();
        let (scope, _directory) = scope(Arc::clone(&bridge), true);
        apply_at(&scope, update(r#"{"n":1}"#), Instant::now());
        let delivered = {
            let bridge = lock_bridge(&bridge);
            bridge.updates[0].clone()
        };
        assert_eq!(delivered.serial, 1);
        assert_eq!(delivered.yappers.sender.addr, scope.self_addr);
        assert_eq!(delivered.yappers.sender.device, scope.device_addr);
        assert_eq!(delivered.yappers.sequence, 1);
        assert!(delivered.yappers.seen.is_empty());
        let script = BridgeState::delivery_script(&delivered);
        assert!(script.starts_with("window.__webxdcReceiveUpdate("));
        assert!(script.contains("\"yappers\""));
        assert!(script.contains("\"sender\""));
        assert!(
            !script.contains(&crate::state::encode_id(scope.account.as_bytes())),
            "the raw account id must never reach the page"
        );
        assert!(
            !script.contains(&crate::state::encode_id(TEST_DEVICE.as_bytes())),
            "the raw device id must never reach the page"
        );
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
}
