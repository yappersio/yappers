//! Pure live-card composition signs only the current account/route fields. Existing
//! inline-proof budgets and unknown ignorable card extensions remain intact.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use hub_core::{
    bounded::LimitError,
    codec::{CanonicalBytes, CanonicalWireError, encode_canonical_body},
    governance::GovernanceEnvelope,
    hub_card::{HubCard, HubCardUnsigned},
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapPath, hub_card_governance_bootstrap_path,
    },
    limits::{INLINE_HUB_CARD_BYTES, MANIFEST_PROOF_OPERATIONS},
    manifest::{
        DeviceManifest, DeviceRouteEnvelope, GovernanceProofOperations, ManifestGovernanceProof,
        ManifestProofBytes,
    },
    wire::WireVersion,
};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_store::LocalIdentity;
/// A live card cannot be composed from inconsistent or oversized current sources.
#[derive(Debug, thiserror::Error)]
pub enum CardBuildError {
    /// Signer, route or manifest differs from the explicit local identity.
    #[error("live card source identity differs")]
    Binding,
    /// The house proof/bootstrap selector could not represent the source.
    #[error("live card governance proof exceeds its bound")]
    ManifestProofUnavailable,
    /// Exact current canonical encoding failed.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// A bounded proof collection could not be constructed.
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// House card/route signature or account binding failed.
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}
/// Composes the exact existing card family; no mailbox or code material enters it.
pub(crate) fn build(
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    current: Option<&HubCard>,
    route: DeviceRouteEnvelope,
    manifest: &DeviceManifest,
    operations: &[GovernanceEnvelope],
) -> Result<HubCard, CardBuildError> {
    if identity.device_id() != device.device_id()
        || identity.device_generation() != device.generation()
        || manifest.id_body.account_id != identity.account_id()
        || route.unsigned.account_id != identity.account_id()
        || route.unsigned.device_id != identity.device_id()
        || route.unsigned.device_generation != identity.device_generation()
        || current.is_some_and(|card| card.unsigned.account_id != identity.account_id())
    {
        return Err(CardBuildError::Binding);
    }
    let unsigned = HubCardUnsigned {
        ext: current.map_or_else(Default::default, |card| card.unsigned.ext.clone()),
        version: WireVersion::new(),
        account_id: identity.account_id(),
        rotation_epoch: current.map_or(1, |card| card.unsigned.rotation_epoch),
        signer_device_id: identity.device_id(),
        signer_device_generation: identity.device_generation(),
        signer_public_key: device.signing_key().public_key(),
        iroh_endpoint_id: identity.iroh_endpoint_id(),
        route: Some(route),
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        inline_manifest_proof: inline_card_proof(manifest, operations)?,
    };
    let card = device.sign_hub_card(unsigned.clone())?;
    let card = match hub_card_governance_bootstrap_path(
        operations.len(),
        unsigned.inline_manifest_proof.as_ref(),
        encode_canonical_body(&card)?.len(),
    )
    .map_err(|_| CardBuildError::ManifestProofUnavailable)?
    {
        HubCardGovernanceBootstrapPath::Inline => card,
        HubCardGovernanceBootstrapPath::PublicPages => device.sign_hub_card(HubCardUnsigned {
            inline_manifest_proof: None,
            ..unsigned
        })?,
    };
    hub_crypto::verify_hub_card(&card, manifest)?;
    Ok(card)
}
/// Existing inline proof budget: larger closures use bounded public governance pages.
fn inline_card_proof(
    manifest: &DeviceManifest,
    operations: &[GovernanceEnvelope],
) -> Result<Option<ManifestProofBytes>, CardBuildError> {
    if operations.len() > MANIFEST_PROOF_OPERATIONS {
        return Ok(None);
    }
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: CanonicalBytes::from_value(manifest)?,
        governance_operations: GovernanceProofOperations::new(operations.to_vec())?,
        checkpoint: None,
    };
    let encoded = match encode_canonical_body(&proof) {
        Ok(encoded) => encoded,
        Err(CanonicalWireError::BodyTooLarge { .. }) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if encoded.len() > INLINE_HUB_CARD_BYTES / 2 {
        return Ok(None);
    }
    Ok(Some(ManifestProofBytes::new(encoded)?))
}

#[cfg(test)]
mod tests;
