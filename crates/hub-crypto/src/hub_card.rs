//! Cryptographic verification for signed account route cards.

use std::fmt;

use hub_core::{
    codec::decode_canonical_body,
    hub_card::HubCard,
    manifest::{ActiveDeviceEntry, DeviceManifest, ManifestGovernanceProof},
};

use crate::{
    CryptoError,
    governance::verify_manifest_governance_proof,
    signing::{verify_device_route_signature, verify_hub_card_signature},
};

impl crate::DeviceKeyBundle {
    /// Keeps the signed live route within the direct invitation budget. Larger inline
    /// proofs use the existing public governance bootstrap; route hints stay exact.
    pub fn encode_direct_friend_card(
        &self,
        card: &HubCard,
    ) -> Result<hub_core::bounded::BoundedBytes<2048>, CryptoError> {
        let mut bytes =
            hub_core::codec::encode_canonical_body(card).map_err(crate::canonical::error)?;
        if bytes.len() > 2048 {
            let compact = self.sign_hub_card(hub_core::hub_card::HubCardUnsigned {
                inline_manifest_proof: None,
                ..card.unsigned.clone()
            })?;
            bytes = hub_core::codec::encode_canonical_body(&compact)
                .map_err(crate::canonical::error)?;
        }
        hub_core::bounded::BoundedBytes::new(bytes).map_err(|_| CryptoError::InvalidProtocolBody)
    }
}

#[derive(Clone)]
pub struct CryptographicallyVerifiedHubCard {
    card: HubCard,
    resolved_manifest: DeviceManifest,
}

impl CryptographicallyVerifiedHubCard {
    #[must_use]
    pub fn card(&self) -> &HubCard {
        &self.card
    }

    #[must_use]
    pub fn resolved_manifest(&self) -> &DeviceManifest {
        &self.resolved_manifest
    }

    #[must_use]
    pub fn into_parts(self) -> (HubCard, DeviceManifest) {
        (self.card, self.resolved_manifest)
    }
}

impl fmt::Debug for CryptographicallyVerifiedHubCard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CryptographicallyVerifiedHubCard")
            .field("account_id", &self.card.unsigned.account_id)
            .field("manifest_id", &self.card.unsigned.manifest_id)
            .field("signer_device_id", &self.card.unsigned.signer_device_id)
            .field("rotation_epoch", &self.card.unsigned.rotation_epoch)
            .finish_non_exhaustive()
    }
}

/// M-07: a device manifest whose authority governance validation settled -- reduced from a
/// complete, accepted governance closure, or a manifest catalogue's validated entry -- so a card
/// checked against it ([`verify_hub_card`]) may be trusted as the account's current route card.
///
/// A raw [`DeviceManifest`] is no such manifest: one decoded from a card's own inline proof, a
/// request, a snapshot or a peer is only what its author claims until governance validation
/// settles it, and [`check_hub_card`] checks a card against it without vouching for it. Every
/// implementation states that its value came out of governance validation; the types that
/// implement it are the ones that validation builds. A raw manifest does not compile:
///
/// ```compile_fail
/// fn mint(
///     card: &hub_core::hub_card::HubCard,
///     manifest: &hub_core::manifest::DeviceManifest,
/// ) {
///     let _ = hub_crypto::verify_hub_card(card, manifest);
/// }
/// ```
pub trait GovernanceValidatedManifest {
    /// The manifest governance validation settled.
    fn governance_validated_manifest(&self) -> &DeviceManifest;
}

/// A verified card's manifest is one governance validation settled: [`verify_hub_card`] is the
/// only way to build the card.
impl GovernanceValidatedManifest for CryptographicallyVerifiedHubCard {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        &self.resolved_manifest
    }
}

/// Test fixtures alone: a manifest a test treats as governance-validated. Only the
/// `internal-test-hooks` feature, which only test builds enable, compiles it.
#[cfg(any(test, feature = "internal-test-hooks"))]
pub struct TestValidatedManifest<'a>(pub &'a DeviceManifest);

#[cfg(any(test, feature = "internal-test-hooks"))]
impl GovernanceValidatedManifest for TestValidatedManifest<'_> {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        self.0
    }
}

/// M-07: verifies `card` against `manifest`, which governance validation settled, as
/// [`check_hub_card`] does, and hands back the verified card.
pub fn verify_hub_card<M: GovernanceValidatedManifest + ?Sized>(
    card: &HubCard,
    manifest: &M,
) -> Result<CryptographicallyVerifiedHubCard, CryptoError> {
    let resolved_manifest = manifest.governance_validated_manifest();
    check_hub_card(card, resolved_manifest)?;
    Ok(CryptographicallyVerifiedHubCard {
        card: card.clone(),
        resolved_manifest: resolved_manifest.clone(),
    })
}

/// Checks `card`'s cryptography against `manifest` alone: its shape, its binding to the
/// manifest and its signer, its route's signature, an inline proof's governance signatures and
/// manifest, and its own signature. M-07: it vouches for nothing about `manifest`, whose
/// authority stays the caller's to settle, and so mints no [`CryptographicallyVerifiedHubCard`]
/// ([`verify_hub_card`] does, from a [`GovernanceValidatedManifest`]).
pub fn check_hub_card(card: &HubCard, manifest: &DeviceManifest) -> Result<(), CryptoError> {
    validate_hub_card_manifest_binding(card, manifest)?;
    if let Some(proof_bytes) = &card.unsigned.inline_manifest_proof {
        let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        verify_manifest_governance_proof(&proof)?;
        if proof
            .manifest
            .decode()
            .map_err(|_| CryptoError::InvalidProtocolBody)?
            != *manifest
        {
            return Err(CryptoError::SelectorMismatch);
        }
    }
    verify_hub_card_signature(card)
}

pub(crate) fn validate_hub_card_manifest_binding<'a>(
    card: &HubCard,
    resolved_manifest: &'a DeviceManifest,
) -> Result<&'a ActiveDeviceEntry, CryptoError> {
    card.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    resolved_manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;

    let unsigned = &card.unsigned;
    if resolved_manifest.manifest_id != unsigned.manifest_id
        || resolved_manifest.id_body.account_id != unsigned.account_id
        || resolved_manifest.id_body.generation != unsigned.manifest_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let signer = resolved_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == unsigned.signer_device_id
                && entry.device_generation == unsigned.signer_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    if signer.signing_public_key != unsigned.signer_public_key
        || signer.iroh_endpoint_id != unsigned.iroh_endpoint_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    if let Some(route) = &unsigned.route {
        verify_device_route_signature(signer.signing_public_key, route)?;
    }
    Ok(signer)
}
