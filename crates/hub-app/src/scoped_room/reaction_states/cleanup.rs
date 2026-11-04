//! Resumable derived-row reclamation. Queue cursors commit with every page. The target
//! visibility marker and reactor generation make logical deletion independent of page order.
use super::*;
use hub_core::ids::ChannelKeyEpochId;
use std::collections::BTreeSet;

pub(in crate::scoped_room) const TARGET_FORGET: u8 = 6;
pub(in crate::scoped_room) const TARGET_DROP: u8 = 7;
pub(in crate::scoped_room) const REACTOR_DROP: u8 = 8;
pub(in crate::scoped_room) const TARGET_RESTORE: u8 = 9;
const PAGE: usize = 64;
const HIDDEN: &[u8] = b"hub.reaction-hidden.v1";
const EPOCH: &[u8] = b"hub.reactor-generation.v1";

pub(in crate::scoped_room) fn hidden_key(topic: RoomScopeId, target: RoomOperationId) -> Vec<u8> {
    [HIDDEN, &pair(topic, target)].concat()
}
fn epoch_key(topic: RoomScopeId, reactor: AccountId) -> Vec<u8> {
    [EPOCH, topic.as_bytes(), reactor.as_bytes()].concat()
}
fn job(rows: &Rows<'_>, kind: u8, topic: RoomScopeId, id: &[u8; 32]) -> Vec<u8> {
    decrypt_queue_key(
        rows.room_id(),
        kind,
        ChannelKeyEpochId::from_bytes(*topic.as_bytes()),
        RoomOperationId::from_bytes(*id),
    )
    .to_vec()
}
fn epoch(value: &[u8]) -> Result<u64, ScopedRoomError> {
    // Existing derived reverse-index values were empty and belong to generation zero.
    if value.is_empty() {
        return Ok(0);
    }
    Ok(u64::from_be_bytes(value.try_into().map_err(|_| corrupt())?))
}
pub(in crate::scoped_room) fn reactor_epoch(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    reactor: AccountId,
) -> Result<u64, ScopedRoomError> {
    epoch(
        &rows
            .get(Table::IndexMeta, &epoch_key(topic, reactor))?
            .unwrap_or_default(),
    )
}
pub(in crate::scoped_room) fn hidden(
    rows: &Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    Ok(rows
        .get(Table::IndexMeta, &hidden_key(topic, target))?
        .is_some())
}
pub(in crate::scoped_room) fn forget_target(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    deleted: bool,
) -> Result<(), ScopedRoomError> {
    let key = hidden_key(topic, target);
    let was = rows.get(Table::IndexMeta, &key)?;
    if was.as_deref() == Some(&[1]) || (!deleted && was.is_some()) {
        return Ok(());
    }
    rows.put(Table::IndexMeta, &key, vec![u8::from(deleted)]);
    rows.delete(
        Table::DecryptQueue,
        &job(rows, TARGET_RESTORE, topic, target.as_bytes()),
    );
    if deleted {
        rows.delete(
            Table::DecryptQueue,
            &job(rows, TARGET_FORGET, topic, target.as_bytes()),
        );
    }
    let marker = job(
        rows,
        if deleted { TARGET_DROP } else { TARGET_FORGET },
        topic,
        target.as_bytes(),
    );
    rows.put(Table::DecryptQueue, &marker, vec![0]);
    Ok(())
}
pub(in crate::scoped_room) fn unhide_target(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    let previous = rows.get(Table::IndexMeta, &hidden_key(topic, target))?;
    if previous.as_deref() == Some(&[1]) {
        return Ok(false);
    }
    if previous.is_none() {
        return Ok(true);
    }
    rows.delete(Table::IndexMeta, &hidden_key(topic, target));
    rows.delete(
        Table::DecryptQueue,
        &job(rows, TARGET_FORGET, topic, target.as_bytes()),
    );
    Ok(true)
}
pub(in crate::scoped_room) fn queue_restore(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    let marker = job(rows, TARGET_RESTORE, topic, target.as_bytes());
    let (start, end) = prefix_range(&pair(topic, target), REACTION_STATES_KEY_BYTES);
    if rows.get(Table::DecryptQueue, &marker)?.is_none()
        && !rows
            .range(Table::ReactionStates, &start, &end, 1)?
            .is_empty()
    {
        rows.put(Table::DecryptQueue, &marker, Vec::new());
    }
    Ok(())
}
pub(in crate::scoped_room) fn restore_target(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    if unhide_target(rows, topic, target)? {
        queue_restore(rows, topic, target)?;
    }
    Ok(())
}
pub(in crate::scoped_room) fn forget_reactor(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    reactor: AccountId,
) -> Result<(), ScopedRoomError> {
    let next = reactor_epoch(rows, topic, reactor)?
        .checked_add(1)
        .ok_or_else(corrupt)?;
    rows.put(
        Table::IndexMeta,
        &epoch_key(topic, reactor),
        next.to_be_bytes().to_vec(),
    );
    let marker = job(rows, REACTOR_DROP, topic, reactor.as_bytes());
    rows.put(Table::DecryptQueue, &marker, next.to_be_bytes().to_vec());
    Ok(())
}
pub(in crate::scoped_room) fn clear_stale_state(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    reactor: AccountId,
) -> Result<bool, ScopedRoomError> {
    let Some(reverse) = rows.get(
        Table::ReactionReactors,
        &reaction_reactors_key(topic, reactor, target),
    )?
    else {
        return Ok(false);
    };
    if epoch(&reverse)? >= reactor_epoch(rows, topic, reactor)? {
        return Ok(false);
    }
    remove_state(rows, topic, target, reactor, true)?;
    Ok(true)
}
fn remove_state(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    target: RoomOperationId,
    reactor: AccountId,
    deleted: bool,
) -> Result<Option<RoomChannelId>, ScopedRoomError> {
    let Some(mut stored) = get(rows, topic, target, reactor)? else {
        if deleted {
            delete(rows, topic, target, reactor)?;
        }
        return Ok(None);
    };
    let channel = stored.record.unsigned.channel_id;
    count(
        rows,
        topic,
        target,
        reactor,
        &stored.counted_entries(),
        &stored.set,
        &[],
    )?;
    if deleted {
        delete(rows, topic, target, reactor)?;
    } else if stored.counted != 0 {
        stored.counted = 0;
        put(rows, topic, &stored)?;
    }
    Ok(Some(channel))
}

