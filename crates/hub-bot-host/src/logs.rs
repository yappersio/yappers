//! A bot's log: its script's stderr and the supervisor's own notes, capped like the app's logs at
//! [`SEGMENTS`] × [`SEGMENT_BYTES`] and sealed under the account folder's data-at-rest key.
//!
//! The segment being written lives in memory and is sealed to `bot-log-<n>` at most every
//! [`FLUSH_EVERY`]; a full one moves to the next slot, overwriting the oldest. The owner's
//! `logs_tail` reads the newest lines; those lines carry what the script printed, so a script
//! that cares keeps its stderr free of message content (docs/bots.md).
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

pub const SEGMENTS: usize = 3;
pub const SEGMENT_BYTES: usize = 1024 * 1024;
pub const MAX_LINE_CHARS: usize = 2_000;
pub const FLUSH_EVERY: Duration = Duration::from_secs(5);
const HEADER: &str = "yappers-bot-log v1 seq=";

struct State {
    /// The sequence number of the segment in memory; its slot is `seq % SEGMENTS`.
    seq: u64,
    current: String,
    dirty: bool,
    flushed_at: Instant,
    /// The bytes of the sealed segments other than the current one.
    sealed: [usize; SEGMENTS],
}

pub struct LogRing {
    dir: PathBuf,
    /// The segment files' prefix (`bot-log-`, or `mcp-audit-` for the MCP audit).
    prefix: &'static str,
    state: Mutex<State>,
}

fn name(prefix: &str, slot: usize) -> String {
    format!("{prefix}{slot}")
}

fn read_segment(dir: &Path, prefix: &str, slot: usize) -> Option<(u64, String)> {
    let bytes = hub_store::data_key::read_document(dir, &name(prefix, slot))?;
    let text = String::from_utf8(bytes.to_vec()).ok()?;
    let (head, body) = text.split_once('\n')?;
    let seq = head.strip_prefix(HEADER)?.parse().ok()?;
    Some((seq, body.to_owned()))
}

impl LogRing {
    /// Opens the ring in `dir`, continuing its newest segment.
    pub fn open(dir: &Path) -> Self {
        Self::open_named(dir, "bot-log-")
    }

    /// Opens a ring whose segments are `<prefix>0..2` in `dir`.
    pub fn open_named(dir: &Path, prefix: &'static str) -> Self {
        let segments: Vec<(usize, u64, String)> = (0..SEGMENTS)
            .filter_map(|slot| read_segment(dir, prefix, slot).map(|(seq, body)| (slot, seq, body)))
            .collect();
        let newest = segments.iter().max_by_key(|(_, seq, _)| *seq);
        let (seq, current) =
            newest.map_or((0, String::new()), |(_, seq, body)| (*seq, body.clone()));
        let mut sealed = [0; SEGMENTS];
        for (slot, other, body) in &segments {
            if *other != seq {
                sealed[*slot] = body.len();
            }
        }
        Self {
            dir: dir.to_path_buf(),
            prefix,
            state: Mutex::new(State {
                seq,
                current,
                dirty: false,
                flushed_at: Instant::now(),
                sealed,
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Appends one line (cut at [`MAX_LINE_CHARS`]; control, bidi and format characters dropped).
    pub fn append(&self, line: &str) {
        let clean = crate::text::clean(line, MAX_LINE_CHARS);
        let mut state = self.state();
        if state.current.len() + clean.len() + 1 > SEGMENT_BYTES {
            let _ = self.seal(&mut state);
            let slot = (state.seq % SEGMENTS as u64) as usize;
            state.sealed[slot] = state.current.len();
            state.seq += 1;
            state.current.clear();
            let next = (state.seq % SEGMENTS as u64) as usize;
            state.sealed[next] = 0;
        }
        state.current.push_str(&clean);
        state.current.push('\n');
        state.dirty = true;
        if state.flushed_at.elapsed() >= FLUSH_EVERY {
            let _ = self.seal(&mut state);
        }
    }

    fn seal(&self, state: &mut State) -> std::io::Result<()> {
        if !state.dirty {
            return Ok(());
        }
        let slot = (state.seq % SEGMENTS as u64) as usize;
        let text = format!("{HEADER}{}\n{}", state.seq, state.current);
        hub_store::data_key::write_document(&self.dir, &name(self.prefix, slot), text.as_bytes())?;
        state.dirty = false;
        state.flushed_at = Instant::now();
        Ok(())
    }

    /// Seals the segment in memory now.
    pub fn flush(&self) -> std::io::Result<()> {
        let mut state = self.state();
        self.seal(&mut state)
    }

    /// The newest `count` lines, oldest first, from the segment in memory and the one before.
    pub fn tail(&self, count: usize) -> Vec<String> {
        let state = self.state();
        let mut lines: VecDeque<String> = state.current.lines().map(str::to_owned).collect();
        if lines.len() < count && state.seq > 0 {
            let previous = ((state.seq - 1) % SEGMENTS as u64) as usize;
            if let Some((_, body)) = read_segment(&self.dir, self.prefix, previous) {
                for line in body.lines().rev() {
                    if lines.len() >= count {
                        break;
                    }
                    lines.push_front(line.to_owned());
                }
            }
        }
        let skip = lines.len().saturating_sub(count);
        lines.into_iter().skip(skip).collect()
    }

    /// The log's size: every segment kept.
    pub fn bytes(&self) -> u64 {
        let state = self.state();
        let current_slot = (state.seq % SEGMENTS as u64) as usize;
        let others: usize = (0..SEGMENTS)
            .filter(|slot| *slot != current_slot)
            .map(|slot| state.sealed[slot])
            .sum();
        (others + state.current.len()) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_rotates_within_three_segments_and_keeps_the_newest_lines() {
        let dir = tempfile::tempdir().unwrap();
        let ring = LogRing::open(dir.path());
        let line = "z".repeat(1000);
        for i in 0..5_000 {
            ring.append(&format!("{i} {line}"));
        }
        ring.flush().unwrap();
        assert!(ring.bytes() <= (SEGMENTS * SEGMENT_BYTES) as u64);
        assert!(ring.bytes() > (2 * SEGMENT_BYTES) as u64);
        let tail = ring.tail(3);
        assert_eq!(tail.len(), 3);
        assert!(tail[2].starts_with("4999 "));
        // Only three slots exist on disk, sealed.
        assert!(dir.path().join("bot-log-2").exists());
        assert!(!dir.path().join("bot-log-3").exists());
        let sealed = std::fs::read(dir.path().join("bot-log-0")).unwrap();
        assert!(!sealed.windows(5).any(|w| w == b"zzzzz"));
        // A reopened ring continues where it stopped.
        let reopened = LogRing::open(dir.path());
        assert!(reopened.tail(1)[0].starts_with("4999 "));
        reopened.append("after");
        assert_eq!(reopened.tail(2)[1], "after");
    }

    #[test]
    fn lines_are_cut_and_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let ring = LogRing::open(dir.path());
        ring.append(&format!("a\u{1b}[31mb{}", "c".repeat(5_000)));
        let line = &ring.tail(1)[0];
        assert!(line.starts_with("a[31mb"));
        assert_eq!(line.chars().count(), MAX_LINE_CHARS);
    }
}
