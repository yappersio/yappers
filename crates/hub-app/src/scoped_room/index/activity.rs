//! Per-channel visible activity. Ordered candidates are metadata only; a visibility change
//! restarts a durable seek cursor. Each worker/read turn inspects at most 64 candidates.
use super::*;
use hub_store::{DECRYPT_QUEUE_KEY_BYTES, decrypt_queue_key};
const ACTIVITY_TAG: u8 = 0x78; // 0x77 belongs to moderation deletion cursors.
const SUMMARY_TAG: u8 = 0x79;
pub(in crate::scoped_room) const QUEUED: u8 = 10;
const PAGE: usize = 64;
fn prefix(room: RoomId, channel: RoomChannelId) -> Vec<u8> {
    [
        room.as_bytes().as_slice(),
        &[ACTIVITY_TAG],
        channel.as_bytes(),
    ]
    .concat()
}
fn summary_key(room: RoomId, channel: RoomChannelId) -> Vec<u8> {
    [
        room.as_bytes().as_slice(),
        &[SUMMARY_TAG],
        channel.as_bytes(),
    ]
    .concat()
}
fn marker(room: RoomId, channel: RoomChannelId) -> Vec<u8> {
    decrypt_queue_key(
        room,
        QUEUED,
        ChannelKeyEpochId::from_bytes(*channel.as_bytes()),
        RoomOperationId::from_bytes(ZERO_ID),
    )
    .to_vec()
}
pub(super) fn missing(
    rows: &Rows<'_>,
    room: RoomId,
    channel: RoomChannelId,
    target: RoomOperationId,
    at: u64,
) -> Result<bool, ScopedRoomError> {
    let mut key = prefix(room, channel);
    key.extend(at.to_be_bytes());
    key.extend(target.as_bytes());
    Ok(rows.get(Table::IndexMeta, &key)?.is_none())
}
pub(super) fn invalidate(rows: &mut Rows<'_>, room: RoomId, channel: RoomChannelId) {
    rows.delete(Table::IndexMeta, &summary_key(room, channel));
    rows.put(Table::DecryptQueue, &marker(room, channel), Vec::new());
}
pub(super) fn record(
    rows: &mut Rows<'_>,
    room: RoomId,
    channel: RoomChannelId,
    target: RoomOperationId,
    at: u64,
    candidate: bool,
    visible: bool,
) -> Result<(), ScopedRoomError> {
    let mut key = prefix(room, channel);
    key.extend(at.to_be_bytes());
    key.extend(target.as_bytes());
    if candidate {
        rows.put(Table::IndexMeta, &key, Vec::new());
    } else {
        rows.delete(Table::IndexMeta, &key);
    }
    let summary = summary_key(room, channel);
    let held = rows
        .get(Table::IndexMeta, &summary)?
        .map(|value| decode_summary(&value))
        .transpose()?;
    if visible {
        let maximum = if held.is_some() {
            true
        } else {
            let start = prefix(room, channel);
            let end = [start.clone(), vec![255; 40]].concat();
            rows.last(Table::IndexMeta, &start, &end)?
                .is_some_and(|(last, _)| last == key)
        };
        if maximum {
            let at = held.flatten().map_or(at, |old| old.max(at));
            rows.put(
                Table::IndexMeta,
                &summary,
                [vec![1], at.to_be_bytes().to_vec()].concat(),
            );
            let job = marker(room, channel);
            if rows.get(Table::DecryptQueue, &job)?.is_some() {
                rows.delete(Table::DecryptQueue, &job);
            }
            return Ok(());
        }
    } else if held.is_some_and(|old| old != Some(at)) {
        return Ok(());
    }
    invalidate(rows, room, channel);
    Ok(())
}

