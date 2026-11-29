//! Portable root control publishes only after the independent durable replay floor advances.

use crate::{
    ClockSample, RequestContext, Result, Store, StoreCommit, StoreError, authority::understood,
    counters, dormancy, schema, signup::within_plan, slots, tables,
};
use hub_core::governance::GovernanceEnvelope;
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        ids::SlotId,
        ops::FrameKind,
        provisioning::RootSlotRoster,
        replies::{ControlReply, ControlState},
        requests::{ControlMutation, PlanSet, Reset},
        storage_types::{
            ledger::{AdmissionLedger, FloorDecision, FloorError},
            slots::{AllocationControlRow, AllocationState},
        },
    },
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use hub_crypto::mailbox::{verify_activation, verify_command, verify_roster};
use redb::ReadableDatabase;
#[cfg(test)]
mod closed_tests;

impl Store {
    /// Installs or restores an already root-signed certified allocation through an included slot.
    pub fn allocate(
        &self,
        context: &RequestContext,
        request: &ControlMutation,
        sample: ClockSample,
    ) -> Result<StoreCommit<ControlReply>> {
        self.publish_control(context, request, FrameKind::ALLOCATE, sample)
    }

    /// Publishes the root's membership decision; transporting it does not grant new root authority.
    pub fn slot_set(
        &self,
        context: &RequestContext,
        request: &ControlMutation,
        sample: ClockSample,
    ) -> Result<StoreCommit<ControlReply>> {
        self.publish_control(context, request, FrameKind::SLOT_SET, sample)
    }

    /// Installs a root-signed operating plan while preserving membership and epoch.
    pub fn plan_set(
        &self,
        context: &RequestContext,
        request: &PlanSet,
        sample: ClockSample,
    ) -> Result<StoreCommit<ControlReply>> {
        understood(request)?;
        if context.request_id == [0; 16] {
            return Err(StoreError::Auth);
        }
        let roster = request.roster.decode()?;
        self.verify_slot_control(
            context,
            &roster,
            request.actor_slot,
            None,
            (
                FrameKind::PLAN_SET,
                &request.unsigned_bytes()?,
                request.signature,
            ),
        )?;
        self.install_control(
            &request.roster,
            Some((request.actor_slot, None)),
            FrameKind::PLAN_SET,
            None,
            sample,
        )
    }

    /// Explicit recovery-key reset advances epoch and disables old admission policy atomically.
    pub fn reset(
        &self,
        context: &RequestContext,
        request: &Reset,
        sample: ClockSample,
    ) -> Result<StoreCommit<ControlReply>> {
        understood(request)?;
        if context.request_id == [0; 16] {
            return Err(StoreError::Auth);
        }
        let roster = request.roster.decode()?;
        verify_command(
            Ed25519PublicKey::from_bytes(roster.recovery_key),
            &context.exporter,
            &context.request_id,
            FrameKind::RESET.code(),
            &request.unsigned_bytes()?,
            request.signature,
        )
        .map_err(|_| StoreError::Auth)?;
        self.install_control(
            &request.roster,
            None,
            FrameKind::RESET,
            Some(request.expected_revision),
            sample,
        )
    }

    fn publish_control(
        &self,
        context: &RequestContext,
        request: &ControlMutation,
        kind: FrameKind,
        sample: ClockSample,
    ) -> Result<StoreCommit<ControlReply>> {
        understood(request)?;
        let roster = request.roster.decode()?;
        self.verify_slot_control(
            context,
            &roster,
            request.actor_slot,
            request.activation.as_ref(),
            (kind, &request.unsigned_bytes()?, request.signature),
        )?;
        self.install_control(
            &request.roster,
            Some((request.actor_slot, request.activation.as_ref())),
            kind,
            None,
            sample,
        )
    }

