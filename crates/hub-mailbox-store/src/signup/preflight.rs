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
        if totals.control_bytes >= self.config.control_bytes {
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
        // MS-4: the store's daily signups cost work as they run out.
        crate::work_floor::check(proof.as_ref(), crate::work_floor::signup(tx, now)?)?;
        let counts = admission_counts(tx, context, now, prior.is_none())?;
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

fn admission_counts(
    tx: &impl tables::ReadTables,
    context: &RequestContext,
    now: u64,
    enrollment: bool,
) -> Result<Vec<(Vec<u8>, ControlCounter)>> {
    let day = now / 86_400_000;
    let endpoint = [b"endpoint/".as_slice(), &context.remote_endpoint].concat();
    let mut result = Vec::new();
    for (key, bucket, limit, increase) in [
        (b"enrolled".to_vec(), 0, 100_000, enrollment),
        (
            crate::work_floor::STORE_DAY_KEY.to_vec(),
            day,
            crate::work_floor::SIGNUPS_PER_DAY,
            true,
        ),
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
