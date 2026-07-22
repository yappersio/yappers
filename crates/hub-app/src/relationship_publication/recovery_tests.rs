use std::sync::{Arc, Barrier};

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    document::RelationshipDocumentIdBody,
    friend::{FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendRequestPayload},
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    hub_card::HubCardUnsigned,
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId, PacketId},
    manifest::{DeviceManifest, DirectAddresses, RelayUrls, TransportBindingUnsigned},
    receipt::ReceiptUnsigned,
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecords, RelationshipGovernanceEvidence,
        RelationshipStaging, RelationshipStagingHashBody, derive_relationship_staging_hash,
    },
    relationship_store::RelationshipPeerHoldReason,
    wire::{
        ContentType, FriendSubmissionSecret, PacketKind, PayloadClass, ReceiptStatus,
        RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, RootSigningKey,
    decrypt_verified_packet, encrypt_packet, verify_receipt_for_manifest,
};
use hub_store::{
    AccountViewEvidenceStoreError, GovernanceStoreError, InboxReceiveContext, PeerCommitAuthority,
    PeerSyncKey, PeerSyncStateUpdate, RelationshipDocumentDescriptor, RelationshipStoreError,
    Store, StoreError, TransportBindingSelector,
};
use hub_viewbase::{
    ExternalContactEvidenceCatalog, ManifestCatalog, RelationshipLaneInput,
    RelationshipLaneQuarantine, RelationshipLaneReduction, RelationshipLaneSelector,
    prepare_relationship_document_publication, reduce_relationship_lane,
    validate_complete_governance,
};

use crate::HubApp;

use super::{
    RelationshipPublicationError, RelationshipPublicationRecovery,
    RelationshipPublicationRecoveryDisposition, RelationshipPublicationRecoveryOutcome,
    publish_staged_relationship, reconstruct_current_lane,
    set_force_unrelated_account_view_failure, set_recovery_before_publish_hook,
};

const ACCOUNT_A: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const ACCOUNT_B: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const ACCOUNT_C: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";
const ACCOUNT_D: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct TestAccount {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    authorization: RootGovernanceEnvelope,
    manifest: DeviceManifest,
}

impl TestAccount {
    fn new(mnemonic: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([marker.wrapping_add(40); 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorization = root
            .authorize_device(
                &device,
                binding,
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            root,
            device,
            authorization,
            manifest,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn governance(&self) -> Vec<RootGovernanceEnvelope> {
        vec![self.authorization.clone()]
    }

    fn card(&self, marker: u8) -> hub_core::hub_card::HubCard {
        let entry = self
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.device.device_id())
            .unwrap();
        self.device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                transport_binding: entry.transport_binding.clone(),
                manifest_id: self.manifest.manifest_id,
                manifest_generation: self.manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
            })
            .unwrap()
    }
}

struct TestPair {
    local: TestAccount,
    sender: TestAccount,
}

struct StagedCase {
    packet_id: PacketId,
    lane: RelationshipLaneReduction,
}

impl TestPair {
    fn new(local_mnemonic: &str, sender_mnemonic: &str, marker: u8) -> Self {
        Self {
            local: TestAccount::new(local_mnemonic, marker),
            sender: TestAccount::new(sender_mnemonic, marker.wrapping_add(20)),
        }
    }

    fn install_local(&self, app: &HubApp) {
        app.store()
            .governance()
            .append(&self.local.authorization, &[])
            .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&self.local.manifest, &self.local.governance())
            .unwrap();
        app.persist_validated_manifest(&catalog, self.local.manifest.manifest_id)
            .unwrap();
        app.rebuild_account(
            self.local.account_id(),
            &[],
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
        app.rebuild_account_view(self.local.account_id()).unwrap();
    }

    fn import_sender_governance(&self, store: &Store) {
        store
            .peer_governance()
            .merge_verified_closure(
                self.local.account_id(),
                self.sender.account_id(),
                &self.sender.governance(),
            )
            .unwrap();
    }

    fn stage(&self, store: &Store, marker: u8) -> StagedCase {
        self.stage_with_event_marker(store, marker, marker)
    }

