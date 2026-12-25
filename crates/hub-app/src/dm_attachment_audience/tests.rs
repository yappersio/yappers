use super::*;
use hub_core::{
    codec::encode_canonical_body,
    content::ContentFileName,
    direct_message::{DirectMessageAttachment, DirectMessageContentKey},
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    wire::{ContentType, WireVersion},
};
use hub_crypto::LocalMessageDirection;
use hub_crypto::{
    AccountMnemonic, IrohEndpointSecret, OsEntropy, RootSigningKey, VaultPassword, VaultRecord,
};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|value| u64::try_from(value.as_millis()).ok())
}

const OWN: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";
const OTHER: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";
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
        let authority = app.current_manifest_authority(root.account_id()).unwrap();
        crate::friend_test_support::install_local(&app, &mnemonic, &device, authority.operations());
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
                            manifest: hub_core::codec::CanonicalBytes::from_value(
                                &(authority.manifest().clone()),
                            )
                            .expect("canonical manifest fixture"),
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
            })
            .unwrap()
    }
}
fn accept_peer(local: &Identity, peer: &Identity) {
    crate::friend_test_support::know_peer(&peer.app, &local.app);
    crate::friend_test_support::know_peer(&local.app, &peer.app);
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
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    let request_id = requested.request_id;
    crate::friend_test_support::admit_request(
        &local.app,
        &local.device,
        &requested.request,
        peer.app
            .current_manifest_authority(requested.request.request.decode().unwrap().sender)
            .unwrap()
            .operations(),
        requested
            .request
            .request
            .decode()
            .unwrap()
            .created_at
            .saturating_add(1),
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
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
}
struct Fixture {
    context: Arc<DmServeContext>,
    local: Identity,
    peer: Identity,
    other: Identity,
    record: ContentPinRecord,
    delivery: OutboxDelivery,
}
impl Fixture {
    fn new() -> Self {
        let local = Identity::new(OWN, 11);
        let peer = Identity::new(PEER, 12);
        let other = Identity::new(OTHER, 13);
        accept_peer(&local, &peer);
        accept_peer(&local, &other);
        let context = DmServeContext::install(
            Arc::clone(&local.app),
            local.root.account_id(),
            Arc::clone(&local.device),
            local.endpoint,
        );
        let content = ContentId::from_bytes([31; 32]);
        let hash = CiphertextBlobHash::from_bytes([32; 32]);
        let bytes = hub_core::content::ContentContainerHeader::new(content, [0; 16], 32)
            .unwrap()
            .ciphertext_bytes()
            .unwrap();
        let descriptor = DirectMessageAttachment {
            content_id: content,
            ciphertext_blob_hash: hash,
            ciphertext_bytes: bytes,
            plaintext_bytes: 32,
            content_key: DirectMessageContentKey::from_bytes([33; 32]),
            file_name: ContentFileName::new("file.bin".to_owned()).unwrap(),
            media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            provider_device_id: local.device.device_id(),
            provider_device_generation: local.device.generation(),
            ext: Default::default(),
        };
        let draft = local
            .app
            .message_history()
            .direct_message_with_attachments(
                local.root.account_id(),
                peer.root.account_id(),
                "caption",
                None,
                vec![descriptor],
            )
            .unwrap();
        let delivery = local
            .app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&local.device),
                local
                    .app
                    .current_manifest_authority(local.root.account_id())
                    .unwrap(),
                peer.root.account_id(),
                draft.content_type,
                &draft.payload,
                now_ms().unwrap(),
                &mut OsEntropy,
            )
            .unwrap();
        let now = now_ms().unwrap();
        local
            .app
            .store()
            .content_pins()
            .add_reference(
                content,
                hash,
                bytes,
                hub_store::ContentPinReference {
                    owner_id: crate::dm_attachments::pin_owner(
                        LocalMessageDirection::Outgoing,
                        content,
                    ),
                    reason: hub_store::ContentPinReason::OutgoingTransfer,
                    created_at_ms: now,
                    expires_at_ms: None,
                    retain_until_ms: now,
                },
                now,
            )
            .unwrap();
        let record = local
            .app
            .store()
            .content_pins()
            .get(content)
            .unwrap()
            .unwrap();
        // These authorization fixtures supply already checked storage metadata; the hash
        // intentionally has no bytes and no test serves it as real ciphertext.
        assert!(
            local
                .app
                .store()
                .content_pins()
                .confirm_content_pin(
                    record.content_id,
                    record.revision,
                    record.hash,
                    record.ciphertext_bytes,
                    now
                )
                .unwrap()
        );
        context.hydrate();
        Self {
            context,
            local,
            peer,
            other,
            record,
            delivery,
        }
    }
}
#[test]
fn dm_provider_rejects_unrelated_accepted_account_knowing_the_hash_but_keeps_named_recipient() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture
            .context
            .authorize(fixture.peer.endpoint, &fixture.record)
            .unwrap()
            .requester(),
        fixture.peer.root.account_id()
    );
    // The log says why, and nothing about who asked.
    for endpoint in [fixture.other.endpoint, IrohEndpointId::from_bytes([99; 32])] {
        let refusal = fixture
            .context
            .authorize(endpoint, &fixture.record)
            .err()
            .unwrap();
        assert_eq!(refusal, ServeRefusal::PeerDevice);
        assert!(!refusal.is_momentary());
    }
    assert_eq!(
        fixture
            .context
            .authorize(fixture.local.endpoint, &fixture.record)
            .unwrap()
            .requester(),
        fixture.local.root.account_id()
    );
    let old = fixture
        .local
        .app
        .current_manifest_authority(fixture.local.root.account_id())
        .unwrap();
    let sibling = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let endpoint = IrohEndpointId::from_bytes([80; 32]);
    let authorization = fixture
        .local
        .root
        .authorize_device(
            &sibling,
            endpoint,
            GovernanceRefs::new(old.manifest().id_body.governance_heads.as_slice().to_vec())
                .unwrap(),
            1,
        )
        .unwrap();
    fixture
        .local
        .app
        .store()
        .governance()
        .append(
            &authorization,
            old.manifest().id_body.governance_heads.as_slice(),
        )
        .unwrap();
    fixture
        .local
        .app
        .rebuild_current_account_authority(fixture.local.root.account_id())
        .unwrap();
    let current = fixture
        .local
        .app
        .current_manifest_authority(fixture.local.root.account_id())
        .unwrap();
    fixture
        .local
        .app
        .store()
        .manifests()
        .put_trusted(
            &current
                .catalog()
                .validated_manifest(current.manifest().manifest_id)
                .unwrap(),
        )
        .unwrap();
    fixture
        .local
        .app
        .rebuild_account_view(fixture.local.root.account_id())
        .unwrap();
    assert_eq!(
        fixture
            .context
            .authorize(endpoint, &fixture.record)
            .unwrap()
            .requester(),
        fixture.local.root.account_id()
    );
}
#[test]
fn block_unfriend_and_known_requester_device_revoke_stop_existing_dm_serve_authority() {
    let fixture = Fixture::new();
    let authority = fixture
        .context
        .authorize(fixture.peer.endpoint, &fixture.record)
        .unwrap();
    fixture
        .local
        .app
        .friend_private_decisions()
        .block(
            &fixture.local.device,
            fixture.peer.root.account_id(),
            now_ms().unwrap(),
        )
        .unwrap();
    assert!(!authority.revalidate_if_due(&fixture.local.app));
    assert!(
        fixture
            .context
            .authorize(fixture.peer.endpoint, &fixture.record)
            .is_err()
    );
    let fixture = Fixture::new();
    let authority = fixture
        .context
        .authorize(fixture.peer.endpoint, &fixture.record)
        .unwrap();
    fixture
        .local
        .app
        .friend_authoring()
        .end_friendship(
            Arc::clone(&fixture.local.device),
            fixture
                .local
                .app
                .current_manifest_authority(fixture.local.root.account_id())
                .unwrap(),
            &fixture.local.card(),
            fixture.peer.root.account_id(),
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    assert!(!authority.revalidate_if_due(&fixture.local.app));
    let fixture = Fixture::new();
    let authority = fixture
        .context
        .authorize(fixture.peer.endpoint, &fixture.record)
        .unwrap();
    let old = fixture
        .peer
        .app
        .current_manifest_authority(fixture.peer.root.account_id())
        .unwrap();
    let replacement = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let add = fixture
        .peer
        .root
        .authorize_device(
            &replacement,
            IrohEndpointId::from_bytes([90; 32]),
            GovernanceRefs::new(old.manifest().id_body.governance_heads.as_slice().to_vec())
                .unwrap(),
            1,
        )
        .unwrap();
    let revoke = fixture
        .peer
        .root
        .revoke_device(
            fixture.peer.device.device_id(),
            fixture.peer.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![add.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut operations = old.operations().to_vec();
    operations.extend([add, revoke]);
    fixture
        .local
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            fixture.local.root.account_id(),
            fixture.peer.root.account_id(),
            &operations,
        )
        .unwrap();
    assert!(!authority.revalidate_if_due(&fixture.local.app));
    // The contact's new device list left this account's own view to be rebuilt: until then the
    // refusal says "try again", and the removed device still gets nothing.
    let refused = || {
        fixture
            .context
            .authorize(fixture.peer.endpoint, &fixture.record)
            .err()
            .expect("a removed device is never served")
    };
    assert_eq!(refused(), ServeRefusal::OwnViewRebuilding);
    assert!(refused().is_momentary());
    fixture
        .local
        .app
        .rebuild_account_view(fixture.local.root.account_id())
        .unwrap();
    // The new list also ended the friendship its revoked device had granted.
    assert_eq!(refused(), ServeRefusal::NotAContact);
    assert!(!refused().is_momentary());
}
#[test]
fn cleared_archive_preserves_pending_dm_audience_then_cancelled_last_source_refuses() {
    let fixture = Fixture::new();
    fixture
        .local
        .app
        .message_history()
        .clear_conversation(
            fixture.local.root.account_id(),
            fixture.peer.root.account_id(),
        )
        .unwrap();
    assert!(
        fixture
            .context
            .authorize(fixture.peer.endpoint, &fixture.record)
            .is_ok(),
        "same pending payload still needs its ciphertext"
    );
    fixture
        .local
        .app
        .store()
        .outbox()
        .cancel(fixture.delivery.envelope.delivery_id, now_ms().unwrap())
        .unwrap();
    assert!(
        fixture
            .context
            .authorize(fixture.peer.endpoint, &fixture.record)
            .is_err()
    );
}
#[test]
fn replaced_runtime_and_different_app_cannot_revalidate_old_dm_authority() {
    let fixture = Fixture::new();
    let old = fixture
        .context
        .authorize(fixture.peer.endpoint, &fixture.record)
        .unwrap();
    assert!(!old.revalidate(&fixture.other.app));
    let current = DmServeContext::install(
        Arc::clone(&fixture.local.app),
        fixture.local.root.account_id(),
        Arc::clone(&fixture.local.device),
        fixture.local.endpoint,
    );
    current.hydrate();
    assert!(!old.revalidate_if_due(&fixture.local.app));
    assert!(
        current
            .authorize(fixture.peer.endpoint, &fixture.record)
            .is_ok()
    );
}

#[test]
fn clear_releases_only_last_unqueued_dm_reference_and_preserves_user_and_active_lease() {
    let fixture = Fixture::new();
    let now = now_ms().unwrap();
    let user = hub_store::ContentPinReference {
        owner_id: hub_store::ContentPinOwnerId::from_bytes([55; 16]),
        reason: hub_store::ContentPinReason::User,
        created_at_ms: now,
        expires_at_ms: None,
        retain_until_ms: now,
    };
    fixture
        .local
        .app
        .store()
        .content_pins()
        .add_reference(
            fixture.record.content_id,
            fixture.record.hash,
            fixture.record.ciphertext_bytes,
            user.clone(),
            now,
        )
        .unwrap();
    let token = hub_store::ContentLeaseToken::from_bytes([56; 16]);
    fixture
        .local
        .app
        .store()
        .content_pins()
        .acquire_lease(
            fixture.record.content_id,
            fixture.record.hash,
            fixture.record.ciphertext_bytes,
            token,
            hub_store::ContentLeaseKind::Serve,
            now,
            60_000,
        )
        .unwrap();
    fixture
        .local
        .app
        .message_history()
        .clear_conversation(
            fixture.local.root.account_id(),
            fixture.peer.root.account_id(),
        )
        .unwrap();
    assert_eq!(
        fixture.local.app.reconcile_direct_message_attachment_pins(
            &fixture.local.device,
            fixture.local.root.account_id(),
            now_ms().unwrap()
        ),
        0,
        "Pending original DM still needs its ciphertext"
    );
    fixture
        .local
        .app
        .store()
        .outbox()
        .cancel(fixture.delivery.envelope.delivery_id, now_ms().unwrap())
        .unwrap();
    assert_eq!(
        fixture.local.app.reconcile_direct_message_attachment_pins(
            &fixture.local.device,
            fixture.local.root.account_id(),
            now_ms().unwrap()
        ),
        1
    );
    let pin = fixture
        .local
        .app
        .store()
        .content_pins()
        .get(fixture.record.content_id)
        .unwrap()
        .unwrap();
    assert_eq!(pin.references, vec![user]);
    assert!(
        fixture
            .local
            .app
            .store()
            .content_pins()
            .list_active_leases(fixture.record.content_id)
            .unwrap()
            .iter()
            .any(|lease| lease.token == token)
    );
}

#[test]
fn active_managed_staging_defers_pin_collection_and_source_change_rejects_whole_plan() {
    let fixture = Fixture::new();
    let account = fixture.local.root.account_id();
    let expected = fixture
        .local
        .app
        .store()
        .content_pins()
        .dm_source_fingerprint(account)
        .unwrap();
    fixture
        .local
        .app
        .message_history()
        .clear_conversation(account, fixture.peer.root.account_id())
        .unwrap();
    let reference = fixture.record.references[0].clone();
    assert!(
        !fixture
            .local
            .app
            .store()
            .content_pins()
            .remove_dm_references_if_sources_match(
                account,
                expected,
                &[(fixture.record.content_id, reference)],
                now_ms().unwrap()
            )
            .unwrap()
    );
    fixture
        .local
        .app
        .store()
        .outbox()
        .cancel(fixture.delivery.envelope.delivery_id, now_ms().unwrap())
        .unwrap();
    let staging = fixture.local.app.begin_content_operation().unwrap();
    assert_eq!(
        fixture.local.app.reconcile_direct_message_attachment_pins(
            &fixture.local.device,
            account,
            now_ms().unwrap()
        ),
        0
    );
    assert_eq!(
        fixture
            .local
            .app
            .store()
            .content_pins()
            .get(fixture.record.content_id)
            .unwrap()
            .unwrap()
            .references,
        fixture.record.references
    );
    drop(staging);
    assert_eq!(
        fixture.local.app.reconcile_direct_message_attachment_pins(
            &fixture.local.device,
            account,
            now_ms().unwrap()
        ),
        1
    );
}

/// R-STORE-1: an archived DM keeps its files' pins however old it gets; only removing the DM
/// releases them.
#[test]
fn archived_dm_keeps_its_file_pin_past_the_old_retention() {
    let fixture = Fixture::new();
    fixture
        .local
        .app
        .store()
        .outbox()
        .cancel(fixture.delivery.envelope.delivery_id, now_ms().unwrap())
        .unwrap();
    let two_hundred_days_ms = 200 * 24 * 60 * 60 * 1_000;
    assert_eq!(
        fixture.local.app.reconcile_direct_message_attachment_pins(
            &fixture.local.device,
            fixture.local.root.account_id(),
            now_ms().unwrap() + two_hundred_days_ms
        ),
        0
    );
    assert!(
        !fixture
            .local
            .app
            .store()
            .content_pins()
            .get(fixture.record.content_id)
            .unwrap()
            .unwrap()
            .references
            .is_empty()
    );
    assert!(
        fixture
            .context
            .authorize(fixture.peer.endpoint, &fixture.record)
            .is_ok(),
        "the archived DM still names the peer"
    );
}

#[tokio::test]
async fn current_dm_audio_export_authenticates_all_bytes_keeps_manual_access_and_never_replaces_destination()
 {
    let local = Identity::new(OWN, 11);
    let peer = Identity::new(PEER, 21);
    accept_peer(&local, &peer);
    let account = local.root.account_id();
    let other = peer.root.account_id();
    // The bytes of an audio file: export authenticates and copies them as they are.
    let encoded = (0..4_133_u32)
        .map(|index| (index * 31 % 251) as u8)
        .collect::<Vec<_>>();
    let source = local._directory.path().join("audio.ogg");
    std::fs::write(&source, &encoded).unwrap();
    let blobs = hub_net::FilesystemBlobStore::load(local._directory.path().join("blobs"))
        .await
        .unwrap();
    let attachments = crate::stage_direct_message_attachments(
        &local.app,
        &blobs,
        &local.device,
        account,
        other,
        vec![crate::DirectMessageOutgoingAttachment {
            source_path: source,
            file_name: ContentFileName::new("audio.ogg".to_owned()).unwrap(),
            media_type: ContentType::new("audio/ogg; codecs=opus".to_owned()).unwrap(),
        }],
        now_ms().unwrap(),
        None,
    )
    .await
    .unwrap();
    let content = attachments[0].content_id;
    let draft = local
        .app
        .message_history()
        .direct_message_with_attachments(account, other, "", None, attachments)
        .unwrap();
    let delivery = local
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&local.device),
            local.app.current_manifest_authority(account).unwrap(),
            other,
            draft.content_type,
            &draft.payload,
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    local
        .app
        .friend_private_decisions()
        .block(&local.device, other, now_ms().unwrap())
        .unwrap();
    assert!(matches!(
        crate::preview_direct_message_attachment(
            &local.app,
            &local.device,
            &blobs,
            account,
            other,
            delivery.envelope.delivery_id,
            content,
            4
        )
        .await,
        Err(crate::DirectMessageAttachmentError::PreviewTooLarge { max_bytes: 4 })
    ));
    let destination = local._directory.path().join("saved.ogg");
    let result = crate::export_direct_message_attachment(
        &local.app,
        &local.device,
        &blobs,
        account,
        other,
        delivery.envelope.delivery_id,
        content,
        &destination,
    )
    .await
    .unwrap();
    assert_eq!(result.file_bytes, encoded.len() as u64);
    let published = std::fs::read(&destination).unwrap();
    assert_eq!(published, encoded);
    assert!(matches!(
        crate::export_direct_message_attachment(
            &local.app,
            &local.device,
            &blobs,
            account,
            other,
            delivery.envelope.delivery_id,
            content,
            &destination
        )
        .await,
        Err(crate::DirectMessageAttachmentError::Io(_))
    ));
    assert_eq!(std::fs::read(&destination).unwrap(), published);
    blobs.shutdown().await.unwrap();
}

/// P7 5.6: a DM attachment encrypts straight into the blob import stream,
/// pins its ciphertext, and exports back to the exact picked bytes.
#[tokio::test]
async fn dm_attachment_round_trips_through_the_streaming_import() {
    let local = Identity::new(OWN, 51);
    let peer = Identity::new(PEER, 61);
    accept_peer(&local, &peer);
    let account = local.root.account_id();
    let other = peer.root.account_id();
    let source = local._directory.path().join("streamed.bin");
    let encoded: Vec<u8> = (0..300_000_u32)
        .map(|index| (index * 17 % 251) as u8)
        .collect();
    std::fs::write(&source, &encoded).unwrap();
    let blobs = hub_net::FilesystemBlobStore::load(local._directory.path().join("blobs"))
        .await
        .unwrap();
    let attachments = crate::stage_direct_message_attachments(
        &local.app,
        &blobs,
        &local.device,
        account,
        other,
        vec![crate::DirectMessageOutgoingAttachment {
            source_path: source,
            file_name: ContentFileName::new("streamed.bin".to_owned()).unwrap(),
            media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        }],
        now_ms().unwrap(),
        None,
    )
    .await
    .unwrap();
    let content = attachments[0].content_id;
    assert_eq!(attachments[0].plaintext_bytes, encoded.len() as u64);
    assert!(attachments[0].ciphertext_bytes > encoded.len() as u64);
    assert!(
        local
            .app
            .store()
            .content_pins()
            .get(content)
            .unwrap()
            .is_some(),
        "the streamed import is pinned"
    );
    let draft = local
        .app
        .message_history()
        .direct_message_with_attachments(account, other, "", None, attachments)
        .unwrap();
    let delivery = local
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&local.device),
            local.app.current_manifest_authority(account).unwrap(),
            other,
            draft.content_type,
            &draft.payload,
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    let destination = local._directory.path().join("streamed-out.bin");
    let result = crate::export_direct_message_attachment(
        &local.app,
        &local.device,
        &blobs,
        account,
        other,
        delivery.envelope.delivery_id,
        content,
        &destination,
    )
    .await
    .unwrap();
    assert_eq!(result.file_bytes, encoded.len() as u64);
    assert_eq!(std::fs::read(&destination).unwrap(), encoded);
    blobs.shutdown().await.unwrap();
}

