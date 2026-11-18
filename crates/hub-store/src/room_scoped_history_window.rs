//! RH2: local fetch preferences/cursors. These rows confer no authority,
//! never change a verdict, and never establish a writer-lane floor.
use crate::{Store, StoreResult, schema};
use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};
use redb::{ReadableDatabase, ReadableTable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedHistoryChoice {
    Last7Days,
    Last30Days,
    /// #182: the newest 90 days, beside the join dialog's two shorter windows.
    Last90Days,
    /// Everything, for a member who already holds it: ordinary sync serves
    /// it and a pass only fills below a window's floors.
    All,
    /// Everything, chosen at a join (S8): `since = 0` through the windowed
    /// newest-first pass, so the first screen arrives as a window's does.
    /// A local choice; nothing on the wire names it.
    AllNewestFirst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedHistoryWindow {
    pub choice: RoomScopedHistoryChoice,
    pub since_ms: u64,
    pub chosen_at_ms: u64,
}
impl Default for RoomScopedHistoryWindow {
    fn default() -> Self {
        Self {
            choice: RoomScopedHistoryChoice::All,
            since_ms: 0,
            chosen_at_ms: 0,
        }
    }
}
impl RoomScopedHistoryWindow {
    #[must_use]
    pub fn at(choice: RoomScopedHistoryChoice, now_ms: u64) -> Self {
        let days = match choice {
            RoomScopedHistoryChoice::Last7Days => 7,
            RoomScopedHistoryChoice::Last30Days => 30,
            RoomScopedHistoryChoice::Last90Days => 90,
            RoomScopedHistoryChoice::All | RoomScopedHistoryChoice::AllNewestFirst => 0,
        };
        let since_ms = if days == 0 {
            0
        } else {
            now_ms.saturating_sub(days * 86_400_000)
        };
        Self {
            choice,
            since_ms,
            chosen_at_ms: now_ms,
        }
    }
    /// Whether this device holds the Space's channels through the windowed
    /// pass rather than ordinary sync: every choice but `All`. A join's
    /// `AllNewestFirst` counts as windowed although it starts at the epoch,
    /// which is what gives a joiner the newest-first first screen.
    #[must_use]
    pub fn windowed(self) -> bool {
        self.choice != RoomScopedHistoryChoice::All
    }
    fn encode(self) -> [u8; 18] {
        let mut bytes = [0; 18];
        bytes[0] = 1;
        bytes[1] = match self.choice {
            RoomScopedHistoryChoice::Last7Days => 1,
            RoomScopedHistoryChoice::Last30Days => 2,
            RoomScopedHistoryChoice::Last90Days => 4,
            RoomScopedHistoryChoice::All => 3,
            RoomScopedHistoryChoice::AllNewestFirst => 5,
        };
        bytes[2..10].copy_from_slice(&self.since_ms.to_be_bytes());
        bytes[10..18].copy_from_slice(&self.chosen_at_ms.to_be_bytes());
        bytes
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != 18 || bytes[0] != 1 {
            return None;
        }
        let choice = match bytes[1] {
            1 => RoomScopedHistoryChoice::Last7Days,
            2 => RoomScopedHistoryChoice::Last30Days,
            3 => RoomScopedHistoryChoice::All,
            4 => RoomScopedHistoryChoice::Last90Days,
            5 => RoomScopedHistoryChoice::AllNewestFirst,
            _ => return None,
        };
        let since_ms = u64::from_be_bytes(bytes[2..10].try_into().ok()?);
        let chosen_at_ms = u64::from_be_bytes(bytes[10..18].try_into().ok()?);
        let result = Self {
            choice,
            since_ms,
            chosen_at_ms,
        };
        (result == Self::at(choice, chosen_at_ms)).then_some(result)
    }
}

/// The phase of a channel's windowed pass (P-RANGED-HISTORY, 2026-11-16):
/// `Walk` fetches every anchor's segment newest first (`order = 1`), then
/// `Tails` fetches the one segment per chain that crosses the window's start
/// (`order = 2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoomScopedBackfillPhase {
    #[default]
    Walk,
    Tails,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomScopedBackfillCursor {
    /// Under `Walk`, the anchor `(created_at_ms, operation)` the pass goes on
    /// strictly below; under `Tails`, the chain position `(seq, operation)`
    /// it goes on after.
    pub before: Option<(u64, RoomOperationId)>,
    /// `Walk`: the chain position inside a segment a page stopped in, which
    /// the next page goes on upward from.
    pub within: Option<(u64, RoomOperationId)>,
    pub phase: RoomScopedBackfillPhase,
    pub done: bool,
    /// Written by a mirror's pass to each chain's start, whatever the
    /// window, rather than by the window's own pass.
    pub full: bool,
}
impl RoomScopedBackfillCursor {
    fn encode(self) -> Option<Vec<u8>> {
        let flags = u8::from(self.done) | (u8::from(self.full) << 1);
        let mut bytes = vec![
            2,
            flags,
            match self.phase {
                RoomScopedBackfillPhase::Walk => 1,
                RoomScopedBackfillPhase::Tails => 2,
            },
            u8::from(self.before.is_some()),
        ];
        if let Some((time, id)) = self.before {
            if id.as_bytes() == &[0; 32] {
                return None;
            }
            bytes.extend_from_slice(&time.to_be_bytes());
            bytes.extend_from_slice(id.as_bytes());
        }
        bytes.push(u8::from(self.within.is_some()));
        if let Some((seq, id)) = self.within {
            if id.as_bytes() == &[0; 32] {
                return None;
            }
            bytes.extend_from_slice(&seq.to_be_bytes());
            bytes.extend_from_slice(id.as_bytes());
        }
        Some(bytes)
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.first() != Some(&2) || bytes.get(1).is_none_or(|flags| *flags > 3) {
            return None;
        }
        let done = bytes[1] & 1 == 1;
        let full = bytes[1] & 2 == 2;
        let phase = match bytes.get(2)? {
            1 => RoomScopedBackfillPhase::Walk,
            2 => RoomScopedBackfillPhase::Tails,
            _ => return None,
        };
        let mut at = 3;
        let before = match bytes.get(at)? {
            0 => {
                at += 1;
                None
            }
            1 => {
                let time = u64::from_be_bytes(bytes.get(at + 1..at + 9)?.try_into().ok()?);
                let id = RoomOperationId::from_bytes(bytes.get(at + 9..at + 41)?.try_into().ok()?);
                if id.as_bytes() == &[0; 32] {
                    return None;
                }
                at += 41;
                Some((time, id))
            }
            _ => return None,
        };
        let within = match bytes.get(at)? {
            0 => {
                at += 1;
                None
            }
            1 => {
                let seq = u64::from_be_bytes(bytes.get(at + 1..at + 9)?.try_into().ok()?);
                let id = RoomOperationId::from_bytes(bytes.get(at + 9..at + 41)?.try_into().ok()?);
                if id.as_bytes() == &[0; 32] {
                    return None;
                }
                at += 41;
                Some((seq, id))
            }
            _ => return None,
        };
        (bytes.len() == at).then_some(Self {
            before,
            within,
            phase,
            done,
            full,
        })
    }
}

fn cursor_key(room: RoomId, channel: RoomChannelId) -> [u8; 64] {
    let mut key = [0; 64];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..].copy_from_slice(channel.as_bytes());
    key
}

impl Store {
    pub fn room_scoped_history_window(&self, room: RoomId) -> StoreResult<RoomScopedHistoryWindow> {
        Ok(self
            .room_scoped_history_window_row(room)?
            .unwrap_or_default())
    }
    /// The window row `room` holds, `None` when it never chose one: what a
    /// join path asks before storing its default (G4).
    pub fn room_scoped_history_window_row(
        &self,
        room: RoomId,
    ) -> StoreResult<Option<RoomScopedHistoryWindow>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_HISTORY_WINDOW)?;
        Ok(table
            .get(room.as_bytes().as_slice())?
            .and_then(|row| RoomScopedHistoryWindow::decode(row.value())))
    }
    /// Explicit local selection. Restart stale cursors in the same write
    /// ([`restarted`]), never dropping the mark that a channel was passed
    /// under a window: ordinary sync never asks below a floor, so a later
    /// widening to `All` fills what a window left below its floors by
    /// history pages from exactly those channels. Existing
    /// operations/floors/authority are untouched.
    pub fn put_room_scoped_history_window(
        &self,
        room: RoomId,
        window: RoomScopedHistoryWindow,
    ) -> StoreResult<()> {
        let canonical = RoomScopedHistoryWindow::at(window.choice, window.chosen_at_ms);
        let write = self.begin_durable_write()?;
        {
            let mut windows = write.open_table(schema::ROOM_SCOPED_HISTORY_WINDOW)?;
            let old = windows
                .get(room.as_bytes().as_slice())?
                .and_then(|row| RoomScopedHistoryWindow::decode(row.value()))
                .unwrap_or_default();
            windows.insert(room.as_bytes().as_slice(), canonical.encode().as_slice())?;
            if old.since_ms != canonical.since_ms || old.choice != canonical.choice {
                let mut cursors = write.open_table(schema::ROOM_SCOPED_BACKFILL_CURSORS)?;
                let start = cursor_key(room, RoomChannelId::from_bytes([0; 32]));
                let end = cursor_key(room, RoomChannelId::from_bytes([255; 32]));
                // One room prefix, at most256 owned rows at a time, each
                // rewritten in place. The write transaction keeps window and
                // cursor reset atomic.
                let mut from = start.to_vec();
                loop {
                    let rows = cursors
                        .range(from.as_slice()..=end.as_slice())?
                        .take(256)
                        .map(|row| {
                            row.map(|(key, value)| {
                                (
                                    key.value().to_vec(),
                                    RoomScopedBackfillCursor::decode(value.value()),
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let Some((last, _)) = rows.last() else {
                        break;
                    };
                    // The least key after the last one read.
                    from.clone_from(last);
                    from.push(0);
                    let more = rows.len() == 256;
                    for (key, cursor) in rows {
                        match restarted(cursor, canonical) {
                            Some(next) => {
                                if let Some(value) = next.encode() {
                                    cursors.insert(key.as_slice(), value.as_slice())?;
                                }
                            }
                            None => {
                                cursors.remove(key.as_slice())?;
                            }
                        }
                    }
                    if !more {
                        break;
                    }
                }
            }
        }
        self.commit_durable(write)?;
        Ok(())
    }
    /// Whether this device keeps any backfill cursor of `room`: one range
    /// read, so a Space never held from a window costs nothing more.
    pub fn room_scoped_backfill_cursors_held(&self, room: RoomId) -> StoreResult<bool> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_BACKFILL_CURSORS)?;
        let start = cursor_key(room, RoomChannelId::from_bytes([0; 32]));
        let end = cursor_key(room, RoomChannelId::from_bytes([255; 32]));
        Ok(table
            .range(start.as_slice()..=end.as_slice())?
            .next()
            .is_some())
    }
    pub fn room_scoped_backfill_cursor(
        &self,
        room: RoomId,
        channel: RoomChannelId,
    ) -> StoreResult<Option<RoomScopedBackfillCursor>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_BACKFILL_CURSORS)?;
        Ok(table
            .get(cursor_key(room, channel).as_slice())?
            .and_then(|row| RoomScopedBackfillCursor::decode(row.value())))
    }
    /// Cursor CAS after durable admission, bound to exact local window.
    /// A stale page cannot complete a widened/narrowed window or overwrite
    /// a concurrently newer cursor. Malformed next values write nothing.
    pub fn compare_and_put_room_scoped_backfill_cursor(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        expected_window: RoomScopedHistoryWindow,
        expected_cursor: Option<RoomScopedBackfillCursor>,
        next: RoomScopedBackfillCursor,
    ) -> StoreResult<bool> {
        let write = self.begin_durable_write()?;
        if !compare_cursor_in_write(
            &write,
            room,
            channel,
            expected_window,
            expected_cursor,
            next,
        )? {
            return Ok(false);
        }
        self.commit_durable(write)?;
        Ok(true)
    }
}