    fn stage_with_event_marker(
        &self,
        store: &Store,
        packet_marker: u8,
        event_marker: u8,
    ) -> StagedCase {
        let event = self.request_event(event_marker);
        let proof = RelationshipLaneProofCarrier::active(RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(vec![event.clone()]).unwrap(),
        });
        let governance =
            validate_complete_governance(self.sender.account_id(), &self.sender.governance())
                .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .seed_from_complete_governance(
                &self.sender.manifest,
                &self.sender.governance(),
                &governance,
            )
            .unwrap();
        let lane = reduce_relationship_lane(RelationshipLaneInput {
            selector: RelationshipLaneSelector {
                event_account: self.sender.account_id(),
                peer_account: self.local.account_id(),
                device_id: self.sender.device.device_id(),
                device_generation: self.sender.device.generation(),
            },
            governance: &governance,
            events: std::slice::from_ref(&event),
            freeze_openings: &[],
            manifests: &catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap();
        let request_id = FriendRequestId::from_bytes([event_marker; 16]);
        let payload = FriendRequestPayload {
            version: WireVersion::new(),
            request_id,
            proof: proof.clone(),
            return_hub_card: self.sender.card(packet_marker),
            display_name: FriendDisplayName::new("Sender".to_owned()).unwrap(),
            small_avatar: None,
        };
        let plaintext = encode_canonical_body(&payload).unwrap();
        let envelope = encrypt_packet(
            &self.sender.device,
            &self.sender.manifest,
            &self.local.manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([packet_marker; 16]),
                delivery_revision: 0,
                packet_seq: u64::from(packet_marker),
                created_at_ms: 1_000 + u64::from(packet_marker),
                expires_at_ms: None,
                kind: PacketKind::FRIEND_REQUEST,
                content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &plaintext,
            &mut PatternEntropy(packet_marker.wrapping_add(80)),
        )
        .unwrap();
        let (verified, opened) = decrypt_verified_packet(
            &self.local.device,
            &self.local.manifest,
            &self.sender.manifest,
            &envelope,
            10_000,
        )
        .unwrap();
        let descriptor = RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: self.local.account_id(),
            peer_account: self.sender.account_id(),
            generation: 1,
        };
        let records = RelationshipDocumentRecords::new(vec![
            RelationshipDocumentRecord::relationship_event(&event).unwrap(),
        ])
        .unwrap();
        let body = RelationshipStagingHashBody {
            version: WireVersion::new(),
            local_account: self.local.account_id(),
            packet_id: envelope.packet_id,
            delivery_id: envelope.delivery_id,
            delivery_revision: envelope.delivery_revision,
            target_event_id: event.unsigned.event_id,
            relationship_descriptor: descriptor,
            proof,
            governance: RelationshipGovernanceEvidence::new(self.sender.governance()).unwrap(),
            records,
        };
        let staging_hash = derive_relationship_staging_hash(&body).unwrap();
        let staging = RelationshipStaging {
            version: body.version,
            local_account: body.local_account,
            packet_id: body.packet_id,
            delivery_id: body.delivery_id,
            delivery_revision: body.delivery_revision,
            target_event_id: body.target_event_id,
            relationship_descriptor: body.relationship_descriptor,
            proof: body.proof,
            governance: body.governance,
            records: body.records,
            staging_hash,
        };
        store
            .relationships()
            .receive_staged_relationship(&verified, &opened, &staging, &lane, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        StagedCase {
            packet_id: envelope.packet_id,
            lane,
        }
    }

    fn request_event(&self, marker: u8) -> SignedRelationshipEvent {
        let requested = RelationshipContactRequested {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: self.local.account_id(),
            display_name: FriendDisplayName::new("Sender".to_owned()).unwrap(),
            avatar_included: false,
        };
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: self.sender.account_id(),
            peer_account: self.local.account_id(),
            author_device_id: self.sender.device.device_id(),
            author_device_generation: self.sender.device.generation(),
            author_manifest_id: self.sender.manifest.manifest_id,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
            created_at_ms: 1_000 + u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&requested).unwrap()).unwrap(),
        };
        self.sender
            .device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    fn verified_receipt(&self, context: InboxReceiveContext<'_>) -> hub_crypto::VerifiedReceipt {
        let receipt = self
            .local
            .device
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.local.device.device_id(),
                receiving_device_generation: self.local.device.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000 + context.receipt_seq,
            })
            .unwrap();
        verify_receipt_for_manifest(&receipt, &self.local.manifest).unwrap()
    }

    fn revoke_sender(&self, store: &Store) {
        let replacement_authorization = self.replacement_authorization();
        let revoke = self
            .sender
            .root
            .revoke_device(
                self.sender.device.device_id(),
                self.sender.device.generation(),
                0,
                None,
                GovernanceRefs::new(vec![replacement_authorization.unsigned.governance_op_id])
                    .unwrap(),
                2,
            )
            .unwrap();
        store
            .peer_governance()
            .merge_verified_closure(
                self.local.account_id(),
                self.sender.account_id(),
                &[
                    self.sender.authorization.clone(),
                    replacement_authorization,
                    revoke,
                ],
            )
            .unwrap();
    }

    fn advance_sender_benignly(&self, store: &Store) {
        store
            .peer_governance()
            .merge_verified_closure(
                self.local.account_id(),
                self.sender.account_id(),
                &[
                    self.sender.authorization.clone(),
                    self.replacement_authorization(),
                ],
            )
            .unwrap();
    }

    fn replacement_authorization(&self) -> RootGovernanceEnvelope {
        let replacement = DeviceKeyBundle::generate(1, &mut PatternEntropy(201)).unwrap();
        let replacement_binding = replacement
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: self.sender.account_id(),
                device_id: replacement.device_id(),
                device_generation: replacement.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([202; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let replacement_authorization = self
            .sender
            .root
            .authorize_device(
                &replacement,
                replacement_binding,
                self.sender.manifest.id_body.mailbox_inbox_id,
                GovernanceRefs::new(vec![self.sender.authorization.unsigned.governance_op_id])
                    .unwrap(),
                1,
            )
            .unwrap();
        replacement_authorization
    }
}

fn reservation_state(store: &Store, account: AccountId) -> (u32, bool, u64) {
    let evidence = store
        .account_views()
        .load_checkpoint_candidate(account)
        .unwrap();
    let reservation = evidence.reservations().first().unwrap();
    (
        reservation.publication_gate_count,
        reservation.hold.is_some(),
        evidence.quarantine_frontier().revision,
    )
}

#[test]
fn staged_crash_reopen_recovers_document_checkpoint_and_gate_once() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 10);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 31);
    let before_revision = app
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap()
        .frontier
        .revision;
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let recovery = RelationshipPublicationRecovery::new(reopened.store());
    assert_eq!(
        recovery
            .reconcile_one(pair.local.account_id(), staged.packet_id)
            .unwrap(),
        RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    assert!(
        reopened
            .store()
            .relationships()
            .page_publications(pair.local.account_id(), None, 128)
            .unwrap()
            .records
            .is_empty()
    );
    assert_eq!(
        reservation_state(reopened.store(), pair.local.account_id()),
        (0, false, before_revision + 1)
    );
    assert!(
        reopened
            .store()
            .account_views()
            .load_current_checkpoint(pair.local.account_id())
            .unwrap()
            .is_some()
    );
    assert_eq!(
        recovery
            .reconcile_one(pair.local.account_id(), staged.packet_id)
            .unwrap(),
        RelationshipPublicationRecoveryOutcome::AlreadyReconciled
    );
    assert_eq!(
        reservation_state(reopened.store(), pair.local.account_id()).2,
        before_revision + 1
    );
}

