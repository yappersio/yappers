//! Candidate CAS, exact page retry and reservation by the bytes received
//! (MS-1): a new candidate checks its declared size against the plan, but
//! reserves only its head; each page reserves its own bytes as it arrives,
//! so a head that declares a large record and sends nothing holds next to
//! nothing.

use super::{RecordMutation, decode_row, maintenance::GcBudget, pointer, policy};
use crate::transaction::WriteTransaction;
use crate::{Result, Store, StoreError, counters, schema, tables};
use hub_core::mailbox::storage_types::record_rows::StoredRecordState;
use hub_core::mailbox::{
    ids::AllocationId,
    provisioning::Plan,
    records::{RecordHead, RecordKind},
    replies::RecordPutReply,
    requests::RecordPut,
    storage_types::{
        record_rows::{CandidateRecordRow, StoredRecordRow},
        retirement::RetiredAuthorityRecord,
    },
};

/// What a record write replaces.
#[derive(Clone, Copy, Default)]
struct Replaced {
    /// The bytes the current record and its replacement both hold until it completes.
    credit: u64,
    /// The replacement, so far, is no larger than the current record.
    no_larger: bool,
}

impl Store {
    pub(super) fn put_publication_page(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        plan: &Plan,
        request: &RecordPut,
        head: &RecordHead,
        now: u64,
    ) -> Result<RecordMutation> {
        let key = schema::record_key(allocation, head.kind, &head.record_id);
        let page_key = schema::page_key(allocation, head.kind, &head.record_id, request.page_index);
        if let Some(stored) = tables::get::<StoredRecordRow>(tx, schema::RECORD_HEADS, &key)? {
            if stored.state == StoredRecordState::DELETING {
                return Err(StoreError::RetryLater);
            }
            if stored.head.as_bytes() != request.head.as_bytes()
                || tables::raw_get(tx, schema::RECORD_PAGES, &page_key)?.as_deref()
                    != Some(request.page.as_slice())
            {
                return Err(StoreError::Conflict);
            }
            return Ok(RecordMutation::Applied(reply(head.record_id, true)));
        }
        let pointers = pointer(tx, allocation, head.kind)?;
        let mut candidate = if let Some(id) = pointers.candidate {
            let existing: CandidateRecordRow = tables::get(
                tx,
                schema::RECORD_CANDIDATES,
                &schema::record_key(allocation, head.kind, &id),
            )?
            .ok_or(StoreError::Integrity)?;
            if now.saturating_sub(existing.last_progress_ms) >= policy::DAY_MS {
                self.abandon_candidate(tx, allocation, head.kind, id)?;
                return Ok(RecordMutation::Deferred);
            }
            if id != head.record_id {
                return Err(StoreError::RetryLater);
            }
            if existing.head.as_bytes() != request.head.as_bytes()
                || existing.retire_previous_day != request.retire_previous_day
            {
                return Err(StoreError::Conflict);
            }
            existing
        } else {
            if pointers.current != head.expected_current {
                return Err(StoreError::Conflict);
            }
            let current_charge = self.check_new_revision(tx, allocation, head)?;
            let declared = policy::charge(head)?;
            if current_charge
                .checked_add(declared)
                .ok_or(StoreError::Quota)?
                > policy::plan_budget(&self.config, plan, head.kind)
                || (head.kind == RecordKind::ACCOUNT_AUTHORITY
                    && u64::from(plan.authority_max_snapshots) < 1 + u64::from(current_charge != 0))
            {
                return Err(StoreError::Quota);
            }
            let reserved = policy::HEAD_CHARGE;
            let replaced = Replaced {
                credit: current_charge,
                no_larger: current_charge >= reserved,
            };
            if !self.make_record_room(tx, allocation, plan, head.kind, reserved, replaced)? {
                return Ok(RecordMutation::Deferred);
            }
            self.reserve_record(tx, allocation, head.kind, head.record_id, reserved)?;
            CandidateRecordRow {
                head: request.head.clone(),
                last_progress_ms: now,
                received_pages: 0,
                received_bytes: 0,
                reserved_charge: reserved,
                retire_previous_day: request.retire_previous_day,
                ext: Default::default(),
            }
        };
        if let Some(existing) = tables::raw_get(tx, schema::RECORD_PAGES, &page_key)? {
            if existing != request.page.as_slice() {
                return Err(StoreError::Conflict);
            }
            return Ok(RecordMutation::Applied(reply(head.record_id, false)));
        }
        candidate.received_pages = candidate
            .received_pages
            .checked_add(1)
            .ok_or(StoreError::Integrity)?;
        candidate.received_bytes = candidate
            .received_bytes
            .checked_add(request.page.len() as u64)
            .ok_or(StoreError::Integrity)?;
        if candidate.received_pages > head.page_count
            || candidate.received_bytes > u64::from(head.total_bytes)
        {
            return Err(StoreError::Malformed);
        }
        // The page's own bytes, reserved now that they are here. The fair share judges what
        // stays once the replacement is complete: the larger of the current record and what
        // has arrived of this one.
        let page_charge = (request.page.len() as u64)
            .checked_add(policy::PAGE_CHARGE)
            .ok_or(StoreError::Malformed)?;
        let arrived = candidate
            .reserved_charge
            .checked_add(page_charge)
            .ok_or(StoreError::Integrity)?;
        let current = self.current_charge(tx, allocation, head.kind)?;
        let replaced = Replaced {
            credit: current.min(arrived),
            no_larger: arrived <= current,
        };
        if !self.make_record_room(tx, allocation, plan, head.kind, page_charge, replaced)? {
            return Ok(RecordMutation::Deferred);
        }
        self.grow_reservation(tx, allocation, head.kind, page_charge)?;
        candidate.reserved_charge = candidate
            .reserved_charge
            .checked_add(page_charge)
            .ok_or(StoreError::Integrity)?;
        candidate.last_progress_ms = now;
        tables::raw_put(tx, schema::RECORD_PAGES, &page_key, request.page.as_slice())?;
        tables::put(tx, schema::RECORD_CANDIDATES, &key, &candidate)?;
        let complete = candidate.received_pages == head.page_count;
        if complete {
            self.activate_record(tx, allocation, head, &candidate, now)?;
        }
        Ok(RecordMutation::Applied(reply(head.record_id, complete)))
    }

