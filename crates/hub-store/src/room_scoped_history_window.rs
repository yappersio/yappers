//! RH2: local fetch preferences/cursors. These rows confer no authority,
//! never change a verdict, and never establish a writer-lane floor.
use crate::{Store, StoreResult, schema};
use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};
use redb::{ReadableDatabase, ReadableTable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedHistoryChoice {
    Last7Days,
    Last30Days,
    All,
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
            RoomScopedHistoryChoice::All => 0,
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
    /// Whether this device holds the Space's channels from a window rather
    /// than from their start: every choice but `All`, which ordinary sync
    /// serves.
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
            RoomScopedHistoryChoice::All => 3,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedBackfillCursor {
    pub before: Option<(u64, RoomOperationId)>,
    pub done: bool,
    /// Written by a mirror's pass to each chain's start, whatever the
    /// window, rather than by the window's own pass.
    pub full: bool,
}
impl RoomScopedBackfillCursor {
    fn encode(self) -> Option<Vec<u8>> {
        let flags = u8::from(self.done) | (u8::from(self.full) << 1);
        let mut bytes = vec![1, flags, u8::from(self.before.is_some())];
        if let Some((time, id)) = self.before {
            if id.as_bytes() == &[0; 32] {
                return None;
            }
            bytes.extend_from_slice(&time.to_be_bytes());
            bytes.extend_from_slice(id.as_bytes());
        }
        Some(bytes)
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.first() != Some(&1) || bytes.get(1).is_none_or(|flags| *flags > 3) {
            return None;
        }
        let done = bytes[1] & 1 == 1;
        let full = bytes[1] & 2 == 2;
        let before = match (bytes.get(2), bytes.len()) {
            (Some(0), 3) => None,
            (Some(1), 43) => {
                let time = u64::from_be_bytes(bytes[3..11].try_into().ok()?);
                let id = RoomOperationId::from_bytes(bytes[11..43].try_into().ok()?);
                if id.as_bytes() == &[0; 32] {
                    return None;
                }
                Some((time, id))
            }
            _ => return None,
        };
        Some(Self { before, done, full })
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
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_HISTORY_WINDOW)?;
        Ok(table
            .get(room.as_bytes().as_slice())?
            .and_then(|row| RoomScopedHistoryWindow::decode(row.value()))
            .unwrap_or_default())
    }
    /// Explicit local selection. Clear stale cursors in the same write;
    /// existing operations/floors/authority are untouched. A window widened
    /// to `All` instead turns each channel's window cursor into an unstarted
    /// pass to the start (`full`), keeping a mirror's own: ordinary sync
    /// never asks below a floor, so those channels fill what the window
    /// left below their floors by history pages.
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
                if old.windowed() && !canonical.windowed() {
                    let restart = RoomScopedBackfillCursor {
                        before: None,
                        done: false,
                        full: true,
                    }
                    .encode()
                    .unwrap_or_default();
                    let mut from = start.to_vec();
                    loop {
                        // One room prefix, at most256 owned rows at a time,
                        // each rewritten in place.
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
                            if !cursor.is_some_and(|cursor| cursor.full) {
                                cursors.insert(key.as_slice(), restart.as_slice())?;
                            }
                        }
                        if !more {
                            break;
                        }
                    }
                } else {
                    loop {
                        // One room prefix, at most256 owned keys at a time. The
                        // write transaction keeps window+cursor reset atomic.
                        let keys = cursors
                            .range(start.as_slice()..=end.as_slice())?
                            .take(256)
                            .map(|row| row.map(|(key, _)| key.value().to_vec()))
                            .collect::<Result<Vec<_>, _>>()?;
                        if keys.is_empty() {
                            break;
                        }
                        for key in keys {
                            cursors.remove(key.as_slice())?;
                        }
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

#[cfg(test)]
mod tests {
    use super::*;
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
        };
        assert!(
            !store
                .compare_and_put_room_scoped_backfill_cursor(room, channel, narrow, None, completed)
                .unwrap()
        );
        let wide = RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::Last30Days, 4_000_000_001);
        store.put_room_scoped_history_window(room, wide).unwrap();
        assert!(
            store
                .room_scoped_backfill_cursor(room, channel)
                .unwrap()
                .is_none()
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
        };
        let mirror = RoomScopedBackfillCursor {
            before: Some((9, RoomOperationId::from_bytes([0x63; 32]))),
            done: false,
            full: true,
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
    }

    #[test]
    fn window_reset_clears_multiple_bounded_batches_only_in_the_selected_room() {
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
                RoomScopedHistoryWindow::at(RoomScopedHistoryChoice::All, window.chosen_at_ms),
            )
            .unwrap();
        for channel in channels {
            assert!(
                store
                    .room_scoped_backfill_cursor(room, channel)
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(
            store.room_scoped_backfill_cursor(other, witness).unwrap(),
            Some(cursor)
        );
        assert_eq!(store.room_scoped_history_window(other).unwrap(), window);
    }
}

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
        cursors.insert(key.as_slice(), value.as_slice())?;
    }
    Ok(true)
}
