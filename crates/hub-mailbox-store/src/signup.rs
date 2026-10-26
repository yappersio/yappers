//! Durable service admission; certificate issuance and work spending share one ledger commit.

use crate::{
    ClockSample, RequestContext, Result, Store, StoreCommit, StoreError,
    auth::understood,
    counters, request_work, schema,
    tables::{self, ReadTables},
};
use hub_core::{
    codec::CanonicalBytes,
    mailbox_next::{
        provisioning::{AllocationCertificate, Plan, SignupRequest},
        requests::Describe,
        storage_types::{control_rows::ControlCounter, ledger::AdmissionLedger},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox_next::{MailboxSigningKey, signup_work_binding, verify_signup_describe};
use redb::ReadableDatabase;

/// Service-selected issuance identity and current load admission requirement.
#[derive(Clone, Copy)]
pub struct SignupOptions {
    /// Fresh nonzero identifier for a new or replacement certificate.
    pub certificate_id: [u8; 16],
    /// Whether current service pressure requires a purpose-bound work offer.
    pub require_work: bool,
}

impl Store {
    /// Issues the exact requested approved certificate after an Immediate ledger commit.
    /// Exact retries return the existing certificate before work or admission counters.
    pub fn signup(
        &self,
        context: &RequestContext,
        request: &Describe,
        service_signer: &MailboxSigningKey,
        options: SignupOptions,
        sample: ClockSample,
    ) -> Result<StoreCommit<AllocationCertificate>> {
        understood(request)?;
        if context.request_id == [0; 16]
            || options.certificate_id == [0; 16]
            || service_signer.public_key() != self.config.service_key
        {
            return Err(StoreError::Malformed);
        }
        verify_signup_describe(request, &context.exporter, &context.request_id)
            .map_err(|_| StoreError::Auth)?;
        let signup = request
            .signup
            .as_ref()
            .ok_or(StoreError::Malformed)?
            .decode()?;
        if signup.allocation.is_zero() {
            return Err(StoreError::Malformed);
        }
        let _guard = self.lock_writer()?;
        self.ledger_write_locked(sample, true, |tx, now| {
            let prior: Option<AllocationCertificate> =
                tables::get(tx, schema::CERTIFICATES, signup.allocation.as_bytes())?;
            let binding: Option<AdmissionLedger> =
                tables::get(tx, schema::ADMISSION_LEDGER, signup.allocation.as_bytes())?;
            if let Some(binding) = &binding
                && (binding.store_id != self.config.store_id
                    || binding.recovery_key != signup.recovery_key
                    || binding.recovery_encryption_key != signup.recovery_encryption_key)
            {
                return Err(StoreError::Denied);
            }
            if prior.is_some() != binding.is_some() {
                return Err(StoreError::Integrity);
            }
            let previous_plan = prior.as_ref().map(|cert| cert.plan.decode()).transpose()?;
            let plan = approved_plan(&signup, previous_plan.as_ref(), &self.config)?;
            if let Some(certificate) = &prior {
                if certificate.plan.as_bytes()
                    == CanonicalBytes::<Plan, 98>::from_value(&plan)?.as_bytes()
                {
                    return Ok(certificate.clone());
                }
                if certificate.certificate_id == options.certificate_id {
                    return Err(StoreError::Conflict);
                }
            }
            request_work::cleanup_work(tx, now)?;
            let verified_work = match signup.work.as_ref() {
                Some(proof) => Some(request_work::verify_request_work(
                    tx,
                    &self.config,
                    context,
                    now,
                    &signup_work_binding(&signup)?,
                    &proof.decode()?,
                )?),
                None if options.require_work => return Err(StoreError::WorkRequired),
                None => None,
            };
            let totals = counters::global(&self.db.begin_read()?)?;
            if totals.control_bytes >= self.config.control_bytes {
                return Err(StoreError::Full);
            }
            if prior.is_some()
                && totals.record_bytes >= self.config.record_bytes.saturating_mul(3) / 4
            {
                return Err(StoreError::RetryLater);
            }
            let counts = admission_counts(tx, context, now, prior.is_none())?;
            let certificate = service_signer
                .sign_allocation_certificate(
                    self.config.service_key,
                    AllocationCertificate {
                        store_id: self.config.store_id,
                        allocation: signup.allocation,
                        recovery_key: signup.recovery_key,
                        recovery_encryption_key: signup.recovery_encryption_key,
                        plan: CanonicalBytes::from_value(&plan)?,
                        certificate_id: options.certificate_id,
                        signature: Ed25519Signature::from_bytes([0; 64]),
                        ext: prior
                            .as_ref()
                            .map_or_else(Default::default, |value| value.ext.clone()),
                    },
                )
                .map_err(|_| StoreError::Denied)?;
            tables::put(
                tx,
                schema::CERTIFICATES,
                signup.allocation.as_bytes(),
                &certificate,
            )?;
            if binding.is_none() {
                tables::put(
                    tx,
                    schema::ADMISSION_LEDGER,
                    signup.allocation.as_bytes(),
                    &AdmissionLedger {
                        store_id: self.config.store_id,
                        allocation: signup.allocation,
                        recovery_key: signup.recovery_key,
                        recovery_encryption_key: signup.recovery_encryption_key,
                        roster_revision: 0,
                        roster_hash: [0; 32],
                        ext: Default::default(),
                    },
                )?;
            }
            for (key, value) in counts {
                tables::put(tx, schema::SIGNUP_COUNTS, &key, &value)?;
            }
            if let Some(offer) = verified_work {
                request_work::spend_work(tx, &offer)?;
            }
            Ok(certificate)
        })
    }
}

fn approved_plan(
    signup: &SignupRequest,
    previous: Option<&Plan>,
    config: &crate::StoreConfig,
) -> Result<Plan> {
    let baseline = previous.cloned().unwrap_or_else(|| config.initial_plan());
    let desired = signup
        .requested_plan
        .as_ref()
        .map(|value| value.decode())
        .transpose()?
        .unwrap_or_else(|| baseline.clone());
    if !within_plan(&desired, &config.supported_plan)
        || desired.retention_days != baseline.retention_days
        || desired.max_items != baseline.max_items
        || desired.max_bytes != baseline.max_bytes
        || desired.max_grants != baseline.max_grants
        || desired.recovery_budget_bytes < baseline.recovery_budget_bytes
        || desired.authority_budget_bytes < baseline.authority_budget_bytes
        || desired.authority_max_snapshots < baseline.authority_max_snapshots
    {
        return Err(StoreError::Quota);
    }
    Ok(desired)
}

pub(crate) fn within_plan(value: &Plan, ceiling: &Plan) -> bool {
    value.retention_days <= ceiling.retention_days
        && value.max_items <= ceiling.max_items
        && value.max_bytes <= ceiling.max_bytes
        && value.max_grants <= ceiling.max_grants
        && value.recovery_budget_bytes <= ceiling.recovery_budget_bytes
        && value.authority_budget_bytes <= ceiling.authority_budget_bytes
        && value.authority_max_snapshots <= ceiling.authority_max_snapshots
}

fn admission_counts(
    tx: &impl ReadTables,
    context: &RequestContext,
    now: u64,
    enrollment: bool,
) -> Result<Vec<(Vec<u8>, ControlCounter)>> {
    let day = now / 86_400_000;
    let endpoint = [b"endpoint/".as_slice(), &context.remote_endpoint].concat();
    let mut result = Vec::new();
    for (key, bucket, limit, increase) in [
        (b"enrolled".to_vec(), 0, 100_000, enrollment),
        (b"store/day".to_vec(), day, 1_000, true),
        (endpoint, day, 2, true),
    ] {
        let mut row: ControlCounter =
            tables::get(tx, schema::SIGNUP_COUNTS, &key)?.unwrap_or(ControlCounter {
                bucket,
                count: 0,
                ext: Default::default(),
            });
        if row.bucket != bucket {
            row.bucket = bucket;
            row.count = 0;
        }
        if increase {
            if row.count >= limit {
                return Err(StoreError::RetryLater);
            }
            row.count += 1;
        }
        result.push((key, row));
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
