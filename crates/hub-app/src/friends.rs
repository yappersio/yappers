//! Friendship route import and authority validation.

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    ids::AccountId,
    manifest::{DeviceManifest, ManifestGovernanceProof},
};
use hub_crypto::{CryptoError, CryptographicallyVerifiedHubCard, verify_hub_card};
use hub_net::endpoint_addr_from_hints;
use hub_store::{
    GovernanceStoreError, HubCardPutOutcome, HubCardStoreError, LocalRouteInstallOutcome,
};
use hub_viewbase::{ManifestCatalog, ManifestCatalogError, validate_complete_governance};

use crate::{HubApp, MailboxPollDestinations, MailboxPollRuntimeError, rebuild::load_governance};

#[derive(Clone, Debug)]
pub struct ImportedHubCard {
    verified: CryptographicallyVerifiedHubCard,
    put_outcome: HubCardPutOutcome,
}

impl ImportedHubCard {
    pub(crate) const fn new(
        verified: CryptographicallyVerifiedHubCard,
        put_outcome: HubCardPutOutcome,
    ) -> Self {
        Self {
            verified,
            put_outcome,
        }
    }

    #[must_use]
    pub fn card(&self) -> &HubCard {
        self.verified.card()
    }

    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
        self.verified.resolved_manifest()
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.card().unsigned.account_id
    }

    #[must_use]
    pub const fn put_outcome(&self) -> HubCardPutOutcome {
        self.put_outcome
    }
}

impl HubApp {
    pub fn import_hub_card(&self, card: &HubCard) -> Result<ImportedHubCard, ImportHubCardError> {
        let (validated, verified, governance) = validate_import(card)?;
        let local_frontier = self.store.governance().frontier(card.unsigned.account_id)?;
        if !local_frontier.is_empty() {
            return Err(ImportHubCardError::LocalRouteRequiresExplicitInstall);
        }
        let identity = self
            .store
            .local_identity()
            .map_err(HubCardStoreError::from)?;
        let before = identity.and_then(|identity| {
            self.store
                .peer_account_authority_stamp(identity.account_id(), card.unsigned.account_id)
                .ok()
        });
        let put_outcome = match identity {
            Some(identity) => self.store.hub_cards().put_bootstrap_contact(
                identity.account_id(),
                &validated,
                &verified,
                &governance,
            )?,
            None => self.store.hub_cards().put(&validated, &verified)?,
        };
        if let Some(identity) = identity {
            if put_outcome != HubCardPutOutcome::AlreadyPresent {
                self.notify_network_route_peer_changed(
                    identity.account_id(),
                    card.unsigned.account_id,
                );
            }
            self.notify_scoped_peer_authority_changed(
                identity.account_id(),
                card.unsigned.account_id,
                before,
            );
        }

        Ok(ImportedHubCard::new(verified, put_outcome))
    }

    pub(crate) fn import_inline_contact_hub_card(
        &self,
        local_account: AccountId,
        card: &HubCard,
    ) -> Result<ImportedHubCard, ImportHubCardError> {
        let (validated, verified, governance) = validate_import(card)?;
        let local_frontier = self.store.governance().frontier(card.unsigned.account_id)?;
        if !local_frontier.is_empty() {
            return Err(ImportHubCardError::LocalRouteRequiresExplicitInstall);
        }
        let before = self
            .store
            .peer_account_authority_stamp(local_account, card.unsigned.account_id)
            .ok();
        let put_outcome = self.store.hub_cards().put_bootstrap_contact(
            local_account,
            &validated,
            &verified,
            &governance,
        )?;
        self.notify_scoped_peer_authority_changed(local_account, card.unsigned.account_id, before);
        if put_outcome != HubCardPutOutcome::AlreadyPresent {
            self.notify_network_route_peer_changed(local_account, card.unsigned.account_id);
        }

        Ok(ImportedHubCard::new(verified, put_outcome))
    }

