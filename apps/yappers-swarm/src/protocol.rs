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
