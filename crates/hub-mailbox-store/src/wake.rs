//! Optional R5 registration and bounded wake dirtiness; custody never depends on providers.
use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreCommit, StoreError,
    authority::understood, data, dormancy, quota::Scope, rate, schema, tables,
    transaction::WriteTransaction,
};
use hub_core::mailbox::{
    copy::Wake,
    grants::Grant,
    ids::{AllocationId, SlotId},
    replies::{PushState, PushWakeReply},
    requests::{PushSet, SiblingWake},
    storage_types::{
        data_rows::{CopyMetaRow, PoolKind, WakeRow},
        slots::{SlotRecord, SlotState},
    },
};
#[cfg(test)]
mod batch_tests;
mod dispatch;
pub use dispatch::WakeDispatch;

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
    for slot in targets {
        dirty(tx, row.allocation, slot, header.wake, now)?;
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
mod tests;
