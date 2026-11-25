//! Slot-isolated inbox reads and durable acknowledgement; hints never consume bits.

use crate::transaction::WriteTransaction;
use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreCommit, StoreError,
    authority::understood,
    data, dormancy, schema,
    tables::{self, ReadTables},
};
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, decode_canonical_body},
    mailbox::{
        copy::Copy,
        ids::CopyId,
        inbox::{Ack, AckDisposition, Get, Pending, PendingEntry},
        replies::{AckReply, GetReply, GetState, PendingReply},
    },
};

impl Store {
    /// Scans at most 1,024 ordered rows and returns only this current slot's headers.
    pub fn pending(
        &self,
        sample: ClockSample,
        actor: &Actor,
        context: &RequestContext,
        request: &Pending,
    ) -> Result<PendingReply> {
        self.read_with_activity(sample, Some(actor), context, |tx, now| {
            self.pending_tx(tx, actor, context, request, now)
        })
    }
    pub(crate) fn pending_tx(
        &self,
        tx: &impl ReadTables,
        actor: &Actor,
        context: &RequestContext,
        request: &Pending,
        now: u64,
    ) -> Result<PendingReply> {
        understood(request)?;
        let access = self.current_slot(tx, actor, context)?;
        let rows = crate::order::rows(
            tx,
            access.allocation,
            request.after_seq,
            1024,
            data::TURN_BYTES,
        )?;
        let mut items = Vec::new();
        let mut next = request.after_seq;
        let mut more = rows.len() == 1024;
        for entry in rows {
            if items.len() >= usize::from(request.limit) {
                more = true;
                break;
            }
            next = entry.sequence;
            let id = entry.id;
            let row = match data::metadata(tx, id) {
                Ok(Some(row)) => row,
                Ok(None) => continue,
                Err(error) if tables::unknown(&error) => continue,
                Err(error) => return Err(error),
            };
            if row.allocation != access.allocation || row.sequence != next {
                return Err(StoreError::Integrity);
            }
            if row.pending_bitmap & data::bit(access.position)? == 0
                || now > data::fence(row.header.decode()?.not_after)?
            {
                continue;
            }
            items.push(CanonicalBytes::from_value(&PendingEntry {
                seq: next,
                header: row.header,
                ext: Default::default(),
            })?);
        }
        Ok(PendingReply {
            items: BoundedVec::new(items).map_err(|_| StoreError::Integrity)?,
            next_after: next,
            more,
            ext: Default::default(),
        })
    }

    /// Reads each requested identity independently; per-item failures do not stop later reads.
    pub fn get(
        &self,
        sample: ClockSample,
        actor: &Actor,
        context: &RequestContext,
        request: &Get,
    ) -> Result<Vec<Result<GetReply>>> {
        self.read_with_activity(sample, Some(actor), context, |tx, now| {
            understood(request)?;
            let access = self.current_slot(tx, actor, context)?;
            let mut cursor = GetCursor {
                allocation: access.allocation,
                position: access.position,
                now,
                budget: usize::try_from(request.byte_budget)
                    .map_err(|_| StoreError::Malformed)?
                    .min(data::TURN_BYTES),
            };
            request
                .ids
                .as_slice()
                .iter()
                .enumerate()
                .map(|(index, id)| {
                    let index = u8::try_from(index).map_err(|_| StoreError::Malformed)?;
                    Ok(get_one(
                        tx,
                        &mut cursor,
                        *id,
                        index,
                        usize::from(index) + 1 == request.ids.len(),
                    ))
                })
                .collect()
        })
    }

    /// Clears only the caller's pending bits; only STORED establishes holder evidence.
    pub fn ack(
        &self,
        sample: ClockSample,
        actor: &Actor,
        context: &RequestContext,
        request: &Ack,
    ) -> Result<StoreCommit<AckReply>> {
        self.write(sample, false, |tx, now| {
            self.ack_tx(tx, actor, context, request, now)
        })
    }
    pub(crate) fn ack_tx(
        &self,
        tx: &WriteTransaction,
        actor: &Actor,
        context: &RequestContext,
        request: &Ack,
        now: u64,
    ) -> Result<AckReply> {
        understood(request)?;
        let access = self.current_slot(tx, actor, context)?;
        dormancy::touch_slot_tx(tx, access.allocation, access.slot, now)?;
        let bit = data::bit(access.position)?;
        for bytes in request.entries.as_slice() {
            let entry = bytes.decode()?;
            let mut row = match data::metadata(tx, entry.copy_id) {
                Ok(Some(row)) => row,
                Ok(None) => continue,
                Err(error) if tables::unknown(&error) => continue,
                Err(error) => return Err(error),
            };
            if row.allocation != access.allocation || row.pending_bitmap & bit == 0 {
                continue;
            }
            let next = row.pending_bitmap & !bit;
            let first_holder = !row.holder_evidence && entry.disposition == AckDisposition::STORED;
            if next == 0 {
                if row.holder_evidence || first_holder {
                    // Someone stored the body: the mailbox copy may go.
                    data::terminalize_copy_tx(tx, &row, false)?;
                } else {
                    // No holder evidence: the last ACK was NOT_ADDRESSED or REJECTED, often
                    // for a slot that is dormant now. Keep the body and its ORDER row so the
                    // returning slot can backfill it; expiry still bounds the stay.
                    data::update_slot_counts(tx, row.allocation, bit, row.sequence, false)?;
                    row.pending_bitmap = 0;
                    row.retained_for_backfill = true;
                    tables::put(tx, schema::COPY_META, entry.copy_id.as_bytes(), &row)?;
                }
                continue;
            }
            data::update_slot_counts(tx, row.allocation, bit, row.sequence, false)?;
            row.holder_evidence |= first_holder;
            row.pending_bitmap = next;
            tables::put(tx, schema::COPY_META, entry.copy_id.as_bytes(), &row)?;
            if first_holder {
                data::set_evictable(tx, &row)?;
            }
        }
        Ok(AckReply {
            processed: u8::try_from(request.entries.len()).map_err(|_| StoreError::Malformed)?,
            ext: Default::default(),
        })
    }
}

struct GetCursor {
    allocation: hub_core::mailbox::ids::AllocationId,
    position: u8,
    now: u64,
    budget: usize,
}
fn get_one(
    tx: &impl ReadTables,
    cursor: &mut GetCursor,
    id: CopyId,
    index: u8,
    last: bool,
) -> Result<GetReply> {
    let mut reply = GetReply {
        index,
        last,
        state: GetState::GONE,
        id,
        copy: None,
        ext: Default::default(),
    };
    let Some(row) = data::metadata(tx, id)? else {
        return Ok(reply);
    };
    if row.allocation != cursor.allocation
        || row.pending_bitmap & data::bit(cursor.position)? == 0
        || cursor.now > data::fence(row.header.decode()?.not_after)?
    {
        return Ok(reply);
    }
    let bytes =
        tables::raw_get(tx, schema::COPY_BODIES, id.as_bytes())?.ok_or(StoreError::Integrity)?;
    if bytes.len() > cursor.budget {
        reply.state = GetState::BUDGET_EXHAUSTED;
        return Ok(reply);
    }
    let copy: Copy = decode_canonical_body(&bytes)?;
    if copy.header.as_bytes() != row.header.as_bytes() {
        return Err(StoreError::Integrity);
    }
    let length = bytes.len();
    reply.copy = Some(CanonicalBytes::from_bytes(bytes)?);
    reply.state = GetState::BODY;
    cursor.budget = cursor
        .budget
        .checked_sub(length)
        .ok_or(StoreError::Integrity)?;
    Ok(reply)
}
