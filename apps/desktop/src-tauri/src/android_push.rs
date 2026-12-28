//! FCM's native adapter. A wake never opens a window or unlocks an account.
use crate::push_commands::{NativePushAdapter, NativePushProvider};
use hub_app::push_registration::{PushAttemptError, PushFuture, PushUnsupported};
use hub_core::push::PushWakeClass;
use serde::Deserialize;
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tauri::tao::platform::android::prelude::{
    JNIEnv, JObject,
    jni::{
        objects::JString,
        sys::{jint, jstring},
    },
};
use tauri::{
    AppHandle, Manager, Wry,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

static APP: OnceLock<AppHandle> = OnceLock::new();
static NATIVE: OnceLock<PluginHandle<Wry>> = OnceLock::new();
static PENDING_ACCEPT: Mutex<Option<String>> = Mutex::new(None);

/// Forgets a cold-call accept that was waiting: it belongs to the account
/// whose swap is ending.
pub(crate) fn forget_process_state() {
    *PENDING_ACCEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}
struct Provider(PluginHandle<Wry>);
#[derive(Deserialize)]
struct Answer {
    reason: Option<String>,
}
#[derive(Deserialize)]
struct PushTraceAnswer {
    traces: String,
}
#[derive(Deserialize)]
struct PushTraceEntry {
    at: u64,
    outcome: String,
}
impl Provider {
    async fn call(&self, command: &'static str) -> Result<(), PushAttemptError> {
        let plugin = self.0.clone();
        let answer = tauri::async_runtime::spawn_blocking(move || {
            plugin.run_mobile_plugin::<Answer>(command, serde_json::json!({}))
        })
        .await
        .map_err(|_| PushAttemptError::Retry)?
        .map_err(|_| PushAttemptError::Retry)?;
        match answer.reason.as_deref() {
            None => Ok(()),
            Some("permission") => Err(PushAttemptError::Unsupported(PushUnsupported::Permission)),
            Some("no native push") => {
                Err(PushAttemptError::Unsupported(PushUnsupported::NoNativePush))
            }
            _ => Err(PushAttemptError::Retry),
        }
    }
}
impl NativePushProvider for Provider {
    fn enable(&self) -> PushFuture<'_, Result<(), PushAttemptError>> {
        Box::pin(self.call("enable"))
    }
    fn disable(&self) -> PushFuture<'_, Result<(), PushUnsupported>> {
        Box::pin(async move {
            self.call("disable").await.map_err(|error| match error {
                PushAttemptError::Unsupported(reason) => reason,
                PushAttemptError::Retry => PushUnsupported::NoNativePush,
            })
        })
    }
}
pub(crate) fn init() -> TauriPlugin<Wry> {
    Builder::new("android-push")
        .setup(|app, api| {
            let plugin = api.register_android_plugin("io.yappers.app", "AndroidPushPlugin")?;
            let _ = APP.set(app.clone());
            let _ = NATIVE.set(plugin.clone());
            app.manage(NativePushAdapter(Arc::new(Provider(plugin))));
            Ok(())
        })
        .build()
}

/// Writes the call pushes the native service handled before this process started: wall time and
/// outcome token only, once, into the exported log.
pub(crate) fn log_pending_trace() {
    let Some(native) = NATIVE.get().cloned() else {
        return;
    };
    // Fire and forget: the page's startup never waits on the native read.
    drop(tauri::async_runtime::spawn_blocking(move || {
        let answer =
            native.run_mobile_plugin::<PushTraceAnswer>("consumePushTrace", serde_json::json!({}));
        let Ok(answer) = answer else {
            return;
        };
        let Ok(traces) = serde_json::from_str::<Vec<PushTraceEntry>>(&answer.traces) else {
            return;
        };
        for entry in traces.into_iter().take(32) {
            let outcome = if entry.outcome.len() <= 32
                && entry
                    .outcome
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            {
                entry.outcome
            } else {
                "unknown".to_owned()
            };
            tracing::info!(
                at_ms = entry.at,
                outcome = %outcome,
                "push: cold call push seen"
            );
        }
    }));
}

