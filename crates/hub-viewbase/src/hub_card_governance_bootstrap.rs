//! Authority validation for root-verified public Hub Card bootstrap evidence.

use std::fmt;

use hub_core::{
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    manifest::{ActiveDeviceEntry, DeviceManifest},
};
use hub_crypto::{
    CryptographicallyVerifiedHubCard, CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence,
    verify_hub_card, verify_hub_card_governance_bootstrap_anchor_signature,
    verify_hub_card_governance_bootstrap_page_signature,
};

use crate::{GovernanceReduceError, GovernanceReduction, ManifestError, reduce_governance};

/// Complete authority derived from one exact root-verified public bootstrap closure.
#[derive(Clone)]
pub struct ValidatedHubCardGovernanceBootstrap {
    verified_card: CryptographicallyVerifiedHubCard,
    reduction: GovernanceReduction,
    root_verified_evidence: CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence,
}

impl ValidatedHubCardGovernanceBootstrap {
    #[must_use]
    pub fn verified_card(&self) -> &CryptographicallyVerifiedHubCard {
        &self.verified_card
    }

    #[must_use]
    pub fn card(&self) -> &HubCard {
        self.verified_card.card()
    }

    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
        self.verified_card.resolved_manifest()
    }

    #[must_use]
    pub fn reduction(&self) -> &GovernanceReduction {
        &self.reduction
    }

    #[must_use]
    pub fn root_verified_evidence(
        &self,
    ) -> &CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence {
        &self.root_verified_evidence
    }

    #[must_use]
    pub fn governance_envelopes(&self) -> &[RootGovernanceEnvelope] {
        &self.root_verified_evidence.assembled().envelopes
    }

    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        CryptographicallyVerifiedHubCard,
        GovernanceReduction,
        CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence,
    ) {
        (
            self.verified_card,
            self.reduction,
            self.root_verified_evidence,
        )
    }
}

