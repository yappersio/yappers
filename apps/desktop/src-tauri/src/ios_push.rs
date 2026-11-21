//! Native-only APNs/PushKit bridge. Tokens and wake results never pass through JavaScript.
use crate::{
    push_commands::{NativePushAdapter, NativePushProvider},
    state::DesktopState,
};
use hub_app::push_registration::{PushAttemptError, PushFuture, PushUnsupported};
use hub_core::push::PushWakeClass;
use hub_core::sync::LockExt;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, c_char},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

struct Hooks {
    request: extern "C" fn(i32, u64),
    deliver: unsafe extern "C" fn(u64, *const c_char),
}
static HOOKS: OnceLock<Hooks> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(1);
static PENDING: Mutex<BTreeMap<u64, oneshot::Sender<i32>>> = Mutex::new(BTreeMap::new());

#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_register_push_hooks(
    request: extern "C" fn(i32, u64),
    deliver: unsafe extern "C" fn(u64, *const c_char),
) {
    let _ = HOOKS.set(Hooks { request, deliver });
}
pub(crate) fn install(app: &AppHandle) {
    let _ = APP.set(app.clone());
    app.manage(NativePushAdapter(Arc::new(Provider)));
}

/// Drops every delivered notification before the page reloads under another account.
pub(crate) fn clear_delivered() {
    unsafe extern "C" {
        fn hub_ios_clear_notifications();
    }
    unsafe { hub_ios_clear_notifications() };
}

/// Removes the delivered notices of the conversation `tag` names: it was read here or on a
/// sibling device (owner decision 2026-11-21). An account switch clears every notice, so the
/// delivered ones are the open account's. A tag with a NUL byte names nothing.
pub(crate) fn dismiss_conversation(tag: &str) {
    unsafe extern "C" {
        fn hub_ios_dismiss_conversation(tag: *const c_char);
    }
    let Ok(tag) = CString::new(tag) else {
        return;
    };
    unsafe { hub_ios_dismiss_conversation(tag.as_ptr()) };
}

