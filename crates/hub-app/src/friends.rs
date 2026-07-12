//! Friendship route import and authority validation.

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    hub_card::HubCardV1,
    ids::AccountId,
    manifest::{DeviceManifestV1, ManifestGovernanceProofV1, TransportBindingV1},
};
use hub_crypto::{CryptoError, CryptographicallyVerifiedHubCardV1, verify_hub_card};
use hub_net::endpoint_addr_from_hints;
use hub_store::{GovernanceStoreError, HubCardPutOutcome, HubCardStoreError};
use hub_viewbase::{ManifestCatalog, ManifestCatalogError};

use crate::{HubApp, MailboxPollDestinations, MailboxPollRuntimeError};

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
        let (validated, verified) = validate_import(card)?;
        let local_frontier = self.store.governance().frontier(card.unsigned.account_id)?;
        if !local_frontier.is_empty() {
            return Err(ImportHubCardError::LocalRouteRequiresExplicitInstall);
        }
        let put_outcome = self.store.hub_cards().put(&validated, &verified)?;

        Ok(ImportedHubCard {
            verified,
            put_outcome,
        })
    }

    pub fn install_local_hub_card(
        &self,
        card: &HubCardV1,
        now_ms: u64,
    ) -> Result<ImportedHubCard, ImportHubCardError> {
        let (validated, verified) = validate_import(card)?;
        if self
            .store
            .governance()
            .frontier(card.unsigned.account_id)?
            .as_slice()
            != validated.manifest().id_body.governance_heads.as_slice()
        {
            return Err(ImportHubCardError::LocalAuthorityMismatch);
        }
        let put_outcome = self
            .store
            .hub_cards()
            .put_local_route(&validated, &verified, now_ms)?;

        Ok(ImportedHubCard {
            verified,
            put_outcome,
        })
    }

    pub fn mailbox_poll_destinations(
        &self,
        local_account: AccountId,
        now_ms: u64,
    ) -> Result<MailboxPollDestinations, LocalMailboxRouteError> {
        let routes = self
            .store
            .hub_cards()
            .mailbox_poll_routes(local_account, now_ms)?
            .ok_or(LocalMailboxRouteError::Unavailable)?;
        let mut destinations = vec![endpoint_addr_from_hints(
            routes.current().unsigned.mailbox_service_endpoint_id,
            &routes.current().unsigned.mailbox_service_direct_addresses,
            &routes.current().unsigned.mailbox_service_relay_urls,
        )?];
        if let Some(grace) = routes.grace() {
            destinations.push(endpoint_addr_from_hints(
                grace.card().unsigned.mailbox_service_endpoint_id,
                &grace.card().unsigned.mailbox_service_direct_addresses,
                &grace.card().unsigned.mailbox_service_relay_urls,
            )?);
        }
        Ok(MailboxPollDestinations::new(destinations)?)
    }
}

fn validate_import(
    card: &HubCardV1,
) -> Result<
    (
        hub_viewbase::ValidatedManifest,
        CryptographicallyVerifiedHubCardV1,
    ),
    ImportHubCardError,
> {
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
    Ok((validated, verified))
}

#[derive(Debug, thiserror::Error)]
pub enum ImportHubCardError {
    #[error("HubCard requires resolver-backed manifest resolution")]
    ManifestResolutionRequired,
    #[error("HubCard inline manifest proof did not produce a validated manifest")]
    ManifestNotValidated,
    #[error("HubCard does not match installed local account authority")]
    LocalAuthorityMismatch,
    #[error("local HubCard requires explicit grace-aware installation")]
    LocalRouteRequiresExplicitInstall,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Manifest(#[from] ManifestCatalogError),
    #[error(transparent)]
    Store(#[from] HubCardStoreError),
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
}

#[derive(Debug, thiserror::Error)]
pub enum LocalMailboxRouteError {
    #[error("local mailbox route is unavailable")]
    Unavailable,
    #[error(transparent)]
    Store(#[from] HubCardStoreError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    Runtime(#[from] MailboxPollRuntimeError),
}
