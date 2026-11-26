//! Purpose-bound work redemption shared by signup and first-contact transactions.
//! No success is durable here: callers spend only in the transaction admitting it.

use crate::transaction::WriteTransaction;
use crate::{
    RequestContext, Result, StoreConfig, StoreError, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::work::WorkProof;
use hub_crypto::mailbox::{
    VerifiedWorkOffer, WorkBinding, evaluate_work_solution, verify_work_offer_bindings,
};

/// An offer that passed current policy, retry, rate and nonce checks.
/// Move this into the adapter's bounded Argon2 pool; it holds no database lock.
pub struct WorkToVerify {
    offer: VerifiedWorkOffer,
    solution: [u8; 16],
    identity: WorkIdentity,
}

/// Opaque proof that one exact request passed bounded work evaluation.
/// It conveys no admission authority: current policy, expiry and nonce are
/// checked again by the successful transaction before spending it.
pub struct VerifiedWork {
    offer: VerifiedWorkOffer,
    identity: WorkIdentity,
}

#[derive(PartialEq, Eq)]
struct WorkIdentity {
    request_hash: [u8; 32],
    endpoint_key: [u8; 32],
    exporter: [u8; 32],
    request_id: [u8; 16],
    remote_endpoint: [u8; 32],
}

impl WorkToVerify {
    /// Signature- and request-binding-verified offer nonce for bounded adapter abuse accounting.
    pub const fn offer_nonce(&self) -> &[u8; 16] {
        self.offer.nonce()
    }
    /// Signed expiry after which the adapter may discard this offer's failure counter.
    pub const fn offer_expires_at(&self) -> u64 {
        self.offer.expires_at()
    }
    /// Transport endpoint whose work is being evaluated, for per-sender abuse bounds.
    pub const fn remote_endpoint(&self) -> &[u8; 32] {
        &self.identity.remote_endpoint
    }
    /// Performs only work evaluation, without store access or a writer lock.
    /// Call from the service's bounded Argon2 executor, never its commit worker.
    pub fn verify(self) -> Result<VerifiedWork> {
        if !evaluate_work_solution(&self.offer, &self.solution).map_err(|_| StoreError::Denied)? {
            return Err(StoreError::Denied);
        }
        Ok(VerifiedWork {
            offer: self.offer,
            identity: self.identity,
        })
    }
}

impl WorkIdentity {
    fn new(config: &StoreConfig, context: &RequestContext, request: &[u8]) -> Self {
        Self {
            request_hash: *blake3::hash(request).as_bytes(),
            endpoint_key: config.endpoint_key.into_bytes(),
            exporter: context.exporter,
            request_id: context.request_id,
            remote_endpoint: context.remote_endpoint,
        }
    }
}

pub(crate) fn prepare_work(
    tx: &impl ReadTables,
    config: &StoreConfig,
    context: &RequestContext,
    now: u64,
    binding: &WorkBinding,
    proof: &WorkProof,
    request: &[u8],
) -> Result<WorkToVerify> {
    let offer = verify_work_offer_bindings(
        config.store_id,
        config.endpoint_key,
        &context.remote_endpoint,
        now,
        binding,
        proof,
    )
    .map_err(|_| StoreError::Denied)?;
    check_unspent(tx, &offer, now)?;
    Ok(WorkToVerify {
        offer,
        solution: proof.solution,
        identity: WorkIdentity::new(config, context, request),
    })
}

pub(crate) fn check_verified(
    tx: &impl ReadTables,
    config: &StoreConfig,
    context: &RequestContext,
    now: u64,
    request: &[u8],
    verified: Option<&VerifiedWork>,
) -> Result<()> {
    let verified = verified.ok_or(StoreError::WorkRequired)?;
    if verified.offer.store() != config.store_id
        || verified.identity != WorkIdentity::new(config, context, request)
    {
        return Err(StoreError::Denied);
    }
    check_unspent(tx, &verified.offer, now)
}

fn check_unspent(tx: &impl ReadTables, offer: &VerifiedWorkOffer, now: u64) -> Result<()> {
    check_nonce(tx, &key(offer), offer.expires_at(), now)
}

// A cheap refusal filter only; the signed offer still needs complete binding
// verification before evaluation. This never creates an authorization token.
pub(crate) fn check_proof_nonce(
    tx: &impl ReadTables,
    config: &StoreConfig,
    proof: &WorkProof,
    now: u64,
) -> Result<()> {
    let offer = proof.offer.decode()?;
    let key = [
        config.store_id.as_bytes().as_slice(),
        offer.nonce.as_slice(),
    ]
    .concat();
    check_nonce(tx, &key, offer.expires_at, now)
}

fn check_nonce(tx: &impl ReadTables, key: &[u8], expires_at: u64, now: u64) -> Result<()> {
    if expires_at < now {
        return Err(StoreError::Denied);
    }
    if let Some(expiry) = tables::raw_get(tx, schema::SPENT_WORK, key)?
        && tables::u64_value(&expiry)? >= now
    {
        return Err(StoreError::Denied);
    }
    Ok(())
}

pub(crate) fn spend_verified(
    tx: &WriteTransaction,
    verified: &VerifiedWork,
    now: u64,
) -> Result<()> {
    check_unspent(tx, &verified.offer, now)?;
    tables::raw_put(
        tx,
        schema::SPENT_WORK,
        &key(&verified.offer),
        &verified.offer.expires_at().to_be_bytes(),
    )
}

fn key(offer: &VerifiedWorkOffer) -> Vec<u8> {
    [
        offer.store().as_bytes().as_slice(),
        offer.nonce().as_slice(),
    ]
    .concat()
}

pub(crate) fn cleanup_work(tx: &WriteTransaction, now: u64) -> Result<usize> {
    const CURSOR: &[u8] = b"spent-work";
    let after = tables::raw_get(tx, schema::META, CURSOR)?;
    let rows = tables::scan_prefix(
        tx,
        schema::SPENT_WORK,
        b"",
        after.as_deref(),
        128,
        16 * 1024,
    )?;
    let mut removed = 0;
    for (key, expiry) in &rows {
        if key.len() != 32 {
            return Err(StoreError::Integrity);
        }
        if tables::u64_value(expiry)? < now {
            tables::remove(tx, schema::SPENT_WORK, key)?;
            removed += 1;
        }
    }
    if rows.len() == 128 {
        if let Some((key, _)) = rows.last() {
            tables::raw_put(tx, schema::META, CURSOR, key)?;
        }
    } else {
        tables::remove(tx, schema::META, CURSOR)?;
    }
    Ok(removed)
}
