//! Typed admission commitments and cheap offer checks before bounded Argon work.
//! No nonce is spent here; admission and spent-marker persistence are one store transaction.

use hub_core::{
    codec::decode_canonical_body,
    mailbox::{
        copy::{Copy, SizeClass},
        ids::StoreId,
        provisioning::SignupRequest,
        requests::WorkChallenge as WireChallenge,
        work::{WorkProof, WorkPurpose},
    },
    request_work::RequestWork,
    wire::Ed25519PublicKey,
};

use super::{PersistentDomain, scalar, tx, verify_persistent};
use crate::{
    CryptoError,
    work::{WorkChallenge, WorkError, WorkParams, mailbox_work_challenge, verify_work},
};

/// Closed commitment computed from one frozen request Copy or signup body.
pub struct WorkBinding {
    challenge: WireChallenge,
}

impl WorkBinding {
    /// Four deterministic values sent in WorkChallenge and copied into the offer.
    pub const fn challenge(&self) -> &WireChallenge {
        &self.challenge
    }
}

/// Commits request work to the exact canonical 4 KiB Copy bytes, including ext.
pub fn request_work_binding(canonical_copy: &[u8]) -> Result<WorkBinding, CryptoError> {
    let copy = decode_canonical_body::<Copy>(canonical_copy).map_err(crate::canonical::error)?;
    let header = copy.header.decode().map_err(crate::canonical::error)?;
    if header.size_class != SizeClass::KIB_4 {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let hash = blake3::hash(&tx(
        "hub.mailbox.work-body.v1",
        &[&scalar(WorkPurpose::REQUEST.code())?, canonical_copy],
    )?);
    Ok(WorkBinding {
        challenge: WireChallenge {
            purpose: WorkPurpose::REQUEST,
            entry_id: header.grant_id.into_bytes(),
            subject: header.copy_id.into_bytes(),
            body_hash: *hash.as_bytes(),
            ext: Default::default(),
        },
    })
}

/// Commits signup work to allocation, recovery keys, exact plan and ext value encodings.
/// Work and signature are excluded so the commitment stays unchanged during retries.
pub fn signup_work_binding(signup: &SignupRequest) -> Result<WorkBinding, CryptoError> {
    crate::canonical::understood_body(signup)?;
    let hash = blake3::hash(&tx(
        "hub.mailbox.work-body.v1",
        &[
            &scalar(WorkPurpose::SIGNUP.code())?,
            signup.allocation.as_bytes(),
            &signup.recovery_key,
            &signup.recovery_encryption_key,
            &scalar(&signup.requested_plan)?,
            &scalar(&signup.ext)?,
        ],
    )?);
    Ok(WorkBinding {
        challenge: WireChallenge {
            purpose: WorkPurpose::SIGNUP,
            entry_id: [0; 16],
            subject: signup.allocation.into_bytes(),
            body_hash: *hash.as_bytes(),
            ext: Default::default(),
        },
    })
}

/// Signature/binding-checked offer, eligible for a separate bounded work evaluation.
/// This is neither admission nor evidence that the store nonce remains unspent.
pub struct VerifiedWorkOffer {
    challenge: WorkChallenge,
    store: StoreId,
    nonce: [u8; 16],
    expires_at: u64,
    bits: u8,
}

impl VerifiedWorkOffer {
    /// Store namespace forming the spent key together with this offer's nonce.
    pub const fn store(&self) -> StoreId {
        self.store
    }
    /// Nonce checked before evaluation and spent atomically only on successful admission.
    pub const fn nonce(&self) -> &[u8; 16] {
        &self.nonce
    }
    /// Last valid redemption instant and retention deadline for its spent marker.
    pub const fn expires_at(&self) -> u64 {
        self.expires_at
    }
    /// Standard Argon2 leading-zero requirement, from zero through 20.
    pub const fn bits(&self) -> u8 {
        self.bits
    }
    /// Closed challenge accepted by the existing work solver using STANDARD parameters.
    pub const fn challenge(&self) -> &WorkChallenge {
        &self.challenge
    }
}

/// Performs cheap canonical/purpose/signature/time/endpoint/body checks in that order.
///
/// Before calling, the store returns existing answers for retained request IDs or
/// identical signup. Afterward it checks `(store, nonce)` unspent, evaluates in its
/// bounded pool, and atomically spends the nonce with successful admission. Quota
/// or retry refusal must leave the offer unspent. The signer is the store endpoint key.
pub fn verify_work_offer_bindings(
    store: StoreId,
    store_endpoint_key: Ed25519PublicKey,
    writer_endpoint: &[u8; 32],
    now_ms: u64,
    expected: &WorkBinding,
    proof: &WorkProof,
) -> Result<VerifiedWorkOffer, CryptoError> {
    crate::canonical::understood_body(proof)?;
    let offer = proof.offer.decode().map_err(crate::canonical::error)?;
    if offer.purpose != expected.challenge.purpose {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_persistent(
        store_endpoint_key,
        PersistentDomain::RequestWork,
        &[store.as_bytes()],
        &offer.unsigned_bytes().map_err(crate::canonical::error)?,
        offer.signature,
    )?;
    if now_ms > offer.expires_at {
        return Err(CryptoError::WorkOfferExpired);
    }
    if &offer.writer_endpoint != writer_endpoint
        || offer.entry_id != expected.challenge.entry_id
        || offer.subject != expected.challenge.subject
        || offer.body_hash != expected.challenge.body_hash
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(VerifiedWorkOffer {
        challenge: mailbox_work_challenge(store, proof.offer.as_bytes()),
        store,
        nonce: offer.nonce,
        expires_at: offer.expires_at,
        bits: offer.bits,
    })
}

/// Evaluates one solution with STANDARD Argon2id after cheap checks and the spent lookup.
/// Bits zero performs no Argon evaluation and accepts only the specified zero solution.
/// The caller must recheck nonce freshness in its successful admission transaction.
pub fn evaluate_work_solution(
    offer: &VerifiedWorkOffer,
    solution: &[u8; 16],
) -> Result<bool, WorkError> {
    if offer.bits == 0 {
        return Ok(solution == &[0; 16]);
    }
    verify_work(
        WorkParams::STANDARD,
        &offer.challenge,
        &RequestWork { nonce: *solution },
        offer.bits,
    )
}

#[cfg(test)]
mod tests;
