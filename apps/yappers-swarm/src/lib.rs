//! The Yappers bot swarm: a real-network convergence test.
//!
//! - [`bot`] is one headless device: the real app core (`hub-desktop`'s
//!   `DesktopState`, through its test-only `swarm_hooks`) behind a JSON-lines
//!   protocol ([`protocol`]) on stdin and stdout.
//! - [`orch`] is the orchestrator: it plans a seeded scenario ([`config`]),
//!   spawns one bot process per device, relays the out-of-band material a
//!   person would (pairing codes, friend codes, invite and join links),
//!   injects churn, waits for convergence, verifies every device's view
//!   against its ledger and writes the report.
//!
//! `docs/operations/bot-swarm.md` explains how to run it and read the report.
// Linux: the netlink types under the network stack nest deep enough that a bot
// command future's Send check passes rustc's default limit of 128 (E0275).
#![recursion_limit = "256"]

pub mod bot;
pub mod config;
pub mod files;
pub mod nonce;
pub mod orch;
pub mod prng;
pub mod protocol;
pub(crate) mod push;
pub mod share_links;
pub mod store_stamp;

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch. Every process of a run reads the same
/// machine clock, so a sender's and a receiver's stamps compare directly.
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Lowercase hex of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

mod mailbox;
