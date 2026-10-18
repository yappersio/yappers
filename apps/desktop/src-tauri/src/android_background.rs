//! Android's side of the background notifications (#3): the `AndroidBackgroundPlugin` Kotlin
//! plugin shows what `background_notify.rs` decided, through the activity's notification engine
//! (its channels, its tap receipts, one notification per conversation) and, for a ring, a
//! full-screen call notification. Calls block on the main thread's answer, so they run on the
//! blocking pool; a failure is logged and dropped, as a notification is never an app error.

use std::sync::OnceLock;

use serde::Serialize;
use serde_json::Value;
use tauri::{
    Runtime,
    plugin::{Builder, TauriPlugin},
};

use crate::background_notify::Notice;

type Sink = Box<dyn Fn(&'static str, Value) + Send + Sync>;
static SINK: OnceLock<Sink> = OnceLock::new();

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-background")
        .setup(|_app, api| {
            let native =
                api.register_android_plugin("io.yappers.app", "AndroidBackgroundPlugin")?;
            let sink: Sink = Box::new(move |command, args| {
                let native = native.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(error) = native.run_mobile_plugin::<Value>(command, args) {
                        tracing::warn!(%error, command, "a background notification was not shown");
                    }
                });
            });
            SINK.set(sink)
                .map_err(|_| std::io::Error::other("Android background already registered"))?;
            Ok(())
        })
        .build()
}

fn send(command: &'static str, args: impl Serialize) {
    let (Some(sink), Ok(args)) = (SINK.get(), serde_json::to_value(args)) else {
        return;
    };
    sink(command, args);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NoticeArgs<'a> {
    account_id: &'a str,
    title: &'a str,
    body: &'a str,
    target: Option<&'a str>,
    call_id: Option<&'a str>,
}

pub(crate) fn notify(account_id: &str, notice: &Notice) {
    send(
        "notify",
        NoticeArgs {
            account_id,
            title: &notice.title,
            body: &notice.body,
            target: notice.target.as_deref(),
            call_id: None,
        },
    );
}

pub(crate) fn ring(account_id: &str, call_id: &str, notice: &Notice) {
    send(
        "ring",
        NoticeArgs {
            account_id,
            title: &notice.title,
            body: &notice.body,
            target: notice.target.as_deref(),
            call_id: Some(call_id),
        },
    );
}

pub(crate) fn cancel_ring(call_id: String) {
    send("cancelRing", serde_json::json!({ "callId": call_id }));
}
