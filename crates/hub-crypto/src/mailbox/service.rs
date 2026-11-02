//! Paired service discovery production and verification without I/O. I16:
//! the configured service pin authorizes both objects; carried relay hints never
//! expand relay trust. Freshness decisions belong to the network adapter.

use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        ids::StoreId,
        service::{Descriptor, StoreIntroduction},
    },
    wire::{Ed25519PublicKey, Ed25519Signature},
};

use super::{MailboxSigningKey, PersistentDomain, verify_persistent};
use crate::CryptoError;

/// Fixed descriptor lifetime in Unix milliseconds: exactly one day.
pub const DESCRIPTOR_LIFETIME_MS: u64 = 86_400_000;

impl MailboxSigningKey {
    /// Signs a descriptor and constructs its matching compact introduction.
    /// This key must be the pinned service key named by the descriptor. The relay
    /// hint is carried unchanged as untrusted routing data, and new introduction ext is empty.
    pub fn sign_service_description(
        &self,
        mut descriptor: Descriptor,
        relay_hint: BoundedBytes<256>,
    ) -> Result<(Descriptor, StoreIntroduction), CryptoError> {
        crate::canonical::understood_body(&descriptor)?;
        validate_lifetime(&descriptor)?;
        if descriptor.service_key != self.public_key().into_bytes() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        descriptor.signature = self.sign_persistent(
            PersistentDomain::Descriptor,
            &[],
            &descriptor
                .unsigned_bytes()
                .map_err(crate::canonical::error)?,
        )?;
        let mut introduction = StoreIntroduction {
            store_id: descriptor.store_id,
            endpoint: descriptor.endpoint,
            service_key: descriptor.service_key,
            relay_hint,
            expires_at: descriptor.expires_at,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        introduction.signature = self.sign_persistent(
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction
                .unsigned_bytes()
                .map_err(crate::canonical::error)?,
        )?;
        Ok((descriptor, introduction))
    }
}

/// Verifies both signatures against a configured pin, exact pair identity and one-day duration.
/// This does not declare the pair fresh or grant relay trust. The caller uses corrected
/// time to distinguish fresh dialing from expired-endpoint Describe refresh.
pub fn verify_service_description(
    expected_store: StoreId,
    pinned_service: Ed25519PublicKey,
    descriptor: &Descriptor,
    introduction: &StoreIntroduction,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(descriptor)?;
    crate::canonical::understood_body(introduction)?;
    validate_lifetime(descriptor)?;
    if descriptor.store_id != expected_store
        || introduction.store_id != expected_store
        || descriptor.service_key != pinned_service.into_bytes()
        || introduction.service_key != descriptor.service_key
        || introduction.endpoint != descriptor.endpoint
        || introduction.expires_at != descriptor.expires_at
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_persistent(
        pinned_service,
        PersistentDomain::Descriptor,
        &[],
        &descriptor
            .unsigned_bytes()
            .map_err(crate::canonical::error)?,
        descriptor.signature,
    )?;
    verify_persistent(
        pinned_service,
        PersistentDomain::StoreIntroduction,
        &[],
        &introduction
            .unsigned_bytes()
            .map_err(crate::canonical::error)?,
        introduction.signature,
    )
}

fn validate_lifetime(descriptor: &Descriptor) -> Result<(), CryptoError> {
    if descriptor.issued_at.checked_add(DESCRIPTOR_LIFETIME_MS) != Some(descriptor.expires_at) {
        return Err(CryptoError::InvalidProtocolBody);
    }
    Ok(())
}
