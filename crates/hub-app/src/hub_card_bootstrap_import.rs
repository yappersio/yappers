use hub_core::{
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapRequest, HubCardGovernanceBootstrapRequestUnsigned,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES,
        derive_hub_card_governance_bootstrap_request_id, derive_hub_card_hash,
    },
    ids::AccountId,
    manifest::DeviceManifest,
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
    ManifestCatalog, ValidatedManifest, validate_complete_governance,
    validate_hub_card_governance_bootstrap,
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
        let validated = validate_hub_card_governance_bootstrap(evidence)
            .map_err(HubCardBootstrapImportError::authority)?;
        persist_verified_bootstrap(
            self,
            local_identity.account_id(),
            card,
            validated.manifest(),
            validated.governance_envelopes(),
        )
    }

    /// Persist a proofless return HubCard using governance already verified by
    /// the enclosing friend-control carrier. This avoids a redundant public
    /// fetch while retaining the same root-of-trust and atomic store boundary.
    pub(crate) fn import_hub_card_with_governance(
        &self,
        local_account: AccountId,
        card: &HubCard,
        manifest: &DeviceManifest,
        governance: &[RootGovernanceEnvelope],
    ) -> Result<ImportedHubCard, HubCardBootstrapImportError> {
        if card.unsigned.inline_manifest_proof.is_some() {
            return Err(HubCardBootstrapImportError::InlineProofPresent);
        }
        let complete = validate_complete_governance(card.unsigned.account_id, governance)
            .map_err(HubCardBootstrapImportError::complete_governance)?;
        let authority = complete
            .authority_snapshot()
            .map_err(HubCardBootstrapImportError::manifest)?;
        let current = authority.manifest();
        if current != manifest {
            return Err(HubCardBootstrapImportError::AuthorityMismatch);
        }
        persist_verified_bootstrap(self, local_account, card, manifest, governance)
    }

    pub(crate) fn prepare_hub_card_with_governance(
        &self,
        local_account: AccountId,
        card: &HubCard,
        manifest: &DeviceManifest,
        governance: &[RootGovernanceEnvelope],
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
        let complete = validate_complete_governance(card.unsigned.account_id, governance)
            .map_err(HubCardBootstrapImportError::complete_governance)?;
        let authority = complete
            .authority_snapshot()
            .map_err(HubCardBootstrapImportError::manifest)?;
        if authority.manifest() != manifest {
            return Err(HubCardBootstrapImportError::AuthorityMismatch);
        }
        let (verified, validated) = validate_verified_bootstrap(card, manifest, governance)?;
        let prepared = self
            .store()
            .hub_cards()
            .prepare_bootstrap_contact_card(local_account, &validated, &verified, governance)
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
    #[error("governance closure validation failed: {0}")]
    CompleteGovernance(Box<hub_viewbase::CompleteGovernanceError>),
    #[error("governance manifest derivation failed: {0}")]
    Manifest(Box<hub_viewbase::ManifestError>),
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

    fn complete_governance(error: hub_viewbase::CompleteGovernanceError) -> Self {
        Self::CompleteGovernance(Box::new(error))
    }

    fn manifest(error: hub_viewbase::ManifestError) -> Self {
        Self::Manifest(Box::new(error))
    }

    fn catalog(error: hub_viewbase::ManifestCatalogError) -> Self {
        Self::Catalog(Box::new(error))
    }

    fn hub_card_store(error: hub_store::HubCardStoreError) -> Self {
        Self::HubCardStore(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::{GovernanceRefs, RootGovernanceEnvelope},
        hub_card::{HubCard, HubCardUnsigned},
        ids::{AccountId, IrohEndpointId, MailboxInboxId},
        manifest::{DeviceManifest, DirectAddresses, RelayUrls},
        wire::{FriendSubmissionSecret, WireVersion},
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    };
    use hub_store::HubCardPutOutcome;
    use hub_viewbase::{reduce_governance, validate_complete_governance};

    use super::HubCardBootstrapImportError;
    use crate::HubApp;

    const PEER_MNEMONIC: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            destination.fill(self.0);
            Ok(())
        }
    }

    struct Peer {
        governance: Vec<RootGovernanceEnvelope>,
        manifest: DeviceManifest,
        device: DeviceKeyBundle,
        root: RootSigningKey,
    }

    impl Peer {
        fn new() -> Self {
            let root = AccountMnemonic::import(PEER_MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
            let authorize = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([41; 32]),
                    MailboxInboxId::from_bytes([30; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let governance = vec![authorize];
            let manifest = reduce_governance(root.account_id(), &governance)
                .unwrap()
                .manifest
                .unwrap();
            Self {
                governance,
                manifest,
                device,
                root,
            }
        }

        fn account(&self) -> AccountId {
            self.root.account_id()
        }

        fn card(&self, inline: bool) -> HubCard {
            let entry = self.manifest.id_body.active_devices.as_slice()[0].clone();
            let inline_manifest_proof = inline.then(|| {
                use hub_core::manifest::{GovernanceProofOperations, ManifestGovernanceProof};
                let proof = ManifestGovernanceProof {
                    version: WireVersion::new(),
                    manifest: self.manifest.clone(),
                    governance_operations: GovernanceProofOperations::new(self.governance.clone())
                        .unwrap(),
                    checkpoint: None,
                };
                hub_core::manifest::ManifestProofBytes::new(
                    hub_core::codec::encode_canonical_body(&proof).unwrap(),
                )
                .unwrap()
            });
            self.device
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: self.account(),
                    rotation_epoch: 0,
                    signer_device_id: self.device.device_id(),
                    signer_device_generation: self.device.generation(),
                    signer_public_key: self.device.signing_key().public_key(),
                    iroh_endpoint_id: entry.iroh_endpoint_id,
                    route: None,
                    manifest_id: self.manifest.manifest_id,
                    manifest_generation: self.manifest.id_body.generation,
                    inline_manifest_proof,
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([50; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    mailbox_inbox_id: self.manifest.id_body.mailbox_inbox_id,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([60; 16]),
                })
                .unwrap()
        }
    }

    #[test]
    fn import_with_governance_persists_only_verified_proofless_card() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let peer = Peer::new();
        let local_account = AccountId::from_bytes([9; 32]);
        let card = peer.card(false);

        let imported = app
            .import_hub_card_with_governance(local_account, &card, &peer.manifest, &peer.governance)
            .unwrap();
        assert_eq!(imported.put_outcome(), HubCardPutOutcome::Inserted);

        let snapshot = app
            .store()
            .hub_cards()
            .current(peer.account())
            .unwrap()
            .expect("verified proofless peer card is stored");
        let stored = snapshot.cards().first().unwrap();
        assert_eq!(stored.unsigned.account_id, peer.account());
        assert!(stored.unsigned.inline_manifest_proof.is_none());
    }

    #[test]
    fn import_with_governance_rejects_inline_card_and_wrong_manifest() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let peer = Peer::new();
        let local_account = AccountId::from_bytes([9; 32]);

        let inline = peer.card(true);
        assert!(matches!(
            app.import_hub_card_with_governance(
                local_account,
                &inline,
                &peer.manifest,
                &peer.governance,
            ),
            Err(HubCardBootstrapImportError::InlineProofPresent)
        ));

        let card = peer.card(false);
        let other = Peer::new_other();
        // A closure for a different account must never authorize this card.
        assert!(
            app.import_hub_card_with_governance(
                local_account,
                &card,
                &other.manifest,
                &other.governance,
            )
            .is_err()
        );
    }

    impl Peer {
        fn new_other() -> Self {
            let root = AccountMnemonic::import(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            )
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
            let authorize = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([81; 32]),
                    MailboxInboxId::from_bytes([31; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let governance = vec![authorize];
            let manifest = validate_complete_governance(root.account_id(), &governance)
                .unwrap()
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone();
            Self {
                governance,
                manifest,
                device,
                root,
            }
        }
    }
}