pub(in crate::scoped_room) struct CleanupWork {
    /// Actual puts/deletes, including chip, rank, counted-entry and summary rows.
    /// Inspected state/reverse pairs cost at least two units even when already current.
    pub(in crate::scoped_room) rows: usize,
    pub(in crate::scoped_room) channels: BTreeSet<RoomChannelId>,
}
pub(in crate::scoped_room) fn run_cleanup(
    rows: &mut Rows<'_>,
    marker: &[u8],
    value: &[u8],
    budget: usize,
) -> Result<CleanupWork, ScopedRoomError> {
    let before = rows.write_count();
    if budget < 2 {
        return Ok(CleanupWork {
            rows: budget.max(1),
            channels: BTreeSet::new(),
        });
    }
    let kind = marker[32];
    let topic = RoomScopeId::from_bytes(id_at(marker, 33)?);
    let subject = id_at(marker, 65)?;
    let mut work = CleanupWork {
        rows: 1,
        channels: BTreeSet::new(),
    };
    if kind == TARGET_RESTORE {
        let target = RoomOperationId::from_bytes(subject);
        let (start, end) = prefix_range(&pair(topic, target), REACTION_STATES_KEY_BYTES);
        let from = if value.is_empty() {
            start
        } else {
            after(value)
        };
        let limit = (budget - 1).min(PAGE);
        let found = rows.range(Table::ReactionStates, &from, &end, limit)?;
        for (key, _) in &found {
            queue(
                rows,
                rows.room_id(),
                target,
                AccountId::from_bytes(id_at(key, 64)?),
            );
        }
        work.rows = (found.len() + 1).max(1);
        if found.len() == limit {
            rows.put(Table::DecryptQueue, marker, found.last().unwrap().0.clone());
        } else {
            rows.delete(Table::DecryptQueue, marker);
        }
        return Ok(work);
    }
    let (table, prefix, cursor, phase) = if kind == REACTOR_DROP {
        if value.len() < 8 {
            return Err(corrupt());
        }
        let mut prefix = topic.as_bytes().to_vec();
        prefix.extend(subject);
        (Table::ReactionReactors, prefix, &value[8..], 0)
    } else {
        let phase = *value.first().ok_or_else(corrupt)?;
        let target = RoomOperationId::from_bytes(subject);
        if !hidden(rows, topic, target)? {
            rows.delete(Table::DecryptQueue, marker);
            return Ok(work);
        }
        (
            if phase == 0 {
                Table::ReactionStates
            } else {
                Table::ReactionChips
            },
            pair(topic, target),
            &value[1..],
            phase,
        )
    };
    let limit = if table == Table::ReactionChips {
        (budget - 1).min(PAGE)
    } else {
        ((budget - 1) / 2).min(PAGE)
    };
    if limit == 0 {
        return Ok(work);
    }
    let mut end = prefix.clone();
    end.extend([255; 256]);
    let from = if cursor.is_empty() {
        prefix
    } else {
        after(cursor)
    };
    let found = rows.range(table, &from, &end, limit)?;
    let mut processed = 0;
    let mut charged = 0;
    for (key, _) in &found {
        if table == Table::ReactionChips {
            processed += 1;
            charged += 1;
            rows.delete(table, key);
            continue;
        }
        let (target, reactor) = if kind == REACTOR_DROP {
            (
                RoomOperationId::from_bytes(id_at(key, 64)?),
                AccountId::from_bytes(subject),
            )
        } else {
            (
                RoomOperationId::from_bytes(subject),
                AccountId::from_bytes(id_at(key, 64)?),
            )
        };
        let stored = get(rows, topic, target, reactor)?;
        // One removed entry deletes its counted row and replaces chip/rank rows (at most
        // four mutations); permanent state removal also changes the signed-state summary.
        let reserve = 3 + 4 * stored
            .as_ref()
            .map_or(0, |state| state.counted.count_ones() as usize);
        if charged + reserve + 1 > budget {
            break;
        }
        let row_before = rows.write_count();
        if kind == REACTOR_DROP {
            if let Some(stored) = get(rows, topic, target, reactor)? {
                work.channels.insert(stored.record.unsigned.channel_id);
            }
            clear_stale_state(rows, topic, target, reactor)?;
        } else if let Some(channel) =
            remove_state(rows, topic, target, reactor, kind == TARGET_DROP)?
        {
            work.channels.insert(channel);
        }
        processed += 1;
        charged += (rows.write_count() - row_before).max(2);
    }
    if processed == 0 && !found.is_empty() {
        work.rows = budget;
        return Ok(work);
    }
    work.rows = (charged + 1).max(rows.write_count() - before + 1);
    if processed < found.len() || found.len() == limit {
        let mut next = if kind == REACTOR_DROP {
            value[..8].to_vec()
        } else {
            vec![phase]
        };
        next.extend(&found[processed - 1].0);
        rows.put(Table::DecryptQueue, marker, next);
    } else if kind != REACTOR_DROP && phase == 0 {
        rows.put(Table::DecryptQueue, marker, vec![1]);
    } else {
        rows.delete(Table::DecryptQueue, marker);
    }
    Ok(work)
}

