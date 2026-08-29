use hub_core::{
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapRequest, HubCardGovernanceBootstrapRequestUnsigned,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES,
        derive_hub_card_governance_bootstrap_request_id, derive_hub_card_hash,
    },
    ids::AccountId,
    manifest::{DeviceManifest, DeviceRouteEnvelope},
    wire::{
        HubCardGovernanceBootstrapPurpose, HubCardGovernanceBootstrapRequestNonce, WireVersion,
    },
};
use hub_crypto::{
    CryptographicallyVerifiedHubCard, EntropySource, OsEntropy, verify_hub_card,
    verify_hub_card_governance_bootstrap_evidence,
};
use hub_net::{IrohEndpoint, ManifestRefreshClient, endpoint_addr_from_device_route};
use hub_viewbase::{
    ManifestCatalog, ValidatedGovernanceClosure, ValidatedHubCardGovernanceBootstrap,
    ValidatedManifest, validate_hub_card_governance_bootstrap,
};

use crate::{HubApp, ImportedHubCard};

impl HubApp {
    /// Resolve a proofless HubCard by fetching its bounded root-signed
    /// governance closure over the authenticated manifest-refresh transport.
    /// No card, manifest, or governance record is persisted before both
    /// cryptographic verification and deterministic viewbase authorization
    /// succeed.
    pub async fn import_hub_card_via_bootstrap(
        &self,
        endpoint: &IrohEndpoint,
        card: &HubCard,
    ) -> Result<ImportedHubCard, HubCardBootstrapImportError> {
        if card.unsigned.inline_manifest_proof.is_some() {
            return Err(HubCardBootstrapImportError::InlineProofPresent);
        }
        let local_identity = self
            .store()
            .local_identity()?
            .ok_or(HubCardBootstrapImportError::LocalIdentityUnavailable)?;
        if local_identity.account_id() == card.unsigned.account_id {
            return Err(HubCardBootstrapImportError::SelfAccount);
        }
        let validated = self
            .fetch_validated_hub_card_bootstrap(endpoint, card, local_identity)
            .await?;
        persist_verified_bootstrap(
            self,
            local_identity.account_id(),
            card,
            validated.manifest(),
            validated.governance_envelopes(),
        )
    }

