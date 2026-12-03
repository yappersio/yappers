//! Optional R5 registration and bounded wake dirtiness; custody never depends on providers.
use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreCommit, StoreError,
    authority::understood, data, dormancy, quota::Scope, rate, schema, tables,
    transaction::WriteTransaction,
};
use hub_core::mailbox::{
    copy::Wake,
    grants::{Grant, GrantKind, GrantState, WakeGrant},
    ids::{AllocationId, SlotId},
    replies::{PushState, PushWakeReply},
    requests::{PushSet, SiblingWake, SpaceWake},
    storage_types::{
        control_rows::StoredGrant,
        data_rows::{CopyMetaRow, PoolKind, WakeRow},
        slots::{SlotRecord, SlotState},
    },
};
use std::collections::BTreeMap;

/// Per-device message wake counter category and hourly budget (MB-16).
const DEVICE_MESSAGE_WAKE_RATE: u8 = 7;
pub(crate) const DEVICE_MESSAGE_WAKES_PER_HOUR: u32 = 120;
/// Per-device call wake counter category and hourly budget (MB-16).
const DEVICE_CALL_WAKE_RATE: u8 = 8;
pub(crate) const DEVICE_CALL_WAKES_PER_HOUR: u32 = 30;
/// A sender's first wake to a device in a window always rings (category and
/// window); bound label: one row per friend and device, overwritten.
const SENDER_FIRST_WAKE_RATE: u8 = 9;
const SENDER_FIRST_WAKE_WINDOW_MS: u64 = 10 * 60_000;
/// One sender's hourly slice of one device's message and call budgets.
const SENDER_MESSAGE_WAKE_RATE: u8 = 10;
pub(crate) const SENDER_MESSAGE_WAKES_PER_HOUR: u32 = 10;
const SENDER_CALL_WAKE_RATE: u8 = 11;
pub(crate) const SENDER_CALL_WAKES_PER_HOUR: u32 = 3;
/// Hostile audit of land/c2: stranger request copies (any pool but the
/// ordinary one) ring a device only from this small hourly budget of their
/// own, never from the shared device budget or a friend's slice, so strangers
/// cannot keep a friend's message from waking the device.
pub(crate) const STRANGER_MESSAGE_WAKE_RATE: u8 = 12;
pub(crate) const STRANGER_MESSAGE_WAKES_PER_HOUR: u32 = 10;
/// SPACE_WAKE per-grant hourly counter category.
const SPACE_WAKE_GRANT_RATE: u8 = 5;
/// SPACE_WAKE per-allocation hourly counter category.
const SPACE_WAKE_ALLOCATION_RATE: u8 = 6;
/// Wakes one allocation may request per hour: twelve all-member bursts of the
/// design's 20 worst-case frames, with room for a second waker's duplicates.
const SPACE_WAKE_ALLOCATION_PER_HOUR: u32 = 240;
#[cfg(test)]
mod batch_tests;
mod dispatch;
pub use dispatch::WakeDispatch;

/// Removes a grant's per-sender wake rows on every device of `allocation`
/// once the grant stops being active, so revoked friends leave nothing
/// behind (bound label: per-sender rows live only while their grant does).
pub(crate) fn forget_sender_tx(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slots: &[SlotId],
    grant: hub_core::mailbox::ids::GrantId,
) -> Result<()> {
    for slot in slots {
        let device = Scope::Own(allocation, *slot).key();
        for category in [
            SENDER_FIRST_WAKE_RATE,
            SENDER_MESSAGE_WAKE_RATE,
            SENDER_CALL_WAKE_RATE,
        ] {
            tables::delete(
                tx,
                schema::RATES,
                &[&[category][..], &device, &grant.into_bytes()].concat(),
            )?;
        }
    }
    Ok(())
}

/// The per-sender wake row key of `grant` on one device, for tests.
#[cfg(test)]
pub(crate) fn sender_key(
    category: u8,
    allocation: AllocationId,
    slot: SlotId,
    grant: hub_core::mailbox::ids::GrantId,
) -> Vec<u8> {
    [
        &[category][..],
        &Scope::Own(allocation, slot).key(),
        &grant.into_bytes(),
    ]
    .concat()
}

