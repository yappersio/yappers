//! A session-owned device signer can prove only its own slots; offers confer no store authority.
use super::*;
use hub_core::{bounded::BoundedVec, codec::CanonicalBytes, wire::Ed25519Signature};

/// Device-held signing material retained only for an authenticated enrollment exchange.
/// No root or sibling key is held, and Debug never exposes this device's seed.
pub struct EnrollmentSigner {
    device: DeviceId,
    generation: u32,
    key: MailboxSigningKey,
}
impl core::fmt::Debug for EnrollmentSigner {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        out.debug_struct("EnrollmentSigner").finish_non_exhaustive()
    }
}
impl DeviceKeyBundle {
    /// Captures this device's signer for bounded CPU-lane work without exporting its seed.
    pub fn mailbox_enrollment_signer(&self) -> EnrollmentSigner {
        let (seed, _) = self.secret_parts();
        EnrollmentSigner {
            device: self.device_id(),
            generation: self.generation(),
            key: MailboxSigningKey::from_seed(seed),
        }
    }
}
impl EnrollmentSigner {
    /// Device identity bound into every proof this signer can produce.
    pub const fn device_id(&self) -> DeviceId {
        self.device
    }
    /// Device generation bound into every proof this signer can produce.
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Proves this device's slot for the caller's independently verified service certificate.
    /// This does not approve signup, membership, a roster or a service pin.
    pub fn propose(
        &self,
        account: AccountId,
        certificate: &AllocationCertificate,
    ) -> Result<SlotProposalBatch, CryptoError> {
        self.sign(
            account,
            &SlotProposalContext::enrollment(certificate)?,
            certificate.store_id,
            certificate.allocation,
        )
    }

    /// Answers one current own-device proof with this device's proof of the same target.
    /// The advisory hash is not an allocation certificate; root approval still verifies
    /// the actual certificate and requires every current device's independent proof.
    pub fn respond(
        &self,
        offered: &SlotProposalBatch,
        current: &DeviceManifest,
    ) -> Result<SlotProposalBatch, CryptoError> {
        verify_enrollment_offer(offered, current)?;
        let target = offered
            .proposals
            .as_slice()
            .first()
            .ok_or(CryptoError::InvalidProtocolBody)?
            .decode()
            .map_err(crate::canonical::error)?;
        let context = SlotProposalContext {
            purpose: SlotProposalPurpose::ENROLLMENT,
            digest: offered.context,
            store: Some((target.store_id, target.allocation)),
        };
        if !current
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == self.device
                    && entry.device_generation == self.generation
                    && entry.signing_public_key == self.key.public_key()
            })
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        self.sign(
            offered.account,
            &context,
            target.store_id,
            target.allocation,
        )
    }

    fn sign(
        &self,
        account: AccountId,
        context: &SlotProposalContext,
        store: StoreId,
        allocation: AllocationId,
    ) -> Result<SlotProposalBatch, CryptoError> {
        let slot = super::super::keys::derive_slot_key(&self.key.export_seed(), store, allocation)?;
        let proposal = slot.sign_slot_proposal(
            account,
            self.device,
            self.generation,
            context,
            SlotProposal {
                store_id: store,
                allocation,
                slot: slot_id(slot.public_key(), store)?,
                slot_key: slot.public_key().into_bytes(),
                slot_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )?;
        let mut batch = SlotProposalBatch {
            account,
            device: self.device,
            generation: self.generation,
            purpose: context.purpose(),
            context: *context.digest(),
            proposals: BoundedVec::new(vec![
                CanonicalBytes::from_value(&proposal).map_err(crate::canonical::error)?,
            ])
            .map_err(|_| CryptoError::InvalidProtocolBody)?,
            device_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        batch.device_signature = self.key.sign_persistent(
            PersistentDomain::SlotProposals,
            &[],
            &batch.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(batch)
    }
}

/// Authenticates an advisory own-device enrollment offer against the accepted current manifest.
/// Its context remains a hash, never an independently verified certificate or root approval.
pub fn verify_enrollment_offer<'a>(
    offered: &'a SlotProposalBatch,
    current: &DeviceManifest,
) -> Result<VerifiedSlotProposals<'a>, CryptoError> {
    if offered.proposals.len() != 1 || offered.purpose != SlotProposalPurpose::ENROLLMENT {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let target = offered
        .proposals
        .as_slice()
        .first()
        .ok_or(CryptoError::InvalidProtocolBody)?
        .decode()
        .map_err(crate::canonical::error)?;
    let context = SlotProposalContext {
        purpose: SlotProposalPurpose::ENROLLMENT,
        digest: offered.context,
        store: Some((target.store_id, target.allocation)),
    };
    verify_slot_proposal_batch(offered, &context, current)
}

#[cfg(test)]
mod tests;
