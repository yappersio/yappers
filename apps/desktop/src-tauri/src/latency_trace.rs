//! The latency trace (MC3, 2026-09-28): with `HUB_TRACE_LATENCY` set, the
//! desktop writes a timestamped line to stderr for each hop of a message's
//! path -- its own commands and invalidation loop here, and hub-app's
//! `hub_latency` events -- so one multi-client run shows where the time
//! goes. With the variable unset no subscriber is installed: a
//! `hub_latency` event then costs one level check, and a [`CommandTrace`]
//! one cached flag read, with nothing timed, formatted or allocated.

use std::{fmt, sync::OnceLock, time::Instant};

/// Turns the trace on: any value but an empty one or `0`.
const TRACE_VARIABLE: &str = "HUB_TRACE_LATENCY";
/// What is written unless `RUST_LOG` says otherwise: every warning, and the
/// trace.
const DEFAULT_DIRECTIVES: &str = "warn,hub_latency=info";

static ENABLED: OnceLock<bool> = OnceLock::new();

/// Whether this process traces (the variable is read once).
pub(crate) fn enabled() -> bool {
    *ENABLED.get_or_init(|| {
        std::env::var_os(TRACE_VARIABLE).is_some_and(|value| !value.is_empty() && value != "0")
    })
}

/// Installs the stderr subscriber when this process traces; otherwise, or
/// when a subscriber is installed already, does nothing.
pub(crate) fn install() {
    if !enabled() {
        return;
    }
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(DEFAULT_DIRECTIVES));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

/// Microseconds from `from` to `to`, saturating.
pub(crate) fn micros(from: Instant, to: Instant) -> u64 {
    u64::try_from(to.saturating_duration_since(from).as_micros()).unwrap_or(u64::MAX)
}

/// The first four bytes of an id as eight hexadecimal digits: the start of
/// its `encode_id` form, which the frontend shows.
pub(crate) struct Short<'a>(pub(crate) &'a [u8]);

impl fmt::Display for Short<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0.iter().take(4) {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// One command's trace line, written when the command ends, however it
/// ends: `unlock_us` from its start to the device vault's unlock (the
/// binding capture's own wait for `operations` included), `wait_us` from
/// there to taking `operations` for its work, and `run_us` from there to
/// its end, with the operation it wrote or the newest message it read.
/// Inert while the process does not trace.
pub(crate) struct CommandTrace {
    name: &'static str,
    started: Option<Instant>,
    unlocked: Option<Instant>,
    locked: Option<Instant>,
    operation: Option<[u8; 4]>,
}

impl CommandTrace {
    pub(crate) fn start(name: &'static str) -> Self {
        Self {
            name,
            started: enabled().then(Instant::now),
            unlocked: None,
            locked: None,
            operation: None,
        }
    }

    /// The device vault is unlocked.
    pub(crate) fn unlocked(&mut self) {
        if self.started.is_some() {
            self.unlocked = Some(Instant::now());
        }
    }

    /// `operations` is held for the command's work.
    pub(crate) fn locked(&mut self) {
        if self.started.is_some() {
            self.locked = Some(Instant::now());
        }
    }

    /// The operation the command wrote, or the newest message it read.
    pub(crate) fn operation(&mut self, id: &[u8]) {
        if self.started.is_some() {
            let mut short = [0; 4];
            for (slot, byte) in short.iter_mut().zip(id) {
                *slot = *byte;
            }
            self.operation = Some(short);
        }
    }
}

impl Drop for CommandTrace {
    fn drop(&mut self) {
        let Some(started) = self.started else {
            return;
        };
        let ended = Instant::now();
        let unlocked = self.unlocked.unwrap_or(started);
        let locked = self.locked.unwrap_or(ended);
        tracing::info!(
            target: "hub_latency",
            command = self.name,
            unlock_us = micros(started, unlocked),
            wait_us = micros(unlocked, locked),
            run_us = micros(locked, ended),
            op = %Short(self.operation.as_ref().map_or(&[][..], |bytes| &bytes[..])),
            "command"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_ids_show_the_encoded_prefix() {
        let id = [0xab, 1, 0xff, 0x10, 9];
        assert_eq!(Short(&id).to_string(), "ab01ff10");
        let encoded = crate::state::encode_id(&id);
        assert!(encoded.starts_with("ab01ff10"));
        assert_eq!(Short(&[]).to_string(), "");
    }

    #[test]
    fn an_untraced_command_records_nothing() {
        let mut trace = CommandTrace {
            name: "test",
            started: None,
            unlocked: None,
            locked: None,
            operation: None,
        };
        trace.unlocked();
        trace.locked();
        trace.operation(&[1, 2, 3, 4, 5]);
        assert!(trace.unlocked.is_none());
        assert!(trace.locked.is_none());
        assert!(trace.operation.is_none());
    }
}
