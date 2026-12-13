//! Android's changed network, from `AndroidNetworkMonitor.kt` straight to Rust (code review
//! L2): the webview may be paused, and iroh's own Android monitor sees nothing. One worker
//! tells each burst of callbacks to the endpoints once (`crate::state::network_change`).

use hub_core::sync::LockExt;
use std::sync::{Mutex, MutexGuard, OnceLock};

use tauri::{
    AppHandle, Manager,
    tao::platform::android::prelude::{JNIEnv, JObject, jni::objects::JString},
};
use tokio::{sync::Notify, time::Instant};

use crate::state::network_change::NetworkChangeBurst;

static APP: OnceLock<AppHandle> = OnceLock::new();
static BURST: Mutex<NetworkChangeBurst> = Mutex::new(NetworkChangeBurst::new());
static WAKE: Notify = Notify::const_new();

/// Starts the worker; callbacks before this, when no endpoint runs yet, are dropped.
pub(crate) fn install(app: &AppHandle) {
    if APP.set(app.clone()).is_ok() {
        tauri::async_runtime::spawn(tell_bursts());
    }
}

fn burst() -> MutexGuard<'static, NetworkChangeBurst> {
    BURST.lock_unpoisoned()
}

async fn tell_bursts() {
    loop {
        let deadline = burst().deadline();
        match deadline {
            Some(at) => tokio::time::sleep_until(at).await,
            None => WAKE.notified().await,
        }
        let Some(generation) = burst().take_due(Instant::now()) else {
            continue;
        };
        // A failed startup has no state yet; its retry binds on the network that runs then.
        let Some(state) = APP
            .get()
            .and_then(|app| crate::account_host::current(app.app_handle()))
        else {
            continue;
        };
        let told = state.notify_network_change(generation).await;
        tracing::info!(
            account = told.account,
            "network: Android reported a changed network; the endpoints were told"
        );
    }
}

/// A change of the default network or of its addresses (`MainActivity.nativeNetworkChanged`),
/// on ConnectivityManager's callback thread. It only notes the change; the worker tells it.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_MainActivity_nativeNetworkChanged(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    servers: JString<'_>,
) {
    // This callback already has a valid JNI frame. Endpoint creation can
    // race startup, so retain the snapshot even before the account opens.
    let Ok(servers) = env.get_string(&servers).map(String::from) else {
        return;
    };
    hub_net::set_android_dns(&servers);
    let Some(state) = APP
        .get()
        .and_then(|app| crate::account_host::current(app.app_handle()))
    else {
        return;
    };
    let generation = state.network_change_generation();
    burst().signal(Instant::now(), generation);
    WAKE.notify_one();
}
