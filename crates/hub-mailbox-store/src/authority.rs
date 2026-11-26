//! Session-bound actors and per-operation current authority checks.
//!
//! Every positive permission rechecks the durable roster floor, current roster
//! membership, activation and exact grant epoch. No network effects occur (I04).

use crate::{
    Actor, RequestContext, Result, Store, StoreError, schema,
    tables::{self, ReadTables},
};
use hub_core::governance::GovernanceEnvelope;
use hub_core::{
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox::{
        grants::{AuthorityReadGrant, Grant, GrantKind, GrantState},
        ids::{AllocationId, GrantId, SlotId},
        ops::FrameKind,
        provisioning::{Plan, RootSlotRoster, RosterSlot},
        requests::RecordGet,
        storage_types::{
            control_rows::StoredGrant,
            ledger::AdmissionLedger,
            slots::{AllocationControlRow, AllocationState, SlotRecord},
        },
    },
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use hub_crypto::mailbox::{verify_command, verify_record_get};
use redb::ReadableDatabase;

pub(crate) struct SlotAccess {
    pub(crate) allocation: AllocationId,
    pub(crate) slot: SlotId,
    pub(crate) position: u8,
    pub(crate) plan: Plan,
    pub(crate) epoch: u32,
    pub(crate) signing_key: Ed25519PublicKey,
}
pub(crate) struct RecordAccess {
    pub(crate) allocation: AllocationId,
    /// Public authority-read grant and the plan's snapshot byte allowance.
    pub(crate) public_read: Option<(GrantId, u64)>,
}
pub(crate) struct WriteAccess {
    pub(crate) allocation: AllocationId,
    pub(crate) own_slot: Option<SlotId>,
    pub(crate) plan: Plan,
    pub(crate) epoch: u32,
    pub(crate) grant_policy: Option<Grant>,
}

impl Store {
    pub(crate) fn current_allocation(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
    ) -> Result<AllocationControlRow> {
        let control: AllocationControlRow =
            tables::get(tx, schema::ALLOCATIONS, allocation.as_bytes())?
                .ok_or(StoreError::Rebuild)?;
        let roster = control.roster.decode()?;
        self.check_account_owner(roster.certificate.decode()?.ext.account)?;
        if roster.store_id != self.config.store_id || roster.allocation != allocation {
            return Err(StoreError::Identity);
        }
        let ledger = self.ledger.begin_read()?;
        let floor: AdmissionLedger =
            tables::get(&ledger, schema::ADMISSION_LEDGER, allocation.as_bytes())?
                .ok_or(StoreError::LedgerMissing)?;
        match floor.check_roster(&control.roster) {
            Ok(hub_core::mailbox::storage_types::ledger::FloorDecision::Current) => Ok(control),
            Err(hub_core::mailbox::storage_types::ledger::FloorError::Canonical(error)) => {
                Err(error.into())
            }
            _ => Err(StoreError::Rebuild),
        }
    }

    pub(crate) fn current_slot(
        &self,
        tx: &impl ReadTables,
        actor: &Actor,
        ctx: &RequestContext,
    ) -> Result<SlotAccess> {
        self.check_actor(actor, ctx)?;
        let slot = actor.slot.ok_or(StoreError::Auth)?;
        let control = self.current_allocation(tx, actor.allocation)?;
        if control.state != AllocationState::READY {
            return Err(StoreError::Rebuild);
        }
        let roster = control.roster.decode()?;
        self.slot_access(tx, &roster, slot)
    }

    pub(crate) fn slot_binding(
        &self,
        tx: &impl ReadTables,
        roster: &RootSlotRoster,
        slot: SlotId,
    ) -> Result<SlotRecord> {
        let signed = roster
            .slots
            .as_slice()
            .iter()
            .find_map(|bytes| match bytes.decode() {
                Ok(binding) if binding.slot == slot => Some(Ok(bytes)),
                Err(error) => Some(Err(error)),
                _ => None,
            })
            .transpose()?
            .ok_or(StoreError::Auth)?;
        self.slot_binding_exact(tx, roster.allocation, slot, signed)
    }

    fn slot_binding_exact(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
        slot: SlotId,
        signed: &CanonicalBytes<RosterSlot, 313>,
    ) -> Result<SlotRecord> {
        let raw = tables::raw_get(tx, schema::SLOTS, &schema::slot_key(allocation, slot))?
            .ok_or(StoreError::RetryLater)?;
        let row: SlotRecord = match decode_canonical_body(&raw) {
            Ok(row) => row,
            Err(hub_core::codec::CanonicalWireError::Unknown(_)) => {
                return Err(StoreError::Unsupported);
            }
            Err(_) => return Err(StoreError::Integrity),
        };
        if row.allocation != allocation || row.roster_slot.as_bytes() != signed.as_bytes() {
            return Err(StoreError::Rebuild);
        }
        Ok(row)
    }

    pub(crate) fn require_activated(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
        slot: SlotId,
        row: &SlotRecord,
    ) -> Result<()> {
        let binding = row.roster_slot.decode()?;
        if binding.pending {
            // Both publishing boundaries verify DEVICE_ACTIVATED before storing.
            // A root binding change removes this row in the same transaction.
            let _: GovernanceEnvelope =
                tables::get(tx, schema::ACTIVATIONS, &schema::slot_key(allocation, slot))?
                    .ok_or(StoreError::Auth)?;
        }
        Ok(())
    }

    pub(crate) fn active_slots(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
    ) -> Result<Vec<(SlotId, SlotRecord)>> {
        let control = self.current_allocation(tx, allocation)?;
        if control.state != AllocationState::READY {
            return Err(StoreError::Rebuild);
        }
        let roster = control.roster.decode()?;
        let mut rows = Vec::with_capacity(roster.slots.len());
        for bytes in roster.slots.as_slice() {
            let slot = bytes.decode()?.slot;
            let row = match self.slot_binding_exact(tx, allocation, slot, bytes) {
                Ok(row) => row,
                Err(StoreError::Unsupported | StoreError::RetryLater) => continue,
                Err(error) => return Err(error),
            };
            match self.require_activated(tx, allocation, slot, &row) {
                Ok(()) => rows.push((slot, row)),
                Err(StoreError::Auth | StoreError::Unsupported) => {}
                Err(error) if tables::unknown(&error) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(rows)
    }

    pub(crate) fn record_reader(
        &self,
        tx: &impl ReadTables,
        actor: Option<&Actor>,
        ctx: &RequestContext,
        request: &RecordGet,
    ) -> Result<RecordAccess> {
        understood(request)?;
        if let Some(proof) = &request.read_proof {
            let proof = proof.decode()?;
            let row: StoredGrant = tables::get(
                tx,
                schema::GRANTS,
                &schema::grant_key(GrantKind::AUTHORITY_READ, proof.grant_id),
            )?
            .ok_or(StoreError::Denied)?;
            let control = self.current_allocation(tx, row.allocation)?;
            if control.state != AllocationState::READY {
                return Err(StoreError::Rebuild);
            }
            let roster = control.roster.decode()?;
            if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
                return Err(StoreError::AllocationClosed);
            }
            if row.epoch != roster.epoch {
                return Err(StoreError::Denied);
            }
            let update = row.update.decode().map_err(|_| StoreError::Denied)?;
            if update.kind != GrantKind::AUTHORITY_READ || update.id != proof.grant_id {
                return Err(StoreError::Integrity);
            }
            let grant: AuthorityReadGrant =
                decode_canonical_body(update.payload.as_slice()).map_err(|_| StoreError::Denied)?;
            verify_record_get(&grant, request, &ctx.exporter, &ctx.request_id)
                .map_err(|_| StoreError::Denied)?;
            let limit = u64::from(roster.plan.decode()?.authority_budget_bytes);
            return Ok(RecordAccess {
                allocation: row.allocation,
                public_read: Some((proof.grant_id, limit)),
            });
        }
        let actor = actor.ok_or(StoreError::Auth)?;
        self.check_actor(actor, ctx)?;
        if actor.slot.is_some() {
            self.current_slot(tx, actor, ctx)?;
        }
        self.current_allocation(tx, actor.allocation)?;
        Ok(RecordAccess {
            allocation: actor.allocation,
            public_read: None,
        })
    }

    pub(crate) fn authorize_writer(
        &self,
        tx: &impl ReadTables,
        actor: Option<&Actor>,
        ctx: &RequestContext,
        grant_id: GrantId,
        proof: (FrameKind, &[u8], Ed25519Signature),
    ) -> Result<WriteAccess> {
        let (kind, unsigned, signature) = proof;
        if !matches!(kind, FrameKind::PUT | FrameKind::STATUS) {
            return Err(StoreError::Malformed);
        }
        if grant_id.is_zero() {
            let access = self.current_slot(tx, actor.ok_or(StoreError::Auth)?, ctx)?;
            verify_command(
                access.signing_key,
                &ctx.exporter,
                &ctx.request_id,
                kind.code(),
                unsigned,
                signature,
            )
            .map_err(|_| StoreError::Denied)?;
            return Ok(WriteAccess {
                allocation: access.allocation,
                own_slot: Some(access.slot),
                plan: access.plan,
                epoch: access.epoch,
                grant_policy: None,
            });
        }
        let row: StoredGrant = tables::get(
            tx,
            schema::GRANTS,
            &schema::grant_key(GrantKind::WRITE, grant_id),
        )?
        .ok_or(StoreError::Denied)?;
        let control = self.current_allocation(tx, row.allocation)?;
        if control.state != AllocationState::READY {
            return Err(StoreError::Rebuild);
        }
        let roster = control.roster.decode()?;
        let update = row.update.decode().map_err(|_| StoreError::Denied)?;
        if update.kind != GrantKind::WRITE || update.id != grant_id {
            return Err(StoreError::Integrity);
        }
        let grant: Grant =
            decode_canonical_body(update.payload.as_slice()).map_err(|_| StoreError::Denied)?;
        if roster.ext.closed == Some(true)
            || roster.ext.provisional == Some(true)
                && row.ext.roster_revision != Some(roster.revision)
        {
            return Err(StoreError::AllocationClosed);
        }
        if grant.state != GrantState::ACTIVE || row.epoch != roster.epoch {
            return Err(StoreError::Denied);
        }
        verify_command(
            Ed25519PublicKey::from_bytes(grant.write_key),
            &ctx.exporter,
            &ctx.request_id,
            kind.code(),
            unsigned,
            signature,
        )
        .map_err(|_| StoreError::Denied)?;
        Ok(WriteAccess {
            allocation: row.allocation,
            own_slot: None,
            plan: roster.plan.decode()?,
            epoch: roster.epoch,
            grant_policy: Some(grant),
        })
    }

    pub(crate) fn check_actor(&self, actor: &Actor, ctx: &RequestContext) -> Result<()> {
        if actor.store != self.config.store_id
            || actor.exporter != ctx.exporter
            || actor.remote_endpoint != ctx.remote_endpoint
            || ctx.request_id == [0; 16]
        {
            return Err(StoreError::Auth);
        }
        Ok(())
    }

    pub(crate) fn current_publisher_slot(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
        slot: SlotId,
    ) -> Result<SlotAccess> {
        let control = self.current_allocation(tx, allocation)?;
        if control.state != AllocationState::READY {
            return Err(StoreError::Rebuild);
        }
        let roster = control.roster.decode()?;
        self.slot_access(tx, &roster, slot)
    }

    fn slot_access(
        &self,
        tx: &impl ReadTables,
        roster: &RootSlotRoster,
        slot: SlotId,
    ) -> Result<SlotAccess> {
        let allocation = roster.allocation;
        let row = self.slot_binding(tx, roster, slot)?;
        self.require_activated(tx, allocation, slot, &row)?;
        let binding = row.roster_slot.decode()?;
        Ok(SlotAccess {
            allocation,
            slot,
            position: row.bitmap_position,
            plan: roster.plan.decode()?,
            epoch: roster.epoch,
            signing_key: Ed25519PublicKey::from_bytes(binding.slot_key),
        })
    }
}

pub(crate) fn understood<T: CanonicalBody>(value: &T) -> Result<()> {
    let validate = || {
        decode_canonical_body::<T>(&encode_canonical_body(value)?)?;
        Ok::<(), hub_core::codec::CanonicalWireError>(())
    };
    validate().map_err(|error| match error {
        hub_core::codec::CanonicalWireError::Unknown(_) => StoreError::Unsupported,
        _ => StoreError::Malformed,
    })
}
