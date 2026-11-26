//! Android's native side of the mini app view: `WebxdcRunnerPlugin.kt` builds
//! and drives the view through the `webxdc-runner` plugin, and `WebxdcNative`
//! hands every request, bridge message, navigation and refusal back here over
//! JNI. Every plugin call waits for the UI thread's answer, so it runs on the
//! blocking pool (`mobile::blocking`).

use std::sync::OnceLock;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tauri::{
    Runtime,
    plugin::{Builder, TauriPlugin},
    tao::platform::android::prelude::{
        JNIEnv, JObject,
        jni::{
            objects::JString,
            sys::{JNI_FALSE, JNI_TRUE, jboolean, jbyteArray, jint, jlong},
        },
    },
};

use super::{Bounds, OpenAnswer, OpenSpec, native_view};

type Call = Box<dyn Fn(&'static str, Value) -> Result<Value, String> + Send + Sync>;

static NATIVE: OnceLock<Call> = OnceLock::new();

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("webxdc-runner")
        .setup(|_app, api| {
            let native = api.register_android_plugin("io.yappers.app", "WebxdcRunnerPlugin")?;
            let call: Call = Box::new(move |command, args| {
                native
                    .run_mobile_plugin::<Value>(command, args)
                    .map_err(|error| error.to_string())
            });
            NATIVE
                .set(call)
                .map_err(|_| std::io::Error::other("the mini app runner is already registered"))?;
            // A plugin call waits for the UI thread, which is busy with this setup: ask from
            // another thread, so the card can name an outdated WebView before any open.
            std::thread::Builder::new()
                .name("webxdc-webview-check".to_owned())
                .spawn(check_support)?;
            Ok(())
        })
        .build()
}

fn call<T: DeserializeOwned>(command: &'static str, args: impl Serialize) -> Result<T, String> {
    let args = serde_json::to_value(args).map_err(|error| error.to_string())?;
    let native = NATIVE
        .get()
        .ok_or_else(|| "the mini app runner plugin is not registered".to_owned())?;
    serde_json::from_value(native(command, args)?).map_err(|error| error.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenArgs<'a> {
    generation: u64,
    url: &'a str,
    script: &'a str,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenReply {
    native_visible: bool,
    profile: bool,
}

#[derive(Serialize)]
struct ViewArgs {
    generation: u64,
}

#[derive(Serialize)]
struct EvaluateArgs<'a> {
    generation: u64,
    script: &'a str,
}

#[derive(Serialize)]
struct VisibleArgs {
    generation: u64,
    visible: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BoundsArgs {
    generation: u64,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
struct Removed {
    removed: bool,
}

#[derive(Deserialize)]
struct Visible {
    visible: bool,
}

#[derive(Deserialize)]
struct Empty {}

/// Ask the native side which required WebView features are missing.
fn check_support() {
    #[derive(Deserialize)]
    struct Support {
        missing: Vec<String>,
    }
    match call::<Support>("support", serde_json::json!({})) {
        Ok(support)
            if support
                .missing
                .iter()
                .any(|missing| missing == "android-outdated") =>
        {
            tracing::warn!("this Android is older than 11; Yapps need their own process");
            super::note_refusal("android-outdated");
        }
        Ok(support) if !support.missing.is_empty() => {
            tracing::warn!(missing = ?support.missing, "the system WebView cannot run mini apps");
            super::note_refusal(super::OUTDATED_PREFIX);
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "the mini app WebView check failed"),
    }
}

pub(super) fn open(spec: &OpenSpec) -> Result<OpenAnswer, String> {
    let reply: OpenReply = call(
        "open",
        OpenArgs {
            generation: spec.generation,
            url: &spec.url,
            script: &spec.script,
            x: spec.bounds.x,
            y: spec.bounds.y,
            width: spec.bounds.width,
            height: spec.bounds.height,
        },
    )?;
    Ok(OpenAnswer {
        native_visible: reply.native_visible,
        in_private: reply.profile,
    })
}

/// Destroy the view and delete its profile; answers whether the profile is gone.
pub(super) fn close(generation: u64) -> Result<bool, String> {
    call::<Removed>("close", ViewArgs { generation }).map(|reply| reply.removed)
}

pub(super) fn evaluate(generation: u64, script: &str) -> Result<(), String> {
    call::<Empty>("evaluate", EvaluateArgs { generation, script }).map(|_| ())
}

pub(super) fn set_visible(generation: u64, visible: bool) -> Result<bool, String> {
    call::<Visible>(
        "setVisible",
        VisibleArgs {
            generation,
            visible,
        },
    )
    .map(|reply| reply.visible)
}

pub(super) fn set_bounds(generation: u64, bounds: Bounds) -> Result<(), String> {
    call::<Empty>(
        "setBounds",
        BoundsArgs {
            generation,
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
        },
    )
    .map(|_| ())
}

#[cfg(feature = "runtime-e2e")]
pub(super) fn snapshot(generation: u64) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Snapshot {
        value: String,
    }
    call::<Snapshot>("snapshot", ViewArgs { generation }).map(|reply| reply.value)
}

// -- JNI: `WebxdcNative.kt` --

fn string(env: &mut JNIEnv<'_>, value: &JString<'_>) -> Option<String> {
    env.get_string(value).ok().map(String::from)
}

/// A JNI `long` is signed; a generation is never negative.
fn generation(value: jlong) -> Option<u64> {
    u64::try_from(value).ok()
}

/// One request of the view: the framed response, or null to refuse it.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_WebxdcNative_nativeServe(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    view: jlong,
    method: JString<'_>,
    url: JString<'_>,
) -> jbyteArray {
    let (Some(view), Some(method), Some(url)) = (
        generation(view),
        string(&mut env, &method),
        string(&mut env, &url),
    ) else {
        return std::ptr::null_mut();
    };
    let Some(framed) = native_view::serve(view, &method, &url) else {
        return std::ptr::null_mut();
    };
    env.byte_array_from_slice(&framed)
        .map_or(std::ptr::null_mut(), |array| array.into_raw())
}

/// One bridge message from a frame of the app's origin.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_WebxdcNative_nativeMessage(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    view: jlong,
    origin: JString<'_>,
    body: JString<'_>,
) {
    if let (Some(view), Some(origin), Some(body)) = (
        generation(view),
        string(&mut env, &origin),
        string(&mut env, &body),
    ) {
        native_view::message(view, &origin, body);
    }
}

/// Whether a frame may navigate to `url`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_WebxdcNative_nativeNavigable(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    view: jlong,
    url: JString<'_>,
) -> jboolean {
    let allowed = match (generation(view), string(&mut env, &url)) {
        (Some(view), Some(url)) => native_view::navigable(view, url),
        _ => false,
    };
    if allowed { JNI_TRUE } else { JNI_FALSE }
}

/// One refusal or page load the view reported.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_WebxdcNative_nativeEvent(
    mut env: JNIEnv<'_>,
    _this: JObject<'_>,
    view: jlong,
    code: jint,
    url: JString<'_>,
) {
    if let (Some(view), Some(event), Some(url)) = (
        generation(view),
        native_view::Event::from_code(code),
        string(&mut env, &url),
    ) {
        native_view::event(view, event, url);
    }
}