    pub(crate) async fn adopt_accepted_contact_hub_card(
        &self,
        endpoint: &IrohEndpoint,
        local_account: AccountId,
        card: &HubCard,
        observed_now_ms: u64,
        local_authority: &hub_viewbase::GovernanceAuthoritySnapshot,
        local_route_token: &hub_store::DeviceRouteCommitToken,
        local_endpoint_id: hub_core::ids::IrohEndpointId,
    ) -> Result<hub_store::AcceptedContactManifestAdoption, AcceptedContactHubCardAdoptionError>
    {
        let (validated_manifest, verified_card, governance) = self
            .validate_accepted_contact_hub_card(endpoint, local_account, card)
            .await?;
        let adopted = self
            .store()
            .adopt_accepted_contact_manifest_for_publication(
                local_account,
                card.unsigned.account_id,
                &governance,
                &validated_manifest,
                &verified_card,
                observed_now_ms,
                local_authority,
                local_route_token,
                local_endpoint_id,
            )
            .map_err(AcceptedContactHubCardAdoptionError::adoption)?;
        self.rebuild_account_view(local_account)
            .map_err(AcceptedContactHubCardAdoptionError::account_view_rebuild)?;
        Ok(adopted)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn adopt_accepted_contact_hub_card_with_detached_route(
        &self,
        endpoint: &IrohEndpoint,
        local_account: AccountId,
        card: &HubCard,
        detached_route: &DeviceRouteEnvelope,
        observed_now_ms: u64,
        local_authority: &hub_viewbase::GovernanceAuthoritySnapshot,
        local_route_token: &hub_store::DeviceRouteCommitToken,
        local_endpoint_id: hub_core::ids::IrohEndpointId,
    ) -> Result<AcceptedContactExactRouteResolution, AcceptedContactHubCardAdoptionError> {
        let (validated_manifest, verified_card, governance) = self
            .validate_accepted_contact_hub_card(endpoint, local_account, card)
            .await?;
        let adopted = self
            .store()
            .adopt_accepted_contact_manifest_with_detached_route_for_publication(
                local_account,
                card.unsigned.account_id,
                &governance,
                &validated_manifest,
                &verified_card,
                detached_route,
                observed_now_ms,
                local_authority,
                local_route_token,
                local_endpoint_id,
            )
            .map_err(AcceptedContactHubCardAdoptionError::adoption)?;
        self.rebuild_account_view(local_account)
            .map_err(AcceptedContactHubCardAdoptionError::account_view_rebuild)?;
        let selector = hub_store::DeviceRouteSelector {
            account_id: detached_route.unsigned.account_id,
            device_id: detached_route.unsigned.device_id,
            device_generation: detached_route.unsigned.device_generation,
        };
        let proof = match self.store().prepare_accepted_contact_route_authority(
            local_account,
            card.unsigned.account_id,
            card,
            selector,
            observed_now_ms,
        ) {
            Ok(proof) => Some(proof),
            Err(
                hub_store::AcceptedContactRouteAuthorityError::DeviceRoute(
                    hub_store::DeviceRouteStoreError::RouteGenerationConflicted { .. }
                    | hub_store::DeviceRouteStoreError::RouteExpired { .. }
                    | hub_store::DeviceRouteStoreError::RouteUnavailable,
                )
                | hub_store::AcceptedContactRouteAuthorityError::SelectorNotActive,
            ) => None,
            Err(error) => return Err(AcceptedContactHubCardAdoptionError::route_authority(error)),
        };
        let selected = proof
            .as_ref()
            .map(|proof| {
                self.store()
                    .revalidate_accepted_contact_route_authority(proof, observed_now_ms)
            })
            .transpose()
            .map_err(AcceptedContactHubCardAdoptionError::route_authority)?;
        let exact_selector_current = match (adopted.exact_route_outcome(), selected.as_ref()) {
            (
                hub_store::AcceptedContactExactRouteOutcome::Applied(
                    hub_store::DeviceRouteInstallOutcome::Inserted
                    | hub_store::DeviceRouteInstallOutcome::Updated
                    | hub_store::DeviceRouteInstallOutcome::AlreadyCurrent,
                ),
                Some(selected),
            ) => selected == detached_route,
            (
                hub_store::AcceptedContactExactRouteOutcome::RetainedHigher {
                    response_generation,
                    retained_generation,
                },
                Some(selected),
            ) => {
                *retained_generation > *response_generation
                    && selected.unsigned.route_generation == *retained_generation
            }
            _ => false,
        };
        Ok(AcceptedContactExactRouteResolution {
            adopted,
            proof,
            exact_selector_current,
        })
    }

    async fn validate_accepted_contact_hub_card(
        &self,
        endpoint: &IrohEndpoint,
        local_account: AccountId,
        card: &HubCard,
    ) -> Result<
        (
            ValidatedManifest,
            CryptographicallyVerifiedHubCard,
            Vec<RootGovernanceEnvelope>,
        ),
        AcceptedContactHubCardAdoptionError,
    > {
        if local_account == card.unsigned.account_id {
            return Err(HubCardBootstrapImportError::SelfAccount.into());
        }
        let local_identity = self
            .store()
            .local_identity()
            .map_err(HubCardBootstrapImportError::from)?
            .ok_or(HubCardBootstrapImportError::LocalIdentityUnavailable)?;
        if local_identity.account_id() != local_account {
            return Err(HubCardBootstrapImportError::AuthorityMismatch.into());
        }
        if card.unsigned.inline_manifest_proof.is_some() {
            crate::friends::validate_import(card)
                .map_err(AcceptedContactHubCardAdoptionError::inline_import)
        } else {
            let validated = self
                .fetch_validated_hub_card_bootstrap(endpoint, card, local_identity)
                .await?;
            let governance = validated.governance_envelopes().to_vec();
            let verified_card = validated.verified_card().clone();
            let mut catalog = ManifestCatalog::new();
            catalog
                .validate_and_insert(validated.manifest(), &governance)
                .map_err(HubCardBootstrapImportError::catalog)?;
            let validated_manifest = catalog
                .validated_manifest(validated.manifest().manifest_id)
                .ok_or(HubCardBootstrapImportError::AuthorityMismatch)?;
            Ok((validated_manifest, verified_card, governance))
        }
    }

    async fn fetch_validated_hub_card_bootstrap(
        &self,
        endpoint: &IrohEndpoint,
        card: &HubCard,
        local_identity: hub_store::LocalIdentity,
    ) -> Result<ValidatedHubCardGovernanceBootstrap, HubCardBootstrapImportError> {
        if card.unsigned.inline_manifest_proof.is_some() {
            return Err(HubCardBootstrapImportError::InlineProofPresent);
        }
        if local_identity.account_id() == card.unsigned.account_id {
            return Err(HubCardBootstrapImportError::SelfAccount);
        }
        let destination = endpoint_addr_from_device_route(
            card.unsigned.iroh_endpoint_id,
            card.unsigned.route.as_ref(),
        )?;
        let mut request_nonce = [0_u8; 32];
        OsEntropy.fill(&mut request_nonce)?;
        let request_unsigned = HubCardGovernanceBootstrapRequestUnsigned {
            version: WireVersion::new(),
            candidate_card_hash: derive_hub_card_hash(card)?,
            account_id: card.unsigned.account_id,
            card_rotation_epoch: card.unsigned.rotation_epoch,
            target_manifest_id: card.unsigned.manifest_id,
            target_manifest_generation: card.unsigned.manifest_generation,
            responder_device_id: card.unsigned.signer_device_id,
            responder_device_generation: card.unsigned.signer_device_generation,
            initiator_endpoint_id: local_identity.iroh_endpoint_id(),
            responder_endpoint_id: card.unsigned.iroh_endpoint_id,
            purpose: HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT,
            request_nonce: HubCardGovernanceBootstrapRequestNonce::from_bytes(request_nonce),
            limit: MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES as u16,
        };
        let request = HubCardGovernanceBootstrapRequest {
            version: WireVersion::new(),
            request_id: derive_hub_card_governance_bootstrap_request_id(&request_unsigned)?,
            unsigned: request_unsigned,
        };
        let response = ManifestRefreshClient::new()
            .fetch_hub_card_governance_bootstrap(endpoint, destination, card, &request)
            .await
            .map_err(HubCardBootstrapImportError::network)?;
        let evidence = verify_hub_card_governance_bootstrap_evidence(
            card,
            &request,
            response.anchor(),
            response.pages(),
        )
        .map_err(HubCardBootstrapImportError::crypto)?;
        validate_hub_card_governance_bootstrap(evidence)
            .map_err(HubCardBootstrapImportError::authority)
    }

    /// Prepares a proofless return HubCard from the sealed governance closure
    /// already validated by the enclosing artifact-authority ingress.
    pub(crate) fn prepare_hub_card_with_validated_governance(
        &self,
        local_account: AccountId,
        card: &HubCard,
        governance: &ValidatedGovernanceClosure,
    ) -> Result<
        (
            CryptographicallyVerifiedHubCard,
            hub_store::PreparedHubCardContact,
        ),
        HubCardBootstrapImportError,
    > {
        if card.unsigned.inline_manifest_proof.is_some() {
            return Err(HubCardBootstrapImportError::InlineProofPresent);
        }
        let verified = verify_hub_card(card, governance.manifest())
            .map_err(HubCardBootstrapImportError::crypto)?;
        let prepared = self
            .store()
            .hub_cards()
            .prepare_bootstrap_contact_card_validated(local_account, governance, &verified)
            .map_err(HubCardBootstrapImportError::hub_card_store)?;
        Ok((verified, prepared))
    }
}

fn persist_verified_bootstrap(
    app: &HubApp,
    local_account: AccountId,
    card: &HubCard,
    manifest: &DeviceManifest,
    governance: &[RootGovernanceEnvelope],
) -> Result<ImportedHubCard, HubCardBootstrapImportError> {
    if local_account == card.unsigned.account_id {
        return Err(HubCardBootstrapImportError::AuthorityMismatch);
    }
    let (verified, validated) = validate_verified_bootstrap(card, manifest, governance)?;
    let put_outcome = app
        .store()
        .hub_cards()
        .put_bootstrap_contact(local_account, &validated, &verified, governance)
        .map_err(HubCardBootstrapImportError::hub_card_store)?;
    Ok(ImportedHubCard::new(verified, put_outcome))
}

fn validate_verified_bootstrap(
    card: &HubCard,
    manifest: &DeviceManifest,
    governance: &[RootGovernanceEnvelope],
) -> Result<(CryptographicallyVerifiedHubCard, ValidatedManifest), HubCardBootstrapImportError> {
    if card.unsigned.inline_manifest_proof.is_some()
        || card.unsigned.account_id != manifest.id_body.account_id
        || card.unsigned.manifest_id != manifest.manifest_id
        || card.unsigned.manifest_generation != manifest.id_body.generation
    {
        return Err(HubCardBootstrapImportError::AuthorityMismatch);
    }
    let verified = verify_hub_card(card, manifest).map_err(HubCardBootstrapImportError::crypto)?;
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(manifest, governance)
        .map_err(HubCardBootstrapImportError::catalog)?;
    let validated: ValidatedManifest = catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(HubCardBootstrapImportError::AuthorityMismatch)?;
    Ok((verified, validated))
}

#[derive(Debug, thiserror::Error)]
pub enum HubCardBootstrapImportError {
    #[error("proofless HubCard import requires an initialized local device")]
    LocalIdentityUnavailable,
    #[error("proofless HubCard import cannot target the local account")]
    SelfAccount,
    #[error("bounded governance bootstrap is only for HubCards without inline proofs")]
    InlineProofPresent,
    #[error("HubCard and verified governance authority do not match")]
    AuthorityMismatch,
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Shape(#[from] hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapShapeError),
    #[error("governance bootstrap network exchange failed: {0}")]
    Network(Box<hub_net::ManifestRefreshClientError>),
    #[error("governance bootstrap cryptographic verification failed: {0}")]
    Crypto(Box<hub_crypto::CryptoError>),
    #[error("governance bootstrap authority validation failed: {0}")]
    Authority(Box<hub_viewbase::HubCardGovernanceBootstrapAuthorityError>),
    #[error("governance manifest catalog validation failed: {0}")]
    Catalog(Box<hub_viewbase::ManifestCatalogError>),
    #[error("verified HubCard persistence failed: {0}")]
    HubCardStore(Box<hub_store::HubCardStoreError>),
}

impl HubCardBootstrapImportError {
    fn network(error: hub_net::ManifestRefreshClientError) -> Self {
        Self::Network(Box::new(error))
    }