#[test]
fn published_crash_reopen_recovers_checkpoint_only() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 20);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 41);
    let candidate = app
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap();
    let publication = prepare_relationship_document_publication(
        candidate.staging.relationship_descriptor.clone(),
        None,
        candidate.staging.records.as_slice(),
    )
    .unwrap();
    app.store()
        .relationships()
        .publish_staged_relationship(&candidate, &staged.lane, &publication)
        .unwrap();
    let document_revision = app
        .store()
        .relationships()
        .load_published_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap()
        .document
        .revision;
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let recovery = RelationshipPublicationRecovery::new(reopened.store());
    assert_eq!(
        recovery
            .reconcile_one(pair.local.account_id(), staged.packet_id)
            .unwrap(),
        RelationshipPublicationRecoveryOutcome::PublishedCompleted
    );
    assert_eq!(
        reservation_state(reopened.store(), pair.local.account_id()).0,
        0
    );
    let evidence = reopened
        .store()
        .account_views()
        .load_checkpoint_candidate(pair.local.account_id())
        .unwrap();
    assert_eq!(evidence.documents()[0].revision, document_revision);
}

#[test]
fn concurrent_live_publication_and_recovery_complete_once() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 30);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 51);
    let before_revision = app
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap()
        .frontier
        .revision;
    let barrier = Arc::new(Barrier::new(3));
    std::thread::scope(|scope| {
        let live_barrier = Arc::clone(&barrier);
        let recovery_barrier = Arc::clone(&barrier);
        let app = &app;
        let pair = &pair;
        let staged = &staged;
        let live = scope.spawn(move || {
            live_barrier.wait();
            publish_staged_relationship(
                app.store(),
                pair.local.account_id(),
                staged.packet_id,
                &staged.lane,
            )
        });
        let recovery = scope.spawn(move || {
            recovery_barrier.wait();
            RelationshipPublicationRecovery::new(app.store())
                .reconcile_one(pair.local.account_id(), staged.packet_id)
        });
        barrier.wait();
        let live = live.join().unwrap();
        let recovery = recovery.join().unwrap();
        assert!(live.is_ok() || recovery.is_ok());
    });
    RelationshipPublicationRecovery::new(app.store())
        .reconcile_one(pair.local.account_id(), staged.packet_id)
        .unwrap();
    assert_eq!(
        reservation_state(app.store(), pair.local.account_id()),
        (0, false, before_revision + 1)
    );
    assert!(
        app.store()
            .relationships()
            .page_publications(pair.local.account_id(), None, 128)
            .unwrap()
            .records
            .is_empty()
    );
}

