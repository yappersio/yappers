//! Typed service and recovery-key issuance. No I/O. I07/I16: supplied trust
//! pins and root recovery keys select actors before complete bodies are signed.

use hub_core::{
    mailbox::{
        ids::StoreId,
        provisioning::{AllocationCertificate, RootSlotRoster},
        service::CatalogEntry,
        work::WorkOffer,
    },
    wire::{Ed25519PublicKey, X25519PublicKey},
};

use super::{MailboxSigningKey, PersistentDomain, verify_persistent, verify_roster};
use crate::{CryptoError, provider};

impl MailboxSigningKey {
    /// Issues a certificate with the configured service key. The admission
    /// transaction separately authorizes its allocation and approved plan.
    pub fn sign_allocation_certificate(
        &self,
        pinned_service: Ed25519PublicKey,
        mut certificate: AllocationCertificate,
    ) -> Result<AllocationCertificate, CryptoError> {
        crate::canonical::understood_body(&certificate)?;
        require_key(self, pinned_service)?;
        provider::validate_hpke_public_key(X25519PublicKey::from_bytes(
            certificate.recovery_encryption_key,
        ))?;
        certificate.signature = self.sign_persistent(
            PersistentDomain::Allocation,
            &[],
            &certificate
                .unsigned_bytes()
                .map_err(crate::canonical::error)?,
        )?;
        Ok(certificate)
    }

    /// Signs a complete roster using its certified recovery key, then verifies
    /// admission, derived slot identities and operating ceilings against the pin.
    pub fn sign_root_slot_roster(
        &self,
        pinned_service: Ed25519PublicKey,
        mut roster: RootSlotRoster,
    ) -> Result<RootSlotRoster, CryptoError> {
        crate::canonical::understood_body(&roster)?;
        require_key(self, Ed25519PublicKey::from_bytes(roster.recovery_key))?;
        roster.signature = self.sign_persistent(
            PersistentDomain::SlotRoster,
            &[],
            &roster.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        verify_roster(&roster, pinned_service, roster.store_id, roster.allocation)?;
        Ok(roster)
    }

    /// Signs a work offer with the configured store endpoint key. The offer's
    /// writer_endpoint is the client identity, never the endpoint signing key.
    /// The issuing adapter checks the two-minute lifetime against its clock.
    pub fn sign_work_offer(
        &self,
        store: StoreId,
        store_endpoint_key: Ed25519PublicKey,
        mut offer: WorkOffer,
    ) -> Result<WorkOffer, CryptoError> {
        crate::canonical::understood_body(&offer)?;
        require_key(self, store_endpoint_key)?;
        offer.signature = self.sign_persistent(
            PersistentDomain::RequestWork,
            &[store.as_bytes()],
            &offer.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(offer)
    }
}

/// Verifies a catalog's exact service identity against an already configured pin.
/// A valid self-signature does not install a contact-supplied service trust pin.
pub fn verify_catalog_entry(
    expected_store: StoreId,
    pinned_service: Ed25519PublicKey,
    entry: &CatalogEntry,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(entry)?;
    if entry.store_id != expected_store || entry.service_key != pinned_service.into_bytes() {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_persistent(
        pinned_service,
        PersistentDomain::Catalog,
        &[],
        &entry.unsigned_bytes().map_err(crate::canonical::error)?,
        entry.signature,
    )
}

fn require_key(key: &MailboxSigningKey, expected: Ed25519PublicKey) -> Result<(), CryptoError> {
    if key.public_key() != expected {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(())
}