pub(crate) fn key(allocation: AllocationId, slot: SlotId, wake: Wake) -> Vec<u8> {
    [
        schema::slot_key(allocation, slot).as_slice(),
        &wake.code().to_be_bytes(),
    ]
    .concat()
}
pub(crate) fn clear_slot_tx(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
) -> Result<()> {
    for wake in [Wake::MESSAGE, Wake::CALL] {
        tables::remove(tx, schema::PENDING_WAKES, &key(allocation, slot, wake))?;
    }
    Ok(())
}
fn dirty(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    wake: Wake,
    now: u64,
) -> Result<()> {
    if wake == Wake::NONE {
        return Ok(());
    }
    let key = key(allocation, slot, wake);
    match tables::get::<WakeRow>(tx, schema::PENDING_WAKES, &key) {
        Ok(Some(mut row)) if now < row.deadline => {
            row.dirty_generation = row
                .dirty_generation
                .checked_add(1)
                .ok_or(StoreError::Integrity)?;
            return tables::put(tx, schema::PENDING_WAKES, &key, &row);
        }
        Err(error) if tables::unknown(&error) => return Ok(()),
        Err(error) => return Err(error),
        _ => {}
    }
    let delay = if wake == Wake::MESSAGE {
        crate::policy::MESSAGE_WAKE_DELAY_MS
    } else {
        0
    };
    let deadline = now
        .checked_add(crate::policy::WAKE_DEADLINE_MS)
        .ok_or(StoreError::Clock)?;
    tables::put(
        tx,
        schema::PENDING_WAKES,
        &key,
        &WakeRow {
            allocation,
            slot,
            wake,
            dirty_since: now,
            next_attempt: now.checked_add(delay).ok_or(StoreError::Clock)?,
            deadline,
            dirty_generation: 1,
            attempts: 0,
            ext: Default::default(),
        },
    )
}
pub(crate) fn mark_copy_tx(
    tx: &WriteTransaction,
    row: &CopyMetaRow,
    slots: &[(SlotId, SlotRecord)],
    grant: Option<&Grant>,
    now: u64,
) -> Result<()> {
    let header = row.header.decode()?;
    // Stranger pools never acquire call authority, including previously stored rows.
    if row.pool != PoolKind::ORDINARY && header.wake != Wake::MESSAGE {
        return Ok(());
    }
    if header.wake == Wake::NONE || row.author_slot.is_some() {
        return Ok(());
    }
    let mut targets = Vec::new();
    for (slot, binding) in slots {
        if binding.state != SlotState::DORMANT
            && registration_known(binding)?
            && row.pending_bitmap & data::bit(binding.bitmap_position)? != 0
        {
            targets.push(*slot);
        }
    }
    if targets.is_empty() {
        return Ok(());
    }
    if let Some(grant) = grant {
        let items = if header.wake == Wake::MESSAGE {
            grant.message_wakes_per_hour
        } else {
            grant.call_wakes_per_hour
        };
        if !rate::take(
            tx,
            Scope::Grant(grant.id),
            rate::Limit {
                category: if header.wake == Wake::MESSAGE { 1 } else { 2 },
                window_ms: 3_600_000,
                items: u32::from(items),
                bytes: u64::MAX,
            },
            now,
            0,
        )? {
            return Ok(());
        }
    }
    // MB-16: each device has its own hourly wake budget across every
    // sender, and each sender only a small slice of it, so no friend (or
    // group of them) rings or buzzes a device past it; the messages still
    // arrive. A sender's first wake in a window always rings, so one hostile
    // friend draining the budget never silences another friend's call.
    let message = header.wake == Wake::MESSAGE;
    let stranger = row.pool != PoolKind::ORDINARY;
    let (category, items, slice_category, slice) = if stranger {
        // Strangers only ever wake for a message (see above) and carry no
        // grant, so no sender slice or first wake applies.
        (
            STRANGER_MESSAGE_WAKE_RATE,
            STRANGER_MESSAGE_WAKES_PER_HOUR,
            SENDER_MESSAGE_WAKE_RATE,
            SENDER_MESSAGE_WAKES_PER_HOUR,
        )
    } else if message {
        (
            DEVICE_MESSAGE_WAKE_RATE,
            DEVICE_MESSAGE_WAKES_PER_HOUR,
            SENDER_MESSAGE_WAKE_RATE,
            SENDER_MESSAGE_WAKES_PER_HOUR,
        )
    } else {
        (
            DEVICE_CALL_WAKE_RATE,
            DEVICE_CALL_WAKES_PER_HOUR,
            SENDER_CALL_WAKE_RATE,
            SENDER_CALL_WAKES_PER_HOUR,
        )
    };
    let sender = grant.map(|grant| grant.id);
    for slot in targets {
        let device = Scope::Own(row.allocation, slot);
        let sender_key = |category: u8| {
            sender.map(|id| [&[category][..], &device.key(), &id.into_bytes()].concat())
        };
        let first = match sender_key(SENDER_FIRST_WAKE_RATE) {
            Some(key) => rate::take_key(
                tx,
                key,
                rate::Limit {
                    category: SENDER_FIRST_WAKE_RATE,
                    window_ms: SENDER_FIRST_WAKE_WINDOW_MS,
                    items: 1,
                    bytes: u64::MAX,
                },
                now,
                0,
            )?,
            None => false,
        };
        let in_slice = match sender_key(slice_category) {
            Some(key) => rate::take_key(
                tx,
                key,
                rate::Limit {
                    category: slice_category,
                    window_ms: 3_600_000,
                    items: slice,
                    bytes: u64::MAX,
                },
                now,
                0,
            )?,
            None => true,
        };
        let in_device = rate::take(
            tx,
            device,
            rate::Limit {
                category,
                window_ms: 3_600_000,
                items,
                bytes: u64::MAX,
            },
            now,
            0,
        )?;
        if first || (in_slice && in_device) {
            dirty(tx, row.allocation, slot, header.wake, now)?;
        }
    }
    Ok(())
}
impl Store {
    /// Replaces or clears only this current slot's exact endpoint-bound R5 registration.
    pub fn push_set(
        &self,
        sample: ClockSample,
        actor: &Actor,
        context: &RequestContext,
        request: &PushSet,
    ) -> Result<StoreCommit<PushWakeReply>> {
        self.write(sample, false, |tx, now| {
            self.push_set_tx(tx, actor, context, request, now)
        })
    }
    pub(crate) fn push_set_tx(
        &self,
        tx: &WriteTransaction,
        actor: &Actor,
        context: &RequestContext,
        request: &PushSet,
        now: u64,
    ) -> Result<PushWakeReply> {
        understood(request)?;
        let access = self.current_slot(tx, actor, context)?;
        let roster = self
            .current_allocation(tx, access.allocation)?
            .roster
            .decode()?;
        if request.registration.is_some()
            && (roster.ext.closed == Some(true) || roster.ext.provisional == Some(true))
        {
            return Err(StoreError::AllocationClosed);
        }
        dormancy::touch_slot_tx(tx, access.allocation, access.slot, now)?;
        let key = schema::slot_key(access.allocation, access.slot);
        let mut row: SlotRecord = tables::get(tx, schema::SLOTS, &key)?.ok_or(StoreError::Auth)?;
        if request.decision_version < row.push_decision_version {
            return Err(StoreError::Stale);
        }
        if request.decision_version == row.push_decision_version {
            // Retries may re-seal identical provider tokens with fresh HPKE randomness.
            // Equal decisions never overwrite the first committed preference.
            return Ok(result(PushState::ACCEPTED));
        }
        if request.registration.is_some() {
            tx.mark_control_growth()?;
        }
        row.push_decision_version = request.decision_version;
        row.push_registration = request.registration.clone();
        tables::put(tx, schema::SLOTS, &key, &row)?;
        if row.push_registration.is_none() {
            clear_slot_tx(tx, access.allocation, access.slot)?;
        }
        Ok(result(PushState::ACCEPTED))
    }
    /// Marks only current activated siblings; message and call budgets remain separate.
    pub fn sibling_wake(
        &self,
        sample: ClockSample,
        actor: &Actor,
        context: &RequestContext,
        request: &SiblingWake,
    ) -> Result<StoreCommit<PushWakeReply>> {
        self.write(sample, false, |tx, now| {
            self.sibling_wake_tx(tx, actor, context, request, now)
        })
    }
    pub(crate) fn sibling_wake_tx(
        &self,
        tx: &WriteTransaction,
        actor: &Actor,
        context: &RequestContext,
        request: &SiblingWake,
        now: u64,
    ) -> Result<PushWakeReply> {
        understood(request)?;
        let access = self.current_slot(tx, actor, context)?;
        if request.slots.as_slice().contains(&access.slot) {
            return Err(StoreError::Malformed);
        }
        dormancy::touch_slot_tx(tx, access.allocation, access.slot, now)?;
        if request.wake == Wake::NONE {
            return Ok(result(PushState::ACCEPTED));
        }
        let slots = self.active_slots(tx, access.allocation)?;
        for wanted in request.slots.as_slice() {
            if !slots.iter().any(|(id, _)| id == wanted) {
                return Err(StoreError::Auth);
            }
        }
        if !rate::take(
            tx,
            Scope::Own(access.allocation, access.slot),
            rate::Limit {
                category: if request.wake == Wake::MESSAGE { 3 } else { 4 },
                window_ms: 3_600_000,
                items: if request.wake == Wake::MESSAGE { 20 } else { 4 },
                bytes: u64::MAX,
            },
            now,
            0,
        )? {
            return Ok(result(PushState::RATE_LIMITED));
        }
        for (slot, row) in slots {
            if request.slots.as_slice().contains(&slot)
                && row.state != SlotState::DORMANT
                && registration_known(&row)?
            {
                dirty(tx, access.allocation, slot, request.wake, now)?;
            }
        }
        Ok(result(PushState::ACCEPTED))
    }
    /// Wakes only slots named by a current WAKE grant bound to this connection's endpoint.
    pub fn space_wake(
        &self,
        sample: ClockSample,
        context: &RequestContext,
        request: &SpaceWake,
    ) -> Result<StoreCommit<PushWakeReply>> {
        self.write(sample, false, |tx, now| {
            self.space_wake_tx(tx, context, request, now)
        })
    }
    pub(crate) fn space_wake_tx(
        &self,
        tx: &WriteTransaction,
        context: &RequestContext,
        request: &SpaceWake,
        now: u64,
    ) -> Result<PushWakeReply> {
        understood(request)?;
        let mut targets = Vec::with_capacity(request.entries.len());
        for (grant_id, slot) in request.entries.as_slice() {
            let authorized = match self.authorized_space_wake(tx, *grant_id, context, now) {
                Ok(found) => found,
                // M8: allocation-local trouble (rebuild, missing ledger,
                // closed roster) skips this entry; only storage failures end
                // the whole frame other members still depend on.
                Err(error) if !error.is_storage_failure() => continue,
                Err(error) => return Err(error),
            };
            let Some((grant, allocation)) = authorized else {
                continue;
            };
            targets.push((grant, allocation, *slot));
        }
        if targets.is_empty() {
            // Nothing proves this endpoint may wake anyone.
            return Err(StoreError::Denied);
        }
        let mut slots: BTreeMap<AllocationId, Option<Vec<(SlotId, SlotRecord)>>> = BTreeMap::new();
        let mut woken = 0_usize;
        let mut limited = false;
        for (grant, allocation, slot) in targets {
            // M7: the grant pays for every attempt before any slot work, so an
            // absent, dormant or malformed target still spends its own hourly
            // budget. A malformed row must never end the frame other members
            // still depend on.
            if !rate::take(
                tx,
                Scope::Grant(grant.id),
                rate::Limit {
                    category: SPACE_WAKE_GRANT_RATE,
                    window_ms: 3_600_000,
                    items: u32::from(grant.wakes_per_hour),
                    bytes: u64::MAX,
                },
                now,
                0,
            )? {
                limited = true;
                continue;
            }
            // The grant names the one member slot that installed it; any other
            // slot in the frame is not this waker's to wake.
            if grant.slot != slot {
                continue;
            }
            let active = match slots.get(&allocation) {
                Some(Some(active)) => active,
                Some(None) => continue,
                None => {
                    let active = match self.active_slots(tx, allocation) {
                        Ok(active) => Some(active),
                        Err(error) if !error.is_storage_failure() => None,
                        Err(error) => return Err(error),
                    };
                    let cached = slots.entry(allocation).or_insert(active);
                    let Some(active) = cached.as_ref() else {
                        continue;
                    };
                    active
                }
            };
            let Some((_, row)) = active.iter().find(|(id, _)| *id == slot) else {
                continue;
            };
            if row.state == SlotState::DORMANT || !matches!(registration_known(row), Ok(true)) {
                continue;
            }
            // One waker at its grant limit spends no allocation budget, so
            // another waker of the same member still wakes within the hour.
            if !rate::take(
                tx,
                Scope::Allocation(allocation),
                rate::Limit {
                    category: SPACE_WAKE_ALLOCATION_RATE,
                    window_ms: 3_600_000,
                    items: SPACE_WAKE_ALLOCATION_PER_HOUR,
                    bytes: u64::MAX,
                },
                now,
                0,
            )? {
                limited = true;
                continue;
            }
            dirty(tx, allocation, slot, Wake::MESSAGE, now)?;
            woken = woken.saturating_add(1);
        }
        Ok(result(if woken > 0 {
            PushState::ACCEPTED
        } else if limited {
            PushState::RATE_LIMITED
        } else {
            PushState::ACCEPTED
        }))
    }

