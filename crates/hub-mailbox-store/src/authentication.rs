//! Session authentication proves a current recovery key or exact root-authorized slot binding.

use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreError,
    authority::understood,
    dormancy, schema,
    tables::{self, ReadTables},
};
use hub_core::governance::GovernanceEnvelope;
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        ops::FrameKind,
        provisioning::AllocationCertificate,
        replies::{AuthReply, AuthState},
        requests::{Auth, AuthRole},
        storage_types::{
            ledger::{AdmissionLedger, FloorDecision},
            slots::{AllocationControlRow, AllocationState},
        },
    },
    wire::Ed25519PublicKey,
};
use hub_crypto::mailbox::{verify_activation, verify_command};
use redb::ReadableDatabase;

impl Store {
    /// Binds a reader to this exporter and endpoint after any due activity or activation update.
    /// Pending slots remain unauthorized until their exact activation predicate verifies.
    pub fn authenticate(
        &self,
        context: &RequestContext,
        request: &Auth,
        sample: ClockSample,
    ) -> Result<(Actor, AuthReply)> {
        understood(request)?;
        if context.request_id == [0; 16] {
            return Err(StoreError::Auth);
        }
        if request.activation.is_some() {
            return self
                .write(sample, false, |tx, now| {
                    let (actor, reply, activation) =
                        self.authenticate_tx(tx, context, request, sample)?;
                    if let Some(activation) = activation {
                        tables::put(
                            tx,
                            schema::ACTIVATIONS,
                            &schema::slot_key(request.allocation, request.slot),
                            &activation,
                        )?;
                    }
                    if let Some(slot) = actor.slot() {
                        dormancy::touch_slot_tx(tx, request.allocation, slot, now)?;
                        dormancy::backfill_slot_tx(tx, request.allocation, slot, now)?;
                    }
                    Ok((actor, reply))
                })
                .map(|committed| committed.into_outcome());
        }
        let activity_actor = Actor {
            store: self.config.store_id,
            allocation: request.allocation,
            slot: (request.role == AuthRole::SLOT).then_some(request.slot),
            exporter: context.exporter,
            remote_endpoint: context.remote_endpoint,
        };
        self.read_with_activity(
            sample,
            activity_actor.slot().map(|_| &activity_actor),
            context,
            |tx, _now| {
                let (actor, reply, _) = self.authenticate_tx(tx, context, request, sample)?;
                Ok((actor, reply))
            },
        )
    }

    fn authenticate_tx(
        &self,
        tx: &impl ReadTables,
        context: &RequestContext,
        request: &Auth,
        sample: ClockSample,
    ) -> Result<(Actor, AuthReply, Option<GovernanceEnvelope>)> {
        let mut verified_activation = None;
        let ledger = self.ledger.begin_read()?;
        let floor: AdmissionLedger = tables::get(
            &ledger,
            schema::ADMISSION_LEDGER,
            request.allocation.as_bytes(),
        )?
        .ok_or(StoreError::Auth)?;
        let control: Option<AllocationControlRow> =
            tables::get(tx, schema::ALLOCATIONS, request.allocation.as_bytes())?;
        let current = control.as_ref().is_some_and(|row| {
            matches!(floor.check_roster(&row.roster), Ok(FloorDecision::Current))
        });
        let slot = if request.role == AuthRole::RECOVERY {
            verify_command(
                Ed25519PublicKey::from_bytes(floor.recovery_key),
                &context.exporter,
                &context.request_id,
                FrameKind::AUTH.code(),
                &request.unsigned_bytes()?,
                request.signature,
            )
            .map_err(|_| StoreError::Auth)?;
            None
        } else {
            if !current {
                return Err(StoreError::Rebuild);
            }
            let control = control.as_ref().ok_or(StoreError::Rebuild)?;
            let row = self.slot_binding(tx, &control.roster.decode()?, request.slot)?;
            let binding = row.roster_slot.decode()?;
            verify_command(
                Ed25519PublicKey::from_bytes(binding.slot_key),
                &context.exporter,
                &context.request_id,
                FrameKind::AUTH.code(),
                &request.unsigned_bytes()?,
                request.signature,
            )
            .map_err(|_| StoreError::Auth)?;
            if let Some(activation) = &request.activation {
                if !binding.pending {
                    return Err(StoreError::Auth);
                }
                let activation = activation.decode()?;
                verify_activation(
                    &binding
                        .activation_rule
                        .as_ref()
                        .ok_or(StoreError::Auth)?
                        .decode()?,
                    &activation,
                )
                .map_err(|_| StoreError::Auth)?;
                verified_activation = Some(activation);
            } else {
                self.require_activated(tx, request.allocation, request.slot, &row)?;
            }
            Some(request.slot)
        };
        let plan = if current {
            control
                .as_ref()
                .ok_or(StoreError::Integrity)?
                .roster
                .decode()?
                .plan
        } else {
            let certificate: AllocationCertificate =
                tables::get(&ledger, schema::CERTIFICATES, request.allocation.as_bytes())?
                    .ok_or(StoreError::Integrity)?;
            CanonicalBytes::from_value(&certificate.plan.decode()?)?
        };
        let ready = current
            && control
                .as_ref()
                .is_some_and(|row| row.state == AllocationState::READY);
        let actor = Actor {
            store: self.config.store_id,
            allocation: request.allocation,
            slot,
            exporter: context.exporter,
            remote_endpoint: context.remote_endpoint,
        };
        Ok((
            actor,
            AuthReply {
                incarnation: self.incarnation.0,
                grant_digest: self.auth_grant_digest_tx(tx, request.allocation)?,
                roster_hash: floor.roster_hash,
                control_revision: floor.roster_revision,
                plan,
                state: if ready {
                    AuthState::READY
                } else {
                    AuthState::REBUILDING
                },
                server_time_ms: self.time_for_reply(sample)?,
                ext: Default::default(),
            },
            verified_activation,
        ))
    }
}