    fn crypto(error: hub_crypto::CryptoError) -> Self {
        Self::Crypto(Box::new(error))
    }

    fn authority(error: hub_viewbase::HubCardGovernanceBootstrapAuthorityError) -> Self {
        Self::Authority(Box::new(error))
    }

    fn catalog(error: hub_viewbase::ManifestCatalogError) -> Self {
        Self::Catalog(Box::new(error))
    }

    fn hub_card_store(error: hub_store::HubCardStoreError) -> Self {
        Self::HubCardStore(Box::new(error))
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AcceptedContactHubCardAdoptionError {
    #[error(transparent)]
    Bootstrap(#[from] HubCardBootstrapImportError),
    #[error("inline HubCard import validation failed: {0}")]
    InlineImport(Box<crate::ImportHubCardError>),
    #[error("accepted-contact HubCard adoption failed: {0}")]
    Adoption(Box<hub_store::AcceptedContactManifestAdoptionError>),
    #[error("accepted-contact account-view rebuild failed: {0}")]
    AccountViewRebuild(Box<crate::RebuildAccountViewError>),
    #[error("accepted-contact exact-route authority failed: {0}")]
    RouteAuthority(Box<hub_store::AcceptedContactRouteAuthorityError>),
}

pub(crate) struct AcceptedContactExactRouteResolution {
    adopted: hub_store::AcceptedContactExactRouteAdoption,
    proof: Option<hub_store::PreparedAcceptedContactRouteAuthority>,
    exact_selector_current: bool,
}

impl AcceptedContactExactRouteResolution {
    pub(crate) fn into_parts(
        self,
    ) -> (
        hub_store::AcceptedContactExactRouteAdoption,
        Option<hub_store::PreparedAcceptedContactRouteAuthority>,
        bool,
    ) {
        (self.adopted, self.proof, self.exact_selector_current)
    }
}

impl AcceptedContactHubCardAdoptionError {
    fn inline_import(error: crate::ImportHubCardError) -> Self {
        Self::InlineImport(Box::new(error))
    }

    fn adoption(error: hub_store::AcceptedContactManifestAdoptionError) -> Self {
        Self::Adoption(Box::new(error))
    }

    fn account_view_rebuild(error: crate::RebuildAccountViewError) -> Self {
        Self::AccountViewRebuild(Box::new(error))
    }

    fn route_authority(error: hub_store::AcceptedContactRouteAuthorityError) -> Self {
        Self::RouteAuthority(Box::new(error))
    }
}
