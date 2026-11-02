//! Pure readiness for later store enrollment; no persistence or root signing.
//!
//! Only verified proposals from every currently expected device make a store
//! ready. Missing/offline phones remain explicit pending devices (I07, I16).

use super::slot_proposals::{SlotProposalContext, VerifiedSlotProposals};
use crate::CryptoError;
use hub_core::{ids::DeviceId, manifest::DeviceManifest};
use std::collections::BTreeSet;

/// Current missing-device result; it is not an enrolled roster or permission grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnrollmentReadiness {
    missing: Vec<DeviceId>,
}

impl EnrollmentReadiness {
    /// True only when all expected current devices have supplied verified slot proofs.
    pub fn is_ready(&self) -> bool {
        self.missing.is_empty()
    }
    /// Sorted current devices still missing this store's verified proposal.
    pub fn missing_devices(&self) -> &[DeviceId] {
        &self.missing
    }
}

/// Rechecks verified proposals against the current device set and certificate context.
/// Duplicate device proposals or changed contexts/keys fail without declaring ready.
/// The caller persists missing-device state and publishes the root-signed roster later.
pub fn enrollment_readiness(
    current: &DeviceManifest,
    context: &SlotProposalContext,
    proposals: &[VerifiedSlotProposals<'_>],
) -> Result<EnrollmentReadiness, CryptoError> {
    crate::canonical::understood_body(current)?;
    if context.purpose() != hub_core::mailbox::bootstrap::SlotProposalPurpose::ENROLLMENT
        || proposals.len() > 32
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut present = BTreeSet::new();
    for verified in proposals {
        let batch = verified.batch;
        if batch.account != current.id_body.account_id
            || batch.purpose != context.purpose()
            || &batch.context != context.digest()
            || !present.insert(batch.device)
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        if !current
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == batch.device
                    && entry.device_generation == batch.generation
                    && entry.signing_public_key == verified.signing_key
            })
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
    }
    Ok(EnrollmentReadiness {
        missing: current
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .filter(|entry| !present.contains(&entry.device_id))
            .map(|entry| entry.device_id)
            .collect(),
    })
}
