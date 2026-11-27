//! AutoMod's spam counters (2026-11-27): one bounded sliding window per
//! member and channel, fed in signed order, never a scan of history. A
//! message is judged from the window that ends at its own signed position,
//! so the verdict is a function of signed data and not arrival order.

use hub_core::{ids::RoomOperationId, limits::ROOM_AUTOMOD_RATE_WINDOW_MS};

use super::ScopedAutoModReason;

/// The messages one member's window in one channel keeps: more than any rule
/// counts, so a burst past every limit is still judged.
const MAX_WINDOW: usize = 256;

/// One message the window keeps: its signed position and text fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpamMessage {
    created_at_ms: u64,
    operation_id: RoomOperationId,
    fingerprint: [u8; 32],
}

/// One member's messages in one channel (see the module doc), always sorted
/// by (signed time, operation id), so insertion order cannot change a verdict.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SpamWindow {
    messages: Vec<SpamMessage>,
}

impl SpamWindow {
    /// Adds `text`, signed at `created_at_ms` as `operation_id`; a repeat is
    /// replaced, and the oldest past the bound leave.
    pub(super) fn observe(
        &mut self,
        created_at_ms: u64,
        operation_id: RoomOperationId,
        text: &str,
    ) {
        let message = SpamMessage {
            created_at_ms,
            operation_id,
            fingerprint: *blake3::hash(text.as_bytes()).as_bytes(),
        };
        match self
            .messages
            .binary_search_by_key(&(created_at_ms, operation_id), |held| {
                (held.created_at_ms, held.operation_id)
            }) {
            Ok(index) => self.messages[index] = message,
            Err(index) => self.messages.insert(index, message),
        }
        if self.messages.len() > MAX_WINDOW {
            let excess = self.messages.len() - MAX_WINDOW;
            self.messages.drain(..excess);
        }
    }

    /// Why the message at `created_at_ms` with `operation_id` is spam under
    /// the rules, if it is: its copies in the repeat window, and its
    /// predecessor count in the fixed rate window.
    pub(super) fn reasons(
        &self,
        created_at_ms: u64,
        operation_id: RoomOperationId,
        repeat_count: u8,
        repeat_window_seconds: u16,
        rate_count: u8,
    ) -> Vec<ScopedAutoModReason> {
        let Some(target) = self
            .messages
            .iter()
            .find(|held| held.created_at_ms == created_at_ms && held.operation_id == operation_id)
            .copied()
        else {
            return Vec::new();
        };
        let mut reasons = Vec::new();
        if repeat_count > 1 {
            let window_ms = u64::from(repeat_window_seconds).saturating_mul(1_000);
            let floor = target.created_at_ms.saturating_sub(window_ms);
            let copies = self
                .messages
                .iter()
                .filter(|held| {
                    held.fingerprint == target.fingerprint
                        && held.created_at_ms >= floor
                        && (held.created_at_ms, held.operation_id)
                            <= (target.created_at_ms, target.operation_id)
                })
                .count();
            if copies >= usize::from(repeat_count) {
                reasons.push(ScopedAutoModReason::Repeat);
            }
        }
        if rate_count > 0 {
            let floor = target
                .created_at_ms
                .saturating_sub(ROOM_AUTOMOD_RATE_WINDOW_MS);
            let count = self
                .messages
                .iter()
                .filter(|held| {
                    held.created_at_ms >= floor
                        && (held.created_at_ms, held.operation_id)
                            <= (target.created_at_ms, target.operation_id)
                })
                .count();
            if count > usize::from(rate_count) {
                reasons.push(ScopedAutoModReason::Rate);
            }
        }
        reasons
    }
}
