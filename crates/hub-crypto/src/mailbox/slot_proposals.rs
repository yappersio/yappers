//! Device-held slot possession and current-device enrollment checks; no I/O.
//!
//! Pairing binds the authenticated transcript. Later enrollment binds an already
//! accepted service certificate and current account governance; root possession
//! alone never substitutes for a device-held slot proof (I07, I16).

use super::{MailboxSigningKey, PersistentDomain, scalar, slot_id, verify_persistent};
use crate::{CryptoError, DeviceKeyBundle};
use hub_core::{
    ids::{AccountId, DeviceId},
    mailbox::{
        bootstrap::{SlotProposal, SlotProposalBatch, SlotProposalPurpose},
        ids::{AllocationId, StoreId},
        provisioning::AllocationCertificate,
    },
    manifest::DeviceManifest,
    pairing::{PairingPreAuthorizationTranscript, derive_pairing_transcript_digest},
    wire::Ed25519PublicKey,
};

mod enrollment;
pub use enrollment::{EnrollmentSigner, verify_enrollment_offer};

/// Closed purpose and commitment for one pairing or later store enrollment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotProposalContext {
    purpose: SlotProposalPurpose,
    digest: [u8; 32],
    store: Option<(StoreId, AllocationId)>,
}

impl SlotProposalContext {
    /// Uses the exact digest of an already authenticated pairing transcript.
    pub const fn pairing(transcript_digest: [u8; 32]) -> Self {
        Self {
            purpose: SlotProposalPurpose::PAIRING,
            digest: transcript_digest,
            store: None,
        }
    }

    /// Binds later enrollment to an already verified current service certificate.
    /// The caller verifies the service pin and current admission before choosing it.
    pub fn enrollment(certificate: &AllocationCertificate) -> Result<Self, CryptoError> {
        let bytes = crate::canonical::understood_body(certificate)?;
        Ok(Self {
            purpose: SlotProposalPurpose::ENROLLMENT,
            digest: *blake3::hash(&bytes).as_bytes(),
            store: Some((certificate.store_id, certificate.allocation)),
        })
    }

    /// Open wire purpose: zero pairing or one later enrollment.
    pub const fn purpose(&self) -> SlotProposalPurpose {
        self.purpose
    }
    /// Exact transcript or canonical certificate commitment.
    pub const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    fn matches_batch(&self, batch: &SlotProposalBatch) -> Result<(), CryptoError> {
        if batch.purpose != self.purpose || batch.context != self.digest {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        Ok(())
    }

    fn matches_proposal(&self, proposal: &SlotProposal) -> Result<(), CryptoError> {
        if self
            .store
            .is_some_and(|expected| expected != (proposal.store_id, proposal.allocation))
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        Ok(())
    }
}

impl MailboxSigningKey {
    /// Signs possession only when this key matches the proposal's key and derived SlotId.
    /// Account/device/generation, purpose and exact context are separate signed fields.
    pub fn sign_slot_proposal(
        &self,
        account: AccountId,
        device: DeviceId,
        generation: u32,
        context: &SlotProposalContext,
        mut proposal: SlotProposal,
    ) -> Result<SlotProposal, CryptoError> {
        crate::canonical::understood_body(&proposal)?;
        if account.as_bytes() == &[0; 32]
            || device.as_bytes() == &[0; 32]
            || generation == 0
            || proposal.slot_key != self.public_key().into_bytes()
            || proposal.slot != slot_id(self.public_key(), proposal.store_id)?
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        context.matches_proposal(&proposal)?;
        proposal.slot_signature = self.sign_persistent(
            PersistentDomain::SlotProposal,
            &[
                account.as_bytes(),
                device.as_bytes(),
                &scalar(generation)?,
                &scalar(context.purpose.code())?,
                &context.digest,
            ],
            &proposal.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(proposal)
    }
}

impl DeviceKeyBundle {
    /// Signs the complete batch after checking this device's identity and every slot proof.
    /// Account membership is checked by the root against its current governance at receipt.
    pub fn sign_mailbox_slot_proposals(
        &self,
        context: &SlotProposalContext,
        mut batch: SlotProposalBatch,
    ) -> Result<SlotProposalBatch, CryptoError> {
        crate::canonical::understood_body(&batch)?;
        if batch.device != self.device_id() || batch.generation != self.generation() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        for bytes in batch.proposals.as_slice() {
            let proposal = bytes.decode().map_err(crate::canonical::error)?;
            let own = self.derive_mailbox_slot(proposal.store_id, proposal.allocation)?;
            if own.public_key().as_bytes() != &proposal.slot_key {
                return Err(CryptoError::SigningIdentityMismatch);
            }
        }
        verify_possession(context, &batch)?;
        let (seed, _encryption) = self.secret_parts();
        batch.device_signature = MailboxSigningKey::from_seed(seed).sign_persistent(
            PersistentDomain::SlotProposals,
            &[],
            &batch.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(batch)
    }
}

/// Borrowed signature/possession evidence that cannot be edited after verification.
pub struct VerifiedSlotProposals<'a> {
    pub(super) batch: &'a SlotProposalBatch,
    pub(super) signing_key: Ed25519PublicKey,
}

impl<'a> VerifiedSlotProposals<'a> {
    /// Exact device-signed batch, including retained unknown even fields.
    pub const fn batch(&self) -> &'a SlotProposalBatch {
        self.batch
    }
}

/// Verifies a later-enrollment batch against the caller's accepted current manifest.
/// The manifest must already have complete governance/revocation validation; this
/// pure helper supplies no network freshness or root approval by itself.
pub fn verify_slot_proposal_batch<'a>(
    batch: &'a SlotProposalBatch,
    context: &SlotProposalContext,
    current: &DeviceManifest,
) -> Result<VerifiedSlotProposals<'a>, CryptoError> {
    crate::canonical::understood_body(batch)?;
    crate::canonical::understood_body(current)?;
    if context.purpose != SlotProposalPurpose::ENROLLMENT
        || batch.account != current.id_body.account_id
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let device = current
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == batch.device && entry.device_generation == batch.generation
        })
        .ok_or(CryptoError::SigningIdentityMismatch)?;
    verify_with_key(batch, context, device.signing_public_key)
}

