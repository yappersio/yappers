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
}
impl RoomScopedBackfillCursor {
    fn encode(self) -> Option<Vec<u8>> {
        let mut bytes = vec![1, u8::from(self.done), u8::from(self.before.is_some())];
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
        if bytes.first() != Some(&1) || bytes.get(1).is_none_or(|flag| *flag > 1) {
            return None;
        }
        let done = bytes[1] == 1;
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
        Some(Self { before, done })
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
    /// existing operations/floors/authority are untouched.
    pub fn put_room_scoped_history_window(
        &self,
        room: RoomId,
        window: RoomScopedHistoryWindow,
    ) -> StoreResult<()> {
        let canonical = RoomScopedHistoryWindow::at(window.choice, window.chosen_at_ms);
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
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
        write.commit()?;
        Ok(())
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
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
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
        write.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previous_116_store_preserves_its_lane_floor_and_reads_missing_windows_as_all() {
        use hub_core::ids::{DeviceId, RoomScopeId};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let room = RoomId::from_bytes([0x31; 32]);
        let scope = RoomScopeId::from_bytes([0x32; 32]);
        let device = DeviceId::from_bytes([0x33; 32]);
        let floor = crate::RoomScopedLaneFloor {
            seq: 2,
            operation_id: RoomOperationId::from_bytes([0x34; 32]),
            previous: RoomOperationId::from_bytes([0x35; 32]),
        };
        store
            .set_room_scoped_lane_floor(scope, device, 1, Some(floor))
            .unwrap();
        // Fixture-only rewind of the two new EMPTY derived tables. Existing
        // source/floor tables remain intact and the upgrade must not scan them.
        let write = store.database().begin_write().unwrap();
        write
            .delete_table(schema::ROOM_SCOPED_HISTORY_WINDOW)
            .unwrap();
        write
            .delete_table(schema::ROOM_SCOPED_BACKFILL_CURSORS)
            .unwrap();
        // Schema 119 added the replay order table.
        write.delete_table(schema::REPLAY_ORDER).unwrap();
        for table in [
            schema::ACCOUNT_BACKUP_ADOPTIONS,
            schema::BACKUP_TRUST_RECORDS,
            schema::BACKUP_HELD_COPIES,
            schema::BACKUP_HELD_META,
            schema::BACKUP_HOLDER_CHECKS,
            // Schema 121 added the own join link keys.
            schema::OWN_ROOM_LINK_KEYS,
            // Schema 122 added the restore rendezvous grants.
            schema::RESTORE_RENDEZVOUS_GRANTS_HELD,
            schema::RESTORE_RENDEZVOUS_GRANTS_SENT,
            // Schema 123 added the block intervals.
            schema::ACCOUNT_BLOCK_INTERVALS,
            // Schema 124 added the collection indexes.
            schema::CONTENT_PIN_DUE,
            schema::CONTENT_PIN_HASHES,
            schema::PHYSICAL_BLOB_ELIGIBLE,
            // Schema 125 added the unsent messages.
            schema::PENDING_SENDS,
            schema::PENDING_SEND_REQUESTS,
            schema::PENDING_SEND_RECEIPTS,
            // Schema 126 added the sibling mailbox carrier.
            schema::DM_SIBLING_CARRIER,
            schema::DM_SIBLING_CARRIER_ORDER,
        ] {
            write.delete_table(table).unwrap();
        }
        // Schema 118 replaced the owner-locator table; a 116 store still has the old one.
        write
            .delete_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
            .unwrap();
        write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
                "physical_owner_locators",
            ))
            .unwrap();
        write
            .open_table(schema::META)
            .unwrap()
            .insert(schema::SCHEMA_VERSION_KEY, 116)
            .unwrap();
        write.commit().unwrap();
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened.room_scoped_history_window(room).unwrap(),
            RoomScopedHistoryWindow::default()
        );
        assert_eq!(
            reopened.room_scoped_lane_floor(scope, device, 1).unwrap(),
            Some(floor)
        );
        assert!(
            reopened
                .room_scoped_backfill_cursor(room, RoomChannelId::from_bytes([0x36; 32]))
                .unwrap()
                .is_none()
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
                done: true
            }
            .encode()
            .is_none()
        );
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
        };
        assert!(
            store
                .compare_and_put_room_scoped_backfill_cursor(room, channel, narrow, None, cursor)
                .unwrap()
        );
        let completed = RoomScopedBackfillCursor {
            before: cursor.before,
            done: true,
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