/// A read settles only its visible targets against outstanding reactor purges. It never
/// walks that reactor's history. If more work is needed, the caller commits and retries.
pub(in crate::scoped_room) fn settle_targets(
    rows: &mut Rows<'_>,
    topic: RoomScopeId,
    targets: &[RoomOperationId],
    budget: usize,
) -> Result<bool, ScopedRoomError> {
    let start = job(rows, REACTOR_DROP, topic, &[0; 32]);
    let end = job(rows, REACTOR_DROP, topic, &[255; 32]);
    let purges = rows.range(Table::DecryptQueue, &start, &end, PAGE + 1)?;
    if purges.len() > PAGE {
        return Ok(false);
    }
    let mut work = 0;
    for target in targets {
        for (marker, _) in &purges {
            let reactor = AccountId::from_bytes(id_at(marker, 65)?);
            let Some(reverse) = rows.get(
                Table::ReactionReactors,
                &reaction_reactors_key(topic, reactor, *target),
            )?
            else {
                continue;
            };
            if epoch(&reverse)? >= reactor_epoch(rows, topic, reactor)? {
                continue;
            }
            let stored = get(rows, topic, *target, reactor)?;
            let reserve = 3 + 4 * stored
                .as_ref()
                .map_or(0, |state| state.counted.count_ones() as usize);
            if work + reserve > budget {
                return Ok(false);
            }
            let before = rows.write_count();
            if clear_stale_state(
                rows,
                topic,
                *target,
                AccountId::from_bytes(id_at(marker, 65)?),
            )? {
                work += (rows.write_count() - before).max(2);
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
pub(super) mod tests;
