//! Read-only signup prechecks shared before work evaluation and at commit.

use super::{SignupOptions, approved_plan};
use crate::{
    RequestContext, Result, Store, StoreError, authority::understood, counters, schema, tables,
};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        provisioning::{AllocationCertificate, Plan, SignupRequest},
        requests::Describe,
        storage_types::{control_rows::ControlCounter, ledger::AdmissionLedger},
    },
};
use hub_crypto::mailbox::verify_signup_describe;
use redb::ReadableDatabase;

pub(super) enum SignupState {
    Existing(AllocationCertificate),
    New(SignupAdmission),
}
pub(super) struct SignupAdmission {
    pub(super) prior: Option<AllocationCertificate>,
    pub(super) plan: Plan,
    pub(super) counts: Vec<(Vec<u8>, ControlCounter)>,
}

pub(super) fn parse_signup(
    context: &RequestContext,
    request: &Describe,
    options: SignupOptions,
) -> Result<SignupRequest> {
    understood(request)?;
    if context.request_id == [0; 16] || options.certificate_id == [0; 16] {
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
    Ok(signup)
}

impl Store {
    pub(super) fn signup_preflight(
        &self,
        tx: &impl tables::ReadTables,
        context: &RequestContext,
        signup: &SignupRequest,
        options: SignupOptions,
        now: u64,
    ) -> Result<SignupState> {
        let account = self.signup_account(signup)?;
        if let Some(account) = account
            && let Some(bound) = tables::get::<
                hub_core::mailbox::storage_types::ledger::AdmissionLedger,
            >(tx, schema::ACCOUNT_ALLOCATIONS, account.as_bytes())?
            && bound.allocation != signup.allocation
        {
            return Err(StoreError::AccountNotAllowed);
        }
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
        if prior
            .as_ref()
            .is_some_and(|cert| cert.ext.account != account)
        {
            return Err(StoreError::Denied);
        }
        let plan = approved_plan(signup, previous_plan.as_ref(), &self.config)?;
        if let Some(certificate) = &prior {
            if certificate.plan.as_bytes()
                == CanonicalBytes::<Plan, 98>::from_value(&plan)?.as_bytes()
            {
                return Ok(SignupState::Existing(certificate.clone()));
            }
            if certificate.certificate_id == options.certificate_id {
                return Err(StoreError::Conflict);
            }
        }
        let totals = counters::global(&self.db.begin_read()?)?;
        // Only real capacity refuses a signup, with its own STORE_FULL code.
        if totals.control_bytes >= self.config.control_bytes
            || (prior.is_none() && totals.record_bytes >= self.config.record_bytes)
        {
            return Err(StoreError::Full);
        }
        if prior.is_some() && totals.record_bytes >= self.config.record_bytes.saturating_mul(3) / 4
        {
            return Err(StoreError::RetryLater);
        }
        let proof = signup
            .work
            .as_ref()
            .map(|proof| proof.decode())
            .transpose()?;
        if let Some(proof) = &proof {
            crate::request_work::check_proof_nonce(tx, &self.config, proof, now)?;
        }
        // The source's own daily limit refuses before any work is asked.
        let counts = crate::work_floor::signup_counts(
            tx,
            &context.remote_endpoint,
            signup.allocation,
            prior.is_none(),
            now,
        )?;
        // MS-4: load and a repeating source cost work; nothing here refuses for load.
        crate::work_floor::check(
            proof.as_ref(),
            crate::work_floor::signup(tx, &context.remote_endpoint, now)?,
        )?;
        if signup.work.is_none() && options.require_work {
            return Err(StoreError::WorkRequired);
        }
        Ok(SignupState::New(SignupAdmission {
            prior,
            plan,
            counts,
        }))
    }
}