/// A channel's cursor once the window becomes `window`: under `All` a
/// window's cursor becomes an unstarted pass to the start (`full`), a
/// mirror's pass going on keeps its place and a finished one goes, since
/// under `All` no cursor means nothing is left below a floor; under a window
/// every cursor restarts as that window's pass.
fn restarted(
    cursor: Option<RoomScopedBackfillCursor>,
    window: RoomScopedHistoryWindow,
) -> Option<RoomScopedBackfillCursor> {
    if window.windowed() {
        return Some(RoomScopedBackfillCursor {
            before: None,
            within: None,
            phase: RoomScopedBackfillPhase::Walk,
            done: false,
            full: false,
        });
    }
    match cursor {
        Some(cursor) if cursor.full && cursor.done => None,
        Some(cursor) if cursor.full => Some(cursor),
        _ => Some(RoomScopedBackfillCursor {
            before: None,
            within: None,
            phase: RoomScopedBackfillPhase::Walk,
            done: false,
            full: true,
        }),
    }
}

/// The cursor CAS; under `All` a finished pass to the start leaves no row.
pub(crate) fn compare_cursor_in_write(
    write: &redb::WriteTransaction,
    room: RoomId,
    channel: RoomChannelId,
    expected_window: RoomScopedHistoryWindow,
    expected_cursor: Option<RoomScopedBackfillCursor>,
    next: RoomScopedBackfillCursor,
) -> StoreResult<bool> {
    let Some(value) = next.encode() else {
        return Ok(false);
    };
    {
        let windows = write.open_table(schema::ROOM_SCOPED_HISTORY_WINDOW)?;
        let current = windows
            .get(room.as_bytes().as_slice())?
            .and_then(|row| RoomScopedHistoryWindow::decode(row.value()))
            .unwrap_or_default();
        if current != expected_window {
            return Ok(false);
        }
        let mut cursors = write.open_table(schema::ROOM_SCOPED_BACKFILL_CURSORS)?;
        let key = cursor_key(room, channel);
        let current = cursors
            .get(key.as_slice())?
            .and_then(|row| RoomScopedBackfillCursor::decode(row.value()));
        if current != expected_cursor {
            return Ok(false);
        }
        if next.done && next.full && !expected_window.windowed() {
            cursors.remove(key.as_slice())?;
        } else {
            cursors.insert(key.as_slice(), value.as_slice())?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_ninety_day_window_starts_exactly_ninety_days_back() {
        let now = 100 * 86_400_000;
        let window = RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::Last90Days, now);
        assert_eq!(window.since_ms, now - 90 * 86_400_000);
        assert!(window.windowed());
        assert_eq!(
            RoomScopedHistoryWindow::decode(&window.encode()),
            Some(window)
        );
    }

    /// S8: everything chosen at a join starts at the epoch and still counts
    /// as windowed, so the newest-first pass serves it.
    #[test]
    fn an_all_join_window_starts_at_the_epoch_and_counts_as_windowed() {
        let now = 100 * 86_400_000;
        let window = RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::AllNewestFirst, now);
        assert_eq!(window.since_ms, 0);
        assert!(window.windowed());
        assert_eq!(
            RoomScopedHistoryWindow::decode(&window.encode()),
            Some(window)
        );
        assert!(!RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::All, now).windowed());
    }

    #[test]
    fn an_all_window_stored_before_the_ninety_day_choice_still_reads_as_all() {
        let chosen_at_ms = 100_u64 * 86_400_000;
        // The bytes an `All` window had before `Last90Days` existed: choice code 3.
        let mut bytes = [0; 18];
        bytes[0] = 1;
        bytes[1] = 3;
        bytes[2..10].copy_from_slice(&0_u64.to_be_bytes());
        bytes[10..18].copy_from_slice(&chosen_at_ms.to_be_bytes());
        assert_eq!(
            RoomScopedHistoryWindow::decode(&bytes),
            Some(RoomScopedHistoryWindow::at(
                RoomScopedHistoryChoice::All,
                chosen_at_ms
            ))
        );
    }

    #[test]
    fn malformed_preferences_do_not_become_a_floor_or_a_completed_cursor() {
        assert!(RoomScopedHistoryWindow::decode(&[0; 18]).is_none());
        let mut invalid =
            RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::Last7Days, 1_000_000_000).encode();
        invalid[9] ^= 1;
        assert!(RoomScopedHistoryWindow::decode(&invalid).is_none());
        assert!(RoomScopedBackfillCursor::decode(&[1, 1, 1]).is_none());
        assert!(
            RoomScopedBackfillCursor {
                before: Some((1, RoomOperationId::from_bytes([0; 32]))),
                done: true,
                full: false,
                within: None,
                phase: hub_store::RoomScopedBackfillPhase::Walk,
            }
            .encode()
            .is_none()
        );
    }
    #[test]
    fn a_mirror_cursor_keeps_its_pass_and_unknown_flags_are_refused() {
        for (done, full) in [(false, false), (true, false), (false, true), (true, true)] {
            let cursor = RoomScopedBackfillCursor {
                before: Some((7, RoomOperationId::from_bytes([0x44; 32]))),
                done,
                full,
                within: None,
                phase: hub_store::RoomScopedBackfillPhase::Walk,
            };
            assert_eq!(
                RoomScopedBackfillCursor::decode(&cursor.encode().unwrap()),
                Some(cursor)
            );
        }
        assert!(RoomScopedBackfillCursor::decode(&[1, 4, 0]).is_none());
    }
    #[test]
    fn a_stale_completion_cannot_override_a_widened_window_or_newer_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let room = RoomId::from_bytes([0x41; 32]);
        let channel = RoomChannelId::from_bytes([0x42; 32]);
        assert_eq!(
            store.room_scoped_history_window(room).unwrap(),
            RoomScopedHistoryWindow::default()
        );
        let narrow = RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::Last7Days, 4_000_000_000);
        store.put_room_scoped_history_window(room, narrow).unwrap();
        let cursor = RoomScopedBackfillCursor {
            before: Some((3_999_999_000, RoomOperationId::from_bytes([0x43; 32]))),
            done: false,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        };
        assert!(
            store
                .compare_and_put_room_scoped_backfill_cursor(room, channel, narrow, None, cursor)
                .unwrap()
        );
        let completed = RoomScopedBackfillCursor {
            before: cursor.before,
            done: true,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        };
        assert!(
            !store
                .compare_and_put_room_scoped_backfill_cursor(room, channel, narrow, None, completed)
                .unwrap()
        );
        let wide = RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::Last30Days, 4_000_000_001);
        store.put_room_scoped_history_window(room, wide).unwrap();
        assert_eq!(
            store.room_scoped_backfill_cursor(room, channel).unwrap(),
            Some(RoomScopedBackfillCursor {
                before: None,
                done: false,
                full: false,
                within: None,
                phase: hub_store::RoomScopedBackfillPhase::Walk,
            }),
            "the widened window's pass starts over, its channel still marked"
        );
        assert!(
            !store
                .compare_and_put_room_scoped_backfill_cursor(
                    room,
                    channel,
                    narrow,
                    Some(cursor),
                    completed
                )
                .unwrap()
        );
        assert_eq!(store.room_scoped_history_window(room).unwrap(), wide);
    }

    /// Slice D: widening a window to `All` restarts each channel's window
    /// cursor as a pass to the start, past one bounded batch, keeps a
    /// mirror's own cursor, and leaves another Space alone; a Space never
    /// held from a window keeps no cursor.
    #[test]
    fn widening_to_all_restarts_window_cursors_as_passes_to_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let room = RoomId::from_bytes([0x61; 32]);
        let other = RoomId::from_bytes([0x62; 32]);
        assert!(!store.room_scoped_backfill_cursors_held(room).unwrap());
        let window =
            RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::Last7Days, 40 * 86_400_000);
        store.put_room_scoped_history_window(room, window).unwrap();
        store.put_room_scoped_history_window(other, window).unwrap();
        let done = RoomScopedBackfillCursor {
            before: None,
            done: true,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        };
        let mirror = RoomScopedBackfillCursor {
            before: Some((9, RoomOperationId::from_bytes([0x63; 32]))),
            done: false,
            full: true,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        };
        let mut channels = Vec::new();
        for index in 1..=300u16 {
            let mut bytes = [0x64; 32];
            bytes[..2].copy_from_slice(&index.to_be_bytes());
            let channel = RoomChannelId::from_bytes(bytes);
            channels.push(channel);
            let cursor = if index == 7 { mirror } else { done };
            assert!(
                store
                    .compare_and_put_room_scoped_backfill_cursor(
                        room, channel, window, None, cursor
                    )
                    .unwrap()
            );
        }
        assert!(
            store
                .compare_and_put_room_scoped_backfill_cursor(other, channels[0], window, None, done)
                .unwrap()
        );
        assert!(store.room_scoped_backfill_cursors_held(room).unwrap());
        store
            .put_room_scoped_history_window(
                room,
                RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::All, window.chosen_at_ms),
            )
            .unwrap();
        let restart = RoomScopedBackfillCursor {
            before: None,
            done: false,
            full: true,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        };
        for (index, channel) in (1..).zip(&channels) {
            assert_eq!(
                store.room_scoped_backfill_cursor(room, *channel).unwrap(),
                Some(if index == 7 { mirror } else { restart })
            );
        }
        assert_eq!(
            store
                .room_scoped_backfill_cursor(other, channels[0])
                .unwrap(),
            Some(done)
        );
        // Under `All`, a finished pass to the start leaves no row, so a
        // Space whose passes all finished costs ordinary sync nothing.
        let all = RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::All, window.chosen_at_ms);
        for channel in &channels {
            let current = store.room_scoped_backfill_cursor(room, *channel).unwrap();
            assert!(
                store
                    .compare_and_put_room_scoped_backfill_cursor(
                        room,
                        *channel,
                        all,
                        current,
                        RoomScopedBackfillCursor {
                            before: None,
                            done: true,
                            full: true,
                            within: None,
                            phase: hub_store::RoomScopedBackfillPhase::Walk,
                        },
                    )
                    .unwrap()
            );
        }
        assert!(!store.room_scoped_backfill_cursors_held(room).unwrap());
        assert!(store.room_scoped_backfill_cursors_held(other).unwrap());
    }

    /// A window change restarts every cursor of the Space as the new
    /// window's pass, past one bounded batch, rather than deleting it, and
    /// leaves another Space alone.
    #[test]
    fn window_reset_restarts_multiple_bounded_batches_only_in_the_selected_room() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let room = RoomId::from_bytes([0x51; 32]);
        let other = RoomId::from_bytes([0x52; 32]);
        let window =
            RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::Last7Days, 40 * 86_400_000);
        store.put_room_scoped_history_window(room, window).unwrap();
        store.put_room_scoped_history_window(other, window).unwrap();
        let cursor = RoomScopedBackfillCursor {
            before: Some((1, RoomOperationId::from_bytes([0x53; 32]))),
            done: false,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        };
        let mut channels = Vec::new();
        for index in 1..=300u16 {
            let mut bytes = [0x54; 32];
            bytes[..2].copy_from_slice(&index.to_be_bytes());
            let channel = RoomChannelId::from_bytes(bytes);
            channels.push(channel);
            assert!(
                store
                    .compare_and_put_room_scoped_backfill_cursor(
                        room, channel, window, None, cursor
                    )
                    .unwrap()
            );
        }
        let witness = channels[0];
        assert!(
            store
                .compare_and_put_room_scoped_backfill_cursor(other, witness, window, None, cursor)
                .unwrap()
        );
        store
            .put_room_scoped_history_window(
                room,
                RoomScopedHistoryWindow::at(
                    RoomScopedHistoryChoice::Last30Days,
                    window.chosen_at_ms,
                ),
            )
            .unwrap();
        for channel in channels {
            assert_eq!(
                store.room_scoped_backfill_cursor(room, channel).unwrap(),
                Some(RoomScopedBackfillCursor {
                    before: None,
                    done: false,
                    full: false,
                    within: None,
                    phase: hub_store::RoomScopedBackfillPhase::Walk,
                })
            );
        }
        assert_eq!(
            store.room_scoped_backfill_cursor(other, witness).unwrap(),
            Some(cursor)
        );
        assert_eq!(store.room_scoped_history_window(other).unwrap(), window);
    }
}
