//! The recent log lines, kept in memory for Settings > About's "Save logs" (test round 1, T26).
//!
//! The desktop wrote no log anywhere: its `eprintln!` lines go to stderr, which a release build on
//! Windows does not have, and the latency trace's subscriber (`HUB_TRACE_LATENCY`) wrote to that
//! same stderr. Now one `tracing` subscriber is always installed, and its lines go into a ring of
//! the newest [`LOG_CAPTURE_MAX_BYTES`]. Nothing reaches the disk until the user saves the log,
//! and then only after `log_redaction.rs` took the secrets out of it.
//!
//! What is kept: the warnings of every crate and the info lines of Hub's own (`hub_app`, this
//! crate); `RUST_LOG` overrides that. With `HUB_TRACE_LATENCY` set the lines also go to stderr and
//! the latency events are kept too.

use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{Mutex, MutexGuard, PoisonError},
};

use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

use crate::latency_trace;

/// The most log text kept: the newest 5 MiB, in whole lines.
pub(crate) const LOG_CAPTURE_MAX_BYTES: usize = 5 * 1024 * 1024;
/// The longest line kept whole; a longer one is cut and says so.
const LOG_LINE_MAX_BYTES: usize = 16 * 1024;
const LINE_CUT_MARK: &str = " ...[line cut]\n";
/// What is kept unless `RUST_LOG` says otherwise.
const KEPT_DIRECTIVES: &str = "warn,hub_app=info,hub_desktop_lib=info,mainline=error";
/// The same, with the latency trace's events.
const TRACED_DIRECTIVES: &str =
    "warn,hub_app=info,hub_desktop_lib=info,hub_latency=info,mainline=error";

/// A byte-bounded queue of log lines, oldest first: a push drops the oldest whole lines until
/// what is kept fits `limit` again, so the text always starts at the start of a line.
struct LogRing {
    lines: VecDeque<String>,
    bytes: usize,
    limit: usize,
}

impl LogRing {
    const fn new(limit: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    fn push(&mut self, line: String) {
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.bytes > self.limit {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
        }
    }
}

static RING: Mutex<LogRing> = Mutex::new(LogRing::new(LOG_CAPTURE_MAX_BYTES));

/// A poisoned lock is still a ring: logging never fails, and never panics, because a thread died.
fn ring() -> MutexGuard<'static, LogRing> {
    RING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `line` as it is kept: at most [`LOG_LINE_MAX_BYTES`], cut on a character boundary.
fn kept_line(mut line: String) -> String {
    if line.len() > LOG_LINE_MAX_BYTES {
        let mut cut = LOG_LINE_MAX_BYTES;
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
        line.push_str(LINE_CUT_MARK);
    }
    line
}

fn record(bytes: &[u8]) {
    let line = kept_line(String::from_utf8_lossy(bytes).into_owned());
    ring().push(line);
}

/// The kept lines, oldest first: the newest [`LOG_CAPTURE_MAX_BYTES`] at most.
#[cfg(not(target_os = "ios"))]
pub(crate) fn recent_logs() -> String {
    let held = ring();
    let mut text = String::with_capacity(held.bytes);
    for line in &held.lines {
        text.push_str(line);
    }
    text
}

/// What the writer sends where: every line into the ring, and to stderr when this process traces.
#[derive(Clone, Copy)]
struct CaptureWriter {
    stderr: bool,
}

impl<'a> MakeWriter<'a> for CaptureWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        *self
    }
}

impl Write for CaptureWriter {
    /// One call is one formatted event, ending in its newline.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        record(bytes);
        if self.stderr {
            // The trace is best effort: a closed stderr never fails a log line.
            let _ = io::stderr().write_all(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The filter directives of a process that traces latency, or not.
const fn directives(traced: bool) -> &'static str {
    if traced {
        TRACED_DIRECTIVES
    } else {
        KEPT_DIRECTIVES
    }
}

/// Installs the subscriber; does nothing when one is installed already.
pub(crate) fn install() {
    let traced = latency_trace::enabled();
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(directives(traced)));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(CaptureWriter { stderr: traced })
        .with_ansi(false)
        .try_init();
}

#[cfg(test)]
#[path = "log_capture_tests.rs"]
mod tests;
