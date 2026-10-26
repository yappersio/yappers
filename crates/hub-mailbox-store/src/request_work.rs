//! Purpose-bound work redemption shared by signup and first-contact transactions.
//! No success is durable here: callers spend only in the transaction admitting it.

use crate::transaction::WriteTransaction;
use crate::{
    RequestContext, Result, StoreConfig, StoreError, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox_next::work::WorkProof;
use hub_crypto::mailbox_next::{
    VerifiedWorkOffer, WorkBinding, evaluate_work_solution, verify_work_offer_bindings,
};

pub(crate) fn verify_request_work(
    tx: &impl ReadTables,
    config: &StoreConfig,
    context: &RequestContext,
    now: u64,
    binding: &WorkBinding,
    proof: &WorkProof,
) -> Result<VerifiedWorkOffer> {
    let offer = verify_work_offer_bindings(
        config.store_id,
        config.endpoint_key,
        &context.remote_endpoint,
        now,
        binding,
        proof,
    )
    .map_err(|_| StoreError::Denied)?;
    if let Some(expiry) = tables::raw_get(tx, schema::SPENT_WORK, &key(&offer))?
        && tables::u64_value(&expiry)? >= now
    {
        return Err(StoreError::Denied);
    }
    // The synchronous adapter must call this operation from its bounded work
    // executor. No async runtime worker or unbounded queue is created by storage.
    if !evaluate_work_solution(&offer, &proof.solution).map_err(|_| StoreError::Denied)? {
        return Err(StoreError::Denied);
    }
    Ok(offer)
}

pub(crate) fn spend_work(tx: &WriteTransaction, offer: &VerifiedWorkOffer) -> Result<()> {
    tables::raw_put(
        tx,
        schema::SPENT_WORK,
        &key(offer),
        &offer.expires_at().to_be_bytes(),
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