    fn check_new_revision(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        head: &RecordHead,
    ) -> Result<u64> {
        let pointers = pointer(tx, allocation, head.kind)?;
        let Some(id) = pointers.current else {
            return Ok(0);
        };
        let current: StoredRecordRow = tables::get(
            tx,
            schema::RECORD_HEADS,
            &schema::record_key(allocation, head.kind, &id),
        )?
        .ok_or(StoreError::Integrity)?;
        if current.state != StoredRecordState::CURRENT {
            return Err(StoreError::Integrity);
        }
        let revision = current.head.decode()?.revision;
        if head.revision < revision {
            return Err(StoreError::Stale);
        }
        if head.revision == revision {
            return Err(StoreError::Conflict);
        }
        Ok(current.charged_bytes)
    }

    /// The charge of the current record of `kind`, or 0 without one.
    fn current_charge(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        kind: RecordKind,
    ) -> Result<u64> {
        let Some(id) = pointer(tx, allocation, kind)?.current else {
            return Ok(0);
        };
        let current: StoredRecordRow = tables::get(
            tx,
            schema::RECORD_HEADS,
            &schema::record_key(allocation, kind, &id),
        )?
        .ok_or(StoreError::Integrity)?;
        Ok(current.charged_bytes)
    }

    /// Adds `charge` to the reservation of the candidate of `kind`.
    fn grow_reservation(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        kind: RecordKind,
        charge: u64,
    ) -> Result<()> {
        let mut pointer = pointer(tx, allocation, kind)?;
        let mut global = counters::global(tx)?;
        let mut usage = super::usage(tx, allocation)?;
        pointer.charged_bytes = pointer
            .charged_bytes
            .checked_add(charge)
            .ok_or(StoreError::Full)?;
        global.record_bytes = global
            .record_bytes
            .checked_add(charge)
            .ok_or(StoreError::Full)?;
        let charged = usage
            .record_bytes
            .checked_add(charge)
            .ok_or(StoreError::Full)?;
        counters::set_record_bytes(&mut global, &mut usage, charged)?;
        counters::put_global(tx, &global)?;
        counters::put_allocation_usage(tx, allocation, &usage)?;
        tables::put(
            tx,
            schema::RECORD_POINTERS,
            &schema::record_prefix(allocation, kind),
            &pointer,
        )
    }

