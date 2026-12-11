//! Immutable custody admission and writer-safe status. I01/I03: current authority
//! precedes retained-ID answers; no retry compares bytes, charges or wakes again.

use crate::transaction::WriteTransaction;
use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreCommit, StoreError,
    authority::understood,
    counters, data, eviction,
    quota::{self, Scope},
    rate, schema,
    tables::{self, ReadTables},
};
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox::{
        copy::{Copy, Wake},
        grants::Grant,
        ids::{AllocationId, SlotId},
        ops::FrameKind,
        provisioning::Plan,
        replies::{PutReply, PutState, StatusReply, StatusState},
        requests::{Put, Status},
        storage_types::{
            data_rows::{CopyMetaRow, PoolKind},
            slots::{AllocationState, SlotState},
        },
    },
};

pub(crate) struct Placement<'a> {
    pub(crate) allocation: AllocationId,
    pub(crate) plan: &'a Plan,
    pub(crate) epoch: u32,
    pub(crate) author_slot: Option<SlotId>,
    pub(crate) grant: Option<&'a Grant>,
    pub(crate) pool: PoolKind,
    /// A pool request's transport sender (`pools.rs`).
    pub(crate) sender: Option<[u8; 32]>,
    /// The allocation of a signed-in device on this store writing through a
    /// grant, when there is one (`standing.rs`).
    pub(crate) writer: Option<AllocationId>,
}

impl Store {
    /// Accepts an ordinary or slot-authenticated own-history copy after Immediate commit.
    pub fn put(
        &self,
        sample: ClockSample,
        actor: Option<&Actor>,
        context: &RequestContext,
        request: &Put,
    ) -> Result<StoreCommit<PutReply>> {
        self.write(sample, true, |tx, now| {
            self.put_tx(tx, actor, context, request, now)
        })
    }

    pub(crate) fn put_tx(
        &self,
        tx: &WriteTransaction,
        actor: Option<&Actor>,
        context: &RequestContext,
        request: &Put,
        now: u64,
    ) -> Result<PutReply> {
        understood(request)?;
        let copy = request.copy.decode()?;
        let header = copy.header.decode()?;
        let access = self.authorize_writer(
            tx,
            actor,
            context,
            header.grant_id,
            (
                FrameKind::PUT,
                &request.unsigned_bytes()?,
                request.signature,
            ),
        )?;
        let roster = self
            .current_allocation(tx, access.allocation)?
            .roster
            .decode()?;
        if roster.ext.closed == Some(true)
            || roster.ext.provisional == Some(true)
                && access
                    .grant_policy
                    .as_ref()
                    .is_none_or(|grant| grant.ext.probe_slot.is_none())
        {
            return Err(StoreError::AllocationClosed);
        }
        if let Some(slot) = access.own_slot {
            crate::dormancy::touch_slot_tx(tx, access.allocation, slot, now)?;
        }
        if data::retained_for(tx, header.copy_id, access.allocation, now)? {
            return Ok(committed());
        }
        if access.own_slot.is_some() && header.wake != Wake::NONE {
            return Err(StoreError::Malformed);
        }
        let placement = Placement {
            allocation: access.allocation,
            plan: &access.plan,
            epoch: access.epoch,
            author_slot: access.own_slot,
            grant: access.grant_policy.as_ref(),
            pool: PoolKind::ORDINARY,
            sender: None,
            writer: actor
                .filter(|_| access.own_slot.is_none())
                .map(Actor::allocation),
        };
        self.admit_copy_tx(tx, &request.copy, placement, now)
    }

    /// Returns uniform retained commitment states without exposing ACK or eviction timing.
    pub fn status(
        &self,
        sample: ClockSample,
        actor: Option<&Actor>,
        context: &RequestContext,
        request: &Status,
    ) -> Result<StatusReply> {
        let activity_actor = actor.filter(|_| request.grant_id.is_zero());
        self.read_with_activity(sample, activity_actor, context, |tx, now| {
            self.status_tx(tx, actor, context, request, now)
        })
    }