/// Code review app-sync-dm #11 / app-runtimes #17: the maintenance runtime has no timer. A DM
/// removal's request runs it; a file only a pending DM names is retried with a backoff until
/// that DM settles, and then released.
#[tokio::test]
async fn maintenance_runs_on_a_request_and_retries_a_pending_source_without_a_timer() {
    let fixture = Fixture::new();
    let account = fixture.local.root.account_id();
    let (_, signals) = tokio::sync::watch::channel(crate::ContentResourceSignals::unknown());
    let mut runtime = crate::DmAttachmentMaintenanceRuntime::spawn(
        Arc::clone(&fixture.local.app),
        Arc::clone(&fixture.local.device),
        signals,
        crate::DmAttachmentMaintenanceRuntimeConfig {
            retry_base: std::time::Duration::from_millis(100),
        },
    )
    .unwrap();
    assert_eq!(runtime.wait_startup().await.unwrap(), 0);
    let pinned = |app: &HubApp| {
        app.store()
            .content_pins()
            .get(fixture.record.content_id)
            .unwrap()
            .is_some_and(|record| !record.references.is_empty())
    };
    // The archived DM goes; its pending delivery still names the file.
    fixture
        .local
        .app
        .message_history()
        .clear_conversation(account, fixture.peer.root.account_id())
        .unwrap();
    assert!(pinned(&fixture.local.app));
    // The delivery settles with no request: the pending pass's retry releases the file.
    fixture
        .local
        .app
        .store()
        .outbox()
        .cancel(fixture.delivery.envelope.delivery_id, now_ms().unwrap())
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while pinned(&fixture.local.app) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the retry released the file");
    runtime.shutdown().await.unwrap();
}