fn decode_summary(value: &[u8]) -> Result<Option<u64>, ScopedRoomError> {
    match value {
        [1] => Ok(None),
        [1, rest @ ..] if rest.len() == 8 => Ok(Some(u64::from_be_bytes(rest.try_into().unwrap()))),
        _ => Err(corrupt()),
    }
}
pub(in crate::scoped_room) struct ActivityWork {
    pub(in crate::scoped_room) rows: usize,
    pub(in crate::scoped_room) channel: RoomChannelId,
    pub(in crate::scoped_room) ready: bool,
    at: Option<u64>,
}
pub(in crate::scoped_room) fn run_queued(
    batch: &mut IndexBatch<'_>,
    key: &[u8],
    cursor: &[u8],
    budget: usize,
) -> Result<ActivityWork, ScopedRoomError> {
    if key.len() != DECRYPT_QUEUE_KEY_BYTES || key[32] != QUEUED || key[65..] != [0; 32] {
        return Err(corrupt());
    }
    let channel = RoomChannelId::from_bytes(key[33..65].try_into().unwrap());
    let room = batch.room_id;
    let start = prefix(room, channel);
    let mut ceiling = if cursor.is_empty() {
        [start.clone(), vec![255; 40]].concat()
    } else {
        if cursor.len() != start.len() + 41 || cursor[0] != 1 || !cursor[1..].starts_with(&start) {
            return Err(corrupt());
        }
        cursor[1..].to_vec()
    };
    let mut work = ActivityWork {
        rows: 0,
        channel,
        ready: false,
        at: None,
    };
    let limit = budget.saturating_sub(2).min(PAGE);
    if limit == 0 {
        work.rows = budget.max(1);
        return Ok(work);
    }
    for _ in 0..limit {
        if ceiling < start {
            work.ready = true;
            break;
        }
        let Some((candidate, _)) = batch.rows.last(Table::IndexMeta, &start, &ceiling)? else {
            work.ready = true;
            break;
        };
        work.rows += 1;
        if candidate.len() != start.len() + 40 {
            return Err(corrupt());
        }
        let operation = RoomOperationId::from_bytes(
            candidate[start.len() + 8..]
                .try_into()
                .map_err(|_| corrupt())?,
        );
        if let Some(row) = batch.content(operation)? {
            let listed = batch.listing(operation, &row)?;
            if listed.shown && !listed.deleted {
                work.ready = true;
                work.at = Some(row.created_at_ms);
                break;
            }
        }
        ceiling = before(&candidate);
    }
    #[cfg(test)]
    {
        batch
            .app
            .scoped_room_runtime
            .dashboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .activity_rows += work.rows;
    }
    if work.ready {
        let mut value = vec![1];
        if let Some(at) = work.at {
            value.extend(at.to_be_bytes());
        }
        batch
            .rows
            .put(Table::IndexMeta, &summary_key(room, channel), value);
        batch.rows.delete(Table::DecryptQueue, key);
    } else {
        batch
            .rows
            .put(Table::DecryptQueue, key, [vec![1], ceiling].concat());
    }
    work.rows += 2;
    Ok(work)
}
pub(in crate::scoped_room) fn latest_activity(
    app: &Arc<HubApp>,
    room: RoomId,
    channel: RoomChannelId,
    history: ScopedChannelHistory,
) -> Result<Option<u64>, ScopedRoomError> {
    ensure_index_ready(app, room)?;
    let key = summary_key(room, channel);
    if let Some(value) = app.store().room_scoped_index_get(Table::IndexMeta, &key)? {
        return Ok(decode_summary(&value)?.filter(|at| history.shows(*at)));
    }
    // Small/empty channels complete a single bounded metadata turn on demand, including
    // offline reads. Large visibility changes leave their cursor for the owned worker.
    let uses = app.scoped_rooms();
    let owner = uses.room_owner(room)?;
    let _guard = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut batch = IndexBatch::new(app, room);
    if let Some(value) = batch.rows.get(Table::IndexMeta, &key)? {
        return Ok(decode_summary(&value)?.filter(|at| history.shows(*at)));
    }
    let job = marker(room, channel);
    let cursor = batch
        .rows
        .get(Table::DecryptQueue, &job)?
        .unwrap_or_default();
    let work = run_queued(&mut batch, &job, &cursor, PAGE + 2)?;
    app.store()
        .commit_room_scoped_index_deferred(&batch.into_delta()?)?;
    if work.ready {
        Ok(work.at.filter(|at| history.shows(*at)))
    } else {
        Err(ScopedRoomError::Pending { missing: 1 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_summary_and_cursor_formats_fail_closed() {
        assert_eq!(decode_summary(&[1]).unwrap(), None);
        assert_eq!(
            decode_summary(&[vec![1], 42u64.to_be_bytes().to_vec()].concat()).unwrap(),
            Some(42)
        );
        for bad in [vec![], vec![0], vec![2], vec![1, 0], vec![1; 10]] {
            assert!(decode_summary(&bad).is_err());
        }
        let directory = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let room = RoomId::from_bytes([17; 32]);
        let channel = RoomChannelId::from_bytes([18; 32]);
        let mut batch = IndexBatch::new(&app, room);
        assert!(run_queued(&mut batch, &marker(room, channel), &[2], 66).is_err());
        let mut key = marker(room, channel);
        key[96] = 1;
        assert!(run_queued(&mut batch, &key, &[], 66).is_err());
        assert!(!batch.rows.has_writes());
    }
}
