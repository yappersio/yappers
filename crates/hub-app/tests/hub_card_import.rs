use hub_app::{HubApp, ImportHubCardError};
use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes,
        RelayUrls, derive_manifest_id,
    },
    wire::{Ed25519Signature, FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_store::{HubCardPutOutcome, HubCardStoreError};
use hub_viewbase::{ManifestCatalog, ManifestCatalogError, validate_complete_governance};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
    authorize: hub_core::governance::GovernanceEnvelope,
    mailbox: MailboxInboxId,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(70)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([7; 32]);
        let mailbox = MailboxInboxId::from_bytes([8; 32]);
        let authorize = root
            .authorize_device(
                &device,
                endpoint_id,
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        Self {
            root,
            device,
            endpoint_id,
            authorize,
            mailbox,
        }
    }

    fn proof(&self, mailbox: MailboxInboxId) -> ManifestGovernanceProof {
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id: self.root.account_id(),
            generation: 1,
            governance_heads: GovernanceRefs::new(vec![self.authorize.unsigned.governance_op_id])
                .unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: self.device.device_id(),
                device_generation: self.device.generation(),
                signing_public_key: self.device.signing_key().public_key(),
                encryption_public_key: self.device.encryption_key().public_key(),
                iroh_endpoint_id: self.endpoint_id,
            }])
            .unwrap(),
            mailbox_inbox_id: mailbox,
        };
        ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: DeviceManifest {
                version: WireVersion::new(),
                manifest_id: derive_manifest_id(&id_body).unwrap(),
                id_body,
            },
            governance_operations: GovernanceProofOperations::new(vec![self.authorize.clone()])
                .unwrap(),
            checkpoint: None,
        }
    }

    /// A local route install requires the current manifest to be trusted, not only derivable
    /// from governance, so the authorization lands together with its manifest.
    fn install_governance(&self, app: &HubApp) {
        let operations = [self.authorize.clone()];
        let manifest = validate_complete_governance(self.root.account_id(), &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        app.store()
            .append_governance_with_manifest(
                &self.authorize,
                &[],
                &catalog.validated_manifest(manifest.manifest_id).unwrap(),
            )
            .unwrap();
    }

    fn card(
        &self,
        proof: &ManifestGovernanceProof,
        inline: bool,
        rotation_epoch: u32,
        secret_marker: u8,
    ) -> HubCard {
        self.card_at_endpoint(proof, inline, rotation_epoch, secret_marker, 9)
    }

    fn card_at_endpoint(
        &self,
        proof: &ManifestGovernanceProof,
        inline: bool,
        rotation_epoch: u32,
        secret_marker: u8,
        endpoint_marker: u8,
    ) -> HubCard {
        self.device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: self.endpoint_id,
                route: None,
                manifest_id: proof.manifest.manifest_id,
                manifest_generation: proof.manifest.id_body.generation,
                inline_manifest_proof: inline.then(|| {
                    ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap()
                }),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: proof.manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([secret_marker; 16]),
            })
            .unwrap()
    }
}

#[test]
fn local_route_install_resolves_current_and_grace_across_restart_and_expiry() {
    const NOW_MS: u64 = 20_000;

    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(fixture.mailbox);
    let first = fixture.card_at_endpoint(&proof, true, 1, 10, 9);
    let second = fixture.card_at_endpoint(&proof, true, 2, 10, 11);
    {
        let app = HubApp::open(Some(temp.path())).unwrap();
        assert!(matches!(
            app.install_local_hub_card(&first, NOW_MS),
            Err(ImportHubCardError::LocalAuthorityMismatch)
        ));
        fixture.install_governance(&app);
        app.install_local_hub_card(&first, NOW_MS).unwrap();
        assert!(matches!(
            app.import_hub_card(&second),
            Err(ImportHubCardError::LocalRouteRequiresExplicitInstall)
        ));
        app.install_local_hub_card(&second, NOW_MS + 1).unwrap();
        let destinations = app
            .mailbox_poll_destinations(fixture.root.account_id(), NOW_MS + 2)
            .unwrap();
        assert_eq!(destinations.as_slice().len(), 2);
        assert_eq!(
            destinations.as_slice()[0].id.as_bytes(),
            second.unsigned.mailbox_service_endpoint_id.as_bytes()
        );
        assert_eq!(
            destinations.as_slice()[1].id.as_bytes(),
            first.unsigned.mailbox_service_endpoint_id.as_bytes()
        );
    }

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    let destinations = reopened
        .mailbox_poll_destinations(fixture.root.account_id(), NOW_MS + 2)
        .unwrap();
    assert_eq!(destinations.as_slice().len(), 2);
    assert_eq!(
        destinations.as_slice()[0].id.as_bytes(),
        second.unsigned.mailbox_service_endpoint_id.as_bytes()
    );
    assert_eq!(
        destinations.as_slice()[1].id.as_bytes(),
        first.unsigned.mailbox_service_endpoint_id.as_bytes()
    );
    let expired = reopened
        .mailbox_poll_destinations(
            fixture.root.account_id(),
            NOW_MS + 1 + hub_store::MAILBOX_ROUTE_GRACE_MS,
        )
        .unwrap();
    assert_eq!(expired.as_slice().len(), 1);
    assert_eq!(
        expired.as_slice()[0].id.as_bytes(),
        second.unsigned.mailbox_service_endpoint_id.as_bytes()
    );
}

