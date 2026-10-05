use hub_core::{
    device_catalog::PeerGovernanceSummary,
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
    pub(crate) fn adopt_catalog_accepted_contact_hub_card(
        &self,
        local_account: AccountId,
        card: &HubCard,
        summary: &PeerGovernanceSummary,
        observed_now_ms: u64,
    ) -> Result<CatalogContactAdoption, AcceptedContactHubCardAdoptionError> {
        let peer_account = card.unsigned.account_id;
        let snapshot = self
            .store()
            .peer_governance()
            .snapshot(local_account, peer_account)
            .map_err(AcceptedContactHubCardAdoptionError::peer_governance)?
            .ok_or(AcceptedContactHubCardAdoptionError::DurableAuthorityUnavailable)?;
        let complete =
            hub_viewbase::validate_complete_governance(peer_account, &snapshot.operations)
                .map_err(AcceptedContactHubCardAdoptionError::complete_governance)?;
        let authority = complete
            .authority_snapshot()
            .map_err(AcceptedContactHubCardAdoptionError::manifest)?;
        let manifest = authority.manifest();
        if summary.peer_account != peer_account || snapshot.frontier.refresh_required {
            return Err(AcceptedContactHubCardAdoptionError::AuthorityMismatch);
        }
        let summary_current = summary.target_manifest_id == Some(manifest.manifest_id)
            && summary.target_governance_op_ids.as_slice()
                == manifest.id_body.governance_heads.as_slice()
            && summary.evidence_set_hash == snapshot.frontier.evidence_set_hash
            && summary.record_count == snapshot.frontier.record_count
            && summary.canonical_bytes == snapshot.frontier.canonical_bytes;
        if !summary_current {
            let held = snapshot
                .operations
                .iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect::<std::collections::BTreeSet<_>>();
            if summary.target_manifest_id.is_some()
                && crate::device_catalog::holds_every_target(
                    &held,
                    summary.target_governance_op_ids.as_slice(),
                )
            {
                return Ok(CatalogContactAdoption::LocalSupersedes(
                    "catalog_adoption_authority_superseded",
                ));
            }
            return Err(AcceptedContactHubCardAdoptionError::AuthorityMismatch);
        }
        if card.unsigned.manifest_id != manifest.manifest_id
            || card.unsigned.manifest_generation != manifest.id_body.generation
        {
            if card.unsigned.manifest_generation < manifest.id_body.generation {
                return Ok(CatalogContactAdoption::LocalSupersedes(
                    "catalog_adoption_hub_card_manifest_superseded",
                ));
            }
            return Err(AcceptedContactHubCardAdoptionError::AuthorityMismatch);
        }
        let verified =
            verify_hub_card(card, manifest).map_err(HubCardBootstrapImportError::crypto)?;
        let mut manifests = ManifestCatalog::new();
        manifests
            .validate_and_insert(manifest, &snapshot.operations)
            .map_err(HubCardBootstrapImportError::catalog)?;
        let validated = manifests
            .validated_manifest(manifest.manifest_id)
            .ok_or(AcceptedContactHubCardAdoptionError::AuthorityMismatch)?;
        let embedded_selector =
            card.unsigned
                .route
                .as_ref()
                .map(|route| hub_store::DeviceRouteSelector {
                    account_id: route.unsigned.account_id,
                    device_id: route.unsigned.device_id,
                    device_generation: route.unsigned.device_generation,
                });
        let (adopted, route_disposition) = match card.unsigned.route.as_ref() {
            Some(route) => match self
                .store()
                .adopt_accepted_contact_manifest_with_exact_route(
                    local_account,
                    peer_account,
                    &snapshot.operations,
                    &validated,
                    &verified,
                    route,
                    observed_now_ms,
                ) {
                Ok(exact) => {
                    let disposition = match exact.exact_route_outcome() {
                        hub_store::AcceptedContactExactRouteOutcome::Applied(outcome) => {
                            CatalogExactRouteDisposition::Applied(*outcome)
                        }
                        hub_store::AcceptedContactExactRouteOutcome::RetainedHigher {
                            response_generation,
                            retained_generation,
                        } => CatalogExactRouteDisposition::RetainedHigher {
                            response_generation: *response_generation,
                            retained_generation: *retained_generation,
                        },
                    };
                    (exact.adoption().clone(), disposition)
                }
                Err(hub_store::AcceptedContactManifestAdoptionError::DeviceRoute(
                    hub_store::DeviceRouteStoreError::RouteGenerationConflicted { .. }
                    | hub_store::DeviceRouteStoreError::RouteExpired { .. },
                )) => {
                    let selector = embedded_selector
                        .ok_or(AcceptedContactHubCardAdoptionError::AuthorityMismatch)?;
                    let before = self
                        .store()
                        .device_routes()
                        .state(selector)
                        .map_err(AcceptedContactHubCardAdoptionError::device_route)?;
                    let _ = self.store().device_routes().selected_for_dial(
                        &authority,
                        selector,
                        observed_now_ms,
                    );
                    let after = self
                        .store()
                        .device_routes()
                        .state(selector)
                        .map_err(AcceptedContactHubCardAdoptionError::device_route)?;
                    return Ok(CatalogContactAdoption::Adopted(
                        CatalogAcceptedContactAdoption {
                            governance_changed: false,
                            hub_card_changed: false,
                            route_changed: before != after,
                            embedded_selector,
                            route_disposition: CatalogExactRouteDisposition::Unresolved,
                            exact_selector_current: false,
                        },
                    ));
                }
                Err(error) => return superseded_or_adoption_error(error),
            },
            None => match self.store().adopt_accepted_contact_manifest(
                local_account,
                peer_account,
                &snapshot.operations,
                &validated,
                &verified,
                observed_now_ms,
            ) {
                Ok(adopted) => (adopted, CatalogExactRouteDisposition::NoEmbeddedRoute),
                Err(error) => return superseded_or_adoption_error(error),
            },
        };
        let exact_selector_current = match (
            embedded_selector,
            card.unsigned.route.as_ref(),
            route_disposition,
        ) {
            (
                Some(selector),
                Some(expected),
                CatalogExactRouteDisposition::Applied(
                    hub_store::DeviceRouteInstallOutcome::Inserted
                    | hub_store::DeviceRouteInstallOutcome::Updated
                    | hub_store::DeviceRouteInstallOutcome::AlreadyCurrent,
                ),
            ) => {
                let proof = self
                    .store()
                    .prepare_accepted_contact_route_authority(
                        local_account,
                        peer_account,
                        card,
                        selector,
                        observed_now_ms,
                    )
                    .map_err(AcceptedContactHubCardAdoptionError::route_authority)?;
                self.store()
                    .revalidate_accepted_contact_route_authority(&proof, observed_now_ms)
                    .map_err(AcceptedContactHubCardAdoptionError::route_authority)?
                    == *expected
            }
            (
                Some(selector),
                Some(_),
                CatalogExactRouteDisposition::RetainedHigher {
                    response_generation,
                    retained_generation,
                },
            ) => {
                let proof = self
                    .store()
                    .prepare_accepted_contact_route_authority(
                        local_account,
                        peer_account,
                        card,
                        selector,
                        observed_now_ms,
                    )
                    .map_err(AcceptedContactHubCardAdoptionError::route_authority)?;
                let selected = self
                    .store()
                    .revalidate_accepted_contact_route_authority(&proof, observed_now_ms)
                    .map_err(AcceptedContactHubCardAdoptionError::route_authority)?;
                retained_generation > response_generation
                    && selected.unsigned.route_generation == retained_generation
            }
            _ => false,
        };
        Ok(CatalogContactAdoption::Adopted(
            CatalogAcceptedContactAdoption {
                governance_changed: adopted.governance_changed(),
                hub_card_changed: adopted.hub_card_outcome()
                    != hub_store::HubCardPutOutcome::AlreadyPresent,
                route_changed: adopted.route_changed(),
                embedded_selector,
                route_disposition,
                exact_selector_current,
            },
        ))
    }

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

/// The local store already holds the same or a newer card, manifest, rotation epoch or route
/// generation for this contact: keep it and report the sibling's older artifact as superseded.
fn superseded_or_adoption_error(
    error: hub_store::AcceptedContactManifestAdoptionError,
) -> Result<CatalogContactAdoption, AcceptedContactHubCardAdoptionError> {
    use hub_store::{
        AcceptedContactManifestAdoptionError as Adoption, DeviceRouteStoreError as Route,
        HubCardStoreError as Card,
    };

    let detail = match &error {
        Adoption::HubCard(Card::ManifestLineageRollback) => {
            "catalog_adoption_hub_card_manifest_lineage_rollback"
        }
        Adoption::HubCard(Card::RotationEpochRollback { .. }) => {
            "catalog_adoption_hub_card_rotation_epoch_rollback"
        }
        Adoption::HubCard(
            Card::RouteGenerationRollback { .. }
            | Card::DeviceRoute(Route::RouteGenerationRollback { .. }),
        )
        | Adoption::DeviceRoute(Route::RouteGenerationRollback { .. }) => {
            "catalog_adoption_route_generation_rollback"
        }
        _ => return Err(AcceptedContactHubCardAdoptionError::adoption(error)),
    };
    Ok(CatalogContactAdoption::LocalSupersedes(detail))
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
    let before = app
        .store()
        .peer_account_authority_stamp(local_account, card.unsigned.account_id)
        .ok();
    let put_outcome = app
        .store()
        .hub_cards()
        .put_bootstrap_contact(local_account, &validated, &verified, governance)
        .map_err(HubCardBootstrapImportError::hub_card_store)?;
    app.notify_scoped_peer_authority_changed(local_account, card.unsigned.account_id, before);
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
pub enum AcceptedContactHubCardAdoptionError {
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
    #[error("catalog HubCard does not match durable peer authority")]
    AuthorityMismatch,
    #[error("catalog HubCard durable peer authority is unavailable")]
    DurableAuthorityUnavailable,
    #[error("catalog HubCard peer-governance read failed: {0}")]
    PeerGovernance(Box<hub_store::PeerGovernanceStoreError>),
    #[error("catalog HubCard governance is invalid: {0}")]
    CompleteGovernance(Box<hub_viewbase::CompleteGovernanceError>),
    #[error("catalog HubCard manifest is invalid: {0}")]
    Manifest(Box<hub_viewbase::ManifestError>),
    #[error("catalog HubCard device-route state failed: {0}")]
    DeviceRoute(Box<hub_store::DeviceRouteStoreError>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CatalogContactAdoption {
    Adopted(CatalogAcceptedContactAdoption),
    /// The local store holds a newer artifact for this contact and keeps it; the detail names
    /// what superseded the sibling's copy.
    LocalSupersedes(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CatalogAcceptedContactAdoption {
    pub(crate) governance_changed: bool,
    pub(crate) hub_card_changed: bool,
    pub(crate) route_changed: bool,
    pub(crate) embedded_selector: Option<hub_store::DeviceRouteSelector>,
    pub(crate) route_disposition: CatalogExactRouteDisposition,
    pub(crate) exact_selector_current: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CatalogExactRouteDisposition {
    NoEmbeddedRoute,
    Applied(hub_store::DeviceRouteInstallOutcome),
    RetainedHigher {
        response_generation: u64,
        retained_generation: u64,
    },
    Unresolved,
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

    fn peer_governance(error: hub_store::PeerGovernanceStoreError) -> Self {
        Self::PeerGovernance(Box::new(error))
    }

    fn complete_governance(error: hub_viewbase::CompleteGovernanceError) -> Self {
        Self::CompleteGovernance(Box::new(error))
    }

    fn manifest(error: hub_viewbase::ManifestError) -> Self {
        Self::Manifest(Box::new(error))
    }

    fn device_route(error: hub_store::DeviceRouteStoreError) -> Self {
        Self::DeviceRoute(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::GovernanceRefs,
        hub_card::HubCardUnsigned,
        ids::{IrohEndpointId, MailboxInboxId},
        manifest::{DirectAddresses, RelayUrls},
        peer_governance::PeerGovernanceFrontier,
        wire::FriendSubmissionSecret,
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError};

    use super::*;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn manifest_of(account: AccountId, operations: &[RootGovernanceEnvelope]) -> DeviceManifest {
        hub_viewbase::validate_complete_governance(account, operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone()
    }

    fn card(device: &DeviceKeyBundle, manifest: &DeviceManifest) -> HubCard {
        device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: manifest.id_body.account_id,
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([61; 32]),
                route: None,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([62; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([63; 16]),
            })
            .unwrap()
    }

    fn summary(
        manifest: &DeviceManifest,
        frontier: &PeerGovernanceFrontier,
    ) -> PeerGovernanceSummary {
        PeerGovernanceSummary {
            version: WireVersion::new(),
            peer_account: manifest.id_body.account_id,
            target_manifest_id: Some(manifest.manifest_id),
            target_governance_op_ids: manifest.id_body.governance_heads.clone(),
            evidence_set_hash: frontier.evidence_set_hash,
            record_count: frontier.record_count,
            canonical_bytes: frontier.canonical_bytes,
        }
    }

    #[test]
    fn offline_sibling_older_sibling_card_keeps_the_newer_local_authority() {
        let ahead_directory = tempfile::tempdir().unwrap();
        let behind_directory = tempfile::tempdir().unwrap();
        let ahead = HubApp::open(Some(ahead_directory.path())).unwrap();
        let behind = HubApp::open(Some(behind_directory.path())).unwrap();
        let local_account = AccountId::from_bytes([60; 32]);
        let peer_root = AccountMnemonic::import(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let peer_account = peer_root.account_id();
        let first_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(70)).unwrap();
        let paired_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
        let first = peer_root
            .authorize_device(
                &first_device,
                IrohEndpointId::from_bytes([71; 32]),
                MailboxInboxId::from_bytes([72; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let paired = peer_root
            .authorize_device(
                &paired_device,
                IrohEndpointId::from_bytes([81; 32]),
                MailboxInboxId::from_bytes([72; 32]),
                GovernanceRefs::new(vec![first.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let older_operations = vec![first.clone()];
        let newer_operations = vec![first, paired];
        let older = manifest_of(peer_account, &older_operations);
        let newer = manifest_of(peer_account, &newer_operations);
        assert!(older.id_body.generation < newer.id_body.generation);
        let ahead_frontier = ahead
            .store()
            .peer_governance()
            .merge_verified_closure(local_account, peer_account, &newer_operations)
            .unwrap();
        let behind_frontier = behind
            .store()
            .peer_governance()
            .merge_verified_closure(local_account, peer_account, &older_operations)
            .unwrap();

        assert_eq!(
            ahead
                .adopt_catalog_accepted_contact_hub_card(
                    local_account,
                    &card(&first_device, &older),
                    &summary(&older, &behind_frontier),
                    1,
                )
                .unwrap(),
            CatalogContactAdoption::LocalSupersedes("catalog_adoption_authority_superseded"),
            "the sibling that was offline ships an older authority and card"
        );
        assert_eq!(
            ahead
                .adopt_catalog_accepted_contact_hub_card(
                    local_account,
                    &card(&first_device, &older),
                    &summary(&newer, &ahead_frontier),
                    1,
                )
                .unwrap(),
            CatalogContactAdoption::LocalSupersedes(
                "catalog_adoption_hub_card_manifest_superseded"
            )
        );
        assert!(matches!(
            behind.adopt_catalog_accepted_contact_hub_card(
                local_account,
                &card(&first_device, &newer),
                &summary(&newer, &ahead_frontier),
                1,
            ),
            Err(AcceptedContactHubCardAdoptionError::AuthorityMismatch)
        ));
        assert_eq!(
            ahead
                .store()
                .peer_governance()
                .snapshot(local_account, peer_account)
                .unwrap()
                .unwrap()
                .frontier,
            ahead_frontier
        );
    }

    #[test]
    fn offline_sibling_store_rollbacks_are_local_supersessions() {
        use hub_store::{
            AcceptedContactManifestAdoptionError as Adoption, DeviceRouteStoreError as Route,
            HubCardStoreError as Card,
        };

        for (error, detail) in [
            (
                Adoption::HubCard(Card::ManifestLineageRollback),
                "catalog_adoption_hub_card_manifest_lineage_rollback",
            ),
            (
                Adoption::HubCard(Card::RotationEpochRollback {
                    installed: 2,
                    proposed: 1,
                }),
                "catalog_adoption_hub_card_rotation_epoch_rollback",
            ),
            (
                Adoption::DeviceRoute(Route::RouteGenerationRollback {
                    installed: 2,
                    proposed: 1,
                }),
                "catalog_adoption_route_generation_rollback",
            ),
        ] {
            assert_eq!(
                superseded_or_adoption_error(error).unwrap(),
                CatalogContactAdoption::LocalSupersedes(detail)
            );
        }
        assert!(matches!(
            superseded_or_adoption_error(Adoption::HubCard(Card::ManifestLineageConflicted)),
            Err(AcceptedContactHubCardAdoptionError::Adoption(_))
        ));
    }
}
