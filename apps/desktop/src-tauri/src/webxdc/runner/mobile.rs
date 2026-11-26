//! The mobile view (Android and iOS): a native web view the mobile host builds
//! beside Tauri's own, with nothing of Tauri in it. Rust keeps everything that
//! decides (`native_view.rs`): the archive it serves, the navigation
//! allowlist, the bridge and the records the host status shows. The native
//! side carries only the engine configuration and forwards each request,
//! message and refusal, tagged with the generation of its view.
//!
//! Android (`WebxdcRunnerPlugin.kt`): a plain `android.webkit.WebView` in its
//! own WebView profile, every request answered by `shouldInterceptRequest`
//! (the app's files, or an empty refusal), network loads blocked, file and
//! content access off, no popups, every permission request denied, and the
//! prelude injected into every frame at document start. iOS
//! (`IOSWebxdcRunner.swift`): a `WKWebView` with a non-persistent data store,
//! an `xdc` scheme handler, the block-all content rule list, no popups and
//! every media capture request denied. WebRTC has no public engine switch on
//! either: the prelude removes it before any app script runs, and the engine
//! self-test proves that in every frame before the first app opens.

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "ios")]
use std::sync::{Arc, atomic::AtomicU8};

use tauri::AppHandle;

use super::{
    Availability, Bounds, ViewFacts, ViewRequest,
    native_view::{self, ViewKind},
};

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
use android as native;
#[cfg(target_os = "android")]
pub(crate) use android::init;

#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
use ios as native;

/// Android serves the app by interception at an `http` origin, as wry does
/// on Windows; WKWebView serves the registered `xdc` scheme itself.
#[cfg(target_os = "android")]
pub(super) const VIEW_ORIGIN: &str = "http://xdc.localhost";
#[cfg(target_os = "ios")]
pub(super) const VIEW_ORIGIN: &str = "xdc://localhost";

#[cfg(target_os = "android")]
pub(super) const NETWORK_BLOCK: &str = "android webview: its own profile, every request answered by the host \
     (the app's files or an empty refusal), network loads blocked, no file or content access, no popups, every \
     permission request denied, and WebRTC removed from every frame before app code runs";
#[cfg(target_os = "ios")]
pub(super) const NETWORK_BLOCK: &str = "wkwebview: a non-persistent data store, block-all WKContentRuleList except \
     xdc:, no popups, every media capture request denied, and WebRTC removed from every frame before app code runs";

/// Whether the native side reported a system WebView without a feature the
/// view needs. Set once, by the startup check or a refused build; the feature
/// stays off for the process.
static WEBVIEW_OUTDATED: AtomicBool = AtomicBool::new(false);

/// Whether the native side reported an Android older than 11 (no out-of-process Yapp view).
static ANDROID_OUTDATED: AtomicBool = AtomicBool::new(false);

/// How the native side starts a refusal for an Android too old for Yapps.
const ANDROID_OUTDATED_PREFIX: &str = "android-outdated";

const ANDROID_OUTDATED_REASON: &str =
    "Yapps need Android 11 or newer: older versions cannot run a Yapp in its own process.";

/// How the native side starts a refusal for a missing engine feature.
const OUTDATED_PREFIX: &str = "webview-outdated:";

const WEBVIEW_OUTDATED_REASON: &str = "Yapps need a newer Android System WebView: this one cannot give the app \
     view its own profile or reach every frame before app code runs.";

/// Open unless the system WebView lacks a required feature; otherwise the
/// engine self-test on the first open decides.
pub(super) fn availability() -> Availability {
    if ANDROID_OUTDATED.load(Ordering::Relaxed) {
        return Availability {
            available: false,
            reason: Some(ANDROID_OUTDATED_REASON),
            code: Some(super::ANDROID_OUTDATED),
        };
    }
    if WEBVIEW_OUTDATED.load(Ordering::Relaxed) {
        Availability {
            available: false,
            reason: Some(WEBVIEW_OUTDATED_REASON),
            code: Some(super::WEBVIEW_OUTDATED),
        }
    } else {
        Availability::yes()
    }
}

/// Record a native refusal that names a missing engine feature.
fn note_refusal(error: &str) {
    if error.contains(ANDROID_OUTDATED_PREFIX) {
        ANDROID_OUTDATED.store(true, Ordering::Relaxed);
    } else if is_outdated(error) {
        WEBVIEW_OUTDATED.store(true, Ordering::Relaxed);
    }
}

fn is_outdated(error: &str) -> bool {
    error.contains(OUTDATED_PREFIX)
}