#[test]
fn proofless_local_route_uses_trusted_governance_and_survives_restart() {
    const NOW_MS: u64 = 25_000;

    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(fixture.mailbox);
    let proofless = fixture.card(&proof, false, 1, 10);
    {
        let app = HubApp::open(Some(temp.path())).unwrap();
        assert!(app.install_local_hub_card(&proofless, NOW_MS).is_err());
        fixture.install_governance(&app);
        let installed = app.install_local_hub_card(&proofless, NOW_MS).unwrap();
        assert_eq!(installed.put_outcome(), HubCardPutOutcome::Inserted);
        let routes = app
            .store()
            .hub_cards()
            .mailbox_poll_routes(fixture.root.account_id(), NOW_MS)
            .unwrap()
            .unwrap();
        assert_eq!(routes.current(), &proofless);
        assert!(routes.current().unsigned.inline_manifest_proof.is_none());
    }

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    let routes = reopened
        .store()
        .hub_cards()
        .mailbox_poll_routes(fixture.root.account_id(), NOW_MS + 1)
        .unwrap()
        .unwrap();
    assert_eq!(routes.current(), &proofless);
    assert!(routes.current().unsigned.inline_manifest_proof.is_none());
}

#[test]
fn stale_own_account_card_cannot_fall_through_peer_import_path() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(fixture.mailbox);
    let stale = fixture.card(&proof, true, 1, 10);
    app.store()
        .governance()
        .append(&fixture.authorize, &[])
        .unwrap();
    let revoke = fixture
        .root
        .revoke_device(
            fixture.device.device_id(),
            fixture.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![fixture.authorize.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    app.store()
        .governance()
        .append(&revoke, &[fixture.authorize.unsigned.governance_op_id])
        .unwrap();
    assert!(matches!(
        app.import_hub_card(&stale),
        Err(ImportHubCardError::LocalRouteRequiresExplicitInstall)
    ));
}

#[test]
fn imports_semantic_card_into_durable_route_cache() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(fixture.mailbox);
    let card = fixture.card(&proof, true, 1, 10);
    {
        let app = HubApp::open(Some(temp.path())).unwrap();
        let imported = app.import_hub_card(&card).unwrap();
        assert_eq!(imported.card(), &card);
        assert_eq!(imported.manifest(), &proof.manifest);
        assert_eq!(imported.put_outcome(), HubCardPutOutcome::Inserted);
    }

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    let current = reopened
        .store()
        .hub_cards()
        .current(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(current.cards(), std::slice::from_ref(&card));
}

#[test]
fn rejects_crypto_valid_semantic_forgery_before_persistence() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(MailboxInboxId::from_bytes([99; 32]));
    let card = fixture.card(&proof, true, 1, 10);

    assert!(matches!(
        app.import_hub_card(&card),
        Err(ImportHubCardError::Manifest(
            ManifestCatalogError::ManifestMismatch
        ))
    ));
    assert!(
        app.store()
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn initialized_account_imports_new_card_and_peer_governance_together() {
    check_initialized_card_import(false);
}

#[test]
fn initialized_card_import_finishes_interrupted_peer_refresh() {
    check_initialized_card_import(true);
}

fn check_initialized_card_import(interrupted_refresh: bool) {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let password = hub_crypto::VaultPassword::new("card-authority-import");
    app.create_account(hub_app::InitialVaultProtector::Password(&password))
        .unwrap();
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    let fixture = Fixture::new();
    let initial = fixture.card(&fixture.proof(fixture.mailbox), true, 1, 10);
    app.import_hub_card(&initial).unwrap();

    let paired = DeviceKeyBundle::generate(1, &mut PatternEntropy(100)).unwrap();
    let authorization = fixture
        .root
        .authorize_device(
            &paired,
            IrohEndpointId::from_bytes([101; 32]),
            fixture.mailbox,
            GovernanceRefs::new(vec![fixture.authorize.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let governance = vec![fixture.authorize.clone(), authorization];
    let manifest = validate_complete_governance(fixture.root.account_id(), &governance)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: manifest.clone(),
        governance_operations: GovernanceProofOperations::new(governance.clone()).unwrap(),
        checkpoint: None,
    };
    let newer = fixture.card(&proof, true, 2, 10);
    if interrupted_refresh {
        let unlocked = app.unlock_local_device_password(&password, 100).unwrap();
        let local_manifest = app.current_manifest_authority(local).unwrap();
        let request = unlocked
            .signing_device()
            .sign_peer_governance_request(
                hub_core::peer_governance_exchange::PeerGovernanceRequestUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    local_account: local,
                    peer_account: fixture.root.account_id(),
                    target_manifest_id: manifest.manifest_id,
                    target_governance_op_ids: hub_core::bounded::BoundedVec::new(
                        manifest.id_body.governance_heads.as_slice().to_vec(),
                    )
                    .unwrap(),
                    requester_device_id: unlocked.identity().device_id(),
                    requester_device_generation: unlocked.identity().device_generation(),
                    requester_manifest_id: local_manifest.manifest().manifest_id,
                    initiator_endpoint_id: unlocked.identity().iroh_endpoint_id(),
                    responder_endpoint_id: IrohEndpointId::from_bytes([102; 32]),
                    request_nonce: hub_core::wire::PeerGovernanceRequestNonce::from_bytes(
                        [103; 32],
                    ),
                    limit: 512,
                },
            )
            .unwrap();
        app.store()
            .peer_governance_refresh()
            .begin(request)
            .unwrap();
        assert!(
            app.store()
                .peer_governance()
                .snapshot(local, fixture.root.account_id())
                .unwrap()
                .unwrap()
                .frontier
                .refresh_required
        );
        unlocked.lock();
    }
    app.import_hub_card(&newer).unwrap();

    let snapshot = app
        .store()
        .peer_governance()
        .snapshot(local, fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.operations.len(), governance.len());
    assert!(!snapshot.frontier.refresh_required);
    assert!(
        app.store()
            .peer_governance_refresh()
            .marker(local, fixture.root.account_id())
            .unwrap()
            .is_none()
    );
    let destination = app
        .store()
        .peer_destinations()
        .prepare_current(local, fixture.root.account_id(), Some(&newer))
        .unwrap();
    assert_eq!(destination.manifest(), &manifest);
    drop(app);
    let reopened = HubApp::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .peer_destinations()
            .prepare_current(local, fixture.root.account_id(), Some(&newer))
            .unwrap()
            .manifest(),
        &manifest
    );
}

#[test]
fn import_exposes_durable_rotation_conflict_instead_of_last_writer() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(fixture.mailbox);
    let first = fixture.card(&proof, true, 1, 10);
    let conflict = fixture.card(&proof, true, 1, 11);
    app.import_hub_card(&first).unwrap();

    assert!(matches!(
        app.import_hub_card(&conflict),
        Err(ImportHubCardError::Store(
            HubCardStoreError::RotationEpochConflicted { epoch: 1 }
        ))
    ));
    assert!(matches!(
        app.store().hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::RotationEpochConflicted { epoch: 1 })
    ));
}

#[test]
fn signature_tamper_and_unresolved_card_never_enter_cache() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(fixture.mailbox);
    let mut tampered = fixture.card(&proof, true, 1, 10);
    tampered.device_signature = flip(tampered.device_signature);
    assert!(matches!(
        app.import_hub_card(&tampered),
        Err(ImportHubCardError::Crypto(
            hub_crypto::CryptoError::InvalidSignature
        ))
    ));

    let unresolved = fixture.card(&proof, false, 1, 10);
    assert!(matches!(
        app.import_hub_card(&unresolved),
        Err(ImportHubCardError::ManifestResolutionRequired)
    ));
    assert!(
        app.store()
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .is_none()
    );
}

fn flip(signature: Ed25519Signature) -> Ed25519Signature {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519Signature::from_bytes(bytes)
}
