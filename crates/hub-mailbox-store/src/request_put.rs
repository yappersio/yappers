//! Separate public/invitation admission with atomic work spending. Current policy
//! precedes retained-ID success; retries do not consume rates, work or quota again.

use crate::{
    ClockSample, RequestContext, Result, Store, StoreCommit, StoreError, authority, data,
    put::Placement, request_pool, request_work, schema, tables,
};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::{
        copy::{SizeClass, Wake},
        ids::AllocationId,
        provisioning::Plan,
        records::RecoveryEnabled,
        replies::{PutReply, PutState},
        requests::RequestPut,
        storage_types::data_rows::PoolKind,
        work::{AdmissionKind, WorkProof},
    },
};
use hub_crypto::mailbox::request_work_binding;

impl Store {
    /// Admits a fixed-class request; invoke from a bounded work executor.
    /// Work preparation and evaluation finish before acquiring the writer lock.
    /// Adapters with separate work/commit pools use the explicit preparation API.
    pub fn request_put(
        &self,
        clock: ClockSample,
        context: &RequestContext,
        request: &RequestPut,
    ) -> Result<StoreCommit<PutReply>> {
        let verified = self
            .prepare_request_work(clock, context, request)?
            .map(request_work::WorkToVerify::verify)
            .transpose()?;
        self.request_put_verified(clock, context, request, verified.as_ref())
    }

    /// Checks current policy, retained identity, rate and nonce using only reads.
    /// None means invitation admission or an existing committed identity; the
    /// committing operation rechecks that state and never trusts this result.
    pub fn prepare_request_work(
        &self,
        clock: ClockSample,
        context: &RequestContext,
        request: &RequestPut,
    ) -> Result<Option<request_work::WorkToVerify>> {
        let now = self.time(clock, true)?;
        self.read(|tx| {
            let Some(admission) = self.request_preflight(tx, context, request, now)? else {
                return Ok(None);
            };
            admission
                .proof
                .as_ref()
                .map(|proof| {
                    request_work::prepare_work(
                        tx,
                        &self.config,
                        context,
                        now,
                        &request_work_binding(request.copy.as_bytes())?,
                        proof,
                        &encode_canonical_body(request)?,
                    )
                })
                .transpose()
        })
    }

    /// The fewest work bits a stranger request from `requester` to the entry
    /// `entry_id` must carry now, however quiet the server is (MS-4,
    /// `work_floor.rs`).
    pub fn request_work_floor(
        &self,
        entry_id: [u8; 16],
        requester: &[u8; 32],
        clock: ClockSample,
    ) -> Result<u8> {
        let now = self.time(clock, false)?;
        self.read(|tx| crate::work_floor::request_entry(tx, entry_id, requester, now))
    }

    /// The fewest work bits a new signup from `endpoint` must carry now (MS-4).
    pub fn signup_work_floor(&self, endpoint: &[u8; 32], clock: ClockSample) -> Result<u8> {
        let now = self.time(clock, false)?;
        use redb::ReadableDatabase;
        crate::work_floor::signup(&self.ledger.begin_read()?, endpoint, now)
    }

    /// Commits using previously evaluated work; this operation never runs Argon2.
    /// Current policy, rate, request bytes, connection, expiry and nonce are
    /// rechecked under the writer lock. Refusals leave work unspent.
    pub fn request_put_verified(
        &self,
        clock: ClockSample,
        context: &RequestContext,
        request: &RequestPut,
        verified: Option<&request_work::VerifiedWork>,
    ) -> Result<StoreCommit<PutReply>> {
        self.write(clock, true, |tx, now| {
            let Some(admission) = self.request_preflight(tx, context, request, now)? else {
                return Ok(committed());
            };
            if admission.proof.is_some() {
                request_work::check_verified(
                    tx,
                    &self.config,
                    context,
                    now,
                    &encode_canonical_body(request)?,
                    verified,
                )?;
            }
            if admission.pool == PoolKind::PUBLIC
                && crate::pools::sender_resident(
                    tx,
                    admission.allocation,
                    &context.remote_endpoint,
                )?
                .is_some()
            {
                // One outstanding request per sender and target. Exact committed
                // retries returned above; this is a genuinely different request.
                return Err(StoreError::RetryLater);
            }
            crate::work_floor::take_request(tx, admission.stranger(context), now)?;
            let reply = self.admit_copy_tx(
                tx,
                &request.copy,
                Placement {
                    allocation: admission.allocation,
                    plan: &admission.plan,
                    epoch: admission.epoch,
                    author_slot: None,
                    grant: None,
                    pool: admission.pool,
                    sender: (admission.pool == PoolKind::PUBLIC).then_some(context.remote_endpoint),
                },
                now,
            )?;
            if admission.proof.is_some() {
                request_work::spend_verified(tx, verified.ok_or(StoreError::WorkRequired)?, now)?;
            }
            request_work::cleanup_work(tx, now)?;
            crate::work_floor::sweep(
                tx,
                schema::RATES,
                &crate::work_floor::request_tags(now),
                crate::work_floor::SWEEP_ROWS,
            )?;
            Ok(reply)
        })
    }