    fn verify_slot_control(
        &self,
        context: &RequestContext,
        roster: &RootSlotRoster,
        actor: SlotId,
        activation: Option<&CanonicalBytes<GovernanceEnvelope, 2048>>,
        proof: (FrameKind, &[u8], Ed25519Signature),
    ) -> Result<()> {
        if context.request_id == [0; 16] {
            return Err(StoreError::Auth);
        }
        let binding = roster
            .slots
            .as_slice()
            .iter()
            .map(|bytes| bytes.decode())
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .find(|slot| slot.slot == actor)
            .ok_or(StoreError::Auth)?;
        verify_command(
            Ed25519PublicKey::from_bytes(binding.slot_key),
            &context.exporter,
            &context.request_id,
            proof.0.code(),
            proof.1,
            proof.2,
        )
        .map_err(|_| StoreError::Auth)?;
        if binding.pending {
            verify_activation(
                &binding
                    .activation_rule
                    .as_ref()
                    .ok_or(StoreError::Auth)?
                    .decode()?,
                &activation.ok_or(StoreError::Auth)?.decode()?,
            )
            .map_err(|_| StoreError::Auth)?;
        } else if activation.is_some() {
            return Err(StoreError::Auth);
        }
        Ok(())
    }

    fn install_control(
        &self,
        bytes: &CanonicalBytes<RootSlotRoster, 11368>,
        actor: Option<(SlotId, Option<&CanonicalBytes<GovernanceEnvelope, 2048>>)>,
        kind: FrameKind,
        expected: Option<u64>,
        sample: ClockSample,
    ) -> Result<StoreCommit<ControlReply>> {
        let roster = bytes.decode()?;
        self.check_account_owner(roster.certificate.decode()?.ext.account)?;
        verify_roster(
            &roster,
            self.config.service_key,
            self.config.store_id,
            roster.allocation,
        )
        .map_err(|_| StoreError::Auth)?;
        if !within_plan(&roster.plan.decode()?, &self.config.supported_plan) {
            return Err(StoreError::Quota);
        }
        let _guard = self.lock_writer()?;
        let mut ledger = self.ledger.begin_read()?;
        let mut floor: Option<AdmissionLedger> = tables::get(
            &ledger,
            schema::ADMISSION_LEDGER,
            roster.allocation.as_bytes(),
        )?;
        if floor.is_none() && kind == FrameKind::ALLOCATE {
            // A certified allocation reclaimed for never activating comes
            // back on its first activation (orphans.rs).
            drop(ledger);
            self.readmit_locked(&roster, sample)?;
            ledger = self.ledger.begin_read()?;
            floor = tables::get(
                &ledger,
                schema::ADMISSION_LEDGER,
                roster.allocation.as_bytes(),
            )?;
        }
        let floor = floor.ok_or(StoreError::LedgerMissing)?;
        let decision = floor.check_roster(bytes).map_err(floor_error)?;
        let previous: Option<AllocationControlRow> =
            self.read(|tx| tables::get(tx, schema::ALLOCATIONS, roster.allocation.as_bytes()))?;
        self.read(|tx| self.validate_operating_plan(tx, &roster))?;
        check_transition(&roster, previous.as_ref(), &floor, kind, expected, decision)?;
        let same_image = previous
            .as_ref()
            .is_some_and(|row| row.roster.as_bytes() == bytes.as_bytes());
        let epoch_changed = previous
            .as_ref()
            .map(|row| row.roster.decode().map(|old| old.epoch != roster.epoch))
            .transpose()?
            .unwrap_or(false);
        drop(ledger);
        let restrictive_control = kind == FrameKind::RESET
            || previous.as_ref().is_some_and(|old| {
                old.roster.decode().is_ok_and(|old| {
                    roster.slots.as_slice().iter().all(|candidate| {
                        candidate.decode().is_ok_and(|candidate| {
                            old.slots.as_slice().iter().any(|bytes| {
                                bytes.decode().is_ok_and(|slot| slot.slot == candidate.slot)
                            })
                        })
                    })
                })
            });
        let staged = self.prepare_message_locked(sample, |tx, now| {
            self.validate_operating_plan(tx, &roster)?;
            let old_charge = slots::control_charge(tx, roster.allocation, previous.as_ref())?;
            let fresh = previous.is_none();
            let usage = counters::allocation_usage(tx, roster.allocation)?;
            counters::put_allocation_usage(tx, roster.allocation, &usage)?;
            self.install_roster_slots(tx, &roster, now)?;
            let row = AllocationControlRow {
                roster: bytes.clone(),
                state: AllocationState::READY,
                ext: previous
                    .as_ref()
                    .map_or_else(Default::default, |row| row.ext.clone()),
            };
            let new_charge = slots::control_charge(tx, roster.allocation, Some(&row))?;
            self.change_control_charge(tx, roster.allocation, old_charge, new_charge)?;
            if restrictive_control {
                tx.allow_restrictive_control();
            }
            tables::put(tx, schema::ALLOCATIONS, roster.allocation.as_bytes(), &row)?;
            if fresh {
                let mut global = counters::global(tx)?;
                // Every installed allocation holds its fair-share floors.
                if u64::from(global.allocations) >= self.config.admitted_allocations() {
                    return Err(StoreError::Full);
                }
                global.allocations = global.allocations.checked_add(1).ok_or(StoreError::Full)?;
                counters::put_global(tx, &global)?;
            }
            if epoch_changed {
                self.reset_request_policy_tx(tx, roster.allocation)?;
                self.cancel_all_record_candidates_tx(tx, roster.allocation)?;
            }
            if let Some((slot, activation)) = actor
                && tables::raw_get(
                    tx,
                    schema::SLOTS,
                    &schema::slot_key(roster.allocation, slot),
                )?
                .is_some()
            {
                if let Some(activation) = activation {
                    tables::put(
                        tx,
                        schema::ACTIVATIONS,
                        &schema::slot_key(roster.allocation, slot),
                        &activation.decode()?,
                    )?;
                }
                dormancy::touch_slot_tx(tx, roster.allocation, slot, now)?;
            }
            Ok(ControlReply {
                control_revision: roster.revision,
                incarnation: self.incarnation.0,
                state: if same_image {
                    ControlState::REPLAY
                } else {
                    ControlState::APPLIED
                },
                ext: Default::default(),
            })
        })?;
        if decision == FloorDecision::Advance {
            self.ledger_write_locked(sample, false, |tx, _| {
                if restrictive_control {
                    tx.allow_restrictive_control();
                }
                let mut updated = floor;
                updated.roster_revision = roster.revision;
                updated.roster_hash = *blake3::hash(bytes.as_bytes()).as_bytes();
                tables::put(
                    tx,
                    schema::ADMISSION_LEDGER,
                    roster.allocation.as_bytes(),
                    &updated,
                )
            })?
            .into_outcome();
        }
        self.commit_prepared_message(staged)
    }