/// Pass-3 D2-01/P5: a file DM that settles after the pending pass waits for its next retry (or
/// used them all up) still wakes maintenance, which releases the pin kept only for it.
#[tokio::test]
async fn settling_a_file_dm_wakes_maintenance_without_its_retry() {
    let fixture = Fixture::new();
    let account = fixture.local.root.account_id();
    let peer = fixture.peer.root.account_id();
    let delivery_id = fixture.delivery.envelope.delivery_id;
    let (_, signals) = tokio::sync::watch::channel(crate::ContentResourceSignals::unknown());
    let mut runtime = crate::DmAttachmentMaintenanceRuntime::spawn(
        Arc::clone(&fixture.local.app),
        Arc::clone(&fixture.local.device),
        signals,
        crate::DmAttachmentMaintenanceRuntimeConfig {
            retry_base: std::time::Duration::from_secs(3_600),
        },
    )
    .unwrap();
    assert_eq!(runtime.wait_startup().await.unwrap(), 0);
    let pinned = |app: &HubApp| {
        app.store()
            .content_pins()
            .get(fixture.record.content_id)
            .unwrap()
            .is_some_and(|record| !record.references.is_empty())
    };
    fixture
        .local
        .app
        .message_history()
        .clear_conversation(account, peer)
        .unwrap();
    // Startup's pass has run and now waits an hour for its retry.
    assert!(pinned(&fixture.local.app));
    fixture
        .local
        .app
        .delivery_retry()
        .cancel_local(account, peer, delivery_id, now_ms().unwrap())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while pinned(&fixture.local.app) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("settling the file DM released its file");
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_pending_pass_backs_off_and_stops_after_its_last_retry() {
    use crate::dm_attachment_maintenance_runtime::next_retry_for_test as next;
    let pending = crate::dm_pin_reconciliation::Reconciled {
        more: false,
        removed: 0,
        pending: true,
    };
    let base = std::time::Duration::from_secs(60);
    let mut attempts = 0;
    let delays = (0..7)
        .map(|_| next(Some(&pending), &mut attempts, base))
        .collect::<Vec<_>>();
    assert_eq!(
        delays[..6],
        [60, 120, 240, 480, 960, 1_800].map(|s| Some(std::time::Duration::from_secs(s)))
    );
    assert_eq!(delays[6], None, "waits for the next request");
    assert_eq!(next(Some(&Default::default()), &mut attempts, base), None);
    assert_eq!(attempts, 0);
    assert_eq!(
        next(None, &mut attempts, base),
        Some(base),
        "a failed pass retries"
    );
}

#[tokio::test]
async fn maintenance_keeps_retry_intent_but_wrong_or_revoked_local_device_still_fails_real_startup()
{
    use std::sync::atomic::Ordering;
    let fixture = Fixture::new();
    let account = fixture.local.root.account_id();
    let wrong = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
    assert!(
        crate::dm_pin_reconciliation::maybe_reconcile(
            &fixture.local.app,
            &wrong,
            account,
            now_ms().unwrap(),
            true,
            false,
        )
        .is_err()
    );
    assert!(
        fixture
            .local
            .app
            .dm_pin_cleanup_requested
            .load(Ordering::Acquire)
    );
    assert_eq!(
        crate::dm_attachment_maintenance_runtime::settle_startup_result(Err(
            crate::dm_attachment_maintenance_runtime::DmAttachmentMaintenanceRuntimeError::Cleanup
        ))
        .unwrap(),
        0
    );
    assert!(
        fixture
            .local
            .app
            .dm_pin_cleanup_requested
            .load(Ordering::Acquire)
    );
    let (_, signals) = tokio::sync::watch::channel(crate::ContentResourceSignals::unknown());
    let mut runtime = crate::DmAttachmentMaintenanceRuntime::spawn(
        Arc::clone(&fixture.local.app),
        wrong,
        signals,
        crate::DmAttachmentMaintenanceRuntimeConfig::default(),
    )
    .unwrap();
    assert!(matches!(
        runtime.wait_startup().await,
        Err(crate::dm_attachment_maintenance_runtime::DmAttachmentMaintenanceRuntimeError::LocalIdentityUnavailable)
    ));
    runtime.shutdown().await.unwrap();
    let old = fixture
        .local
        .app
        .current_manifest_authority(account)
        .unwrap();
    let replacement = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let add = fixture
        .local
        .root
        .authorize_device(
            &replacement,
            IrohEndpointId::from_bytes([220; 32]),
            GovernanceRefs::new(old.manifest().id_body.governance_heads.as_slice().to_vec())
                .unwrap(),
            1,
        )
        .unwrap();
    fixture
        .local
        .app
        .store()
        .governance()
        .append(&add, old.manifest().id_body.governance_heads.as_slice())
        .unwrap();
    let loss = fixture
        .local
        .root
        .revoke_device(
            fixture.local.device.device_id(),
            fixture.local.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![add.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    fixture
        .local
        .app
        .store()
        .governance()
        .append(&loss, &[add.unsigned.governance_op_id])
        .unwrap();
    let (_, signals) = tokio::sync::watch::channel(crate::ContentResourceSignals::unknown());
    let mut runtime = crate::DmAttachmentMaintenanceRuntime::spawn(
        Arc::clone(&fixture.local.app),
        Arc::clone(&fixture.local.device),
        signals,
        crate::DmAttachmentMaintenanceRuntimeConfig::default(),
    )
    .unwrap();
    assert!(matches!(
        runtime.wait_startup().await,
        Err(crate::dm_attachment_maintenance_runtime::DmAttachmentMaintenanceRuntimeError::LocalIdentityUnavailable)
    ));
    runtime.shutdown().await.unwrap();
}

/// App-content #9: the pending index drops the entries of DMs that left the outbox, keeps its
/// count exact, and forgets a blob no pending DM names any more.
#[test]
fn pending_index_drops_the_entries_of_settled_deliveries() {
    let entry = |delivery: u8, content: u8| PendingEntry {
        peer: AccountId::from_bytes([1; 32]),
        content: ContentId::from_bytes([content; 32]),
        bytes: 64,
        delivery: DeliveryId::from_bytes([delivery; 16]),
        fingerprint: [delivery; 32],
        version: 1,
    };
    let mut index = PendingIndex::default();
    index.sources.insert(
        CiphertextBlobHash::from_bytes([1; 32]),
        vec![entry(1, 1), entry(2, 1)],
    );
    index
        .sources
        .insert(CiphertextBlobHash::from_bytes([2; 32]), vec![entry(2, 2)]);
    index.count = 3;
    assert_eq!(index.deliveries().len(), 2);

    let settled = DeliveryId::from_bytes([2; 16]);
    index.retain(|entry| entry.delivery != settled);
    assert_eq!(index.count, 1);
    assert_eq!(
        index.deliveries().into_iter().collect::<Vec<_>>(),
        [DeliveryId::from_bytes([1; 16])]
    );
    assert!(
        !index
            .sources
            .contains_key(&CiphertextBlobHash::from_bytes([2; 32]))
    );
}

fn enqueue_capacity_delete(fixture: &Fixture, target: hub_core::ids::DeliveryId) {
    let app = &fixture.local.app;
    let local = fixture.local.root.account_id();
    let peer = fixture.peer.root.account_id();
    if app
        .store()
        .outbox()
        .status(target)
        .unwrap()
        .is_some_and(|status| status.state == hub_store::OutboxState::Pending)
    {
        app.store()
            .outbox()
            .cancel(target, now_ms().unwrap())
            .unwrap();
    }
    let draft = app
        .message_history()
        .prepare_delete_draft(local, peer, target)
        .unwrap();
    app.friend_packet_authoring()
        .enqueue(
            Arc::clone(&fixture.local.device),
            app.current_manifest_authority(local).unwrap(),
            peer,
            draft.content_type,
            &draft.payload,
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
}
#[test]
fn text_delete_with_fifty_thousand_retained_files_never_reads_pin_inventory() {
    let fixture = Fixture::new();
    let app = &fixture.local.app;
    let local = fixture.local.root.account_id();
    let peer = fixture.peer.root.account_id();
    hub_store::seed_checked_pin_inventory_for_test(app.store(), 50_000).unwrap();
    let text = app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&fixture.local.device),
            app.current_manifest_authority(local).unwrap(),
            peer,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "text only",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    hub_store::take_pin_inventory_rows_for_test();
    hub_store::take_dm_pin_checks_for_test();
    enqueue_capacity_delete(&fixture, text.envelope.delivery_id);
    let result = crate::dm_pin_reconciliation::maybe_reconcile(
        app,
        &fixture.local.device,
        local,
        now_ms().unwrap(),
        false,
        false,
    )
    .unwrap();
    assert_eq!(result.removed, 0);
    assert!(!result.pending);
    assert_eq!(hub_store::take_pin_inventory_rows_for_test(), 0);
    assert_eq!(hub_store::take_dm_pin_checks_for_test(), 0);
    assert!(
        app.store()
            .content_pins()
            .get(fixture.record.content_id)
            .unwrap()
            .unwrap()
            .has_live_reference(now_ms().unwrap())
    );
    eprintln!(
        "LIMIT-09 retained_files=50000 text_delete old_pin_rows=50000 old_audience_reads=50000 new_inventory_rows=0 new_affected_file_checks=0"
    );
}
#[test]
fn a_file_delete_checks_only_its_hash_and_releases_it_only_after_the_last_dm() {
    let fixture = Fixture::new();
    let app = &fixture.local.app;
    let local = fixture.local.root.account_id();
    let peer = fixture.peer.root.account_id();
    let (unrelated, _) =
        hub_store::seed_checked_pin_inventory_for_test(app.store(), 50_000).unwrap();
    let source = app
        .store()
        .outbox()
        .payload_source(fixture.delivery.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let source = hub_crypto::SealedOutboxPayload::decode(&source).unwrap();
    let payload = hub_crypto::open_outbox_payload(
        &fixture.local.device,
        local,
        fixture.delivery.envelope.delivery_id,
        &source,
    )
    .unwrap();
    // A1: a second DM of the same files is its own delivery, so it carries its own salt.
    let payload = hub_store::dm_id_fixtures::resalted(
        hub_core::direct_message::DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
        &payload,
        hub_crypto::new_delivery_id_salt(&mut OsEntropy).unwrap(),
    );
    let second = app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&fixture.local.device),
            app.current_manifest_authority(local).unwrap(),
            peer,
            ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            &payload,
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    app.store()
        .outbox()
        .cancel(second.envelope.delivery_id, now_ms().unwrap())
        .unwrap();
    hub_store::take_pin_inventory_rows_for_test();
    hub_store::take_dm_pin_checks_for_test();
    enqueue_capacity_delete(&fixture, fixture.delivery.envelope.delivery_id);
    let retained = crate::dm_pin_reconciliation::maybe_reconcile(
        app,
        &fixture.local.device,
        local,
        now_ms().unwrap(),
        false,
        false,
    )
    .unwrap();
    assert_eq!(retained.removed, 0);
    assert_eq!(hub_store::take_dm_pin_checks_for_test(), 1);
    enqueue_capacity_delete(&fixture, second.envelope.delivery_id);
    let released = crate::dm_pin_reconciliation::maybe_reconcile(
        app,
        &fixture.local.device,
        local,
        now_ms().unwrap(),
        false,
        false,
    )
    .unwrap();
    assert_eq!(released.removed, 1);
    assert_eq!(hub_store::take_dm_pin_checks_for_test(), 1);
    assert_eq!(hub_store::take_pin_inventory_rows_for_test(), 0);
    assert!(
        app.store()
            .content_pins()
            .get(fixture.record.content_id)
            .unwrap()
            .unwrap()
            .references
            .is_empty()
    );
    assert_eq!(
        app.store()
            .content_pins()
            .get(unrelated)
            .unwrap()
            .unwrap()
            .references
            .len(),
        1
    );
    eprintln!(
        "LIMIT-09 retained_files=50000 file_delete old_pin_rows=50000 new_inventory_rows=0 new_affected_file_checks=1 last_reference_releases=1"
    );
}

/// Ignored benchmark for the DM upload path: encrypts and imports one ~50 MiB
/// file through [`crate::stage_direct_message_attachments`], the path a DM
/// with files takes before it is queued. Run it alone with
/// `cargo test -p hub-app --lib dm_attachment_upload_bench -- --ignored --nocapture --test-threads 1`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "benchmark: run alone with --ignored --nocapture"]
async fn dm_attachment_upload_bench() {
    const FILE_BYTES: usize = 50 * 1024 * 1024;
    let local = Identity::new(OWN, 31);
    let peer = Identity::new(PEER, 41);
    accept_peer(&local, &peer);
    let account = local.root.account_id();
    let other = peer.root.account_id();
    let source = local._directory.path().join("bench.bin");
    let mut bytes = vec![0_u8; FILE_BYTES];
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    for byte in &mut bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    std::fs::write(&source, &bytes).unwrap();
    let blobs = hub_net::FilesystemBlobStore::load(local._directory.path().join("blobs"))
        .await
        .unwrap();
    let started = std::time::Instant::now();
    let staged = crate::stage_direct_message_attachments(
        &local.app,
        &blobs,
        &local.device,
        account,
        other,
        vec![crate::DirectMessageOutgoingAttachment {
            source_path: source,
            file_name: ContentFileName::new("bench.bin".to_owned()).unwrap(),
            media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        }],
        now_ms().unwrap(),
        None,
    )
    .await
    .unwrap();
    let elapsed = started.elapsed();
    let ciphertext_bytes = staged[0].ciphertext_bytes;
    let mib = ciphertext_bytes as f64 / (1024.0 * 1024.0);
    println!("dm upload bench, {ciphertext_bytes} ciphertext bytes:");
    println!(
        "  encrypt+import            {:>8.0} ms  {:>7.1} MiB/s",
        elapsed.as_secs_f64() * 1_000.0,
        mib / elapsed.as_secs_f64()
    );
    blobs.shutdown().await.unwrap();
}