    pub(crate) fn status_tx(
        &self,
        tx: &impl ReadTables,
        actor: Option<&Actor>,
        context: &RequestContext,
        request: &Status,
        now: u64,
    ) -> Result<StatusReply> {
        understood(request)?;
        let access = self.authorize_writer(
            tx,
            actor,
            context,
            request.grant_id,
            (
                FrameKind::STATUS,
                &request.unsigned_bytes()?,
                request.signature,
            ),
        )?;
        let states = request
            .ids
            .as_slice()
            .iter()
            .map(|id| {
                data::retained_for(tx, *id, access.allocation, now).map(|yes| {
                    if yes {
                        StatusState::COMMITTED
                    } else {
                        StatusState::GONE
                    }
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(StatusReply {
            states: BoundedVec::new(states).map_err(|_| StoreError::Malformed)?,
            ext: Default::default(),
        })
    }

    pub(crate) fn admit_copy_tx<const MAX: usize>(
        &self,
        tx: &WriteTransaction,
        frozen: &CanonicalBytes<Copy, MAX>,
        placement: Placement<'_>,
        now: u64,
    ) -> Result<PutReply> {
        let copy = frozen.decode()?;
        understood(&copy)?;
        let header = copy.header.decode()?;
        if data::retained_for(tx, header.copy_id, placement.allocation, now)? {
            return Ok(committed());
        }
        if tables::raw_get(tx, schema::COPY_META, header.copy_id.as_bytes())?.is_some()
            || data::tombstone(tx, header.copy_id)?.is_some()
        {
            return Err(StoreError::RetryLater);
        }
        if self.current_allocation(tx, placement.allocation)?.state != AllocationState::READY {
            return Err(StoreError::Rebuild);
        }
        if header.epoch != placement.epoch {
            return Err(StoreError::Stale);
        }
        let duration = if placement.pool == PoolKind::ORDINARY {
            u64::from(placement.plan.retention_days) * 86_400_000
        } else {
            86_400_000
        };
        let latest = now.checked_add(duration).ok_or(StoreError::Clock)?;
        if header.not_after > latest {
            return Err(StoreError::Malformed);
        }
        if now > data::fence(header.not_after)? {
            return Err(StoreError::Expired);
        }
        let mut slots = self.active_slots(tx, placement.allocation)?;
        if let Some(target) = placement.grant.and_then(|grant| grant.ext.probe_slot) {
            if header.wake != Wake::NONE
                || copy.ciphertext.len() > 4096
                || header.not_after
                    > now
                        .saturating_add(600_000)
                        .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
            {
                return Err(StoreError::Malformed);
            }
            slots.retain(|(slot, _)| *slot == target);
        }
        let mut bitmap = 0_u32;
        for (id, slot) in &slots {
            if slot.state != SlotState::DORMANT && placement.author_slot != Some(*id) {
                bitmap |= data::bit(slot.bitmap_position)?;
            }
        }
        if bitmap == 0 && placement.author_slot.is_none() {
            return Err(StoreError::RetryLater);
        }
        if placement.pool == PoolKind::ORDINARY {
            writer_rate(tx, &placement, header.grant_id, now, copy.ciphertext.len())?;
        }
        self.reserve_terminal_tx(
            tx,
            placement.allocation,
            u64::from(placement.plan.max_items).saturating_mul(FENCES_PER_ITEM),
        )?;
        if bitmap == 0 {
            // MB-3: a tombstone-only copy holds no body, but its fence and
            // expiry rows still grow the file, so it leaves the body floor.
            tx.mark_body_growth()?;
            tables::raw_put(
                tx,
                schema::TOMBSTONES,
                &data::tombstone_key(header.copy_id, placement.allocation),
                &header.not_after.to_be_bytes(),
            )?;
            tables::raw_put(
                tx,
                schema::EXPIRY,
                &schema::expiry_key(data::fence(header.not_after)?, header.copy_id, 1),
                &[],
            )?;
            return Ok(committed());
        }
        let charge = u64::try_from(copy.ciphertext.len())
            .map_err(|_| StoreError::Malformed)?
            .checked_add(quota::RESIDENT_OVERHEAD)
            .ok_or(StoreError::Malformed)?;
        let mut budget = eviction::Budget::new();
        let today = u32::try_from(now / 86_400_000).map_err(|_| StoreError::Clock)?;
        if placement.pool == PoolKind::ORDINARY {
            if let Some(grant) = placement.grant {
                eviction::ensure(
                    tx,
                    Scope::Grant(grant.id),
                    u32::from(grant.max_items),
                    u64::from(grant.max_bytes),
                    charge,
                    today,
                    &mut budget,
                )?;
            }
            eviction::ensure(
                tx,
                Scope::Allocation(placement.allocation),
                placement.plan.max_items,
                placement.plan.max_bytes,
                charge,
                today,
                &mut budget,
            )?;
        } else {
            let maximum = match placement.pool {
                PoolKind::PUBLIC => crate::policy::PUBLIC_POOL_ITEMS,
                PoolKind::INVITATION => crate::policy::INVITATION_POOL_ITEMS,
                _ => return Err(StoreError::Unsupported),
            };
            let sender = placement.sender.ok_or(StoreError::Integrity)?;
            // The pool's own fair share decides first, so evicting here can
            // also release store-wide bytes before the shared reserve check.
            crate::pools::ensure_room(
                tx,
                placement.allocation,
                placement.pool,
                &sender,
                charge,
                maximum,
                now,
            )?;
            crate::pools::check_reserve(tx, &self.config, charge)?;
            // MB-17: once the store-wide request reserve nears full, requests
            // to unestablished allocations (a Sybil fleet messaging itself)
            // are refused first; requests to established users still land.
            if self.config.is_public()
                && crate::fair::under_pressure(
                    crate::pools::total(tx)?.saturating_add(charge),
                    self.config.request_pool_bytes,
                )
                && !crate::standing::established(tx, placement.allocation)?
            {
                return Err(StoreError::Full);
            }
            let requests = crate::policy::PUBLIC_POOL_ITEMS + crate::policy::INVITATION_POOL_ITEMS;
            eviction::ensure(
                tx,
                Scope::Requests(placement.allocation),
                requests,
                crate::policy::pool_bytes(requests),
                charge,
                today,
                &mut budget,
            )?;
        }
        // Resident body growth may use the inbox reserve (it exists for inbox
        // acceptance) but leaves the body floor, so a disk filled by bodies
        // still commits ACK, expiry and control maintenance.
        tx.mark_body_growth()?;
        let mut usage = counters::allocation_usage(tx, placement.allocation)?;
        let sequence = usage.next_sequence;
        usage.next_sequence = sequence.checked_add(1).ok_or(StoreError::Integrity)?;
        counters::put_allocation_usage(tx, placement.allocation, &usage)?;
        let row = CopyMetaRow {
            allocation: placement.allocation,
            header: copy.header.clone(),
            sequence,
            pending_bitmap: bitmap,
            holder_evidence: false,
            received_day: u32::try_from(now / 86_400_000).map_err(|_| StoreError::Clock)?,
            charged_bytes: charge,
            author_slot: placement.author_slot,
            pool: placement.pool,
            retained_for_backfill: false,
            ext: hub_core::mailbox::storage_types::data_rows::CopyMetaExtensions {
                sender: placement.sender,
                ..Default::default()
            },
        };
        data::charge(tx, &row, true)?;
        // A copy through a grant is real traffic from a live counterpart; an
        // own-history copy is the owner's own activity (`standing.rs`).
        if placement.pool == PoolKind::ORDINARY {
            if placement.author_slot.is_some() {
                crate::standing::mark_use(tx, placement.allocation)?;
            } else if let Some(grant) = placement.grant {
                crate::standing::mark_inbound(
                    tx,
                    placement.allocation,
                    grant.id,
                    placement.writer,
                )?;
            }
        }
        data::update_slot_counts(tx, placement.allocation, bitmap, sequence, true)?;
        tables::raw_put(
            tx,
            schema::COPY_BODIES,
            header.copy_id.as_bytes(),
            frozen.as_bytes(),
        )?;
        tables::put(tx, schema::COPY_META, header.copy_id.as_bytes(), &row)?;
        crate::pools::index(tx, &row)?;
        tables::raw_put(
            tx,
            schema::ORDER,
            &schema::order_key(placement.allocation, sequence),
            header.copy_id.as_bytes(),
        )?;
        tables::raw_put(
            tx,
            schema::EXPIRY,
            &schema::expiry_key(data::fence(header.not_after)?, header.copy_id, 0),
            &[],
        )?;
        crate::wake::mark_copy_tx(tx, &row, &slots, placement.grant, now)?;
        Ok(committed())
    }

    /// Reserves this copy's replay fence (SRV-01): under pressure only an
    /// established receiving allocation gets one, within its fair share, so
    /// fences a Sybil group piles up never refuse established users' copies.
    fn reserve_terminal_tx(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        max_fences: u64,
    ) -> Result<()> {
        let mut total = counters::global(tx)?;
        let mut own = counters::allocation_usage(tx, allocation)?;
        total.terminal_entries = total
            .terminal_entries
            .checked_add(1)
            .ok_or(StoreError::Full)?;
        total.terminal_bytes = total
            .terminal_bytes
            .checked_add(quota::TERMINAL_BYTES)
            .ok_or(StoreError::Full)?;
        let old = own.terminal_entries;
        own.terminal_entries = old.checked_add(1).ok_or(StoreError::Integrity)?;
        // MB-3: an allocation's fences are bounded by its own plan, so
        // tombstone-only copies cannot pile up past what its inbox could hold
        // over a retention period.
        if own.terminal_entries > max_fences {
            return Err(StoreError::Quota);
        }
        crate::fair::admit(
            tx,
            crate::fair::Budget::Terminal,
            total.terminal_entries,
            allocation,
            old,
            own.terminal_entries,
        )?;
        counters::put_global(tx, &total)?;
        counters::put_allocation_usage(tx, allocation, &own)
    }
}

/// Replay fences one allocation may hold per item of its plan's `max_items`:
/// a fence outlives its body by up to the retention period, so a busy inbox
/// holds several fences per resident item (bound label: plan-scaled, freed
/// as fences expire).
const FENCES_PER_ITEM: u64 = 10;

fn writer_rate(
    tx: &WriteTransaction,
    placement: &Placement<'_>,
    grant: hub_core::mailbox::ids::GrantId,
    now: u64,
    ciphertext: usize,
) -> Result<()> {
    let (scope, items, bytes) = match placement.author_slot {
        Some(slot) => (
            Scope::Own(placement.allocation, slot),
            crate::policy::OWN_ITEMS_PER_MINUTE,
            crate::policy::OWN_BYTES_PER_MINUTE,
        ),
        None => (
            Scope::Grant(grant),
            crate::policy::GRANT_ITEMS_PER_MINUTE,
            u64::MAX,
        ),
    };
    if !rate::take(
        tx,
        scope,
        rate::Limit {
            category: 0,
            window_ms: 60_000,
            items,
            bytes,
        },
        now,
        u64::try_from(ciphertext).map_err(|_| StoreError::Malformed)?,
    )? || !rate::take(
        tx,
        Scope::Allocation(placement.allocation),
        rate::Limit {
            category: 0,
            window_ms: 60_000,
            items: crate::policy::ALLOCATION_ITEMS_PER_MINUTE,
            bytes: u64::MAX,
        },
        now,
        0,
    )? {
        return Err(StoreError::RetryLater);
    }
    Ok(())
}

fn committed() -> PutReply {
    PutReply {
        state: PutState::COMMITTED,
        ext: Default::default(),
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod activity_tests;

#[cfg(test)]
mod review_tests;
