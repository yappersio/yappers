use super::*;
use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddresses, RelayUrls},
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, IrohEndpointSecret, OsEntropy, RootSigningKey, VaultPassword, VaultRecord,
};
const OWN: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";
struct Identity {
    app: Arc<HubApp>,
    root: RootSigningKey,
    device: Arc<DeviceKeyBundle>,
    endpoint: IrohEndpointId,
    _directory: tempfile::TempDir,
}
impl Identity {
    fn new(words: &str, marker: u8) -> Self {
        let mnemonic = AccountMnemonic::import(words).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let mut entropy = OsEntropy;
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut entropy).unwrap());
        let endpoint = IrohEndpointId::from_bytes(
            *iroh::SecretKey::from_bytes(&[marker; 32])
                .public()
                .as_bytes(),
        );
        let initial = root
            .authorize_device(
                &device,
                endpoint,
                MailboxInboxId::from_bytes([marker; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new("dm-audience-offline-crypto-fixture");
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            root.account_id(),
            &device,
            &IrohEndpointSecret::from_bytes([marker; 32]),
            &password,
            &mut entropy,
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &hub_store::InitialIdentity::new(root_vault, device_vault, initial).unwrap(),
            )
            .unwrap();
        app.rebuild_account_view(root.account_id()).unwrap();
        Self {
            app,
            root,
            device,
            endpoint,
            _directory: directory,
        }
    }
    fn card(&self) -> hub_core::hub_card::HubCard {
        let authority = self
            .app
            .current_manifest_authority(self.root.account_id())
            .unwrap();
        self.device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: self.endpoint,
                route: None,
                manifest_id: authority.manifest().manifest_id,
                manifest_generation: authority.manifest().id_body.generation,
                inline_manifest_proof: Some(
                    hub_core::manifest::ManifestProofBytes::new(
                        encode_canonical_body(&hub_core::manifest::ManifestGovernanceProof {
                            ext: Default::default(),
                            version: WireVersion::new(),
                            manifest: authority.manifest().clone(),
                            governance_operations:
                                hub_core::manifest::GovernanceProofOperations::new(
                                    authority.operations().to_vec(),
                                )
                                .unwrap(),
                            checkpoint: None,
                        })
                        .unwrap(),
                    )
                    .unwrap(),
                ),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([100; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: authority.manifest().id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([101; 16]),
            })
            .unwrap()
    }
}
fn finalize(
    carrier: &hub_core::sender_authority::ArtifactAuthorityCarrier,
    plan: &hub_core::sender_authority::ArtifactAuthorityPagePlan,
) -> hub_core::sender_authority::FinalizedArtifactAuthorityEvidence {
    let mut sequence =
        hub_core::sender_authority::ArtifactAuthorityPageSequence::new(carrier).unwrap();
    plan.for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}
