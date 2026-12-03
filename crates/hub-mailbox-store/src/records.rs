//! Durable paged publications with exact retries, protected current records and bounded cleanup.

use hub_core::mailbox::storage_types::record_rows::StoredRecordState;
mod admission;
mod lifecycle;
mod maintenance;
pub(crate) mod policy;
pub(crate) mod read_budget;

use crate::transaction::WriteTransaction;
use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreCommit, StoreError, authority, schema,
    tables::{self, ReadTables},
};
use hub_core::{
    bounded::BoundedBytes,
    codec::decode_canonical_body,
    mailbox::{
        ids::{AllocationId, SlotId},
        records::RecordKind,
        replies::{RecordGetReply, RecordPutReply},
        requests::{RecordGet, RecordPut},
        storage_types::record_rows::{RecordPointerRow, StoredRecordRow},
    },
};
use hub_crypto::mailbox::verify_record_head;

pub(crate) enum RecordMutation {
    Applied(RecordPutReply),
    Deferred,
}

impl Store {
    pub(crate) fn validate_control_plan_tx(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
        plan: &hub_core::mailbox::provisioning::Plan,
    ) -> Result<()> {
        for kind in RECORD_KINDS {
            if pointer(tx, allocation, kind)?.charged_bytes
                > policy::plan_budget(&self.config, plan, kind)
            {
                return Err(StoreError::Quota);
            }
        }
        if crate::counters::allocation_usage(tx, allocation)?.authority_snapshots
            > plan.authority_max_snapshots
        {
            return Err(StoreError::Quota);
        }
        Ok(())
    }

    /// Durably stores one candidate page or returns an exact completed-publication retry.
    /// Retired-cache cleanup may commit maintenance and return RetryLater without accepting the page.
    pub fn record_put(
        &self,
        clock: ClockSample,
        actor: &Actor,
        context: &RequestContext,
        request: &RecordPut,
    ) -> Result<StoreCommit<RecordPutReply>> {
        let committed = self.write(clock, true, |tx, now| {
            self.record_put_tx(tx, actor, context, request, now)
        })?;
        match committed.into_outcome() {
            RecordMutation::Applied(reply) => Ok(StoreCommit { value: reply }),
            RecordMutation::Deferred => Err(StoreError::RetryLater),
        }
    }

