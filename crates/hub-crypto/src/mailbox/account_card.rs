//! Current account cards use the existing house Signed transcript and strict Ed25519.
//!
//! This module has no I/O. Card signatures authenticate device statements; the
//! caller's accepted current governance supplies account membership (I04, I21).

use crate::{CryptoError, signing::Signed};
use hub_core::{
    domains::SignatureDomain,
    hub_card::{HubCard, HubCardUnsigned},
    manifest::DeviceManifest,
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

impl Signed for HubCard {
    type Unsigned = HubCardUnsigned;
    const DOMAIN: SignatureDomain = SignatureDomain::HubCard;
    const SHAPE_ERROR: CryptoError = CryptoError::InvalidProtocolBody;

    fn unsigned(&self) -> &Self::Unsigned {
        &self.unsigned
    }
    fn signature(&self) -> Ed25519Signature {
        self.device_signature
    }
    fn set_signature(&mut self, signature: Ed25519Signature) {
        self.device_signature = signature;
    }
    fn validate(&self) -> Result<(), CryptoError> {
        crate::canonical::understood_body(self).map(|_| ())
    }

    fn new(unsigned: Self::Unsigned, public_key: Ed25519PublicKey) -> Result<Self, CryptoError> {
        crate::canonical::understood_body(&unsigned)?;
        if unsigned.signer_public_key != public_key {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        Ok(Self {
            version: WireVersion::new(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([0; 64]),
        })
    }
}

/// Verifies the current card's strict device signature with its embedded signer key.
///
/// Exact canonical extensions participate. Correct signatures over unknown
/// critical fields return UnsupportedMailboxBody and confer no route authority.
/// This function alone does not prove current account membership.
pub fn verify_account_card_signature(card: &HubCard) -> Result<(), CryptoError> {
    crate::signing::verify(card.unsigned.signer_public_key, card)
}

/// Verifies the card signature, route signature and signer binding to current governance.
///
/// The caller supplies the complete manifest after independently accepting its
/// current governance and revocations. This function does not fetch or reduce
/// governance, and an inline proof alone is never accepted as current authority.
pub fn verify_account_card_for_current_manifest(
    card: &HubCard,
    current: &DeviceManifest,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(current)?;
    verify_account_card_signature(card)?;
    card.validate_manifest_binding(current)
        .map_err(|_| CryptoError::SelectorMismatch)?;
    if let Some(route) = &card.unsigned.route {
        crate::signing::verify_device_route_signature(card.unsigned.signer_public_key, route)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "account_card_tests.rs"]
mod tests;