/// Clears a cold call notice whose call ended elsewhere or was cancelled before it rang.
pub(crate) fn clear_cold_call() {
    let Some(native) = NATIVE.get().cloned() else {
        return;
    };
    // Fire and forget: dropping the handle detaches the task.
    drop(tauri::async_runtime::spawn_blocking(move || {
        native.run_mobile_plugin::<Answer>("clearColdCall", serde_json::json!({}))
    }));
}

/// Drops every delivered notification before the page reloads under another account.
pub(crate) fn clear_delivered() {
    let Some(native) = NATIVE.get().cloned() else {
        return;
    };
    // Fire and forget: dropping the handle detaches the task.
    drop(tauri::async_runtime::spawn_blocking(move || {
        native.run_mobile_plugin::<Answer>("clearDelivered", serde_json::json!({}))
    }));
}

/// M9: after a deadhand wipe's disable, drops the cold notices and the `hub-fcm` prefs, so
/// nothing of the wiped account's push setup survives the restart.
pub(crate) async fn forget_native() {
    let Some(native) = NATIVE.get().cloned() else {
        return;
    };
    let forget = tauri::async_runtime::spawn_blocking(move || {
        native.run_mobile_plugin::<Answer>("forget", serde_json::json!({}))
    });
    if !matches!(
        tokio::time::timeout(Duration::from_secs(5), forget).await,
        Ok(Ok(Ok(_)))
    ) {
        tracing::warn!("push: the wipe could not clear the native push state");
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidPushBridge_nativeEnabled(
    _env: JNIEnv<'_>,
    _this: JObject<'_>,
) -> tauri::tao::platform::android::prelude::jni::sys::jboolean {
    // The native flag means "some slot has push on": an inactive account keeps
    // the device registration until the last such slot turns it off.
    APP.get()
        .and_then(|app| app.try_state::<crate::account_host::AccountHost>())
        .is_some_and(|host| host.any_push_on())
        .into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidPushBridge_nativeToken(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    token: JString<'_>,
) {
    let Some(app) = APP.get() else { return };
    let Some(runtime) = crate::account_host::current_runtime(app.app_handle()) else {
        return;
    };
    let state = runtime.state();
    if !state
        .push_registration()
        .is_ok_and(|r| r.snapshot().enabled)
    {
        tracing::info!("push: FCM token ignored, push is off");
        return;
    }
    let Ok(token) = env.get_string(&token) else {
        return;
    };
    let token: String = token.into();
    // The state and its route come from the same runtime: a swap between the two lookups
    // must not tag A's token with B's route.
    let route = app
        .try_state::<crate::account_host::AccountHost>()
        .and_then(|host| host.push_route(runtime.slot()));
    let _ = state.push_token_updated(2, 1, token.into_bytes(), None, route);
}

/// A wake with its optional route tag. Answers null when the active account
/// handled it, an empty string for the ordinary cold notice, and a label when
/// an inactive account's tag arrived.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidPushBridge_nativeWake(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    class: jint,
    tag: JString<'_>,
) -> jstring {
    let class = match class {
        1 => PushWakeClass::MESSAGE,
        2 => PushWakeClass::CALL,
        _ => return std::ptr::null_mut(),
    };
    let tag = env
        .get_string(&tag)
        .ok()
        .map(|tag| tag.to_string_lossy().into_owned())
        .filter(|tag| !tag.is_empty());
    let Some(app) = APP.get() else {
        return wake_answer(&mut env, Some(String::new()));
    };
    let route = app
        .try_state::<crate::account_host::AccountHost>()
        .map_or(crate::account_host::WakeRoute::ColdNotice, |host| {
            host.route_wake(tag.as_deref())
        });
    crate::account_host::announce_push_wake(app, &route);
    if route != crate::account_host::WakeRoute::Handled {
        return wake_answer(&mut env, route.native_answer());
    }
    let Some(state) = crate::account_host::current(app.app_handle()) else {
        return wake_answer(&mut env, Some(String::new()));
    };
    if !state
        .push_registration()
        .is_ok_and(|r| r.snapshot().enabled)
    {
        tracing::info!("push: FCM wake ignored, push is off");
        return wake_answer(&mut env, Some(String::new()));
    }
    // The service callback owns this worker thread. Keep it alive until the bounded fetch ends;
    // a MESSAGE wake also waits for its Space catch-up, capped well under this budget.
    // Normal authenticated message/call observers own OS notifications and F1 receipts.
    // M8: a wake that found the keys sealed or ran out of time answers a cold notice, so the
    // native notice stands in for the notification this process could not show.
    let outcome =
        tauri::async_runtime::block_on(state.handle_push_wake(class, Duration::from_secs(20)));
    if outcome.call_ended_elsewhere() {
        clear_cold_call();
    }
    let handled = outcome.handled();
    wake_answer(&mut env, if handled { None } else { Some(String::new()) })
}

fn wake_answer(env: &mut JNIEnv<'_>, answer: Option<String>) -> jstring {
    let Some(answer) = answer else {
        return std::ptr::null_mut();
    };
    env.new_string(answer)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// A user accepted a locally receipted cold ring and opened the app normally. This never unlocks it.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_MainActivity_nativeAcceptColdCall(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    token: JString<'_>,
) {
    let Ok(token) = env.get_string(&token) else {
        return;
    };
    let token: String = token.into();
    if token.len() != 36 || !token.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return;
    }
    *PENDING_ACCEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(token);
    if let Some(app) = APP.get() {
        try_pending_accept(app);
    }
}

/// Called by normal app-lock changes and the user's Activity resume, never by a cold FCM service.
pub(crate) fn try_pending_accept(app: &AppHandle) {
    let Some(state) = crate::account_host::current(app.app_handle()) else {
        return;
    };
    if !state.app_lock_status().is_ok_and(|status| !status.locked()) {
        return;
    }
    let Some(token) = PENDING_ACCEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    else {
        return;
    };
    let Some(native) = NATIVE.get().cloned() else {
        return;
    };
    let app = app.clone();
    crate::crash_capture::spawn_logged(async move {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Receipt {
            remaining_ms: u64,
        }
        // Native rechecks the owned pending receipt, its same-boot expiry and consumes it once.
        let started = tokio::time::Instant::now();
        let receipt = tauri::async_runtime::spawn_blocking(move || {
            native.run_mobile_plugin::<Receipt>(
                "consumeColdCall",
                serde_json::json!({"token": token}),
            )
        });
        let Ok(Ok(Ok(receipt))) = tokio::time::timeout(Duration::from_secs(5), receipt).await
        else {
            return;
        };
        if receipt.remaining_ms == 0 || receipt.remaining_ms > 60_000 {
            return;
        }
        let Some(state) = crate::account_host::current(app.app_handle()) else {
            return;
        };
        if !state
            .push_registration()
            .is_ok_and(|r| r.snapshot().enabled)
        {
            return;
        }
        let remaining =
            Duration::from_millis(receipt.remaining_ms).saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return;
        }
        let deadline = tokio::time::Instant::now() + remaining;
        let outcome = state
            .handle_push_wake(PushWakeClass::CALL, remaining.min(Duration::from_secs(20)))
            .await;
        if outcome.call_ended_elsewhere() {
            clear_cold_call();
        }
        if let Some(call) = outcome.incoming_call {
            // Check the receipt deadline again before committing; do not cancel media setup after acceptance.
            let _ = state
                .dm_call_accept_cold_push(&call.call_id, deadline)
                .await;
        }
    });
}

/// Stop cold delivery immediately when the choice turns off; token deletion still follows mailbox unregister.
pub(crate) async fn suspend_delivery() {
    if let Some(native) = NATIVE.get().cloned() {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            native.run_mobile_plugin::<Answer>("suspendDelivery", serde_json::json!({}))
        })
        .await;
    }
}
