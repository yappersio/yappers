//! FCM's native adapter. A wake never opens a window or unlocks an account.
use crate::push_commands::{NativePushAdapter, NativePushProvider};
use hub_app::push_registration::{PushFuture, PushUnsupported};
use hub_core::push::PushWakeClass;
use serde::Deserialize;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tauri::tao::platform::android::prelude::{
    JNIEnv, JObject,
    jni::{objects::JString, sys::jint},
};
use tauri::{
    AppHandle, Manager, Wry,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

static APP: OnceLock<AppHandle> = OnceLock::new();
struct Provider(PluginHandle<Wry>);
#[derive(Deserialize)]
struct Answer {
    reason: Option<String>,
}
impl Provider {
    async fn call(&self, command: &'static str) -> Result<(), PushUnsupported> {
        let plugin = self.0.clone();
        let answer = tauri::async_runtime::spawn_blocking(move || {
            plugin.run_mobile_plugin::<Answer>(command, serde_json::json!({}))
        })
        .await
        .map_err(|_| PushUnsupported::NoNativePush)?
        .map_err(|_| PushUnsupported::NoNativePush)?;
        match answer.reason.as_deref() {
            None => Ok(()),
            Some("permission") => Err(PushUnsupported::Permission),
            _ => Err(PushUnsupported::NoNativePush),
        }
    }
}
impl NativePushProvider for Provider {
    fn enable(&self) -> PushFuture<'_, Result<(), PushUnsupported>> {
        Box::pin(self.call("enable"))
    }
    fn disable(&self) -> PushFuture<'_, Result<(), PushUnsupported>> {
        Box::pin(self.call("disable"))
    }
}
pub(crate) fn init() -> TauriPlugin<Wry> {
    Builder::new("android-push")
        .setup(|app, api| {
            let plugin = api.register_android_plugin("io.yappers.app", "AndroidPushPlugin")?;
            let _ = APP.set(app.clone());
            app.manage(NativePushAdapter(Arc::new(Provider(plugin))));
            Ok(())
        })
        .build()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidPushBridge_nativeEnabled(
    _env: JNIEnv<'_>,
    _this: JObject<'_>,
) -> tauri::tao::platform::android::prelude::jni::sys::jboolean {
    APP.get()
        .and_then(|app| app.try_state::<crate::state::DesktopState>())
        .is_some_and(|state| {
            state
                .push_registration()
                .is_ok_and(|r| r.snapshot().enabled)
        })
        .into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidPushBridge_nativeToken(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    token: JString<'_>,
) {
    let Some(app) = APP.get() else { return };
    let Some(state) = app.try_state::<crate::state::DesktopState>() else {
        return;
    };
    if !state
        .push_registration()
        .is_ok_and(|r| r.snapshot().enabled)
    {
        return;
    }
    let Ok(token) = env.get_string(&token) else {
        return;
    };
    let token: String = token.into();
    let _ = state.push_token_updated(2, 1, token.into_bytes(), None);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidPushBridge_nativeWake(
    _env: JNIEnv<'_>,
    _this: JObject<'_>,
    class: jint,
) {
    let class = match class {
        1 => PushWakeClass::MESSAGE,
        2 => PushWakeClass::CALL,
        _ => return,
    };
    let Some(app) = APP.get() else { return };
    let Some(state) = app.try_state::<crate::state::DesktopState>() else {
        return;
    };
    if !state
        .push_registration()
        .is_ok_and(|r| r.snapshot().enabled)
    {
        return;
    }
    // The service callback owns this worker thread. Keep it alive until the bounded fetch ends.
    // Normal authenticated message/call observers own OS notifications and F1 receipts.
    tauri::async_runtime::block_on(state.handle_push_wake(class, Duration::from_secs(20)));
}