#[test]
fn permanent_authority_change_installs_hold_and_retires_marker() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 40);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 61);
    pair.revoke_sender(app.store());

    assert_eq!(
        RelationshipPublicationRecovery::new(app.store())
            .reconcile_one(pair.local.account_id(), staged.packet_id)
            .unwrap(),
        RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled
    );
    let evidence = app
        .store()
        .account_views()
        .load_checkpoint_candidate(pair.local.account_id())
        .unwrap();
    let reservation = evidence.reservations().first().unwrap();
    assert_eq!(reservation.publication_gate_count, 0);
    assert_eq!(
        reservation.hold.as_ref().unwrap().reason,
        RelationshipPeerHoldReason::AUTHORITY_CHANGED
    );
    assert!(
        app.store()
            .relationships()
            .page_publications(pair.local.account_id(), None, 128)
            .unwrap()
            .records
            .is_empty()
    );
    assert!(
        app.store()
            .account_views()
            .load_current_checkpoint(pair.local.account_id())
            .unwrap()
            .is_some()
    );
}

#[test]
fn account_page_recovery_is_prefix_isolated() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let first = TestPair::new(ACCOUNT_A, ACCOUNT_B, 50);
    let second = TestPair::new(ACCOUNT_C, ACCOUNT_D, 80);
    first.install_local(&app);
    second.install_local(&app);
    first.import_sender_governance(app.store());
    second.import_sender_governance(app.store());
    first.stage(app.store(), 71);
    let second_staged = second.stage(app.store(), 91);

    let report = RelationshipPublicationRecovery::new(app.store())
        .reconcile_page(first.local.account_id(), None, 1)
        .unwrap();
    assert_eq!(report.scanned, 1);
    assert_eq!(report.staged_completed, 1);
    assert_eq!(report.next_cursor, None);
    assert!(
        app.store()
            .relationships()
            .load_staged_publication(second.local.account_id(), second_staged.packet_id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn retryable_missing_governance_leaves_marker_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 60);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage(app.store(), 81);
    let before = app
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap()
        .marker;

    let error = RelationshipPublicationRecovery::new(app.store())
        .reconcile_one(pair.local.account_id(), staged.packet_id)
        .unwrap_err();
    assert!(error.is_retryable());
    assert!(matches!(
        error,
        RelationshipPublicationError::PeerGovernanceUnavailable
    ));
    assert_eq!(
        app.store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .unwrap()
            .marker,
        before
    );
    assert_eq!(
        app.store()
            .relationships()
            .page_publications(pair.local.account_id(), None, 128)
            .unwrap()
            .records
            .len(),
        1
    );
}

