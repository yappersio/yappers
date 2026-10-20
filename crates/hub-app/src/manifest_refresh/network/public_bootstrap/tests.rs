use super::*;
use hub_core::{
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapRequestUnsigned, derive_hub_card_governance_bootstrap_request_id,
        derive_hub_card_hash,
    },
    ids::{IrohEndpointId, MailboxInboxId},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, DirectAddresses,
        RelayUrls,
    },
    wire::{
        FriendSubmissionSecret, HubCardGovernanceBootstrapPurpose,
        HubCardGovernanceBootstrapRequestNonce,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey, VaultPassword, VaultRecord,
};
use hub_store::InitialIdentity;
use std::sync::Arc;

struct CounterEntropy(u64);
impl EntropySource for CounterEntropy {
    fn fill(&mut self, target: &mut [u8]) -> Result<(), EntropyError> {
        for chunk in target.chunks_mut(8) {
            let bytes = self.0.to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
            self.0 += 1;
        }
        Ok(())
    }
}
struct Fixture {
    _directory: tempfile::TempDir,
    app: Arc<crate::HubApp>,
    root: RootSigningKey,
    device: Arc<DeviceKeyBundle>,
    manifest: hub_core::manifest::DeviceManifest,
    published: hub_core::hub_card::HubCard,
}
impl Fixture {
    fn new() -> Self {
        let mnemonic = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let mut entropy = CounterEntropy(500);
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut entropy).unwrap());
        let endpoint_secret = iroh::SecretKey::from_bytes(&[19; 32]);
        let endpoint = IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes());
        let mailbox = MailboxInboxId::from_bytes([20; 32]);
        let initial = root
            .authorize_device(
                &device,
                endpoint,
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new("public-card-offline-fixture");
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            root.account_id(),
            &device,
            &IrohEndpointSecret::from_bytes([19; 32]),
            &password,
            &mut entropy,
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &InitialIdentity::new(root_vault, device_vault, initial.clone()).unwrap(),
            )
            .unwrap();
        let mut operations = vec![initial];
        let mut frontier = vec![operations[0].unsigned.governance_op_id];
        let mut height = 1;
        while operations.len() < 513 {
            let temporary = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
            let authorized = root
                .authorize_device(
                    &temporary,
                    IrohEndpointId::from_bytes([23; 32]),
                    mailbox,
                    GovernanceRefs::new(frontier.clone()).unwrap(),
                    height,
                )
                .unwrap();
            height += 1;
            frontier = vec![authorized.unsigned.governance_op_id];
            operations.push(authorized);
            let revoked = root
                .revoke_device(
                    temporary.device_id(),
                    temporary.generation(),
                    0,
                    None,
                    GovernanceRefs::new(frontier.clone()).unwrap(),
                    height,
                )
                .unwrap();
            height += 1;
            frontier = vec![revoked.unsigned.governance_op_id];
            operations.push(revoked);
        }
        app.store()
            .governance()
            .merge_closure(&operations, &frontier)
            .unwrap();
        app.rebuild_current_account_authority(root.account_id())
            .unwrap();
        let authority = app.current_manifest_authority(root.account_id()).unwrap();
        let manifest = authority.manifest().clone();
        let validated = authority
            .catalog()
            .validated_manifest(manifest.manifest_id)
            .unwrap();
        app.store().manifests().put_trusted(&validated).unwrap();
        app.rebuild_account_view(root.account_id()).unwrap();
        assert_eq!(authority.operations().len(), 513);
        let now = super::super::system_now_ms().unwrap();
        let route = device
            .sign_device_route(DeviceRouteUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                route_generation: 1,
                issued_at_ms: now,
                expires_at_ms: now + 300_000,
                hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let published = device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: root.account_id(),
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: endpoint,
                route: Some(route),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([24; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: mailbox,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([25; 16]),
            })
            .unwrap();
        let verified = hub_crypto::verify_hub_card(&published, &manifest).unwrap();
        app.store()
            .hub_cards()
            .put_current_local_route_with_route(&validated, &verified, now)
            .unwrap();
        Self {
            _directory: directory,
            app,
            root,
            device,
            manifest,
            published,
        }
    }
    fn request_for(&self, card: &hub_core::hub_card::HubCard) -> HubCardGovernanceBootstrapRequest {
        let unsigned = HubCardGovernanceBootstrapRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            candidate_card_hash: derive_hub_card_hash(card).unwrap(),
            account_id: card.unsigned.account_id,
            card_rotation_epoch: card.unsigned.rotation_epoch,
            target_manifest_id: card.unsigned.manifest_id,
            target_manifest_generation: card.unsigned.manifest_generation,
            responder_device_id: card.unsigned.signer_device_id,
            responder_device_generation: card.unsigned.signer_device_generation,
            initiator_endpoint_id: IrohEndpointId::from_bytes([26; 32]),
            responder_endpoint_id: card.unsigned.iroh_endpoint_id,
            purpose: HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT,
            request_nonce: HubCardGovernanceBootstrapRequestNonce::from_bytes([27; 32]),
            limit: 64,
        };
        HubCardGovernanceBootstrapRequest {
            version: WireVersion::new(),
            request_id: derive_hub_card_governance_bootstrap_request_id(&unsigned).unwrap(),
            unsigned,
        }
    }
    fn ingress(&self) -> ManifestRefreshIngress {
        let card = &self.published.unsigned;
        ManifestRefreshIngress::new(
            Arc::clone(&self.app),
            Arc::clone(&self.device),
            super::super::ManifestRefreshRoute::new(
                card.rotation_epoch,
                card.mailbox_service_endpoint_id,
                card.mailbox_service_direct_addresses.clone(),
                card.mailbox_service_relay_urls.clone(),
                card.friend_submission_secret.clone(),
            ),
        )
    }
}
#[test]
fn public_bootstrap_accepts_exact_published_route_bearing_proofless_card_past_512_operations() {
    let fixture = Fixture::new();
    let request = fixture.request_for(&fixture.published);
    let selected = select_current_public_card(
        &request,
        &fixture.published,
        &fixture.manifest,
        &fixture.device,
    )
    .unwrap();
    assert_eq!(selected, fixture.published);
    assert!(selected.unsigned.route.is_some());
    fixture
        .ingress()
        .prepare_public(
            AuthenticatedTransportPeer::from_endpoint_id(request.unsigned.initiator_endpoint_id),
            &request,
        )
        .unwrap();
}
#[test]
fn bootstrap_wrong_route_hash_unknown_account_manifest_device_and_signature_fail_closed() {
    let fixture = Fixture::new();
    let request = fixture.request_for(&fixture.published);
    let mut route_changed = fixture.published.unsigned.clone();
    let original_route = route_changed.route.take().unwrap();
    route_changed.route = Some(
        fixture
            .device
            .sign_device_route(DeviceRouteUnsigned {
                route_generation: original_route.unsigned.route_generation + 1,
                ..original_route.unsigned
            })
            .unwrap(),
    );
    let wrong_route = fixture.device.sign_hub_card(route_changed).unwrap();
    assert!(
        select_current_public_card(&request, &wrong_route, &fixture.manifest, &fixture.device)
            .is_err()
    );
    let mut account_changed = fixture.published.clone();
    account_changed.unsigned.account_id = hub_core::ids::AccountId::from_bytes([28; 32]);
    assert!(matches!(
        select_current_public_card(
            &request,
            &account_changed,
            &fixture.manifest,
            &fixture.device
        ),
        Err(ManifestRefreshNetworkError::Unauthorized)
    ));
    let mut manifest_changed = fixture.published.clone();
    manifest_changed.unsigned.manifest_id = hub_core::ids::ManifestId::from_bytes([28; 32]);
    assert!(matches!(
        select_current_public_card(
            &request,
            &manifest_changed,
            &fixture.manifest,
            &fixture.device
        ),
        Err(ManifestRefreshNetworkError::Unauthorized)
    ));
    let mut device_changed = fixture.published.clone();
    device_changed.unsigned.signer_device_id = hub_core::ids::DeviceId::from_bytes([28; 32]);
    assert!(matches!(
        select_current_public_card(
            &request,
            &device_changed,
            &fixture.manifest,
            &fixture.device
        ),
        Err(ManifestRefreshNetworkError::Unauthorized)
    ));
    let mut signature_changed = fixture.published.clone();
    signature_changed.device_signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert!(matches!(
        select_current_public_card(
            &request,
            &signature_changed,
            &fixture.manifest,
            &fixture.device
        ),
        Err(ManifestRefreshNetworkError::Unauthorized)
    ));
}
#[test]
fn proofless_current_invite_variant_preserves_hash_and_publication_replacement_is_detected() {
    let fixture = Fixture::new();
    let endpoint_only = fixture
        .device
        .sign_hub_card(HubCardUnsigned {
            route: None,
            inline_manifest_proof: None,
            ..fixture.published.unsigned.clone()
        })
        .unwrap();
    let request = fixture.request_for(&endpoint_only);
    assert_eq!(
        select_current_public_card(
            &request,
            &fixture.published,
            &fixture.manifest,
            &fixture.device
        )
        .unwrap(),
        endpoint_only
    );
    assert!(require_current_publication(&fixture.published, &fixture.published).is_ok());
    let updated = fixture
        .device
        .sign_hub_card(HubCardUnsigned {
            rotation_epoch: 2,
            ..fixture.published.unsigned.clone()
        })
        .unwrap();
    assert!(matches!(
        require_current_publication(&fixture.published, &updated),
        Err(ManifestRefreshNetworkError::ConcurrentMutation)
    ));
    assert_eq!(
        fixture
            .app
            .store()
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        fixture.manifest.id_body.governance_heads.as_slice()
    );
}

mod client_boundary_tests;
