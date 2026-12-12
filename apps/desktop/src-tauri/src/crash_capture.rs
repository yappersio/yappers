//! Local crash capture (N7): a panic writes a redacted record to the log, and
//! background work nobody joins reports a panic it ends with there too.
//!
//! Nothing is sent anywhere: the record lands in the same bounded, redacted
//! local log the diagnostics export already includes.

use std::{backtrace::Backtrace, cell::Cell, future::Future, panic::PanicHookInfo, sync::Once};

use crate::log_redaction::redact_secrets;

static INSTALL: Once = Once::new();

thread_local! {
    /// Set while the hook writes its record, so a panic in logging itself is
    /// never logged recursively.
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
}

/// Installs the process panic hook, keeping the default one's stderr output:
/// every panic writes its message, location and a backtrace into the local
/// log, redacted by [`crate::log_redaction`].
pub(crate) fn install() {
    INSTALL.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            record(info);
            default(info);
        }));
    });
}

/// The longest panic payload a record keeps: a payload is free text, and a
/// panic that formats a whole buffer must not fill the log.
const MAX_PANIC_PAYLOAD_CHARS: usize = 512;

/// Spawns `work` on the async runtime and writes a panic it ends with to the
/// log. A task nobody joins must not die silently.
pub(crate) fn spawn_logged<F, T>(work: F)
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    spawn_detached(async move {
        if let Err(error) = tokio::spawn(work).await {
            if error.is_panic() {
                let payload = error.into_panic();
                let message = redact_secrets(panic_message(payload.as_ref()));
                tracing::error!("a background task panicked: {}", truncate_payload(&message));
            } else {
                tracing::warn!("a background task ended without finishing");
            }
        }
    });
}

/// Spawns blocking `work` and writes a panic it ends with to the log, for a
/// blocking task nobody joins.
pub(crate) fn spawn_blocking_logged<F, T>(work: F)
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    spawn_detached(async move {
        if let Err(error) = tokio::task::spawn_blocking(work).await {
            if error.is_panic() {
                let payload = error.into_panic();
                let message = redact_secrets(panic_message(payload.as_ref()));
                tracing::error!("a background task panicked: {}", truncate_payload(&message));
            } else {
                tracing::warn!("a background task ended without finishing");
            }
        }
    });
}

/// Writes one panic record: its message, location and a backtrace, redacted.
fn record(info: &PanicHookInfo<'_>) {
    if IN_HOOK.with(|in_hook| in_hook.replace(true)) {
        return;
    }
    let location = info.location().map_or_else(
        || "unknown location".to_owned(),
        |location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        },
    );
    let record = format!(
        "panic at {location}: {}\nbacktrace:\n{}",
        truncate_payload(&redact_secrets(panic_message(info.payload()))),
        Backtrace::force_capture()
    );
    let record = redact_secrets(&record);
    #[cfg(target_os = "android")]
    crate::log_capture::save_panic(&record);
    tracing::error!("{}", record);
    IN_HOOK.with(|in_hook| in_hook.set(false));
}

/// `text` cut to [`MAX_PANIC_PAYLOAD_CHARS`], on a character boundary.
fn truncate_payload(text: &str) -> String {
    text.chars().take(MAX_PANIC_PAYLOAD_CHARS).collect()
}

/// A panic payload's message; a payload that is not a string says so.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload")
}

/// The app's async runtime: tauri's (the same tokio runtime, installed at start) in the app,
/// tokio's own in the headless server.
fn spawn_detached(work: impl Future<Output = ()> + Send + 'static) {
    #[cfg(feature = "gui")]
    tauri::async_runtime::spawn(work);
    #[cfg(not(feature = "gui"))]
    tokio::spawn(work);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// N7: an ordinary panic writes its message, location and backtrace, with
    /// a secret-shaped payload value redacted, and a payload of free text is
    /// cut to 512 characters after redaction while the location and backtrace
    /// stay.
    #[test]
    fn the_panic_hook_writes_a_redacted_record() {
        crate::log_capture::install();
        install();

        let panic = std::panic::catch_unwind(|| panic!("probe password=SuperSecret123"));
        assert!(panic.is_err());

        let long = "é".repeat(5_000);
        let panic = std::panic::catch_unwind(|| panic!("{long}"));
        assert!(panic.is_err());

        let logs = crate::log_capture::recent_logs();
        assert!(logs.contains("panic at"), "{logs}");
        assert!(logs.contains("crash_capture.rs"), "{logs}");
        assert!(logs.contains("backtrace:"), "{logs}");
        assert!(logs.contains("password=[redacted]"), "{logs}");
        assert!(!logs.contains("SuperSecret123"), "{logs}");
        assert!(
            logs.contains(&"é".repeat(MAX_PANIC_PAYLOAD_CHARS)),
            "{logs}"
        );
        assert!(
            !logs.contains(&"é".repeat(MAX_PANIC_PAYLOAD_CHARS + 1)),
            "the payload was not cut to {MAX_PANIC_PAYLOAD_CHARS} characters"
        );
    }
}