fn accept_peer(local: &Identity, peer: &Identity) {
    let requested = peer
        .app
        .friend_authoring()
        .request(
            Arc::clone(&peer.device),
            peer.app
                .current_manifest_authority(peer.root.account_id())
                .unwrap(),
            &peer.card(),
            &local.card(),
            hub_core::friend::FriendDisplayName::new("Peer".to_owned()).unwrap(),
            None,
            system_now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let request_id = requested.request_id;
    let authority = finalize(&requested.request.authority, &requested.authority_plan);
    crate::FriendRequestIngress::new_with_authority(
        Arc::clone(&local.app),
        Arc::clone(&local.device),
        local
            .app
            .current_manifest_authority(local.root.account_id())
            .unwrap(),
    )
    .unwrap()
    .receive_with_finalized_authority(
        hub_net::AuthenticatedTransportPeer::from_endpoint_id(peer.endpoint),
        hub_net::FriendControlBody::Request(requested.request),
        &authority,
    )
    .unwrap();
    local
        .app
        .friend_authoring()
        .accept(
            Arc::clone(&local.device),
            local
                .app
                .current_manifest_authority(local.root.account_id())
                .unwrap(),
            &local.card(),
            peer.root.account_id(),
            request_id,
            system_now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
}

#[test]
fn fetch_revalidation_refuses_different_local_endpoint_and_known_local_device_loss() {
    let local = Identity::new(OWN, 11);
    let account = local.root.account_id();
    require_fetch_local_device(&local.app, &local.device, account, local.endpoint).unwrap();
    assert!(
        require_fetch_local_device(
            &local.app,
            &local.device,
            account,
            IrohEndpointId::from_bytes([12; 32])
        )
        .is_err()
    );
    let before = local.app.current_manifest_authority(account).unwrap();
    let loss = local
        .root
        .revoke_device(
            local.device.device_id(),
            local.device.generation(),
            0,
            None,
            GovernanceRefs::new(
                before
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            1,
        )
        .unwrap();
    local
        .app
        .store()
        .governance()
        .append(&loss, before.manifest().id_body.governance_heads.as_slice())
        .unwrap();
    assert!(
        require_fetch_local_device(&local.app, &local.device, account, local.endpoint).is_err()
    );
}
#[test]
fn fetch_provider_uses_complete_current_peer_authority_instead_of_stale_card_devices() {
    let local = Identity::new(OWN, 11);
    let peer = Identity::new(PEER, 21);
    accept_peer(&local, &peer);
    let content = ContentId::from_bytes([7; 32]);
    let attachment = DirectMessageAttachment {
        content_id: content,
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([8; 32]),
        ciphertext_bytes: hub_core::content::ContentContainerHeader::new(content, [0; 16], 1)
            .unwrap()
            .ciphertext_bytes()
            .unwrap(),
        plaintext_bytes: 1,
        content_key: DirectMessageContentKey::from_bytes([9; 32]),
        file_name: ContentFileName::new("one.bin".to_owned()).unwrap(),
        media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        provider_device_id: peer.device.device_id(),
        provider_device_generation: peer.device.generation(),
    };
    let address = peer_address(
        &local.app,
        local.root.account_id(),
        peer.root.account_id(),
        attachment.provider_device_id,
        attachment.provider_device_generation,
        system_now_ms(),
    )
    .unwrap();
    assert_eq!(address.id.as_bytes(), peer.endpoint.as_bytes());
    let before = peer
        .app
        .current_manifest_authority(peer.root.account_id())
        .unwrap();
    let replacement = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let add = peer
        .root
        .authorize_device(
            &replacement,
            IrohEndpointId::from_bytes([22; 32]),
            before.manifest().id_body.mailbox_inbox_id,
            GovernanceRefs::new(
                before
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            1,
        )
        .unwrap();
    let loss = peer
        .root
        .revoke_device(
            peer.device.device_id(),
            peer.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![add.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut operations = before.operations().to_vec();
    operations.extend([add, loss]);
    local
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(local.root.account_id(), peer.root.account_id(), &operations)
        .unwrap();
    assert!(
        peer_address(
            &local.app,
            local.root.account_id(),
            peer.root.account_id(),
            attachment.provider_device_id,
            attachment.provider_device_generation,
            system_now_ms()
        )
        .is_err()
    );
    // The revoked provider is not asked; the peer's current device is, in
    // case it holds the file, and the provider's loss is what a fetch that
    // finds no holder reports.
    let (sources, provider_error) = fetch_sources(
        &local.app,
        &local.device,
        local.root.account_id(),
        peer.root.account_id(),
        LocalMessageDirection::Incoming,
        &attachment,
    );
    assert_eq!(
        sources,
        [FetchSource::Peer {
            device_id: replacement.device_id(),
            device_generation: replacement.generation(),
        }]
    );
    assert!(matches!(
        provider_error,
        Some(DirectMessageAttachmentFetchError::ProviderDeviceGone)
    ));
}