    fn request_preflight(
        &self,
        tx: &impl tables::ReadTables,
        context: &RequestContext,
        request: &RequestPut,
        now: u64,
    ) -> Result<Option<RequestAdmission>> {
        let copy = request.copy.decode()?;
        let header = copy.header.decode()?;
        // Independently enforce request notification authority before policy or retained IDs.
        if header.size_class != SizeClass::KIB_4
            || (header.wake != Wake::MESSAGE && header.wake != Wake::NONE)
        {
            return Err(StoreError::Denied);
        }
        authority::understood(request)?;
        if context.request_id == [0; 16] {
            return Err(StoreError::Auth);
        }
        let owner = tables::raw_get(tx, schema::REQUEST_INDEX, header.grant_id.as_bytes())?
            .ok_or(StoreError::Denied)?;
        let allocation = AllocationId::from_bytes(
            owner
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        let current = self.current_allocation(tx, allocation)?;
        let roster = current.roster.decode()?;
        if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
            return Err(StoreError::AllocationClosed);
        }
        let policy = request_pool::current_policy(tx, allocation)?.ok_or(StoreError::Denied)?;
        let bootstrap = policy.bootstrap.decode()?;
        if policy.enabled != RecoveryEnabled::ENABLED
            || policy.entry_id != header.grant_id.into_bytes()
            || bootstrap.epoch != header.epoch
        {
            return Err(StoreError::Denied);
        }
        if data::retained_for(tx, header.copy_id, allocation, now)? {
            return Ok(None);
        }
        let admission = request.admission.decode()?;
        let (pool, proof, limit) = match admission.kind {
            AdmissionKind::INVITATION => {
                let supplied: [u8; 32] = admission
                    .payload
                    .as_slice()
                    .try_into()
                    .map_err(|_| StoreError::Denied)?;
                // Hash's fixed-array PartialEq uses constant_time_eq_32. This
                // wraps the raw token bytes; it does not hash or log the token.
                if blake3::Hash::from(bootstrap.invitation_token) != supplied {
                    return Err(StoreError::Denied);
                }
                (PoolKind::INVITATION, None, policy.invitation_per_hour)
            }
            AdmissionKind::WORK => {
                let proof = decode_canonical_body::<WorkProof>(admission.payload.as_slice())?;
                (PoolKind::PUBLIC, Some(proof), policy.stranger_per_hour)
            }
            _ => return Err(StoreError::Denied),
        };
        if let Some(proof) = &proof {
            // A spent or expired offer keeps its exact refusal even when the
            // sender already holds a resident request.
            crate::request_work::check_proof_nonce(tx, &self.config, proof, now)?;
        }
        let admission = RequestAdmission {
            allocation,
            plan: roster.plan.decode()?,
            epoch: bootstrap.epoch,
            pool,
            proof,
            limit,
        };
        // The budget is the sender's, never the target's; one spammer
        // exhausts only its own (owner decision 2026-11-22).
        if !crate::work_floor::request_available(tx, admission.stranger(context), now)? {
            return Err(StoreError::RetryLater);
        }
        // MS-4: the sender's own volume past its free share costs work.
        if admission.pool == PoolKind::PUBLIC {
            crate::work_floor::check(
                admission.proof.as_ref(),
                crate::work_floor::request(tx, allocation, &context.remote_endpoint, now)?,
            )?;
        }
        Ok(Some(admission))
    }
}

struct RequestAdmission {
    allocation: AllocationId,
    plan: Plan,
    epoch: u32,
    pool: PoolKind,
    proof: Option<WorkProof>,
    limit: u16,
}

impl RequestAdmission {
    fn stranger<'a>(&self, context: &'a RequestContext) -> crate::work_floor::Stranger<'a> {
        crate::work_floor::Stranger {
            target: self.allocation,
            requester: &context.remote_endpoint,
            per_hour: self.limit,
            public: self.pool == PoolKind::PUBLIC,
        }
    }
}

fn committed() -> PutReply {
    PutReply {
        state: PutState::COMMITTED,
        ext: Default::default(),
    }
}

#[cfg(test)]
mod tests;