/// The app handle once setup installed it: a push that launched the app can arrive first.
async fn installed_app() -> &'static AppHandle {
    loop {
        if let Some(app) = APP.get() {
            return app;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct Pending(u64);
impl Drop for Pending {
    fn drop(&mut self) {
        PENDING.lock_unpoisoned().remove(&self.0);
    }
}
/// Swift's answer: 0 done, 1 permission refused, 2 provisioning failed, 3 the token was late,
/// 4 native push unavailable. A late
/// answer (the permission prompt is still open, or the token is slow) is a retry, never a missing
/// capability: a token that arrives later still registers.
async fn request(action: i32) -> Result<(), PushAttemptError> {
    let hooks = HOOKS
        .get()
        .ok_or(PushAttemptError::Unsupported(PushUnsupported::NoNativePush))?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    PENDING.lock_unpoisoned().insert(id, tx);
    let _pending = Pending(id);
    (hooks.request)(action, id);
    match tokio::time::timeout(Duration::from_secs(35), rx).await {
        Ok(Ok(0)) => Ok(()),
        Ok(Ok(1)) => Err(PushAttemptError::Unsupported(PushUnsupported::Permission)),
        Ok(Ok(4)) => Err(PushAttemptError::Unsupported(PushUnsupported::NoNativePush)),
        // APNs registration failures (2) do not prove a missing capability.
        // Explicit capability (4) and permission (1) failures remain terminal.
        _ => Err(PushAttemptError::Retry),
    }
}
struct Provider;
impl NativePushProvider for Provider {
    fn enable(&self) -> PushFuture<'_, Result<(), PushAttemptError>> {
        Box::pin(request(1))
    }
    fn disable(&self) -> PushFuture<'_, Result<(), PushUnsupported>> {
        Box::pin(async {
            request(0).await.map_err(|error| match error {
                PushAttemptError::Unsupported(reason) => reason,
                PushAttemptError::Retry => PushUnsupported::NoNativePush,
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_push_reply(id: u64, status: i32) {
    if let Some(tx) = PENDING.lock_unpoisoned().remove(&id) {
        let _ = tx.send(status);
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Event {
    Tokens {
        environment: u8,
        alert: Vec<u8>,
        voip: Vec<u8>,
    },
    Wake {
        class: u8,
        #[serde(default)]
        tag: Option<String>,
    },
    Call {
        action: String,
        video: bool,
        #[serde(rename = "callId")]
        call_id: String,
        #[serde(default)]
        muted: bool,
        #[serde(default)]
        authorized: bool,
    },
}
pub(crate) fn deliver(id: u64, value: serde_json::Value) {
    if let (Some(hooks), Ok(json)) = (HOOKS.get(), CString::new(value.to_string())) {
        // Swift copies this temporary string before dispatching to its main queue.
        unsafe { (hooks.deliver)(id, json.as_ptr()) };
    }
}

/// Called only by the in-process Swift delegates; payload is copied before returning.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hub_ios_push_event(payload: *const c_char, id: u64) {
    if payload.is_null() {
        return;
    }
    let bytes = unsafe { CStr::from_ptr(payload) }.to_bytes();
    if bytes.len() > 4096 {
        return;
    }
    let Ok(event) = serde_json::from_slice::<Event>(bytes) else {
        return;
    };
    crate::crash_capture::spawn_logged(async move {
        let class = match &event {
            Event::Wake { class: 2, .. } => PushWakeClass::CALL,
            _ => PushWakeClass::MESSAGE,
        };
        let budget = Duration::from_secs(if class == PushWakeClass::CALL { 25 } else { 10 });
        let result = tokio::time::timeout(budget, async {
            let app = installed_app().await;
            let host = app.try_state::<crate::account_host::AccountHost>();
            // H2: a wake waits only for an open or a swap under way, so a push that launched
            // the app reaches the account it woke; the picker hears it at once, and a routed
            // slot is marked waiting without opening it.
            if let Event::Wake { class: 1 | 2, tag } = &event {
                let route = match &host {
                    Some(host) => host.route_wake_when_settled(tag.as_deref()).await,
                    None => crate::account_host::WakeRoute::ColdNotice,
                };
                crate::account_host::announce_push_wake(app, &route);
                return match route {
                    crate::account_host::WakeRoute::Handled => {
                        let state = crate::account_host::current(app.app_handle())?;
                        serde_json::to_value(state.handle_push_wake(class, budget).await).ok()
                    }
                    crate::account_host::WakeRoute::ColdNotice => {
                        Some(serde_json::json!({"incomingCall": null, "timedOut": true}))
                    }
                    crate::account_host::WakeRoute::Routed { label, slot } => {
                        Some(serde_json::json!({
                            "incomingCall": null,
                            "timedOut": true,
                            "routed": true,
                            "label": label,
                            "slot": slot.as_str()
                        }))
                    }
                    crate::account_host::WakeRoute::Dropped => {
                        Some(serde_json::json!({"incomingCall": null, "timedOut": false}))
                    }
                };
            }
            let host = host?;
            let runtime = host.runtime_when_open().await;
            let state = runtime.state();
            match event {
                Event::Tokens {
                    environment,
                    alert,
                    voip,
                } => {
                    let route = host.push_route(runtime.slot());
                    let _ = state.push_token_updated(1, environment, alert, Some(voip), route);
                    Some(serde_json::json!({"ok": true}))
                }
                Event::Call {
                    action,
                    call_id,
                    muted,
                    authorized,
                    video,
                } => Some(
                    crate::ios_callkit::action(state, &action, &call_id, muted, authorized, video)
                        .await,
                ),
                _ => None,
            }
        })
        .await
        .ok()
        .flatten()
        .unwrap_or(serde_json::json!({"incomingCall": null, "timedOut": true}));
        if id != 0 {
            deliver(id, result);
        }
    });
}