    /// Test round 1, T33: the peer HubCard a friend request goes to. A card
    /// with an inline proof imports as [`Self::import_inline_contact_hub_card`]
    /// does. A proofless one -- a friend invite that dropped its proof to fit
    /// in 2 KB, or a card past the inline limits -- carries no authority of
    /// its own: it must be one of the cards stored for its account, and it
    /// verifies against the manifest stored with them, which the import that
    /// fetched the account's governance first
    /// ([`Self::import_hub_card_via_bootstrap`]) verified. Without such a
    /// card it is refused [`ImportHubCardError::ManifestResolutionRequired`].
    pub(crate) fn import_contact_hub_card(
        &self,
        local_account: AccountId,
        card: &HubCard,
    ) -> Result<ImportedHubCard, ImportHubCardError> {
        if card.unsigned.inline_manifest_proof.is_some() {
            return self.import_inline_contact_hub_card(local_account, card);
        }
        let peer_account = card.unsigned.account_id;
        if !self.store.governance().frontier(peer_account)?.is_empty() {
            return Err(ImportHubCardError::LocalRouteRequiresExplicitInstall);
        }
        let stored = self
            .store
            .hub_cards()
            .current(peer_account)?
            .filter(|stored| stored.cards().contains(card))
            .ok_or(ImportHubCardError::ManifestResolutionRequired)?;
        let verified = verify_hub_card(card, stored.manifest())?;
        Ok(ImportedHubCard::new(
            verified,
            HubCardPutOutcome::AlreadyPresent,
        ))
    }

    pub(crate) fn prepare_inline_contact_hub_card(
        &self,
        local_account: AccountId,
        card: &HubCard,
    ) -> Result<
        (
            CryptographicallyVerifiedHubCard,
            hub_store::PreparedHubCardContact,
        ),
        ImportHubCardError,
    > {
        let (validated, verified, governance) = validate_import(card)?;
        let local_frontier = self.store.governance().frontier(card.unsigned.account_id)?;
        if !local_frontier.is_empty() {
            return Err(ImportHubCardError::LocalRouteRequiresExplicitInstall);
        }
        let prepared = self.store.hub_cards().prepare_bootstrap_contact_card(
            local_account,
            &validated,
            &verified,
            &governance,
        )?;
        Ok((verified, prepared))
    }

    pub fn install_local_hub_card(
        &self,
        card: &HubCard,
        now_ms: u64,
    ) -> Result<ImportedHubCard, ImportHubCardError> {
        let (validated, verified) = if card.unsigned.inline_manifest_proof.is_some() {
            let (validated, verified, _) = validate_import(card)?;
            (validated, verified)
        } else {
            validate_local_bootstrap_import(self, card)?
        };
        if self
            .store
            .governance()
            .frontier(card.unsigned.account_id)?
            .as_slice()
            != validated.manifest().id_body.governance_heads.as_slice()
        {
            return Err(ImportHubCardError::LocalAuthorityMismatch);
        }
        let report = self
            .store
            .hub_cards()
            .put_current_local_route_with_route(&validated, &verified, now_ms)?;
        let LocalRouteInstallOutcome::Installed(put_outcome) = report.route else {
            return Err(ImportHubCardError::LocalRouteConflict);
        };

        Ok(ImportedHubCard::new(verified, put_outcome))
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

pub(crate) fn validate_import(
    card: &HubCard,
) -> Result<
    (
        hub_viewbase::ValidatedManifest,
        CryptographicallyVerifiedHubCard,
        Vec<RootGovernanceEnvelope>,
    ),
    ImportHubCardError,
> {
    let proof_bytes = card
        .unsigned
        .inline_manifest_proof
        .as_ref()
        .ok_or(ImportHubCardError::ManifestResolutionRequired)?;
    let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())?;
    let verified = verify_hub_card(card, &proof.manifest)?;
    let governance = proof.governance_operations.into_inner();

    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&proof.manifest, &governance)?;
    let validated = catalog
        .validated_manifest(proof.manifest.manifest_id)
        .ok_or(ImportHubCardError::ManifestNotValidated)?;
    Ok((validated, verified, governance))
}

fn validate_local_bootstrap_import(
    app: &HubApp,
    card: &HubCard,
) -> Result<
    (
        hub_viewbase::ValidatedManifest,
        CryptographicallyVerifiedHubCard,
    ),
    ImportHubCardError,
> {
    let loaded = load_governance(app.store(), card.unsigned.account_id)
        .map_err(|_| ImportHubCardError::LocalAuthorityMismatch)?;
    let complete = validate_complete_governance(card.unsigned.account_id, &loaded.operations)
        .map_err(|_| ImportHubCardError::LocalAuthorityMismatch)?;
    if complete.reduction().governance_heads != loaded.frontier {
        return Err(ImportHubCardError::LocalAuthorityMismatch);
    }
    let manifest = complete
        .authority_snapshot()
        .map_err(|_| ImportHubCardError::LocalAuthorityMismatch)?
        .manifest()
        .clone();
    let verified = verify_hub_card(card, &manifest)?;
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &loaded.operations)?;
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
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
    #[error("local HubCard route conflicts with durable route state")]
    LocalRouteConflict,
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
