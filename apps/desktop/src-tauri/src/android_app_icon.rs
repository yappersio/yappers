//! Android's launcher icon switch (lane app-icon, 2026-11-19): one activity
//! alias per look, enabled through `AndroidAppIconPlugin.kt`. The aliases are
//! declared in AndroidManifest.xml; only the chosen one stays enabled, and
//! `DONT_KILL_APP` keeps the running process.

use std::sync::OnceLock;

use serde::Serialize;
use serde_json::Value;
use tauri::{
    Runtime,
    plugin::{Builder, TauriPlugin},
};

type Call = Box<dyn Fn(&'static str, Value) -> Result<Value, String> + Send + Sync>;

static NATIVE: OnceLock<Call> = OnceLock::new();

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("app-icon")
        .setup(|_app, api| {
            let native = api.register_android_plugin("io.yappers.app", "AndroidAppIconPlugin")?;
            let call: Call = Box::new(move |command, args| {
                native
                    .run_mobile_plugin::<Value>(command, args)
                    .map_err(|error| error.to_string())
            });
            NATIVE
                .set(call)
                .map_err(|_| std::io::Error::other("Android app icon already registered"))?;
            Ok(())
        })
        .build()
}

#[derive(Serialize)]
struct IconArgs<'a> {
    look: &'a str,
}

/// Enables the alias of `look` and disables the rest.
pub(crate) fn set(look: Option<&str>) -> Result<(), String> {
    let args = serde_json::to_value(IconArgs {
        look: look.unwrap_or("sky-light"),
    })
    .map_err(|error| error.to_string())?;
    let call = NATIVE.get().ok_or_else(|| "not registered".to_owned())?;
    call("setAppIcon", args).map(|_| ())
}