/// Verifies a new device's pairing proposals against its authenticated transcript.
/// This does not assume the not-yet-authorized new device already belongs to a manifest.
pub fn verify_pairing_slot_proposals<'a>(
    batch: &'a SlotProposalBatch,
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<VerifiedSlotProposals<'a>, CryptoError> {
    crate::canonical::understood_body(batch)?;
    crate::canonical::understood_body(transcript)?;
    let digest = derive_pairing_transcript_digest(transcript).map_err(crate::canonical::error)?;
    if batch.account != transcript.challenge.requested_account_id
        || batch.device != transcript.offer.initiator_device_id
        || batch.generation != transcript.offer.proposed_device_generation
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_with_key(
        batch,
        &SlotProposalContext::pairing(*digest.as_bytes()),
        transcript.offer.signing_public_key,
    )
}

fn verify_with_key<'a>(
    batch: &'a SlotProposalBatch,
    context: &SlotProposalContext,
    key: Ed25519PublicKey,
) -> Result<VerifiedSlotProposals<'a>, CryptoError> {
    verify_possession(context, batch)?;
    verify_persistent(
        key,
        PersistentDomain::SlotProposals,
        &[],
        &batch.unsigned_bytes().map_err(crate::canonical::error)?,
        batch.device_signature,
    )?;
    Ok(VerifiedSlotProposals {
        batch,
        signing_key: key,
    })
}

fn verify_possession(
    context: &SlotProposalContext,
    batch: &SlotProposalBatch,
) -> Result<(), CryptoError> {
    context.matches_batch(batch)?;
    for bytes in batch.proposals.as_slice() {
        let proposal = bytes.decode().map_err(crate::canonical::error)?;
        context.matches_proposal(&proposal)?;
        let key = Ed25519PublicKey::from_bytes(proposal.slot_key);
        if slot_id(key, proposal.store_id)? != proposal.slot {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        verify_persistent(
            key,
            PersistentDomain::SlotProposal,
            &[
                batch.account.as_bytes(),
                batch.device.as_bytes(),
                &scalar(batch.generation)?,
                &scalar(batch.purpose.code())?,
                &batch.context,
            ],
            &proposal.unsigned_bytes().map_err(crate::canonical::error)?,
            proposal.slot_signature,
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "slot_proposals_tests.rs"]
mod tests;
