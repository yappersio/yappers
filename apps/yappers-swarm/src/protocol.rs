//! The JSON-lines protocol between the orchestrator and a bot.
//!
//! The orchestrator writes one [`Request`] per line to the bot's stdin. The
//! bot answers each with one [`Response`] line on stdout, in any order (it
//! runs requests concurrently, as the app's webview may), and writes
//! unsolicited event lines in between: an object with an `event` field
//! (see [`EVENT_READY`] and the others below). Nothing else goes to stdout;
//! the bot logs to its own file.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The command API this build speaks. The cross-version runner refuses a bot
/// whose `info` names a version outside [`MIN_API_VERSION`]..=[`API_VERSION`].
///
/// Version 0 is every bot built before the handshake existed: the command API
/// as it stood then, which this runner still drives as its baseline. A change
/// that removes or changes an existing command's request or result must raise
/// [`MIN_API_VERSION`]; a purely additive command does not.
pub const API_VERSION: u64 = 1;

/// The oldest command API this runner drives (see [`API_VERSION`]).
pub const MIN_API_VERSION: u64 = 0;

/// Whether this runner can drive a bot that reports `version`.
#[must_use]
pub const fn api_compatible(version: u64) -> bool {
    version.wrapping_sub(MIN_API_VERSION) <= API_VERSION.wrapping_sub(MIN_API_VERSION)
}

/// The version a bot's `info`/`ping` answer names, with the check's message
/// when this runner must refuse it. A missing field is a pre-handshake bot
/// (version 0).
pub fn api_verdict(reported: Option<u64>) -> Result<u64, String> {
    let version = reported.unwrap_or(0);
    if api_compatible(version) {
        Ok(version)
    } else {
        Err(format!(
            "bot command API version {version} is incompatible with this runner (supported {MIN_API_VERSION}..={API_VERSION}); rebuild the bot from a compatible commit"
        ))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub cmd: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
    /// When the bot started and finished the command (ms since the epoch).
    pub started_ms: u64,
    pub finished_ms: u64,
}

/// A refused or failed command: `code` is the app's own stable error code
/// (`CommandError`'s) where the app refused it, else a harness code
/// (`bad_args`, `not_found`, `timeout`, `panic`, ...).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The bot opened its store and started its services:
/// `{ event, pid, accountReady, accountId, deviceId }`.
pub const EVENT_READY: &str = "ready";
/// The store did not open: `{ event, error }`; the bot then exits.
pub const EVENT_FATAL: &str = "fatal";
/// The device read an item's marker for the first time this process:
/// `{ event, nonce, at, kind, via }`.
pub const EVENT_SEEN: &str = "seen";
/// A command's task panicked: `{ event, cmd, message }`.
pub const EVENT_PANIC: &str = "panic";

#[cfg(test)]
mod tests {
    use super::{API_VERSION, MIN_API_VERSION, api_compatible, api_verdict};

    #[test]
    fn the_handshake_accepts_the_baseline_and_refuses_outside_the_range() {
        assert_eq!(MIN_API_VERSION, 0);
        assert!(api_compatible(0), "a pre-handshake bot is the baseline");
        assert!(api_compatible(API_VERSION));
        assert!(!api_compatible(API_VERSION + 1));
        assert!(!api_compatible(u64::MAX));
        assert_eq!(api_verdict(None), Ok(0));
        assert_eq!(api_verdict(Some(API_VERSION)), Ok(API_VERSION));
        let message = api_verdict(Some(API_VERSION + 1)).expect_err("newer API is refused");
        assert!(message.contains("incompatible"), "{message}");
        assert!(message.contains(&API_VERSION.to_string()), "{message}");
    }
}
