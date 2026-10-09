//! Receipt cache evidence follows retained replay bindings, independently of live payload quota.
//! Transport evidence:4096 per sender/generation plus live packets. Genuine
//! relationship proof pins follow source retention. Activity display copies follow
//! the actual20,000-row/account feed, grant no delivery authority, and survive a
//! rebuild of the derived transport indexes. Sender cardinality is not capped here.
use super::{
    InboxStoreError,
    codec::{decode_delivery_binding, decode_indexed_receipt, decode_packet_binding},
    persistence::{delivery_key, packet_key, replay_binding_key},
    repository::{DELIVERY_KEY_PREFIX, REPLAY_BINDING_KEY_BYTES},
};
use crate::{StoreError, StoreResult, schema};
use hub_core::{
    ids::{DeliveryId, PacketId},
    receipt::Receipt,
};
use redb::{ReadableTable, ReadableTableMetadata};
use std::ops::Bound;
const CURSOR: &[u8] = b"cursor";
const USAGE: &[u8] = b"usage";
pub(super) const TURN_ROWS: usize = 128;

fn key(prefix: u8, id: &[u8]) -> Vec<u8> {
    let mut key = vec![prefix];
    key.extend_from_slice(id);
    key
}
fn count(bytes: &[u8]) -> Result<u64, InboxStoreError> {
    Ok(u64::from_be_bytes(bytes.try_into().map_err(|_| {
        InboxStoreError::Corrupt("receipt retention count")
    })?))
}
fn usage(write: &redb::WriteTransaction) -> Result<[u64; 5], InboxStoreError> {
    let table = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?;
    let Some(value) = table.get(USAGE).map_err(StoreError::from)? else {
        return Err(InboxStoreError::Corrupt("receipt retention usage missing"));
    };
    if value.value().len() != 40 {
        return Err(InboxStoreError::Corrupt("receipt retention usage invalid"));
    }
    Ok([
        count(&value.value()[..8])?,
        count(&value.value()[8..16])?,
        count(&value.value()[16..24])?,
        count(&value.value()[24..32])?,
        count(&value.value()[32..])?,
    ])
}
fn store_usage(write: &redb::WriteTransaction, usage: [u64; 5]) -> Result<(), InboxStoreError> {
    let bytes = usage
        .into_iter()
        .flat_map(u64::to_be_bytes)
        .collect::<Vec<_>>();
    write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?
        .insert(USAGE, bytes.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}
fn change(value: u64, added: u64, removed: u64) -> Result<u64, InboxStoreError> {
    value
        .checked_add(added)
        .and_then(|value| value.checked_sub(removed))
        .ok_or(InboxStoreError::Corrupt("receipt retention usage overflow"))
}
pub(crate) fn initialize_in_write(write: &redb::WriteTransaction, fresh: bool) -> StoreResult<()> {
    super::activity_receipts::initialize(write, fresh)?;
    let mut table = write.open_table(schema::INBOX_RETENTION)?;
    if table.get(CURSOR)?.is_none() {
        let occupied = table.get(USAGE)?.is_some() || table.len()? > 2;
        table.insert(
            CURSOR,
            if occupied {
                &[6u8][..]
            } else if fresh {
                &[5u8][..]
            } else {
                &[0u8][..]
            },
        )?;
        table.insert(USAGE, &[0u8; 40][..])?;
    }
    drop(table);
    // The cursor persists across opens: every publication staged while the cache is not being
    // cleared pins its receipt in the same writer, and clearing (phase 6) ends by walking the
    // publications again, so a reopen never restarts the walk.
    repair_header(write).map_err(|_| StoreError::Corrupt("receipt retention cache initialization"))
}
fn phase(write: &redb::WriteTransaction) -> Result<u8, InboxStoreError> {
    let table = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?;
    let value = table
        .get(CURSOR)
        .map_err(StoreError::from)?
        .ok_or(InboxStoreError::Corrupt("receipt retention cursor missing"))?;
    value
        .value()
        .first()
        .copied()
        .filter(|phase| *phase <= 6)
        .ok_or(InboxStoreError::Corrupt("receipt retention phase"))
}
fn reset_cache(write: &redb::WriteTransaction) -> Result<(), InboxStoreError> {
    let mut table = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?;
    table.insert(CURSOR, &[6u8][..]).map_err(StoreError::from)?;
    table
        .insert(USAGE, &[0u8; 40][..])
        .map_err(StoreError::from)?;
    Ok(())
}
fn repair_header(write: &redb::WriteTransaction) -> Result<(), InboxStoreError> {
    let checked = (|| {
        let stage = phase(write)?;
        let cursor = write
            .open_table(schema::INBOX_RETENTION)
            .map_err(StoreError::from)?
            .get(CURSOR)
            .map_err(StoreError::from)?
            .ok_or(InboxStoreError::Corrupt("retention cursor missing"))?
            .value()
            .to_vec();
        let after = cursor.len().saturating_sub(1);
        let valid = match stage {
            0 | 1 => after == 0 || after == 64,
            2 => after == 0 || after == 76,
            3 => after == 0 || after == 32,
            4 => after == 0 || after == 17 || after == 17 + REPLAY_BINDING_KEY_BYTES,
            5 => after == 0,
            6 => after <= 33,
            _ => false,
        };
        if !valid {
            return Ok(false);
        }
        let counts = usage(write)?;
        if counts[1] > counts[0] || counts[3] > counts[0] || counts[4] > counts[2] {
            return Ok(false);
        }
        if stage == 5 {
            let rows = write
                .open_table(schema::INBOX_RETENTION)
                .map_err(StoreError::from)?
                .len()
                .map_err(StoreError::from)?;
            let bindings = write
                .open_table(schema::REPLAY_BINDINGS)
                .map_err(StoreError::from)?
                .len()
                .map_err(StoreError::from)?;
            let Some(display_rows) =
                super::activity_receipts::row_count(write).map_err(InboxStoreError::Store)?
            else {
                return Ok(true);
            };
            let expected = [4, bindings, counts[0], counts[1], counts[3], display_rows]
                .into_iter()
                .try_fold(0u64, |total, part| {
                    total
                        .checked_add(part)
                        .ok_or(InboxStoreError::Corrupt("retention cache row count"))
                })?;
            if rows != expected {
                return Ok(false);
            }
        }
        Ok(true)
    })();
    match checked {
        Ok(true) => Ok(()),
        Ok(false) | Err(InboxStoreError::Corrupt(_)) => reset_cache(write),
        Err(error) => Err(error),
    }
}

pub(super) fn anchor(
    write: &redb::WriteTransaction,
    packet: PacketId,
    replay_key: &[u8],
) -> Result<(), InboxStoreError> {
    if phase(write)? == 6 {
        return Ok(());
    }
    write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?
        .insert(key(b'a', packet.as_bytes()).as_slice(), replay_key)
        .map_err(StoreError::from)?;
    Ok(())
}
pub(crate) fn pin_receipt(
    write: &redb::WriteTransaction,
    packet: PacketId,
    witness: &[u8],
) -> Result<(), InboxStoreError> {
    if phase(write)? == 6 {
        return Ok(());
    }
    let mut counters = usage(write)?;
    let mut table = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?;
    if table
        .get(key(b'e', packet.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Ok(());
    }
    table
        .insert(key(b'e', packet.as_bytes()).as_slice(), witness)
        .map_err(StoreError::from)?;
    if table
        .get(key(b'r', packet.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        let bytes = write
            .open_table(schema::INBOX_RECEIPTS)
            .map_err(StoreError::from)?
            .get(packet.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .ok_or(InboxStoreError::Corrupt("source proof receipt missing"))?
            .value()
            .len() as u64;
        counters[3] = change(counters[3], 1, 0)?;
        counters[4] = change(counters[4], bytes, 0)?;
    }
    drop(table);
    store_usage(write, counters)
}

pub(super) fn register_receipt(
    write: &redb::WriteTransaction,
    receipt: &Receipt,
    encoded_bytes: usize,
) -> Result<(), InboxStoreError> {
    if phase(write)? == 6 {
        return Ok(());
    }
    let reference = key(b'r', receipt.unsigned.packet_id.as_bytes());
    let delivery = receipt.unsigned.delivery_id;
    let refkey = key(b'd', delivery.as_bytes());
    let mut counters = usage(write)?;
    let mut table = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?;
    let existing = table
        .get(reference.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    if let Some(existing) = existing {
        if existing.as_slice() != delivery.as_bytes() || counters[0] == 0 {
            drop(table);
            reset_cache(write)?;
        }
        return Ok(());
    }
    let refs_result = table
        .get(refkey.as_slice())
        .map_err(StoreError::from)?
        .map(|value| count(value.value()))
        .transpose();
    let refs = match refs_result {
        Ok(refs) => refs.unwrap_or(0),
        Err(InboxStoreError::Corrupt(_)) => {
            drop(table);
            reset_cache(write)?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    if refs > counters[0] {
        drop(table);
        reset_cache(write)?;
        return Ok(());
    }
    counters[0] = change(counters[0], 1, 0)?;
    counters[2] = change(counters[2], encoded_bytes as u64, 0)?;
    if table
        .get(key(b'e', receipt.unsigned.packet_id.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        counters[3] = change(counters[3], 1, 0)?;
        counters[4] = change(counters[4], encoded_bytes as u64, 0)?;
    }
    if refs == 0 {
        let bytes = write
            .open_table(schema::INBOX)
            .map_err(StoreError::from)?
            .get(delivery_key(delivery).as_slice())
            .map_err(StoreError::from)?
            .ok_or(InboxStoreError::Corrupt(
                "retained receipt delivery missing",
            ))?
            .value()
            .len() as u64;
        counters[1] = change(counters[1], 1, 0)?;
        counters[2] = change(counters[2], bytes, 0)?;
    }
    table
        .insert(reference.as_slice(), delivery.as_bytes().as_slice())
        .map_err(StoreError::from)?;
    table
        .insert(
            refkey.as_slice(),
            change(refs, 1, 0)?.to_be_bytes().as_slice(),
        )
        .map_err(StoreError::from)?;
    drop(table);
    store_usage(write, counters)
}
pub(super) fn forget_receipt(
    write: &redb::WriteTransaction,
    packet: PacketId,
) -> Result<(), InboxStoreError> {
    forget_receipt_inner(write, packet, false)
}
pub(super) fn forget_refused(
    write: &redb::WriteTransaction,
    packet: PacketId,
) -> Result<(), InboxStoreError> {
    forget_receipt_inner(write, packet, true)
}
fn forget_receipt_inner(
    write: &redb::WriteTransaction,
    packet: PacketId,
    refused: bool,
) -> Result<(), InboxStoreError> {
    write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?
        .remove(key(b'a', packet.as_bytes()).as_slice())
        .map_err(StoreError::from)?;
    let pending = phase(write)?;
    if !refused && (pending < 2 || pending == 6) {
        return Ok(());
    }
    let pinned = pinned_in_write(write, packet)?;
    if !refused && phase(write)? == 6 {
        return Ok(());
    }
    write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?
        .remove(key(b'a', packet.as_bytes()).as_slice())
        .map_err(StoreError::from)?;
    if pinned {
        if refused {
            return Err(InboxStoreError::Corrupt("refused receipt is source proof"));
        }
        return Ok(());
    }
    if !refused {
        let receipt = write
            .open_table(schema::INBOX_RECEIPTS)
            .map_err(StoreError::from)?
            .get(packet.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_indexed_receipt(value.value()))
            .transpose()?;
        if let Some(receipt) = receipt {
            super::activity_receipts::preserve(write, &receipt.receipt)
                .map_err(InboxStoreError::Store)?;
        }
    }
    let removed = write
        .open_table(schema::INBOX_RECEIPTS)
        .map_err(StoreError::from)?
        .remove(packet.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().len() as u64);
    let mut counters = usage(write)?;
    let complete_references = phase(write)? >= 4;
    let mut table = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?;
    table
        .remove(key(b'a', packet.as_bytes()).as_slice())
        .map_err(StoreError::from)?;
    let reference = table
        .remove(key(b'r', packet.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let Some(reference) = reference else {
        return Ok(());
    };
    let Ok(selector) = <[u8; 16]>::try_from(reference.as_slice()) else {
        drop(table);
        reset_cache(write)?;
        return Ok(());
    };
    let delivery = DeliveryId::from_bytes(selector);
    let refkey = key(b'd', delivery.as_bytes());
    let refs = table
        .get(refkey.as_slice())
        .map_err(StoreError::from)?
        .map(|value| count(value.value()))
        .transpose();
    let refs = match refs {
        Ok(Some(refs)) if refs > 0 && refs <= counters[0] => refs - 1,
        Ok(_) | Err(InboxStoreError::Corrupt(_)) => {
            drop(table);
            reset_cache(write)?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    counters[0] = change(counters[0], 0, 1)?;
    counters[2] = change(counters[2], 0, removed.unwrap_or(0))?;
    if refs == 0 {
        table.remove(refkey.as_slice()).map_err(StoreError::from)?;
        counters[1] = change(counters[1], 0, 1)?;
        // Until the legacy receipt scan finishes, unknown old references may
        // still exist. Preserve their delivery row for the later bounded sweep.
        let row = write
            .open_table(schema::INBOX)
            .map_err(StoreError::from)?
            .get(delivery_key(delivery).as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().len() as u64)
            .unwrap_or(0);
        counters[2] = change(counters[2], 0, row)?;
        if complete_references {
            write
                .open_table(schema::INBOX)
                .map_err(StoreError::from)?
                .remove(delivery_key(delivery).as_slice())
                .map_err(StoreError::from)?;
        }
    } else {
        table
            .insert(refkey.as_slice(), refs.to_be_bytes().as_slice())
            .map_err(StoreError::from)?;
    }
    drop(table);
    store_usage(write, counters)
}
/// Each stage examines at most `limit` rows; cursors advance over examined rows,
/// including unanchored legacy receipts. No historical scan occurs at schema open.
pub(super) fn maintain_in_write(
    write: &redb::WriteTransaction,
    limit: usize,
) -> Result<usize, InboxStoreError> {
    let limit = limit.min(512);
    let display_examined =
        super::activity_receipts::maintain(write, limit).map_err(InboxStoreError::Store)?;
    repair_header(write)?;
    let limit = limit - display_examined;
    if limit == 0 {
        return Ok(display_examined);
    }
    let cursor = {
        let table = write
            .open_table(schema::INBOX_RETENTION)
            .map_err(StoreError::from)?;
        table
            .get(CURSOR)
            .map_err(StoreError::from)?
            .ok_or(InboxStoreError::Corrupt("receipt retention cursor missing"))?
            .value()
            .to_vec()
    };
    let stage = cursor[0];
    if stage == 5 {
        return Ok(display_examined);
    }
    let after = &cursor[1..];
    if stage == 4 {
        let (next, examined) = sweep_deliveries(write, after, limit)?;
        write
            .open_table(schema::INBOX_RETENTION)
            .map_err(StoreError::from)?
            .insert(CURSOR, next.as_slice())
            .map_err(StoreError::from)?;
        return Ok(examined + display_examined);
    }
    let table = write
        .open_table(match stage {
            0 => schema::RELATIONSHIP_EVENT_PUBLICATION,
            1 => schema::RELATIONSHIP_PUBLICATION,
            2 => schema::REPLAY_BINDINGS,
            3 => schema::INBOX_RECEIPTS,
            6 => schema::INBOX_RETENTION,
            _ => return Err(InboxStoreError::Corrupt("receipt retention stage")),
        })
        .map_err(StoreError::from)?;
    let start = [b'a'];
    let mut end = [0xff; 17];
    end[0] = b't';
    let lower = if after.is_empty() {
        if stage == 6 {
            Bound::Included(start.as_slice())
        } else {
            Bound::Unbounded
        }
    } else {
        Bound::Excluded(after)
    };
    let upper = if stage == 6 {
        Bound::Included(end.as_slice())
    } else {
        Bound::Unbounded
    };
    let range: (Bound<&[u8]>, Bound<&[u8]>) = (lower, upper);
    let rows = table
        .range::<&[u8]>(range)
        .map_err(StoreError::from)?
        .take(limit)
        .map(|entry| {
            let (key, value) = entry.map_err(StoreError::from)?;
            Ok((key.value().to_vec(), value.value().to_vec()))
        })
        .collect::<Result<Vec<_>, InboxStoreError>>()?;
    drop(table);
    for (rowkey, value) in &rows {
        match stage {
            0 | 1 => {
                let packet =
                    crate::relationship::receipt_pin_for_publication_row(rowkey, value, stage == 0)
                        .map_err(|_| {
                            InboxStoreError::Corrupt("relationship receipt pin backfill")
                        })?;
                let mut witness = vec![stage];
                witness.extend_from_slice(rowkey);
                pin_receipt(write, packet, &witness)?;
            }
            2 => {
                let binding = decode_packet_binding(value)?;
                anchor(write, binding.packet_id, rowkey)?;
            }
            3 => {
                let indexed = decode_indexed_receipt(value)?;
                let packet = indexed.receipt.unsigned.packet_id;
                let anchored = write
                    .open_table(schema::INBOX_RETENTION)
                    .map_err(StoreError::from)?
                    .get(key(b'a', packet.as_bytes()).as_slice())
                    .map_err(StoreError::from)?
                    .is_some();
                let live = write
                    .open_table(schema::INBOX)
                    .map_err(StoreError::from)?
                    .get(packet_key(packet).as_slice())
                    .map_err(StoreError::from)?
                    .is_some();
                let pinned = write
                    .open_table(schema::INBOX_RETENTION)
                    .map_err(StoreError::from)?
                    .get(key(b'e', packet.as_bytes()).as_slice())
                    .map_err(StoreError::from)?
                    .is_some();
                if anchored || live || pinned {
                    register_receipt(write, &indexed.receipt, value.len())?;
                } else {
                    forget_receipt(write, packet)?;
                }
            }
            6 => {
                if rowkey.as_slice() != CURSOR {
                    write
                        .open_table(schema::INBOX_RETENTION)
                        .map_err(StoreError::from)?
                        .remove(rowkey.as_slice())
                        .map_err(StoreError::from)?;
                }
            }
            _ => unreachable!(),
        }
    }
    let next = if rows.len() < limit {
        if stage == 6 {
            store_usage(write, [0; 5])?;
            vec![0]
        } else {
            vec![stage + 1]
        }
    } else {
        let mut next = vec![stage];
        next.extend_from_slice(&rows.last().expect("full batch").0);
        next
    };
    write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?
        .insert(CURSOR, next.as_slice())
        .map_err(StoreError::from)?;
    Ok(rows.len() + display_examined)
}

/// Stage 4: drops each inbox delivery row that no counted receipt references and no replay
/// binding names. The counts are a cache and never the authority: before a row goes, its
/// sender's replay bindings are read. That read resumes across turns -- the cursor then holds
/// the delivery row and the last binding read -- so a turn examines about `limit` rows however
/// many bindings a sender holds. Returns the next cursor and the rows examined.
fn sweep_deliveries(
    write: &redb::WriteTransaction,
    after: &[u8],
    limit: usize,
) -> Result<(Vec<u8>, usize), InboxStoreError> {
    const ROW: usize = 17;
    let mut examined = 0;
    let (mut previous, mut verifying) = if after.len() > ROW {
        (
            None,
            Some((after[..ROW].to_vec(), Some(after[ROW..].to_vec()))),
        )
    } else {
        ((!after.is_empty()).then(|| after.to_vec()), None)
    };
    loop {
        if let Some((row, bindings_after)) = verifying.take() {
            let budget = limit.saturating_sub(examined).max(1);
            match unbound_delivery_scan(write, &row, bindings_after.as_deref(), budget)? {
                BindingScan::Paused { last, scanned } => {
                    examined += scanned;
                    return Ok((
                        [&[4u8][..], row.as_slice(), last.as_slice()].concat(),
                        examined,
                    ));
                }
                BindingScan::Finished { scanned } => {
                    examined += scanned;
                    previous = Some(row);
                }
            }
        }
        if examined >= limit {
            let next = [&[4u8][..], previous.as_deref().unwrap_or_default()].concat();
            return Ok((next, examined));
        }
        let start = [DELIVERY_KEY_PREFIX];
        let mut end = [0xff; ROW];
        end[0] = DELIVERY_KEY_PREFIX;
        let lower = previous
            .as_deref()
            .map_or(Bound::Included(start.as_slice()), Bound::Excluded);
        let row = write
            .open_table(schema::INBOX)
            .map_err(StoreError::from)?
            .range::<&[u8]>((lower, Bound::Included(end.as_slice())))
            .map_err(StoreError::from)?
            .next()
            .transpose()
            .map_err(StoreError::from)?
            .map(|(key, _)| key.value().to_vec());
        let Some(row) = row else {
            return Ok((vec![5], examined));
        };
        examined += 1;
        let referenced = row.len() != ROW
            || write
                .open_table(schema::INBOX_RETENTION)
                .map_err(StoreError::from)?
                .get(key(b'd', &row[1..]).as_slice())
                .map_err(StoreError::from)?
                .is_some();
        if referenced {
            previous = Some(row);
        } else {
            verifying = Some((row, None));
        }
    }
}

enum BindingScan {
    /// `scanned` bindings read up to `last`, none naming the delivery yet.
    Paused { last: Vec<u8>, scanned: usize },
    /// The row is decided: kept, or dropped because nothing names it.
    Finished { scanned: usize },
}

/// Reads at most `limit` of the replay bindings of the sender of delivery row `row`, after
/// `after`. A binding naming the delivery, or one that does not decode, keeps the row, as does
/// a delivery row that does not decode (the audit reports it). With every binding read and
/// none naming it, the row goes unless a receipt counted it meanwhile.
fn unbound_delivery_scan(
    write: &redb::WriteTransaction,
    row: &[u8],
    after: Option<&[u8]>,
    limit: usize,
) -> Result<BindingScan, InboxStoreError> {
    let delivery = DeliveryId::from_bytes(
        row[1..]
            .try_into()
            .map_err(|_| InboxStoreError::Corrupt("receipt retention delivery cursor"))?,
    );
    let value = write
        .open_table(schema::INBOX)
        .map_err(StoreError::from)?
        .get(row)
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let Some(Ok(binding)) = value.map(|value| decode_delivery_binding(&value)) else {
        return Ok(BindingScan::Finished { scanned: 0 });
    };
    let start = replay_binding_key(binding.sender, 0);
    let end = replay_binding_key(binding.sender, u64::MAX);
    let lower = match after {
        Some(after) if after.len() == start.len() && after[..68] == start[..68] => {
            Bound::Excluded(after)
        }
        _ => Bound::Included(start.as_slice()),
    };
    let mut scanned = 0;
    let mut last = Vec::new();
    {
        let bindings = write
            .open_table(schema::REPLAY_BINDINGS)
            .map_err(StoreError::from)?;
        for entry in bindings
            .range::<&[u8]>((lower, Bound::Included(end.as_slice())))
            .map_err(StoreError::from)?
        {
            if scanned == limit {
                return Ok(BindingScan::Paused { last, scanned });
            }
            let (key, value) = entry.map_err(StoreError::from)?;
            scanned += 1;
            if decode_packet_binding(value.value())
                .map_or(true, |bound| bound.delivery_id == delivery)
            {
                return Ok(BindingScan::Finished { scanned });
            }
            last = key.value().to_vec();
        }
    }
    let referenced = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?
        .get(key(b'd', delivery.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .is_some();
    if !referenced {
        write
            .open_table(schema::INBOX)
            .map_err(StoreError::from)?
            .remove(row)
            .map_err(StoreError::from)?;
    }
    Ok(BindingScan::Finished { scanned })
}

pub(super) fn pending_in_read(read: &redb::ReadTransaction) -> Result<bool, InboxStoreError> {
    let table = read
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?;
    let Some(cursor) = table.get(CURSOR).map_err(StoreError::from)? else {
        return Ok(true);
    };
    let Some(usage) = table.get(USAGE).map_err(StoreError::from)? else {
        return Ok(true);
    };
    Ok(cursor.value() != [5u8]
        || usage.value().len() != 40
        || super::activity_receipts::pending(read).map_err(InboxStoreError::Store)?)
}
fn pin_witness(packet: PacketId, witness: &[u8], row: Option<&[u8]>) -> bool {
    let Some(row) = row else {
        return false;
    };
    if witness.len() != 65 || witness[0] > 1 {
        return false;
    }
    crate::relationship::receipt_pin_for_publication_row(&witness[1..], row, witness[0] == 0)
        .is_ok_and(|actual| actual == packet)
}
pub(super) fn pinned_in_read(
    read: &redb::ReadTransaction,
    packet: PacketId,
) -> Result<bool, InboxStoreError> {
    let witness = read
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?
        .get(key(b'e', packet.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let Some(witness) = witness else {
        return Ok(false);
    };
    if witness.len() != 65 || witness[0] > 1 {
        return Ok(false);
    }
    let row = read
        .open_table(if witness[0] == 0 {
            schema::RELATIONSHIP_EVENT_PUBLICATION
        } else {
            schema::RELATIONSHIP_PUBLICATION
        })
        .map_err(StoreError::from)?
        .get(&witness[1..])
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    Ok(pin_witness(packet, &witness, row.as_deref()))
}
pub(super) fn pinned_in_write(
    write: &redb::WriteTransaction,
    packet: PacketId,
) -> Result<bool, InboxStoreError> {
    let witness = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?
        .get(key(b'e', packet.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let Some(witness) = witness else {
        return Ok(false);
    };
    if witness.len() != 65 || witness[0] > 1 {
        reset_cache(write)?;
        return Ok(false);
    }
    let row = write
        .open_table(if witness[0] == 0 {
            schema::RELATIONSHIP_EVENT_PUBLICATION
        } else {
            schema::RELATIONSHIP_PUBLICATION
        })
        .map_err(StoreError::from)?
        .get(&witness[1..])
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    if !pin_witness(packet, &witness, row.as_deref()) {
        reset_cache(write)?;
        return Ok(false);
    }
    Ok(pin_witness(packet, &witness, row.as_deref()))
}
/// A legacy delivery with no counted references is ambiguous until the receipt
/// backfill completes; never use an unanchored transport row as replay authority.
pub(super) fn delivery_retained(
    write: &redb::WriteTransaction,
    delivery: DeliveryId,
) -> Result<bool, InboxStoreError> {
    if phase(write)? == 6 {
        return Err(InboxStoreError::RetentionBackfillPending);
    }
    let table = write
        .open_table(schema::INBOX_RETENTION)
        .map_err(StoreError::from)?;
    if table
        .get(key(b'd', delivery.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Ok(true);
    }
    drop(table);
    if phase(write)? < 4 || phase(write)? == 6 {
        return Err(InboxStoreError::RetentionBackfillPending);
    }
    Ok(false)
}

#[cfg(test)]
pub(super) fn snapshot_for_test(read: &redb::ReadTransaction) -> ([u64; 5], bool) {
    let table = read.open_table(schema::INBOX_RETENTION).unwrap();
    let value = table.get(USAGE).unwrap().unwrap();
    let counts =
        std::array::from_fn(|index| count(&value.value()[index * 8..index * 8 + 8]).unwrap());
    (counts, !pending_in_read(read).unwrap())
}