/// What the native side needs to build one view.
struct OpenSpec {
    generation: u64,
    url: String,
    /// The prelude, injected into every frame before any app script.
    script: String,
    bounds: Bounds,
    /// iOS: the compile state of the block-all rule list, set by the native side.
    #[cfg(target_os = "ios")]
    rules: Arc<AtomicU8>,
}

/// What the native side answered about a built view.
struct OpenAnswer {
    native_visible: bool,
    /// Whether the view's store is its own and not persisted (Android: its own
    /// profile; iOS: a non-persistent data store).
    in_private: bool,
}

/// Run a blocking native call off the async runtime.
async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| "the mini app native call was dropped".to_owned())?
}

/// Register the view, then ask the native side to build it. A failed build
/// leaves no registration behind.
async fn build_view(request: ViewRequest, kind: ViewKind) -> Result<ViewFacts, String> {
    let registered = native_view::register(request, kind)?;
    let generation = registered.generation;
    #[cfg(target_os = "ios")]
    let rules = Arc::new(AtomicU8::new(super::RULES_PENDING));
    let spec = OpenSpec {
        generation,
        url: registered.url,
        script: registered.script,
        bounds: registered.bounds,
        #[cfg(target_os = "ios")]
        rules: Arc::clone(&rules),
    };
    let answer = match blocking(move || native::open(&spec)).await {
        Ok(answer) => answer,
        Err(error) => {
            note_refusal(&error);
            // The native side may have half-built the view: take it down too.
            let _ = blocking(move || native::close(generation)).await;
            native_view::forget(generation);
            return Err(error);
        }
    };
    Ok(ViewFacts {
        native_visible: answer.native_visible,
        in_private: Some(answer.in_private),
        #[cfg(target_os = "ios")]
        content_rules: Some(rules),
        #[cfg(not(target_os = "ios"))]
        content_rules: None,
        proxy_port: None,
        proxy_connections: None,
    })
}

pub(super) async fn build(
    _app: &AppHandle,
    request: ViewRequest,
    installed: Box<dyn FnOnce(ViewFacts) + Send>,
) -> Result<(), String> {
    installed(build_view(request, ViewKind::App).await?);
    Ok(())
}

/// Close the app view. `None` when none was open; otherwise whether the
/// native side destroyed the view and deleted its store.
pub(super) async fn close(_app: &AppHandle) -> Option<bool> {
    let (generation, _) = native_view::current_of(ViewKind::App)?;
    let removed = blocking(move || native::close(generation)).await;
    native_view::forget(generation);
    Some(removed.unwrap_or_else(|error| {
        tracing::warn!(%error, "the mini app view could not be closed cleanly");
        false
    }))
}

pub(super) async fn evaluate(
    _app: &AppHandle,
    instance: String,
    script: String,
) -> Result<(), String> {
    let Some((generation, open)) = native_view::current_of(ViewKind::App) else {
        return Err("the mini app view is not open".to_owned());
    };
    // The view may have been replaced since the caller read its instance:
    // another instance never receives this one's script.
    if open != instance {
        return Err("another mini app view is open".to_owned());
    }
    blocking(move || native::evaluate(generation, &script)).await
}

pub(super) async fn set_visible(app: &AppHandle, visible: bool) -> Result<(bool, bool), String> {
    let Some((generation, _)) = native_view::current_of(ViewKind::App) else {
        return Err("the mini app view is not open".to_owned());
    };
    let locked = crate::account_host::current(app).is_some_and(|state| state.app_ui_locked());
    let visible = super::effective_visible(visible, locked);
    let native = blocking(move || native::set_visible(generation, visible)).await?;
    Ok((visible, native))
}

pub(super) async fn set_bounds(_app: &AppHandle, bounds: Bounds) -> Result<(), String> {
    let Some((generation, _)) = native_view::current_of(ViewKind::App) else {
        return Err("the mini app view is not open".to_owned());
    };
    blocking(move || native::set_bounds(generation, bounds)).await
}

pub(super) async fn build_self_test(_app: &AppHandle, request: ViewRequest) -> Result<(), String> {
    build_view(request, ViewKind::SelfTest).await.map(|_| ())
}

pub(super) async fn close_self_test(_app: &AppHandle) {
    let Some((generation, _)) = native_view::current_of(ViewKind::SelfTest) else {
        return;
    };
    if let Err(error) = blocking(move || native::close(generation)).await {
        tracing::warn!(%error, "the mini app self-test view could not be closed cleanly");
    }
    native_view::forget(generation);
}

#[cfg(feature = "runtime-e2e")]
pub(super) async fn probe_snapshot(_app: &AppHandle) -> Result<String, String> {
    let Some((generation, _)) = native_view::current_of(ViewKind::App) else {
        return Err("the mini app view is not open".to_owned());
    };
    blocking(move || native::snapshot(generation)).await
}