    fn reserve_record(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        kind: RecordKind,
        id: [u8; 32],
        charge: u64,
    ) -> Result<()> {
        let mut pointer = pointer(tx, allocation, kind)?;
        let mut global = counters::global(tx)?;
        let mut usage = super::usage(tx, allocation)?;
        if pointer.candidate.is_some() {
            return Err(StoreError::Conflict);
        }
        pointer.candidate = Some(id);
        pointer.charged_bytes = pointer
            .charged_bytes
            .checked_add(charge)
            .ok_or(StoreError::Full)?;
        global.record_bytes = global
            .record_bytes
            .checked_add(charge)
            .ok_or(StoreError::Full)?;
        let charged = usage
            .record_bytes
            .checked_add(charge)
            .ok_or(StoreError::Full)?;
        counters::set_record_bytes(&mut global, &mut usage, charged)?;
        usage.record_candidates = usage
            .record_candidates
            .checked_add(1)
            .ok_or(StoreError::Full)?;
        if kind == RecordKind::ACCOUNT_AUTHORITY {
            usage.authority_snapshots = usage
                .authority_snapshots
                .checked_add(1)
                .ok_or(StoreError::Quota)?;
        }
        counters::put_global(tx, &global)?;
        counters::put_allocation_usage(tx, allocation, &usage)?;
        tables::put(
            tx,
            schema::RECORD_POINTERS,
            &schema::record_prefix(allocation, kind),
            &pointer,
        )
    }

    fn make_record_room(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        plan: &Plan,
        kind: RecordKind,
        charge: u64,
        replaced: Replaced,
    ) -> Result<bool> {
        let constraints = || -> Result<()> {
            let pointer = pointer(tx, allocation, kind)?;
            let usage = super::usage(tx, allocation)?;
            if pointer
                .charged_bytes
                .checked_add(charge)
                .ok_or(StoreError::Quota)?
                > policy::plan_budget(&self.config, plan, kind)
                // A new candidate (none reserved yet) counts as one more snapshot.
                || (pointer.candidate.is_none()
                    && kind == RecordKind::ACCOUNT_AUTHORITY
                    && usage.authority_snapshots >= plan.authority_max_snapshots)
            {
                return Err(StoreError::Quota);
            }
            let global = counters::global(tx)?;
            let Replaced { credit, no_larger } = if kind == RecordKind::ACCOUNT_AUTHORITY {
                Replaced::default()
            } else {
                replaced
            };
            // Resident request pools occupy the same record budget, so
            // records and pools together never pass it from either side; a
            // replacement's temporary overlap is credited (MB-1).
            if global
                .record_bytes
                .checked_add(crate::pools::total(tx)?)
                .and_then(|used| used.checked_add(charge))
                .is_none_or(|used| used.saturating_sub(credit) > self.config.record_bytes)
            {
                return Err(StoreError::Full);
            }
            // Keeping a record current at its size is no growth: no share refuses it.
            if no_larger {
                return Ok(());
            }
            policy::global_budget(tx, allocation, charge, credit, &global, &usage)
        };
        if ready(constraints())? {
            return Ok(true);
        }
        let prefix = schema::record_prefix(allocation, kind);
        let mut budget = GcBudget::new();
        let mut progressed = self.cleanup_record_prefix(tx, &prefix, &mut budget)? > 0;
        if ready(constraints())? {
            return Ok(true);
        }
        if kind == RecordKind::ACCOUNT_AUTHORITY {
            let mut retired =
                tables::scan_prefix(tx, schema::RECORD_RETIRED, &prefix, None, 33, 64 * 1024)?
                    .into_iter()
                    .map(|(_, bytes)| decode_row::<RetiredAuthorityRecord>(&bytes))
                    .collect::<Result<Vec<_>>>()?;
            if retired.len() > 32 {
                return Err(StoreError::Integrity);
            }
            retired.sort_by_key(|row| (row.supersession_sequence, row.record_id));
            if let Some(oldest) = retired.first() {
                self.retire_to_gc(tx, allocation, kind, oldest.record_id)?;
                progressed = true;
                self.cleanup_record_prefix(tx, &prefix, &mut budget)?;
            }
        }
        match constraints() {
            Ok(()) => Ok(true),
            Err(error) if progressed && pressure(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn reply(record_id: [u8; 32], complete: bool) -> RecordPutReply {
    RecordPutReply {
        record_id,
        complete,
        ext: Default::default(),
    }
}

fn pressure(error: &StoreError) -> bool {
    matches!(
        error,
        StoreError::Quota | StoreError::Full | StoreError::RetryLater
    )
}

fn ready(result: Result<()>) -> Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(error) if pressure(&error) => Ok(false),
        Err(error) => Err(error),
    }
}
