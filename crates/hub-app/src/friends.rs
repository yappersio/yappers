//! Friendship route import and authority validation.

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    hub_card::HubCardV1,
    ids::AccountId,
    manifest::{DeviceManifestV1, ManifestGovernanceProofV1, TransportBindingV1},
};
use hub_crypto::{CryptoError, CryptographicallyVerifiedHubCardV1, verify_hub_card};
use hub_store::{HubCardPutOutcome, HubCardStoreError};
use hub_viewbase::{ManifestCatalog, ManifestCatalogError};

use crate::HubApp;

#[derive(Clone, Debug)]
pub struct ImportedHubCard {
    verified: CryptographicallyVerifiedHubCardV1,
    put_outcome: HubCardPutOutcome,
}

impl ImportedHubCard {
    #[must_use]
    pub fn card(&self) -> &HubCardV1 {
        self.verified.card()
    }

    #[must_use]
    pub fn manifest(&self) -> &DeviceManifestV1 {
        self.verified.resolved_manifest()
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.card().unsigned.account_id
    }

    #[must_use]
    pub fn transport_binding(&self) -> &TransportBindingV1 {
        &self.card().unsigned.transport_binding
    }

    #[must_use]
    pub const fn put_outcome(&self) -> HubCardPutOutcome {
        self.put_outcome
    }
}

impl HubApp {
    pub fn import_hub_card(&self, card: &HubCardV1) -> Result<ImportedHubCard, ImportHubCardError> {
        let proof_bytes = card
            .unsigned
            .inline_manifest_proof
            .as_ref()
            .ok_or(ImportHubCardError::ManifestResolutionRequired)?;
        let proof = decode_canonical_body::<ManifestGovernanceProofV1>(proof_bytes.as_slice())?;
        let verified = verify_hub_card(card, &proof.manifest)?;

        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&proof.manifest, proof.governance_operations.as_slice())?;
        let validated = catalog
            .validated_manifest(proof.manifest.manifest_id)
            .ok_or(ImportHubCardError::ManifestNotValidated)?;
        let put_outcome = self.store.hub_cards().put(&validated, &verified)?;

        Ok(ImportedHubCard {
            verified,
            put_outcome,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportHubCardError {
    #[error("HubCard requires resolver-backed manifest resolution")]
    ManifestResolutionRequired,
    #[error("HubCard inline manifest proof did not produce a validated manifest")]
    ManifestNotValidated,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Manifest(#[from] ManifestCatalogError),
    #[error(transparent)]
    Store(#[from] HubCardStoreError),
}
