//! Durable service admission; certificate issuance and work spending share one ledger commit.

use crate::{
    ClockSample, RequestContext, Result, Store, StoreCommit, StoreError, request_work, schema,
    tables,
};
use hub_core::{
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        provisioning::{AllocationCertificate, Plan, SignupRequest},
        requests::Describe,
        storage_types::ledger::AdmissionLedger,
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{MailboxSigningKey, signup_work_binding};
use redb::ReadableDatabase;

/// Service-selected issuance identity and current load admission requirement.
#[derive(Clone, Copy)]
pub struct SignupOptions {
    /// Fresh nonzero identifier for a new or replacement certificate.
    pub certificate_id: [u8; 16],
    /// Whether current service pressure requires a purpose-bound work offer.
    pub require_work: bool,
}

mod preflight;
use preflight::{SignupState, parse_signup};

impl Store {
    fn signup_account(&self, signup: &SignupRequest) -> Result<Option<hub_core::ids::AccountId>> {
        if signup.ext.account.is_none() && self.config.allowed_accounts.is_empty() {
            return Ok(None);
        }
        let account = hub_crypto::mailbox::verify_signup_account(
            self.config.store_id,
            self.config.service_key,
            signup,
        )
        .map_err(|_| StoreError::AccountNotAllowed)?;
        self.check_account_owner(Some(account))?;
        Ok(Some(account))
    }

    /// The active grants an allocation with `plan` may hold: its plan, or
    /// this service's current default when that is larger, so an allocation
    /// certified under an older, smaller default is not walled in before
    /// its certificate is renewed.
    pub(crate) fn grant_ceiling(&self, plan: &Plan) -> u32 {
        u32::from(plan.max_grants.max(self.config.initial_plan().max_grants))
    }

    pub(crate) fn check_account_owner(
        &self,
        account: Option<hub_core::ids::AccountId>,
    ) -> Result<()> {
        if !self.config.allowed_accounts.is_empty()
            && account.is_none_or(|id| !self.config.allowed_accounts.contains(&id))
        {
            return Err(StoreError::AccountNotAllowed);
        }
        Ok(())
    }
    /// Issues the exact requested approved certificate after an Immediate ledger commit.
    /// Exact retries return the existing certificate before work or admission counters.
    /// Invoke from a bounded work executor; evaluation precedes the writer lock.
    pub fn signup(
        &self,
        context: &RequestContext,
        request: &Describe,
        service_signer: &MailboxSigningKey,
        options: SignupOptions,
        sample: ClockSample,
    ) -> Result<StoreCommit<AllocationCertificate>> {
        let verified = self
            .prepare_signup_work(context, request, options, sample)?
            .map(request_work::WorkToVerify::verify)
            .transpose()?;
        self.signup_verified(
            context,
            request,
            service_signer,
            options,
            sample,
            verified.as_ref(),
        )
    }

    /// Checks signup identity, exact retries, capacity, rate and nonce with reads.
    /// Evaluate the returned work in the adapter's bounded Argon2 pool, then pass
    /// its token to signup_verified. None needs no work evaluation.
    pub fn prepare_signup_work(
        &self,
        context: &RequestContext,
        request: &Describe,
        options: SignupOptions,
        sample: ClockSample,
    ) -> Result<Option<request_work::WorkToVerify>> {
        let signup = parse_signup(context, request, options)?;
        let now = self.time(sample, true)?;
        let tx = self.ledger.begin_read()?;
        if let SignupState::Existing(_) =
            self.signup_preflight(&tx, context, &signup, options, now)?
        {
            return Ok(None);
        }
        signup
            .work
            .as_ref()
            .map(|proof| {
                request_work::prepare_work(
                    &tx,
                    &self.config,
                    context,
                    now,
                    &signup_work_binding(&signup)?,
                    &proof.decode()?,
                    &encode_canonical_body(request)?,
                )
            })
            .transpose()
    }

    /// Issues a certificate using already evaluated work; never evaluates Argon2.
    /// The transaction rechecks current admission state, exact request/context,
    /// expiry and spent nonce. It spends work only alongside successful issuance.
    pub fn signup_verified(
        &self,
        context: &RequestContext,
        request: &Describe,
        service_signer: &MailboxSigningKey,
        options: SignupOptions,
        sample: ClockSample,
        verified: Option<&request_work::VerifiedWork>,
    ) -> Result<StoreCommit<AllocationCertificate>> {
        let signup = parse_signup(context, request, options)?;
        if service_signer.public_key() != self.config.service_key {
            return Err(StoreError::Malformed);
        }
        let _guard = self.lock_writer()?;
        self.ledger_write_locked(sample, true, |tx, now| {
            let admission = match self.signup_preflight(tx, context, &signup, options, now)? {
                SignupState::Existing(certificate) => return Ok(certificate),
                SignupState::New(admission) => admission,
            };
            if signup.work.is_some() {
                request_work::check_verified(
                    tx,
                    &self.config,
                    context,
                    now,
                    &encode_canonical_body(request)?,
                    verified,
                )?;
            }
            let prior = &admission.prior;
            let plan = &admission.plan;
            let certificate = service_signer
                .sign_allocation_certificate(
                    self.config.service_key,
                    AllocationCertificate {
                        store_id: self.config.store_id,
                        allocation: signup.allocation,
                        recovery_key: signup.recovery_key,
                        recovery_encryption_key: signup.recovery_encryption_key,
                        plan: CanonicalBytes::from_value(plan)?,
                        certificate_id: options.certificate_id,
                        signature: Ed25519Signature::from_bytes([0; 64]),
                        ext: hub_core::mailbox::provisioning::AllocationOwnerExtensions {
                            account: self.signup_account(&signup)?,
                            unknown: prior
                                .as_ref()
                                .map(|value| value.ext.unknown.clone())
                                .unwrap_or_default(),
                        },
                    },
                )
                .map_err(|_| StoreError::Denied)?;
            tables::put(
                tx,
                schema::CERTIFICATES,
                signup.allocation.as_bytes(),
                &certificate,
            )?;
            if prior.is_none() {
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
            if let Some(account) = certificate.ext.account {
                let binding: AdmissionLedger =
                    tables::get(tx, schema::ADMISSION_LEDGER, signup.allocation.as_bytes())?
                        .ok_or(StoreError::Integrity)?;
                tables::put(
                    tx,
                    schema::ACCOUNT_ALLOCATIONS,
                    account.as_bytes(),
                    &binding,
                )?;
            }
            for (key, value) in admission.counts {
                tables::put(tx, schema::SIGNUP_COUNTS, &key, &value)?;
            }
            crate::work_floor::sweep(
                tx,
                schema::SIGNUP_COUNTS,
                &crate::work_floor::signup_tags(now),
                crate::work_floor::SWEEP_ROWS,
            )?;
            if signup.work.is_some() {
                request_work::spend_verified(tx, verified.ok_or(StoreError::WorkRequired)?, now)?;
            }
            request_work::cleanup_work(tx, now)?;
            Ok(certificate)
        })
    }
}

fn approved_plan(
    signup: &SignupRequest,
    previous: Option<&Plan>,
    config: &crate::StoreConfig,
) -> Result<Plan> {
    // The operator's current default is a floor: renewing an allocation
    // certified under an older, smaller default raises it to today's.
    let baseline = previous.map_or_else(
        || config.initial_plan(),
        |previous| raised(previous, &config.initial_plan()),
    );
    let desired = signup
        .requested_plan
        .as_ref()
        .map(|value| value.decode())
        .transpose()?
        .unwrap_or_else(|| baseline.clone());
    // MS-1: a request alone never raises the plan. A larger plan comes from
    // the operator's configuration (the baseline), never from the client, so
    // no account can lift itself out of the fair share by asking.
    if !within_plan(&desired, &config.supported_plan)
        || desired.retention_days != baseline.retention_days
        || desired.max_items != baseline.max_items
        || desired.max_bytes != baseline.max_bytes
        || desired.max_grants != baseline.max_grants
        || desired.recovery_budget_bytes != baseline.recovery_budget_bytes
        || desired.authority_budget_bytes != baseline.authority_budget_bytes
        || desired.authority_max_snapshots != baseline.authority_max_snapshots
    {
        return Err(StoreError::Quota);
    }
    Ok(desired)
}

/// `plan` with each ceiling raised to at least `floor`'s.
fn raised(plan: &Plan, floor: &Plan) -> Plan {
    Plan {
        retention_days: plan.retention_days.max(floor.retention_days),
        max_items: plan.max_items.max(floor.max_items),
        max_bytes: plan.max_bytes.max(floor.max_bytes),
        max_grants: plan.max_grants.max(floor.max_grants),
        recovery_budget_bytes: plan.recovery_budget_bytes.max(floor.recovery_budget_bytes),
        authority_budget_bytes: plan
            .authority_budget_bytes
            .max(floor.authority_budget_bytes),
        authority_max_snapshots: plan
            .authority_max_snapshots
            .max(floor.authority_max_snapshots),
        ext: plan.ext.clone(),
    }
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

#[cfg(test)]
mod account_tests;
#[cfg(test)]
mod tests;