impl fmt::Debug for ValidatedHubCardGovernanceBootstrap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ValidatedHubCardGovernanceBootstrap")
            .field("account_id", &self.manifest().id_body.account_id)
            .field("manifest_id", &self.manifest().manifest_id)
            .field("manifest_generation", &self.manifest().id_body.generation)
            .field(
                "governance_head_count",
                &self.manifest().id_body.governance_heads.len(),
            )
            .field("operation_count", &self.governance_envelopes().len())
            .field("page_count", &self.root_verified_evidence.pages().len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HubCardGovernanceBootstrapAuthorityError {
    #[error(transparent)]
    Reduction(#[from] GovernanceReduceError),
    #[error("root-verified governance closure contains rejected nodes")]
    RejectedGovernance,
    #[error("root-verified governance closure contains buffered nodes")]
    BufferedGovernance,
    #[error("accepted governance count does not equal the exact root-verified closure")]
    IncompleteAcceptance,
    #[error("derived governance heads do not match the bootstrap anchor")]
    GovernanceHeadsMismatch,
    #[error("root-verified governance closure cannot derive a manifest")]
    Manifest(#[from] ManifestError),
    #[error("derived manifest does not match candidate selectors")]
    ManifestSelectorMismatch,
    #[error("derived manifest does not authorize the candidate responder")]
    ResponderSelectorMismatch,
    #[error("candidate responder endpoint does not match anchor or manifest baseline semantics")]
    ResponderEndpointMismatch,
    #[error("bootstrap anchor signature is invalid for the derived responder")]
    InvalidAnchorSignature,
    #[error("bootstrap page signature is invalid for the derived responder")]
    InvalidPageSignature,
    #[error("candidate Hub Card is invalid for the derived manifest")]
    InvalidHubCard,
}

/// Derives public Hub Card authority from one exact root-verified closure.
pub fn validate_hub_card_governance_bootstrap(
    evidence: CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence,
) -> Result<ValidatedHubCardGovernanceBootstrap, HubCardGovernanceBootstrapAuthorityError> {
    let anchor = evidence.anchor();
    let card = evidence.card();
    let envelopes = &evidence.assembled().envelopes;
    let reduction = reduce_governance(anchor.unsigned.account_id, envelopes)?;

    if !reduction.rejected.is_empty() {
        return Err(HubCardGovernanceBootstrapAuthorityError::RejectedGovernance);
    }
    if !reduction.buffered.is_empty() {
        return Err(HubCardGovernanceBootstrapAuthorityError::BufferedGovernance);
    }
    if reduction.accepted.len() != envelopes.len() {
        return Err(HubCardGovernanceBootstrapAuthorityError::IncompleteAcceptance);
    }
    if reduction.governance_heads.as_slice() != anchor.unsigned.target_governance_heads.as_slice() {
        return Err(HubCardGovernanceBootstrapAuthorityError::GovernanceHeadsMismatch);
    }

    let manifest = reduction.manifest.clone()?;
    let candidate = &card.unsigned;
    if manifest.id_body.account_id != candidate.account_id
        || manifest.id_body.account_id != anchor.unsigned.account_id
        || manifest.manifest_id != candidate.manifest_id
        || manifest.manifest_id != anchor.unsigned.target_manifest_id
        || manifest.id_body.generation != candidate.manifest_generation
        || manifest.id_body.generation != anchor.unsigned.target_manifest_generation
        || manifest.id_body.mailbox_inbox_id != candidate.mailbox_inbox_id
    {
        return Err(HubCardGovernanceBootstrapAuthorityError::ManifestSelectorMismatch);
    }

    let responder = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == anchor.unsigned.responder_device_id
                && entry.device_generation == anchor.unsigned.responder_device_generation
        })
        .ok_or(HubCardGovernanceBootstrapAuthorityError::ResponderSelectorMismatch)?;
    if responder.device_id != candidate.signer_device_id
        || responder.device_generation != candidate.signer_device_generation
        || responder.signing_public_key != candidate.signer_public_key
    {
        return Err(HubCardGovernanceBootstrapAuthorityError::ResponderSelectorMismatch);
    }
    validate_responder_endpoint(
        card,
        &manifest,
        responder,
        anchor.unsigned.responder_endpoint_id,
    )?;

    verify_hub_card_governance_bootstrap_anchor_signature(
        responder.signing_public_key,
        evidence.anchor(),
    )
    .map_err(|_| HubCardGovernanceBootstrapAuthorityError::InvalidAnchorSignature)?;
    for page in evidence.pages() {
        verify_hub_card_governance_bootstrap_page_signature(responder.signing_public_key, page)
            .map_err(|_| HubCardGovernanceBootstrapAuthorityError::InvalidPageSignature)?;
    }

    let verified_card = verify_hub_card(evidence.card(), &manifest)
        .map_err(|_| HubCardGovernanceBootstrapAuthorityError::InvalidHubCard)?;
    Ok(ValidatedHubCardGovernanceBootstrap {
        verified_card,
        reduction,
        root_verified_evidence: evidence,
    })
}

fn validate_responder_endpoint(
    card: &HubCard,
    manifest: &DeviceManifest,
    responder: &ActiveDeviceEntry,
    anchor_endpoint_id: hub_core::ids::IrohEndpointId,
) -> Result<(), HubCardGovernanceBootstrapAuthorityError> {
    let advertised = &card.unsigned.transport_binding;
    let baseline = &responder.transport_binding;
    let advertised_endpoint_id = advertised.unsigned.iroh_endpoint_id;
    let advertised_generation = advertised.unsigned.addressing_generation;
    let baseline_generation = baseline.unsigned.addressing_generation;
    if anchor_endpoint_id != advertised_endpoint_id
        || advertised_generation < baseline_generation
        || (advertised_generation == baseline_generation && advertised != baseline)
        || manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id != responder.device_id
                    && entry.transport_binding.unsigned.iroh_endpoint_id == advertised_endpoint_id
            })
    {
        return Err(HubCardGovernanceBootstrapAuthorityError::ResponderEndpointMismatch);
    }
    Ok(())
}