#[test]
fn staged_recovery_accepts_benign_governance_advance() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 70);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 101);
    pair.advance_sender_benignly(app.store());

    assert_eq!(
        RelationshipPublicationRecovery::new(app.store())
            .reconcile_one(pair.local.account_id(), staged.packet_id)
            .unwrap(),
        RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    assert!(
        app.store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(reservation_state(app.store(), pair.local.account_id()).0, 0);
}

#[test]
fn concurrent_governance_advance_cas_conflict_is_retryable_and_effect_free() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 80);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 111);
    let candidate = app
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap();
    let recovered = reconstruct_current_lane(app.store(), &candidate).unwrap();
    let publication = prepare_relationship_document_publication(
        candidate.staging.relationship_descriptor.clone(),
        candidate
            .document
            .as_ref()
            .map(|document| hub_viewbase::RelationshipDocumentBaseline {
                revision: document.revision,
                heads: &document.heads,
                bytes: &document.bytes,
            }),
        candidate.staging.records.as_slice(),
    )
    .unwrap();
    let usage_before = app
        .store()
        .relationships()
        .usage(pair.local.account_id())
        .unwrap();
    let frontier_before = app
        .store()
        .relationships()
        .quarantine_frontier(pair.local.account_id())
        .unwrap();
    pair.advance_sender_benignly(app.store());

    let error = app
        .store()
        .relationships()
        .publish_recovered_staged_relationship(
            &candidate,
            &recovered.peer_governance,
            &recovered.lane,
            &publication,
        )
        .unwrap_err();
    let classified = RelationshipPublicationError::from(error);
    assert!(classified.is_retryable());
    assert!(matches!(
        classified,
        RelationshipPublicationError::Store(RelationshipStoreError::PublicationCasConflict)
    ));
    assert_eq!(
        app.store()
            .relationships()
            .usage(pair.local.account_id())
            .unwrap(),
        usage_before
    );
    assert_eq!(
        app.store()
            .relationships()
            .quarantine_frontier(pair.local.account_id())
            .unwrap(),
        frontier_before
    );
    assert_eq!(
        app.store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .unwrap()
            .marker,
        candidate.marker
    );
}

#[test]
fn unrelated_permanent_account_view_failure_preserves_published_marker_and_gate() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 90);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 121);
    let candidate = app
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap();
    let publication = prepare_relationship_document_publication(
        candidate.staging.relationship_descriptor.clone(),
        None,
        candidate.staging.records.as_slice(),
    )
    .unwrap();
    app.store()
        .relationships()
        .publish_staged_relationship(&candidate, &staged.lane, &publication)
        .unwrap();
    let published_before = app
        .store()
        .relationships()
        .load_published_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap();
    let frontier_before = app
        .store()
        .relationships()
        .quarantine_frontier(pair.local.account_id())
        .unwrap();

    set_force_unrelated_account_view_failure(true);
    let disposition = RelationshipPublicationRecovery::new(app.store())
        .reconcile_one_disposition(pair.local.account_id(), staged.packet_id);
    set_force_unrelated_account_view_failure(false);

    assert!(matches!(
        disposition,
        RelationshipPublicationRecoveryDisposition::Fatal(
            RelationshipPublicationError::AccountView(_)
        )
    ));
    let published_after = app
        .store()
        .relationships()
        .load_published_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(published_after.marker, published_before.marker);
    assert_eq!(published_after.document, published_before.document);
    assert_eq!(
        app.store()
            .relationships()
            .quarantine_frontier(pair.local.account_id())
            .unwrap(),
        frontier_before
    );
    assert_eq!(frontier_before.peer_gate_count, 1);
}