    pub(crate) fn record_put_tx(
        &self,
        tx: &WriteTransaction,
        actor: &Actor,
        context: &RequestContext,
        request: &RecordPut,
        now: u64,
    ) -> Result<RecordMutation> {
        authority::understood(request)?;
        let access = self.current_slot(tx, actor, context)?;
        let roster = self
            .current_allocation(tx, access.allocation)?
            .roster
            .decode()?;
        if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
            return Err(StoreError::AllocationClosed);
        }
        let head = request.head.decode()?;
        policy::page_shape(&head, request.page_index, request.page.as_slice())?;
        let publisher = self.current_publisher_slot(tx, access.allocation, head.publisher_slot)?;
        verify_record_head(
            publisher.signing_key,
            self.config.store_id,
            access.allocation,
            &head,
        )
        .map_err(|_| StoreError::Auth)?;
        crate::dormancy::touch_slot_tx(tx, access.allocation, access.slot, now)?;
        // A record written is real use (`standing.rs`).
        crate::standing::mark_use(tx, access.allocation)?;
        self.put_publication_page(tx, access.allocation, &access.plan, request, &head, now)
    }

    /// Reads one authorized current or retained page, committing activity only when due.
    /// Read grants and recovery readers do not refresh an unrelated device slot.
    pub fn record_get(
        &self,
        clock: ClockSample,
        actor: Option<&Actor>,
        context: &RequestContext,
        request: &RecordGet,
    ) -> Result<RecordGetReply> {
        let activity_actor =
            actor.filter(|actor| request.read_proof.is_none() && actor.slot().is_some());
        self.read_with_activity(clock, activity_actor, context, |tx, now| {
            self.record_get_tx(tx, actor, context, request, now)
        })
    }

    pub(crate) fn record_get_tx(
        &self,
        tx: &impl ReadTables,
        actor: Option<&Actor>,
        context: &RequestContext,
        request: &RecordGet,
        now: u64,
    ) -> Result<RecordGetReply> {
        let access = self.record_reader(tx, actor, context, request)?;
        let pointer = pointer(tx, access.allocation, request.kind)?;
        let id = request
            .record_id
            .or(pointer.current)
            .ok_or(StoreError::NotFound)?;
        let key = schema::record_key(access.allocation, request.kind, &id);
        let row: StoredRecordRow =
            tables::get(tx, schema::RECORD_HEADS, &key)?.ok_or(StoreError::NotFound)?;
        let head = row.head.decode()?;
        if row.state == StoredRecordState::DELETING
            || (row.state == StoredRecordState::RETIRED
                && head.kind != RecordKind::ACCOUNT_AUTHORITY)
        {
            return Err(StoreError::NotFound);
        }
        if head.record_id != id || head.kind != request.kind {
            return Err(StoreError::Integrity);
        }
        if request.page_index >= head.page_count {
            return Err(StoreError::NotFound);
        }
        let page = tables::raw_get(
            tx,
            schema::RECORD_PAGES,
            &schema::page_key(access.allocation, request.kind, &id, request.page_index),
        )?
        .ok_or(StoreError::Integrity)?;
        policy::page_shape(&head, request.page_index, &page).map_err(|_| StoreError::Integrity)?;
        if let Some((grant, limit)) = access.public_read {
            self.authority_reads.charge(
                grant,
                &context.remote_endpoint,
                u64::try_from(page.len()).map_err(|_| StoreError::Integrity)?,
                limit,
                now,
            )?;
        }
        Ok(RecordGetReply {
            head: row.head,
            page_index: request.page_index,
            page: BoundedBytes::new(page).map_err(|_| StoreError::Integrity)?,
            ext: Default::default(),
        })
    }

    /// Advances restart-safe record expiry/abandonment and bounded physical page reclamation.
    pub fn cleanup_records(&self, clock: ClockSample) -> Result<StoreCommit<usize>> {
        self.write(clock, true, |tx, now| self.maintain_records_tx(tx, now))
    }

    /// One record maintenance page; a row it cannot process is quarantined
    /// (SRV-08), so candidate expiry and record GC keep running past it.
    pub(crate) fn cleanup_record_work(
        &self,
        clock: ClockSample,
    ) -> Result<crate::MaintenanceOutcome> {
        Ok(self
            .page_or_quarantine(clock, |at| {
                Ok(self
                    .write(clock, true, |tx, now| {
                        self.maintain_record_work_tx(tx, now, at)
                    })?
                    .into_outcome())
            })?
            .unwrap_or(crate::MaintenanceOutcome {
                processed: 1,
                expired_items: 0,
                more_due_work: true,
                quarantined: 1,
                quarantine_stopped: false,
            }))
    }

    pub(crate) fn cancel_record_candidates_tx(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        removed: &[SlotId],
    ) -> Result<()> {
        for code in RECORD_KINDS {
            let pointers = pointer(tx, allocation, code)?;
            if let Some(id) = pointers.candidate {
                let candidate: hub_core::mailbox::storage_types::record_rows::CandidateRecordRow =
                    tables::get(
                        tx,
                        schema::RECORD_CANDIDATES,
                        &schema::record_key(allocation, code, &id),
                    )?
                    .ok_or(StoreError::Integrity)?;
                if removed.contains(&candidate.head.decode()?.publisher_slot) {
                    self.abandon_candidate(tx, allocation, code, id)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn cancel_all_record_candidates_tx(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
    ) -> Result<()> {
        for kind in RECORD_KINDS {
            if let Some(id) = pointer(tx, allocation, kind)?.candidate {
                self.abandon_candidate(tx, allocation, kind, id)?;
            }
        }
        Ok(())
    }
}

const RECORD_KINDS: [RecordKind; 3] = [
    RecordKind::RECOVERY,
    RecordKind::REQUEST_POLICY,
    RecordKind::ACCOUNT_AUTHORITY,
];

pub(super) fn pointer(
    tx: &impl ReadTables,
    allocation: AllocationId,
    kind: RecordKind,
) -> Result<RecordPointerRow> {
    Ok(tables::get(
        tx,
        schema::RECORD_POINTERS,
        &schema::record_prefix(allocation, kind),
    )?
    .unwrap_or(RecordPointerRow {
        current: None,
        candidate: None,
        supersession_sequence: 0,
        charged_bytes: 0,
        steady_bytes: 0,
        ext: Default::default(),
    }))
}

pub(super) fn decode_key(key: &[u8]) -> Result<(AllocationId, RecordKind, [u8; 32])> {
    if key.len() != 66 {
        return Err(StoreError::Integrity);
    }
    let allocation = key
        .get(..32)
        .and_then(|b| b.try_into().ok())
        .ok_or(StoreError::Integrity)?;
    let kind = key
        .get(32..34)
        .and_then(|b| b.try_into().ok())
        .map(u16::from_be_bytes)
        .ok_or(StoreError::Integrity)?;
    let id = key
        .get(34..)
        .and_then(|b| b.try_into().ok())
        .ok_or(StoreError::Integrity)?;
    let kind = RecordKind::from_code(kind).ok_or(StoreError::Integrity)?;
    if !kind.is_known() {
        return Err(StoreError::Unsupported);
    }
    Ok((AllocationId::from_bytes(allocation), kind, id))
}

pub(super) fn decode_row<T: hub_core::codec::CanonicalBody>(bytes: &[u8]) -> Result<T> {
    Ok(decode_canonical_body(bytes)?)
}

pub(super) fn usage(
    tx: &impl ReadTables,
    allocation: AllocationId,
) -> Result<hub_core::mailbox::storage_types::counters::AllocationUsage> {
    tables::get(tx, schema::ALLOCATION_USAGE, allocation.as_bytes())?.ok_or(StoreError::Integrity)
}

#[cfg(test)]
mod activity_tests;
#[cfg(test)]
mod evolution_tests;
#[cfg(test)]
pub(crate) mod fixtures;
#[cfg(test)]
mod maintenance_tests;
#[cfg(test)]
mod tests;