    fn validate_operating_plan(
        &self,
        tx: &impl crate::tables::ReadTables,
        roster: &RootSlotRoster,
    ) -> Result<()> {
        let plan = roster.plan.decode()?;
        let usage = counters::allocation_usage(tx, roster.allocation)?;
        let grants: Option<hub_core::mailbox::storage_types::control_rows::ControlUsage> =
            tables::get(
                tx,
                schema::USAGE,
                &crate::grants::usage_key(roster.allocation),
            )?;
        if usage.resident_items > plan.max_items
            || usage.resident_bytes > plan.max_bytes
            || grants.is_some_and(|value| value.active > self.grant_ceiling(&plan))
        {
            return Err(StoreError::Quota);
        }
        self.validate_control_plan_tx(tx, roster.allocation, &plan)
    }
}

fn floor_error(error: FloorError) -> StoreError {
    match error {
        FloorError::BindingMismatch => StoreError::Denied,
        FloorError::Stale => StoreError::Stale,
        FloorError::Conflict => StoreError::Conflict,
        FloorError::Canonical(error) => error.into(),
    }
}

fn check_transition(
    roster: &RootSlotRoster,
    previous: Option<&AllocationControlRow>,
    floor: &AdmissionLedger,
    kind: FrameKind,
    expected: Option<u64>,
    decision: FloorDecision,
) -> Result<()> {
    if decision == FloorDecision::Current {
        return Ok(());
    }
    if kind == FrameKind::RESET && expected != Some(floor.roster_revision) {
        return Err(StoreError::Conflict);
    }
    if let Some(previous) = previous {
        let old = previous.roster.decode()?;
        if kind == FrameKind::RESET {
            if roster.epoch <= old.epoch {
                return Err(StoreError::Stale);
            }
        } else if roster.epoch != old.epoch {
            return Err(StoreError::Conflict);
        }
        if kind == FrameKind::PLAN_SET && roster.slots != old.slots {
            return Err(StoreError::Conflict);
        }
        if kind == FrameKind::SLOT_SET && roster.plan.as_bytes() != old.plan.as_bytes() {
            return Err(StoreError::Conflict);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod activation_tests;

#[cfg(test)]
mod reuse_tests;

#[cfg(test)]
mod floor_tests;

#[cfg(test)]
mod terminal_tests;
