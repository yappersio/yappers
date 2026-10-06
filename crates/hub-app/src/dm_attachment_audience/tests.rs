use super::*;
use hub_core::{
    codec::encode_canonical_body,
    content::ContentFileName,
    direct_message::{DirectMessageAttachment, DirectMessageContentKey},
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::MailboxInboxId,
    manifest::{DirectAddresses, RelayUrls},
    wire::{ContentType, FriendSubmissionSecret, WireVersion},
};
use hub_crypto::LocalMessageDirection;
use hub_crypto::{
    AccountMnemonic, IrohEndpointSecret, OsEntropy, RootSigningKey, VaultPassword, VaultRecord,
};
use hub_store::{ContentPinReason, ContentPinReference};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|value| u64::try_from(value.as_millis()).ok())
}

// Persisted book has only revision plus key/high-water. Its snapshot exposes
// every sorted provider key and complete signed claim, including tombstones.
// Compare all of them without adding a production PartialEq implementation.
fn assert_same_provider_book(
    actual: &hub_store::PersistedContentProviderBook,
    expected: &hub_store::PersistedContentProviderBook,
) {
    assert_eq!(actual.revision, expected.revision);
    assert_eq!(actual.book.snapshot(), expected.book.snapshot());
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
            now_ms().unwrap(),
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
    assert!(
        fixture
            .context
            .authorize(fixture.other.endpoint, &fixture.record)
            .is_err()
    );
    assert!(
        fixture
            .context
            .authorize(IrohEndpointId::from_bytes([99; 32]), &fixture.record)
            .is_err()
    );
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
            old.manifest().id_body.mailbox_inbox_id,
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
            old.manifest().id_body.mailbox_inbox_id,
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
async fn retained_legacy_transfer_and_provider_book_survive_startup_without_legacy_network_grants()
{
    let fixture = Fixture::new();
    let local = fixture.local.root.account_id();
    let peer = fixture.peer.root.account_id();
    let now = now_ms().unwrap();
    let current = fixture.local.app.current_manifest_authority(local).unwrap();
    let mut ciphertext = std::io::Cursor::new(Vec::new());
    let encrypted = hub_crypto::encrypt_content_container(
        &mut std::io::Cursor::new(b"retained old store row"),
        22,
        &mut ciphertext,
        &mut OsEntropy,
    )
    .unwrap();
    let hash = CiphertextBlobHash::from_bytes(*blake3::hash(ciphertext.get_ref()).as_bytes());
    let provider_hint = fixture
        .peer
        .device
        .sign_device_route(hub_core::manifest::DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: peer,
            device_id: fixture.peer.device.device_id(),
            device_generation: fixture.peer.device.generation(),
            route_generation: 1,
            issued_at_ms: now,
            expires_at_ms: now + 60_000,
            hint_mode: hub_core::manifest::DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: hub_core::manifest::DeviceRouteDirectAddresses::new(Vec::new())
                .unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let offer = hub_crypto::seal_content_offer(
        &encrypted,
        hub_crypto::ContentOfferParameters {
            ciphertext_blob_hash: hash,
            revision: 1,
            expires_at_ms: None,
            provider_hints: hub_core::content::ContentProviderHints::new(vec![provider_hint])
                .unwrap(),
            file_name: ContentFileName::new("retained.bin".to_owned()).unwrap(),
            media_type: None,
        },
        current.manifest(),
        &mut OsEntropy,
    )
    .unwrap();
    fixture
        .local
        .app
        .store()
        .content_transfers()
        .install_incoming_offer(offer.clone(), peer, now)
        .unwrap();
    let transfer = fixture
        .local
        .app
        .store()
        .content_transfers()
        .get(encrypted.content_id())
        .unwrap()
        .unwrap();
    fixture
        .local
        .app
        .store()
        .content_pins()
        .add_reference(
            encrypted.content_id(),
            hash,
            encrypted.ciphertext_bytes,
            ContentPinReference {
                owner_id: hub_store::ContentPinOwnerId::from_bytes([234; 16]),
                reason: ContentPinReason::OutgoingTransfer,
                created_at_ms: now,
                expires_at_ms: None,
                retain_until_ms: now,
            },
            now,
        )
        .unwrap();
    let pin = fixture
        .local
        .app
        .store()
        .content_pins()
        .get(encrypted.content_id())
        .unwrap()
        .unwrap();
    assert!(
        fixture
            .context
            .authorize(fixture.peer.endpoint, &pin)
            .is_err(),
        "a retained legacy row is not a modern DM audience grant"
    );
    assert!(
        fixture
            .context
            .authorize(fixture.local.endpoint, &pin)
            .is_ok(),
        "own active devices keep their local-account access"
    );
    let claim = fixture
        .local
        .device
        .sign_content_provider_claim(hub_core::content_provider::ContentProviderClaimUnsigned {
            version: WireVersion::new(),
            content_id: encrypted.content_id(),
            ciphertext_blob_hash: hash,
            ciphertext_bytes: encrypted.ciphertext_bytes,
            provider_account_id: local,
            provider_device_id: fixture.local.device.device_id(),
            provider_device_generation: fixture.local.device.generation(),
            provider_manifest_id: current.manifest().manifest_id,
            route: None,
            audience: hub_core::content_provider::ContentProviderAudience::contact(peer),
            provider_sequence: 1,
            issued_at_ms: now,
            expires_at_ms: now + 60000,
            available: true,
        })
        .unwrap();
    let frontier = fixture
        .local
        .app
        .store()
        .governance()
        .frontier(local)
        .unwrap();
    let guard = fixture
        .local
        .app
        .store()
        .governance()
        .room_authority_guard(local, current.operations(), &frontier)
        .unwrap();
    let (book, _) = fixture
        .local
        .app
        .store()
        .content_providers()
        .apply_contact_claim(
            local,
            None,
            current.governance(),
            &guard,
            claim.clone(),
            now,
        )
        .unwrap();
    let key = book.book.key();
    let (duplicate, outcome) = fixture
        .local
        .app
        .store()
        .content_providers()
        .apply_contact_claim(
            local,
            Some(book.revision),
            current.governance(),
            &guard,
            claim.clone(),
            now,
        )
        .unwrap();
    assert_same_provider_book(&duplicate, &book);
    assert_eq!(outcome, hub_store::ContentProviderApply::Duplicate);
    let mut changed = claim.unsigned.clone();
    changed.provider_sequence = 2;
    changed.ciphertext_blob_hash = CiphertextBlobHash::from_bytes([235; 32]);
    let conflict = fixture
        .local
        .device
        .sign_content_provider_claim(changed)
        .unwrap();
    assert!(matches!(
        fixture
            .local
            .app
            .store()
            .content_providers()
            .apply_contact_claim(
                local,
                Some(book.revision),
                current.governance(),
                &guard,
                conflict,
                now
            ),
        Err(hub_store::ContentProviderStoreError::ContentBindingConflict)
    ));
    assert!(matches!(
        fixture
            .local
            .app
            .store()
            .content_providers()
            .apply_contact_claim(
                fixture.other.root.account_id(),
                Some(book.revision),
                current.governance(),
                &guard,
                claim,
                now
            ),
        Err(hub_store::ContentProviderStoreError::AudienceMismatch)
    ));
    assert_same_provider_book(
        &fixture
            .local
            .app
            .store()
            .content_providers()
            .get(key)
            .unwrap()
            .unwrap(),
        &book,
    );
    let (_, signals) = tokio::sync::watch::channel(crate::ContentResourceSignals::unknown());
    let mut runtime = crate::DmAttachmentMaintenanceRuntime::spawn(
        Arc::clone(&fixture.local.app),
        Arc::clone(&fixture.local.device),
        signals,
        crate::DmAttachmentMaintenanceRuntimeConfig::default(),
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    runtime.shutdown().await.unwrap();
    assert_eq!(
        fixture
            .local
            .app
            .store()
            .content_transfers()
            .get(encrypted.content_id())
            .unwrap()
            .unwrap(),
        transfer
    );
    assert_same_provider_book(
        &fixture
            .local
            .app
            .store()
            .content_providers()
            .get(key)
            .unwrap()
            .unwrap(),
        &book,
    );
    let Fixture {
        context,
        local,
        peer,
        other,
        record: _,
        delivery: _,
    } = fixture;
    let Identity {
        app,
        root: _,
        device: _,
        endpoint: _,
        _directory,
    } = local;
    drop(context);
    drop(app);
    drop(peer);
    drop(other);
    let reopened = HubApp::open(Some(_directory.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .content_transfers()
            .get(encrypted.content_id())
            .unwrap()
            .unwrap(),
        transfer
    );
    assert_same_provider_book(
        &reopened
            .store()
            .content_providers()
            .get(key)
            .unwrap()
            .unwrap(),
        &book,
    );
    assert_eq!(
        reopened
            .store()
            .content_pins()
            .get(encrypted.content_id())
            .unwrap()
            .unwrap()
            .references,
        pin.references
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
    let samples = (0..hub_audio::FRAME_SAMPLES_PER_CHANNEL + 37)
        .map(|index| ((index * 31) % 20000) as i16 - 10000)
        .collect::<Vec<_>>();
    let encoded =
        hub_audio::encode_recorded_audio(&samples, hub_audio::AudioChannels::Mono).unwrap();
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
            media_type: ContentType::new(hub_audio::RECORDED_AUDIO_MEDIA_TYPE.to_owned()).unwrap(),
        }],
        local._directory.path(),
        now_ms().unwrap(),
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
    let decoded = hub_audio::decode_recorded_audio(&published).unwrap();
    assert_eq!(decoded.info.channels, hub_audio::AudioChannels::Mono);
    assert_eq!(decoded.info.samples_per_channel, samples.len() as u64);
    assert_eq!(decoded.samples.len(), samples.len());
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
            true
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
    let retry_at = fixture
        .local
        .app
        .dm_pin_cleanup_after
        .load(Ordering::Acquire);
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
    assert_eq!(
        fixture
            .local
            .app
            .dm_pin_cleanup_after
            .load(Ordering::Acquire),
        retry_at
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
            old.manifest().id_body.mailbox_inbox_id,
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