    /// The active WAKE grant of `grant_id`, only when this connection's endpoint is its waker.
    fn authorized_space_wake(
        &self,
        tx: &WriteTransaction,
        grant_id: hub_core::mailbox::ids::GrantId,
        context: &RequestContext,
        now: u64,
    ) -> Result<Option<(WakeGrant, AllocationId)>> {
        let Some(row): Option<StoredGrant> = tables::get(
            tx,
            schema::GRANTS,
            &schema::grant_key(GrantKind::WAKE, grant_id),
        )?
        else {
            return Ok(None);
        };
        let (update, unknown) = row.update.decode_preserving_unknown()?;
        if unknown.is_some() || update.kind != GrantKind::WAKE || update.id != grant_id {
            return Ok(None);
        }
        let grant: WakeGrant =
            match hub_core::codec::decode_canonical_body(update.payload.as_slice()) {
                Ok(grant) => grant,
                Err(hub_core::codec::CanonicalWireError::Unknown(_)) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
        if grant.id != grant_id
            || grant.state != GrantState::ACTIVE
            || grant.waker_endpoint != context.remote_endpoint
            || now >= grant.not_after_ms
        {
            return Ok(None);
        }
        let roster = self
            .current_allocation(tx, row.allocation)?
            .roster
            .decode()?;
        if row.epoch != roster.epoch {
            return Ok(None);
        }
        Ok(Some((grant, row.allocation)))
    }
}
fn registration_known(row: &SlotRecord) -> Result<bool> {
    let Some(bytes) = &row.push_registration else {
        return Ok(false);
    };
    match hub_core::codec::decode_canonical_body::<hub_core::push::SealedPushRegistration>(
        bytes.as_slice(),
    ) {
        Ok(_) => Ok(true),
        Err(hub_core::codec::CanonicalWireError::Unknown(_)) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn result(state: PushState) -> PushWakeReply {
    PushWakeReply {
        state,
        ext: Default::default(),
    }
}

#[cfg(test)]
mod space_wake_tests;
#[cfg(test)]
mod tests;