#[test]
fn nested_store_corruption_and_schema_errors_are_fatal() {
    let corruption = RelationshipPublicationError::AccountView(Box::new(
        crate::account_view_publication::AccountViewPublicationError::Store(
            AccountViewEvidenceStoreError::Governance(GovernanceStoreError::Store(
                StoreError::Corrupt("test corruption"),
            )),
        ),
    ));
    assert!(!corruption.is_retryable());

    let schema = RelationshipPublicationError::AccountView(Box::new(
        crate::account_view_publication::AccountViewPublicationError::Store(
            AccountViewEvidenceStoreError::Governance(GovernanceStoreError::Store(
                StoreError::UnsupportedSchema {
                    found: 2,
                    supported: 1,
                },
            )),
        ),
    ));
    assert!(!schema.is_retryable());
}

#[test]
fn concurrent_same_event_count_document_update_is_retryable_then_recovers() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 100);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());

    let initial = pair.stage(app.store(), 131);
    assert_eq!(
        RelationshipPublicationRecovery::new(app.store())
            .reconcile_one(pair.local.account_id(), initial.packet_id)
            .unwrap(),
        RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    let staged = pair.stage_with_event_marker(app.store(), 132, 131);
    let staged_before = app
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap();
    let frontier_before = app
        .store()
        .relationships()
        .quarantine_frontier(pair.local.account_id())
        .unwrap();
    let usage_before = app
        .store()
        .relationships()
        .usage(pair.local.account_id())
        .unwrap();
    let descriptor =
        RelationshipDocumentDescriptor::new(staged_before.staging.relationship_descriptor.clone())
            .unwrap();
    let document_before = app
        .store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .unwrap();
    let entry = pair
        .local
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == pair.local.device.device_id())
        .unwrap();
    let binding = &entry.transport_binding.unsigned;
    let token = app
        .store()
        .transport_bindings()
        .commit_token(
            TransportBindingSelector {
                account_id: pair.local.account_id(),
                device_id: pair.local.device.device_id(),
                device_generation: pair.local.device.generation(),
            },
            binding.iroh_endpoint_id,
            binding.addressing_generation,
        )
        .unwrap();
    let authority = PeerCommitAuthority::new(
        app.store()
            .governance()
            .frontier(pair.local.account_id())
            .unwrap(),
        token,
    )
    .unwrap();
    let peer_update = PeerSyncStateUpdate {
        key: PeerSyncKey::new(
            pair.local.account_id(),
            descriptor.document_id,
            pair.local.device.device_id(),
            pair.local.device.generation(),
        )
        .unwrap(),
        expected_revision: None,
        bytes: vec![1],
    };

    let loaded = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    let hook_loaded = Arc::clone(&loaded);
    let hook_resume = Arc::clone(&resume);
    set_recovery_before_publish_hook(
        staged.packet_id,
        Box::new(move || {
            hook_loaded.wait();
            hook_resume.wait();
        }),
    );
    let first_attempt = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            RelationshipPublicationRecovery::new(app.store())
                .reconcile_one(pair.local.account_id(), staged.packet_id)
        });
        loaded.wait();
        let update = app
            .store()
            .documents()
            .compare_and_replace_relationship_with_peer_state(
                &descriptor,
                Some(document_before.revision),
                &authority,
                &document_before.heads,
                &document_before.bytes,
                &peer_update,
            );
        resume.wait();
        let updated = update.unwrap();
        assert_eq!(updated.document.revision, document_before.revision + 1);
        worker.join().unwrap()
    });

    let error = first_attempt.unwrap_err();
    assert!(error.is_retryable());
    assert!(matches!(
        error,
        RelationshipPublicationError::Store(RelationshipStoreError::Document(
            hub_store::DocumentStoreError::DocumentConflict { .. }
        ))
    ));
    assert_eq!(
        app.store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .unwrap()
            .marker,
        staged_before.marker
    );
    assert_eq!(
        app.store()
            .relationships()
            .quarantine_frontier(pair.local.account_id())
            .unwrap(),
        frontier_before
    );
    assert_eq!(
        app.store()
            .relationships()
            .usage(pair.local.account_id())
            .unwrap()
            .event_count,
        usage_before.event_count
    );

    assert_eq!(
        RelationshipPublicationRecovery::new(app.store())
            .reconcile_one(pair.local.account_id(), staged.packet_id)
            .unwrap(),
        RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    assert!(
        app.store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .is_none()
    );
}
