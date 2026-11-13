use std::sync::{Arc, Barrier};

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    document::RelationshipDocumentIdBody,
    friend::{FRIEND_DECISION_CONTENT_TYPE, FriendDecisionPayload},
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId, PacketId},
    manifest::DeviceManifest,
    receipt::ReceiptUnsigned,
    relationship::{
        RelationshipCausalParents, RelationshipContactRemoved, RelationshipEventIdBody,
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
        ContentType, PacketKind, PayloadClass, ReceiptStatus, RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PacketMetadata, RootSigningKey, VaultPassword, VaultRecord, decrypt_verified_packet,
    encrypt_packet, verify_receipt_for_manifest,
};
use hub_store::{
    AccountViewEvidenceStoreError, GovernanceStoreError, InboxReceiveContext, InitialIdentity,
    PeerCommitAuthority, PeerSyncKey, PeerSyncStateUpdate, RelationshipDocumentDescriptor,
    RelationshipStoreError, Store, StoreError,
};
use hub_viewbase::{
    ManifestCatalog, RelationshipLaneInput, RelationshipLaneQuarantine, RelationshipLaneReduction,
    RelationshipLaneSelector, prepare_relationship_document_publication, reduce_relationship_lane,
    validate_complete_governance,
};

use crate::{
    HubApp, RelationshipPublicationRuntime, RelationshipPublicationRuntimeConfig,
    RelationshipPublicationRuntimeTrigger,
    account_initialization::set_after_relationship_publication_preflight_hook,
    friend_test_hooks::{
        set_force_unrelated_account_view_failure, set_recovery_before_publish_hook,
        set_recovery_hook,
    },
};

use super::{
    RelationshipPublicationError, RelationshipPublicationRecovery,
    RelationshipPublicationRecoveryDisposition, RelationshipPublicationRecoveryOutcome,
    publish_staged_relationship, reconstruct_current_lane, transient_store_error,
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
    authorization: GovernanceEnvelope,
    manifest: DeviceManifest,
    endpoint_secret: IrohEndpointSecret,
}

impl TestAccount {
    fn new(mnemonic: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(40); 32]);
        let endpoint = hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes()).public();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(*endpoint.as_bytes()),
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
            endpoint_secret,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn governance(&self) -> Vec<GovernanceEnvelope> {
        vec![self.authorization.clone()]
    }

    fn card(&self) -> hub_core::hub_card::HubCard {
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
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: entry.iroh_endpoint_id,
                route: None,
                manifest_id: self.manifest.manifest_id,
                manifest_generation: self.manifest.id_body.generation,
                inline_manifest_proof: None,
            })
            .unwrap()
    }
}

struct TestPair {
    local: TestAccount,
    sender: TestAccount,
    local_mnemonic: &'static str,
}

struct StagedCase {
    packet_id: PacketId,
    lane: RelationshipLaneReduction,
}

impl TestPair {
    fn new(local_mnemonic: &'static str, sender_mnemonic: &str, marker: u8) -> Self {
        Self {
            local: TestAccount::new(local_mnemonic, marker),
            sender: TestAccount::new(sender_mnemonic, marker.wrapping_add(20)),
            local_mnemonic,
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
        app.rebuild_account(self.local.account_id(), &[]).unwrap();
        app.rebuild_account_view(self.local.account_id()).unwrap();
    }

    fn install_local_identity(&self, app: &HubApp, password: &VaultPassword, marker: u8) {
        let mnemonic = AccountMnemonic::import(self.local_mnemonic).unwrap();
        let mut entropy = PatternEntropy(marker);
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            self.local.account_id(),
            &self.local.device,
            &self.local.endpoint_secret,
            password,
            &mut entropy,
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &InitialIdentity::new(root_vault, device_vault, self.local.authorization.clone())
                    .unwrap(),
            )
            .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&self.local.manifest, &self.local.governance())
            .unwrap();
        app.persist_validated_manifest(&catalog, self.local.manifest.manifest_id)
            .unwrap();
        app.rebuild_account(self.local.account_id(), &[]).unwrap();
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

    /// Leaves a governance refresh of the sender begun and never finished, as a crash does.
    fn begin_sender_refresh(&self, store: &Store) {
        let request = self
            .local
            .device
            .sign_peer_governance_request(
                hub_core::peer_governance_exchange::PeerGovernanceRequestUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    local_account: self.local.account_id(),
                    peer_account: self.sender.account_id(),
                    target_manifest_id: self.sender.manifest.manifest_id,
                    target_governance_op_ids: hub_core::bounded::BoundedVec::new(
                        self.sender
                            .manifest
                            .id_body
                            .governance_heads
                            .as_slice()
                            .to_vec(),
                    )
                    .unwrap(),
                    requester_device_id: self.local.device.device_id(),
                    requester_device_generation: self.local.device.generation(),
                    requester_manifest_id: self.local.manifest.manifest_id,
                    initiator_endpoint_id: IrohEndpointId::from_bytes([213; 32]),
                    responder_endpoint_id: IrohEndpointId::from_bytes([214; 32]),
                    request_nonce: hub_core::wire::PeerGovernanceRequestNonce::from_bytes(
                        [215; 32],
                    ),
                    limit: 512,
                },
            )
            .unwrap();
        store.peer_governance_refresh().begin(request).unwrap();
    }

    fn stage_then_lose_governance(&self, store: &Store, marker: u8) -> StagedCase {
        self.import_sender_governance(store);
        let staged = self.stage(store, marker);
        hub_store::mailbox::test_support::lose_peer_governance(
            store,
            self.local.account_id(),
            self.sender.account_id(),
        )
        .unwrap();
        staged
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
        self.stage_events(store, packet_marker, vec![self.removal_event(event_marker)])
    }

    fn stage_events(
        &self,
        store: &Store,
        packet_marker: u8,
        events: Vec<SignedRelationshipEvent>,
    ) -> StagedCase {
        let event = events.last().unwrap().clone();
        let proof = RelationshipLaneProofCarrier::active(RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(events.clone()).unwrap(),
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
            events: &events,
            freeze_openings: &[],
            manifests: &catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap();
        let request_id = hub_core::codec::decode_canonical_body::<RelationshipContactRemoved>(
            event.unsigned.id_body.event_body.as_slice(),
        )
        .unwrap()
        .request_id;
        let payload = FriendDecisionPayload {
            version: WireVersion::new(),
            request_id,
            proof: proof.clone(),
            return_hub_card: self.sender.card(),
            decision_kind: hub_core::wire::FriendDecisionKind::REMOVED,
            ext: Default::default(),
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
                kind: PacketKind::FRIEND_DECISION,
                content_type: ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &plaintext,
            &mut PatternEntropy(packet_marker.wrapping_add(80)),
        )
        .unwrap();
        let verified = decrypt_verified_packet(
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
        let mut records = events
            .iter()
            .map(|event| RelationshipDocumentRecord::relationship_event(event).unwrap())
            .collect::<Vec<_>>();
        records.sort_by_key(|record| record.event_id);
        let records = RelationshipDocumentRecords::new(records).unwrap();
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
            .receive_staged_relationship(&verified, &staging, &lane, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        StagedCase {
            packet_id: envelope.packet_id,
            lane,
        }
    }

    fn removal_event(&self, marker: u8) -> SignedRelationshipEvent {
        let requested = RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: self.local.account_id(),
            accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([marker; 32]),
        };
        let id_body = RelationshipEventIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.sender.account_id(),
            peer_account: self.local.account_id(),
            author_device_id: self.sender.device.device_id(),
            author_device_generation: self.sender.device.generation(),
            author_manifest_id: self.sender.manifest.manifest_id,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(vec![requested.accepted_event_id])
                .unwrap(),
            created_at_ms: 1_000 + u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_REMOVED,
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
                ext: Default::default(),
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

    fn replacement_authorization(&self) -> GovernanceEnvelope {
        let replacement = DeviceKeyBundle::generate(1, &mut PatternEntropy(201)).unwrap();
        self.sender
            .root
            .authorize_device(
                &replacement,
                IrohEndpointId::from_bytes([202; 32]),
                GovernanceRefs::new(vec![self.sender.authorization.unsigned.governance_op_id])
                    .unwrap(),
                1,
            )
            .unwrap()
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
fn older_staged_proof_preserves_a_newer_committed_lane() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 100);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let account = pair.local.account_id();
    let store = app.store();
    let repo = store.relationships();
    let first = pair.removal_event(131);
    let older = pair.stage_events(store, 131, vec![first.clone()]);
    let original = repo
        .load_staged_publication(account, older.packet_id)
        .unwrap()
        .unwrap();
    let mut body = first.unsigned.id_body.clone();
    body.lane_seq = 2;
    body.previous_event_id = Some(first.unsigned.event_id);
    body.created_at_ms += 1;
    let next = pair
        .sender
        .device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap();
    let newer = pair.stage_events(store, 132, vec![first, next]);
    let recovery = RelationshipPublicationRecovery::new(&app);
    assert_eq!(
        recovery.reconcile_one(account, newer.packet_id).unwrap(),
        RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    let retained = repo
        .load_staged_publication(account, older.packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(retained.staging, original.staging);
    assert_eq!(
        reconstruct_current_lane(store, &retained)
            .unwrap()
            .lane
            .verified_events()
            .len(),
        2
    );
    assert_eq!(
        recovery.reconcile_one(account, older.packet_id).unwrap(),
        RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    let state = reservation_state(store, account);
    assert_eq!((state.0, state.1), (0, false));
    assert_eq!(
        repo.load_lane(account, newer.lane.selector())
            .unwrap()
            .unwrap()
            .events
            .len(),
        2
    );
    store.audit_relationships_for_tests().unwrap();
}

#[test]
fn staged_activation_restart_recovers_before_account_rebuild() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 6);
    let password = VaultPassword::new("staged-activation-restart");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 7);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 8);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .activate_local_account()
            .unwrap()
            .unwrap()
            .account_id(),
        pair.local.account_id()
    );
    assert!(
        reopened
            .store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .store()
            .account_views()
            .load_current_checkpoint(pair.local.account_id())
            .unwrap()
            .is_some()
    );
}

#[test]
fn published_activation_restart_recovers_before_account_rebuild() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 9);
    let password = VaultPassword::new("published-activation-restart");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 10);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 11);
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
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    reopened.activate_local_account().unwrap().unwrap();
    assert!(
        reopened
            .store()
            .relationships()
            .load_published_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reservation_state(reopened.store(), pair.local.account_id()).0,
        0
    );
}

/// AP-4/T8: activation leaves a marker whose peer governance is missing for the full network,
/// so it activates instead of failing closed until a refresh that activation never runs.
#[test]
fn missing_governance_activation_leaves_marker_for_the_network() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 12);
    let password = VaultPassword::new("missing-governance-activation");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 13);
    let staged = pair.stage_then_lose_governance(app.store(), 14);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .activate_local_account()
            .unwrap()
            .unwrap()
            .account_id(),
        pair.local.account_id()
    );
    let persisted = reopened
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(persisted.frontier.peer_gate_count, 1);
}

/// SW-23: a relationship publication in flight -- published, its account
/// view not yet -- holds a publication gate that refuses ordinary checkpoint
/// candidates (`PublicationInFlight`) until its own view is published. The
/// Space directory folds the account core only and publishes nothing, so
/// the gate never makes it unavailable: a friend request accepted or a
/// block in flight once failed every directory read meanwhile, and a
/// session runtime then hid and fetched nothing by the directory.
#[test]
fn a_relationship_publication_in_flight_never_makes_the_space_directory_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 200);
    let password = VaultPassword::new("sw23-directory-gate");
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    pair.install_local_identity(&app, &password, 201);
    let space = app
        .scoped_rooms()
        .create_space(&pair.local.device, "SW-23", 1_000)
        .unwrap();
    let second_space = app
        .scoped_rooms()
        .create_space(&pair.local.device, "SW-23 later", 1_001)
        .unwrap();
    // Record the directory entry before holding the relationship gate, as
    // the session runtime's directory upkeep would.
    let record_joined = |room_id, membership_operation_id, now_ms| {
        let descriptor =
            crate::sync::AccountDocumentDescriptor::account_core(pair.local.account_id()).unwrap();
        let selector = hub_store::SourceSelector {
            account_id: pair.local.account_id(),
            device_id: pair.local.device.device_id(),
            device_generation: pair.local.device.generation(),
        };
        let head = app.store().local_sources().head(selector).unwrap();
        let joined = hub_core::domain::SpaceDirectoryJoined {
            version: WireVersion::new(),
            room_id,
            membership_operation_id,
            bootstrap: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        };
        let payload = hub_core::domain::AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind: hub_core::wire::AccountOperationKind::SPACE_DIRECTORY_JOINED,
            causal_parents: hub_core::domain::OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: hub_core::domain::AccountOperationBody::new(
                encode_canonical_body(&joined).unwrap(),
            )
            .unwrap(),
        };
        let id_body = hub_core::governance::OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: pair.local.account_id(),
            scope_id: descriptor.body.scope_id,
            document_id: descriptor.document_id,
            author_device_id: pair.local.device.device_id(),
            author_device_generation: pair.local.device.generation(),
            author_manifest_id: pair.local.manifest.manifest_id,
            source_seq: head.map_or(1, |head| head.source_seq + 1),
            previous_operation_id: head.map(|head| head.operation_id),
            created_at_ms: now_ms,
            carrier_kind: hub_core::wire::DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: hub_core::governance::DomainOperationPayload::new(
                encode_canonical_body(&payload).unwrap(),
            )
            .unwrap(),
        };
        let operation = pair
            .local
            .device
            .sign_operation(hub_core::governance::SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: hub_core::governance::derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        let local = operation.clone();
        app.local_documents()
            .publish_at_governance_frontier(
                &local,
                head,
                pair.local.manifest.id_body.governance_heads.as_slice(),
                descriptor,
                crate::sync::DocumentActor::new(
                    pair.local.device.device_id(),
                    pair.local.device.generation(),
                )
                .unwrap(),
                crate::sync::DocumentLimits::production(),
            )
            .unwrap();
    };
    record_joined(space.room_id, space.genesis_operation_id, 1_002);
    app.rebuild_account_view(pair.local.account_id()).unwrap();
    let before = app.scoped_rooms().space_directory().unwrap();
    assert!(
        before
            .entries()
            .iter()
            .any(|entry| entry.room_id == space.room_id)
    );
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 202);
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
    assert!(
        matches!(
            app.store()
                .account_views()
                .load_checkpoint_candidate(pair.local.account_id()),
            Err(AccountViewEvidenceStoreError::PublicationInFlight)
        ),
        "the gate refuses an ordinary checkpoint while its own view is unpublished"
    );

    let folded = app
        .scoped_rooms()
        .space_directory()
        .expect("directory folds through a publication gate");
    assert!(
        folded
            .entries()
            .iter()
            .any(|entry| entry.room_id == space.room_id)
    );
    let read = crate::account_view_publication::prepare_account_view_for_reading(
        app.store(),
        pair.local.account_id(),
        None,
    )
    .unwrap();
    assert!(
        matches!(
            app.store()
                .account_views()
                .publish_rebuilt_checkpoint(&read.evidence, &read.checkpoint),
            Err(hub_store::AccountViewCheckpointStoreError::CandidateMismatch)
        ),
        "a read-only fold must never publish a checkpoint"
    );
    assert!(
        app.store()
            .account_views()
            .load_current_checkpoint(pair.local.account_id())
            .unwrap()
            .is_none()
    );
    record_joined(
        second_space.room_id,
        second_space.genesis_operation_id,
        1_003,
    );
    let next_read = app.scoped_rooms().space_directory().unwrap();
    assert!(
        !Arc::ptr_eq(&folded, &next_read),
        "absent checkpoints cannot identify unchanged evidence for caching"
    );
    assert!(
        !folded
            .entries()
            .iter()
            .any(|entry| entry.room_id == second_space.room_id)
    );
    assert!(
        next_read
            .entries()
            .iter()
            .any(|entry| entry.room_id == second_space.room_id),
        "new signed directory evidence is visible while the gate still holds"
    );
    assert!(
        matches!(
            app.store()
                .account_views()
                .load_checkpoint_candidate(pair.local.account_id()),
            Err(AccountViewEvidenceStoreError::PublicationInFlight)
        ),
        "the read never removes the publication gate"
    );
}

/// P2 #2: a published marker whose account view can never be published ends with a hold at
/// activation, as a terminal one does, so startup completes and the gate opens; the
/// published document stays.
#[test]
fn corrupt_evidence_activation_ends_the_marker_with_a_hold() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 15);
    let password = VaultPassword::new("corrupt-evidence-activation");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 16);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 17);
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

    set_force_unrelated_account_view_failure(true);
    let activated = app.activate_local_account();
    set_force_unrelated_account_view_failure(false);
    assert!(activated.unwrap().is_some(), "startup completes");
    assert_ended_with_hold(
        &app,
        &pair,
        candidate.staging.relationship_descriptor.clone(),
    );
}

/// The marker is gone, its peer reservation holds with no gate, and its document stays.
fn assert_ended_with_hold(
    app: &HubApp,
    pair: &TestPair,
    descriptor: hub_core::document::RelationshipDocumentIdBody,
) {
    let descriptor = RelationshipDocumentDescriptor::new(descriptor).unwrap();
    assert!(
        app.store()
            .relationships()
            .page_publications(pair.local.account_id(), None, 128)
            .unwrap()
            .records
            .is_empty()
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
            .documents()
            .get_relationship(&descriptor)
            .unwrap()
            .is_some(),
        "the signed document stays"
    );
}

#[tokio::test]
async fn active_owner_with_marker_returns_recovery_in_progress_and_wakes_runtime() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 18);
    let password = VaultPassword::new("active-owner-marker");
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    pair.install_local_identity(&app, &password, 19);
    let mut runtime = RelationshipPublicationRuntime::spawn(
        Arc::clone(&app),
        pair.local.account_id(),
        RelationshipPublicationRuntimeConfig::default(),
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    let mut snapshots = runtime.subscribe();
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 20);

    let error = app.activate_local_account().unwrap_err();
    assert!(matches!(
        error,
        crate::LocalAccountActivationError::RelationshipPublicationRecovery(error)
            if matches!(
                *error,
                crate::RelationshipPublicationActivationRecoveryError::RecoveryInProgress {
                    packet_id
                } if packet_id == staged.packet_id
            )
    ));
    let snapshot = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(snapshot) = snapshots.borrow().clone()
                && snapshot.trigger == RelationshipPublicationRuntimeTrigger::Wake
                && snapshot.report.completed == 1
            {
                break snapshot;
            }
            snapshots.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(snapshot.running);
    assert!(
        app.store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .is_none()
    );
    runtime.shutdown().await.unwrap();
}

#[test]
fn marker_appearing_after_preflight_fails_closed_before_rebuild() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 21);
    let password = VaultPassword::new("marker-after-preflight");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 22);
    let local_account = pair.local.account_id();
    let staged_packet = Arc::new(std::sync::Mutex::new(None));
    let staged_packet_for_hook = Arc::clone(&staged_packet);
    set_after_relationship_publication_preflight_hook(
        &app,
        local_account,
        Box::new(move |app| {
            pair.import_sender_governance(app.store());
            let staged = pair.stage(app.store(), 23);
            *staged_packet_for_hook.lock().unwrap() = Some(staged.packet_id);
        }),
    );

    let error = app.activate_local_account().unwrap_err();
    let packet_id = staged_packet.lock().unwrap().unwrap();
    assert!(matches!(
        error,
        crate::LocalAccountActivationError::RelationshipPublicationRecovery(error)
            if matches!(
                *error,
                crate::RelationshipPublicationActivationRecoveryError::MarkerAppeared {
                    packet_id: actual
                } if actual == packet_id
            )
    ));
    assert!(
        app.store()
            .relationships()
            .load_staged_publication(local_account, packet_id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn successful_activation_clears_stale_unowned_publication_error() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 24);
    let password = VaultPassword::new("clear-stale-publication-error");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 25);
    let local_account = pair.local.account_id();
    assert!(!app.signal_relationship_publication_failure(
        local_account,
        "stale publication failure".to_owned()
    ));
    assert!(
        app.pending_relationship_publication_error(local_account)
            .is_some()
    );

    app.activate_local_account().unwrap().unwrap();

    assert!(
        app.pending_relationship_publication_error(local_account)
            .is_none()
    );
}

#[test]
fn failed_activation_preserves_stale_unowned_publication_error() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 26);
    let password = VaultPassword::new("preserve-stale-publication-error");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 27);
    let local_account = pair.local.account_id();
    // T8: a marker whose peer governance is missing no longer fails activation, so this test
    // uses one that appears after the preflight, which still fails closed.
    set_after_relationship_publication_preflight_hook(
        &app,
        local_account,
        Box::new(move |app| {
            pair.import_sender_governance(app.store());
            pair.stage(app.store(), 29);
        }),
    );
    let expected = "preserved publication failure";
    assert!(!app.signal_relationship_publication_failure(local_account, expected.to_owned()));

    assert!(app.activate_local_account().is_err());

    assert_eq!(
        app.pending_relationship_publication_error(local_account)
            .as_deref(),
        Some(expected)
    );
}

#[test]
fn redb_retry_classification_is_recursive_and_fail_closed() {
    let type_mismatch = StoreError::Table(Box::new(redb::TableError::TableTypeMismatch {
        table: "relationships".to_owned(),
        key: redb::TypeName::new("key"),
        value: redb::TypeName::new("value"),
    }));
    let corrupted = StoreError::Storage(redb::StorageError::Corrupted("bad page".to_owned()));
    let value_too_large = StoreError::Storage(redb::StorageError::ValueTooLarge(usize::MAX));
    let transient_io = StoreError::Storage(redb::StorageError::Io(std::io::Error::from(
        std::io::ErrorKind::WouldBlock,
    )));
    let nested_transient_io = StoreError::Table(Box::new(redb::TableError::Storage(
        redb::StorageError::Io(std::io::Error::from(std::io::ErrorKind::TimedOut)),
    )));

    assert!(!transient_store_error(&type_mismatch));
    assert!(!transient_store_error(&corrupted));
    assert!(!transient_store_error(&value_too_large));
    assert!(transient_store_error(&transient_io));
    assert!(transient_store_error(&nested_transient_io));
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
    let recovery = RelationshipPublicationRecovery::new(&reopened);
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
    let recovery = RelationshipPublicationRecovery::new(&reopened);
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
                app,
                pair.local.account_id(),
                staged.packet_id,
                &staged.lane,
            )
        });
        let recovery = scope.spawn(move || {
            recovery_barrier.wait();
            RelationshipPublicationRecovery::new(app)
                .reconcile_one(pair.local.account_id(), staged.packet_id)
        });
        barrier.wait();
        let live = live.join().unwrap();
        let recovery = recovery.join().unwrap();
        assert!(live.is_ok() || recovery.is_ok());
    });
    RelationshipPublicationRecovery::new(&app)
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
        RelationshipPublicationRecovery::new(&app)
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

    let report = RelationshipPublicationRecovery::new(&app)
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
    let staged = pair.stage_then_lose_governance(app.store(), 81);
    let before = app
        .store()
        .relationships()
        .load_staged_publication(pair.local.account_id(), staged.packet_id)
        .unwrap()
        .unwrap()
        .marker;

    let error = RelationshipPublicationRecovery::new(&app)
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

/// AP-4/T8: without a network, a staged marker whose peer governance is gone is left for the
/// full network instead of ending with a hold, and it completes once that governance arrives.
#[test]
fn offline_recovery_leaves_a_marker_waiting_for_peer_governance_then_it_completes() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 62);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 83);

    let disposition = RelationshipPublicationRecovery::new(&app)
        .reconcile_one_disposition_offline(pair.local.account_id(), staged.packet_id);
    assert!(matches!(
        disposition,
        RelationshipPublicationRecoveryDisposition::Waiting
    ));
    assert!(
        app.store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .is_some(),
        "the marker stays for the full network"
    );

    pair.import_sender_governance(app.store());
    let completed = RelationshipPublicationRecovery::new(&app)
        .reconcile_one(pair.local.account_id(), staged.packet_id)
        .unwrap();
    assert_eq!(
        completed,
        RelationshipPublicationRecoveryOutcome::StagedCompleted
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

/// AP-4: without a network, an interrupted governance refresh of the peer is aborted, which
/// reopens the governance it held, and the staged marker completes without a hold.
#[test]
fn offline_recovery_aborts_an_interrupted_peer_refresh_and_completes() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 64);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 85);
    pair.begin_sender_refresh(app.store());
    let waiting = RelationshipPublicationRecovery::new(&app)
        .reconcile_one(pair.local.account_id(), staged.packet_id)
        .unwrap_err();
    assert!(matches!(
        waiting,
        RelationshipPublicationError::PeerGovernanceUnavailable
    ));

    let disposition = RelationshipPublicationRecovery::new(&app)
        .reconcile_one_disposition_offline(pair.local.account_id(), staged.packet_id);
    assert!(matches!(
        disposition,
        RelationshipPublicationRecoveryDisposition::Completed(
            RelationshipPublicationRecoveryOutcome::StagedCompleted
        )
    ));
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
        RelationshipPublicationRecovery::new(&app)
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
            &recovered.proof_lane,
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

/// P2 #2: a permanent failure to publish a published marker's view no longer keeps its gate
/// shut until a restart: the marker ends with a hold.
#[test]
fn unrelated_permanent_account_view_failure_ends_the_published_marker_with_a_hold() {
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
    set_force_unrelated_account_view_failure(true);
    let disposition = RelationshipPublicationRecovery::new(&app)
        .reconcile_one_disposition(pair.local.account_id(), staged.packet_id);
    set_force_unrelated_account_view_failure(false);

    assert!(matches!(
        disposition,
        RelationshipPublicationRecoveryDisposition::Terminal(
            RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled
        )
    ));
    assert_ended_with_hold(
        &app,
        &pair,
        candidate.staging.relationship_descriptor.clone(),
    );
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
fn activation_page_retryability_preserves_typed_store_classification() {
    let cas = super::RelationshipPublicationActivationRecoveryError::Page(Box::new(
        RelationshipStoreError::PublicationCasConflict,
    ));
    let unavailable = super::RelationshipPublicationActivationRecoveryError::Page(Box::new(
        RelationshipStoreError::PeerGovernanceUnavailable,
    ));
    let corrupt = super::RelationshipPublicationActivationRecoveryError::Page(Box::new(
        RelationshipStoreError::Store(StoreError::Corrupt("activation page")),
    ));
    let malformed = super::RelationshipPublicationActivationRecoveryError::Page(Box::new(
        RelationshipStoreError::Corrupt("activation marker"),
    ));

    assert!(cas.is_retryable());
    assert!(unavailable.is_retryable());
    assert!(!corrupt.is_retryable());
    assert!(!malformed.is_retryable());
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
        RelationshipPublicationRecovery::new(&app)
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
    let authority = PeerCommitAuthority::new(
        app.store()
            .governance()
            .frontier(pair.local.account_id())
            .unwrap(),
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
            RelationshipPublicationRecovery::new(&app)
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
        RelationshipPublicationRecovery::new(&app)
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

/// SW-26 (seed 3): an unrelated write that moves the account's evidence
/// revision between the growth admission and the publication write that
/// consumes it -- a local decline, a peer's governance -- is a race. Recovery
/// prepares again from the current evidence; it never parks the marker as
/// fatal, which would hold the publication gate and refuse every later
/// account-view rebuild until a restart.
#[test]
fn evidence_write_after_growth_admission_is_a_race_recovery_completes() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 110);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 141);

    let admitted = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    let hook_admitted = Arc::clone(&admitted);
    let hook_resume = Arc::clone(&resume);
    set_recovery_hook(
        staged.packet_id,
        crate::friend_test_hooks::Keyed::RecoveryAfterGrowthAdmission,
        Box::new(move || {
            hook_admitted.wait();
            hook_resume.wait();
        }),
    );
    let disposition = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            RelationshipPublicationRecovery::new(&app)
                .reconcile_one_disposition(pair.local.account_id(), staged.packet_id)
        });
        admitted.wait();
        pair.advance_sender_benignly(app.store());
        resume.wait();
        worker.join().unwrap()
    });

    assert!(
        matches!(
            disposition,
            RelationshipPublicationRecoveryDisposition::Completed(
                RelationshipPublicationRecoveryOutcome::StagedCompleted
            )
        ),
        "{disposition:?}"
    );
    assert!(
        app.store()
            .relationships()
            .load_staged_publication(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(reservation_state(app.store(), pair.local.account_id()).0, 0);
    app.rebuild_account_view(pair.local.account_id()).unwrap();
}

/// 0.0.1 test #117: a relationship publication in flight -- a friend request on its way, its
/// account view not yet published -- refuses every ordinary rebuild of the view, and the write
/// that started it dropped the stored one. A projection read meanwhile folds the view for reading
/// and shows the account with its profile; it once projected a ready account without one, which
/// sent the app back to onboarding's profile step and then to its finalization card.
#[test]
fn a_relationship_publication_in_flight_never_projects_the_account_without_its_profile() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 210);
    let password = VaultPassword::new("issue-117-profile-gate");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 211);
    app.profile_authoring()
        .set(
            &pair.local.device,
            crate::ProfileUpdate {
                display_name: hub_core::bounded::BoundedString::new("Ada".to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
            },
            1_000,
        )
        .unwrap();
    let projected_name = |app: &HubApp| {
        app.project_ready_account(pair.local.account_id(), 2_000)
            .unwrap()
            .account
            .profile
            .map(|profile| profile.display_name)
    };
    assert_eq!(projected_name(&app).as_deref(), Some("Ada"));

    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 212);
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
    assert!(matches!(
        app.store()
            .account_views()
            .load_checkpoint_candidate(pair.local.account_id()),
        Err(AccountViewEvidenceStoreError::PublicationInFlight)
    ));
    assert!(
        app.store()
            .account_views()
            .load_current_checkpoint(pair.local.account_id())
            .unwrap()
            .is_none(),
        "the publication's write dropped the stored view"
    );

    // A fresh app holds no earlier projection. Where no view can be had at all, as for an account
    // before its first one, it still projects (without a profile), never fails.
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    crate::account_projection::FAIL_PROJECTION_VIEWS.set(true);
    let viewless = reopened.project_ready_account(pair.local.account_id(), 2_000);
    crate::account_projection::FAIL_PROJECTION_VIEWS.set(false);
    assert!(viewless.unwrap().account.profile.is_none());
    // The name comes from the view folded for reading.
    assert_eq!(projected_name(&reopened).as_deref(), Some("Ada"));
    assert!(
        matches!(
            reopened
                .store()
                .account_views()
                .load_checkpoint_candidate(pair.local.account_id()),
            Err(AccountViewEvidenceStoreError::PublicationInFlight)
        ),
        "the read never removes the publication gate"
    );
}

/// F8: activation's one source of truth is the runtime's waiting set. A marker it recorded as
/// waiting is left; the same marker without that record blocks again.
#[test]
fn a_recorded_waiting_marker_is_the_only_one_activation_leaves() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 12);
    let password = VaultPassword::new("waiting-marker-source-of-truth");
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local_identity(&app, &password, 13);
    let staged = pair.stage_then_lose_governance(app.store(), 14);

    let report = app
        .recover_pending_relationship_publications_for_activation(pair.local.account_id())
        .unwrap();
    assert_eq!(report.deferred, 1);
    assert!(
        app.network_waiting_publications(pair.local.account_id())
            .contains(&staged.packet_id)
    );
    assert!(
        app.store()
            .relationships()
            .publication_waiting(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .is_some(),
        "the first wait is durable"
    );
    app.ensure_no_pending_relationship_publications_for_activation(pair.local.account_id())
        .expect("a recorded waiting marker does not block activation");

    app.set_network_waiting_publications(
        pair.local.account_id(),
        std::collections::BTreeSet::new(),
    );
    assert!(matches!(
        app.ensure_no_pending_relationship_publications_for_activation(pair.local.account_id()),
        Err(crate::RelationshipPublicationActivationRecoveryError::MarkerAppeared { packet_id })
            if packet_id == staged.packet_id
    ));
}

/// F8: a marker outside the recorded waiting set is reported as blocking.
#[test]
fn a_marker_outside_the_waiting_set_blocks_activation() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 12);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    pair.import_sender_governance(app.store());
    let staged = pair.stage(app.store(), 15);
    app.set_network_waiting_publications(
        pair.local.account_id(),
        std::collections::BTreeSet::new(),
    );
    assert_eq!(
        super::first_blocking_for_activation(&app, pair.local.account_id()).unwrap(),
        Some(staged.packet_id)
    );
    app.set_network_waiting_publications(
        pair.local.account_id(),
        std::collections::BTreeSet::from([staged.packet_id]),
    );
    assert_eq!(
        super::first_blocking_for_activation(&app, pair.local.account_id()).unwrap(),
        None
    );
}

/// F9: seven days and three completed online refreshes for the missing peer end a waiting
/// marker with the existing hold.
#[test]
fn a_waiting_marker_ends_after_seven_days_and_three_completed_refreshes() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 170);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 171);
    let now = hub_core::time::unix_now_ms_saturating();
    let store = app.store().relationships();
    store
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - super::WAITING_HOLD_MS,
        )
        .unwrap();
    let today = hub_core::time::utc_day_number(now);
    for day in [today - 2, today - 1, today] {
        store
            .record_peer_refresh_completed(pair.local.account_id(), pair.sender.account_id(), day)
            .unwrap();
    }
    let disposition = RelationshipPublicationRecovery::new(&app)
        .reconcile_one_disposition(pair.local.account_id(), staged.packet_id);
    assert!(
        matches!(
            disposition,
            RelationshipPublicationRecoveryDisposition::Terminal(
                RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled
            )
        ),
        "{disposition:?}"
    );
    assert!(
        app.store()
            .relationships()
            .page_publications(pair.local.account_id(), None, 128)
            .unwrap()
            .records
            .is_empty()
    );
    let evidence = app
        .store()
        .account_views()
        .load_checkpoint_candidate(pair.local.account_id())
        .unwrap();
    assert_eq!(
        evidence
            .reservations()
            .first()
            .unwrap()
            .hold
            .as_ref()
            .unwrap()
            .reason,
        RelationshipPeerHoldReason::AUTHORITY_CHANGED
    );
}

/// F9: a peer that returns before the deadline completes the marker normally.
#[tokio::test]
async fn a_waiting_marker_completes_when_governance_returns_before_the_deadline() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 172);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 173);
    let now = hub_core::time::unix_now_ms_saturating();
    let store = app.store().relationships();
    store
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - super::WAITING_HOLD_MS,
        )
        .unwrap();
    pair.import_sender_governance(app.store());
    for _ in 0..super::WAITING_HOLD_COMPLETED_REFRESHES {
        app.note_peer_governance_refresh_attempt_finished(
            pair.local.account_id(),
            pair.sender.account_id(),
            true,
            true,
        )
        .await;
    }

    assert_eq!(
        RelationshipPublicationRecovery::new(&app)
            .reconcile_one(pair.local.account_id(), staged.packet_id)
            .unwrap(),
        RelationshipPublicationRecoveryOutcome::StagedCompleted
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

/// F9: seven days with only two completed refreshes keeps waiting.
#[test]
fn a_waiting_marker_keeps_waiting_with_two_completed_refreshes() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 174);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 175);
    let now = hub_core::time::unix_now_ms_saturating();
    let store = app.store().relationships();
    store
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - super::WAITING_HOLD_MS,
        )
        .unwrap();
    let today = hub_core::time::utc_day_number(now);
    for day in [today - 1, today] {
        store
            .record_peer_refresh_completed(pair.local.account_id(), pair.sender.account_id(), day)
            .unwrap();
    }
    assert!(matches!(
        RelationshipPublicationRecovery::new(&app)
            .reconcile_one_disposition(pair.local.account_id(), staged.packet_id),
        RelationshipPublicationRecoveryDisposition::Retryable(
            RelationshipPublicationError::PeerGovernanceUnavailable
        )
    ));
    assert!(
        app.store()
            .relationships()
            .page_publications(pair.local.account_id(), None, 128)
            .unwrap()
            .records
            .len()
            == 1
    );
}

/// F9: three completed refreshes in one day keep waiting.
#[test]
fn a_waiting_marker_keeps_waiting_with_three_refreshes_in_one_day() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 176);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 177);
    let now = hub_core::time::unix_now_ms_saturating();
    let store = app.store().relationships();
    store
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - 24 * 60 * 60 * 1_000,
        )
        .unwrap();
    let today = hub_core::time::utc_day_number(now);
    for _ in 0..super::WAITING_HOLD_COMPLETED_REFRESHES {
        store
            .record_peer_refresh_completed(pair.local.account_id(), pair.sender.account_id(), today)
            .unwrap();
    }
    assert_eq!(
        store
            .publication_waiting(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .unwrap()
            .1,
        1,
        "three attempts on one UTC day count once"
    );
    assert!(matches!(
        RelationshipPublicationRecovery::new(&app)
            .reconcile_one_disposition(pair.local.account_id(), staged.packet_id),
        RelationshipPublicationRecoveryDisposition::Retryable(
            RelationshipPublicationError::PeerGovernanceUnavailable
        )
    ));
}

/// F9: after the hold, the friend view a new friend request reads still builds; the hold does
/// not keep the peer's gate or block the request path's view step.
#[test]
fn a_friend_request_view_works_after_the_waiting_hold() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 178);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 179);
    let now = hub_core::time::unix_now_ms_saturating();
    let store = app.store().relationships();
    store
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - super::WAITING_HOLD_MS,
        )
        .unwrap();
    let today = hub_core::time::utc_day_number(now);
    for day in [today - 2, today - 1, today] {
        store
            .record_peer_refresh_completed(pair.local.account_id(), pair.sender.account_id(), day)
            .unwrap();
    }
    assert!(matches!(
        RelationshipPublicationRecovery::new(&app)
            .reconcile_one_disposition(pair.local.account_id(), staged.packet_id),
        RelationshipPublicationRecoveryDisposition::Terminal(_)
    ));

    let (view, _) = app
        .friend_view(pair.local.account_id(), crate::SettleWait::Wait)
        .expect("the held peer no longer blocks the request path's view");
    assert!(view.checkpoint().account_id == pair.local.account_id());
}

/// F9: attempts that all fail, as for an unreachable peer, still count when they had local
/// connectivity. After seven days and three connected failures on distinct days the marker
/// ends with the hold.
#[test]
fn a_waiting_marker_ends_after_seven_days_and_three_unreachable_attempts() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 181);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 182);
    let now = hub_core::time::unix_now_ms_saturating();
    app.store()
        .relationships()
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - super::WAITING_HOLD_MS,
        )
        .unwrap();
    let today = hub_core::time::utc_day_number(now);
    for day in [today - 2, today - 1, today] {
        app.store()
            .relationships()
            .record_peer_refresh_completed(pair.local.account_id(), pair.sender.account_id(), day)
            .unwrap();
    }
    assert!(matches!(
        RelationshipPublicationRecovery::new(&app)
            .reconcile_one_disposition(pair.local.account_id(), staged.packet_id),
        RelationshipPublicationRecoveryDisposition::Terminal(
            RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled
        )
    ));
}

/// F9: three quick failed attempts with no connectivity do not count, even after seven days.
#[tokio::test]
async fn three_quick_attempts_without_connectivity_count_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 187);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 188);
    let now = hub_core::time::unix_now_ms_saturating();
    app.store()
        .relationships()
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - super::WAITING_HOLD_MS,
        )
        .unwrap();
    for _ in 0..super::WAITING_HOLD_COMPLETED_REFRESHES {
        app.note_peer_governance_refresh_attempt_finished(
            pair.local.account_id(),
            pair.sender.account_id(),
            false,
            false,
        )
        .await;
    }
    assert_eq!(
        app.store()
            .relationships()
            .publication_waiting(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .unwrap()
            .1,
        0
    );
    assert!(matches!(
        RelationshipPublicationRecovery::new(&app)
            .reconcile_one_disposition(pair.local.account_id(), staged.packet_id),
        RelationshipPublicationRecoveryDisposition::Retryable(
            RelationshipPublicationError::PeerGovernanceUnavailable
        )
    ));
}

/// F9: three connected failed attempts on one UTC day count once.
#[tokio::test]
async fn three_connected_failed_attempts_on_one_day_count_once() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 189);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 190);
    let now = hub_core::time::unix_now_ms_saturating();
    app.store()
        .relationships()
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - super::WAITING_HOLD_MS,
        )
        .unwrap();
    for _ in 0..super::WAITING_HOLD_COMPLETED_REFRESHES {
        app.note_peer_governance_refresh_attempt_finished(
            pair.local.account_id(),
            pair.sender.account_id(),
            false,
            true,
        )
        .await;
    }
    assert_eq!(
        app.store()
            .relationships()
            .publication_waiting(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .unwrap()
            .1,
        1
    );
}

/// F9 clarification: an offline device never starts an attempt, so it never counts. Seven days
/// with no attempt still waits.
#[test]
fn an_offline_device_with_no_refresh_attempts_does_not_count() {
    let directory = tempfile::tempdir().unwrap();
    let pair = TestPair::new(ACCOUNT_A, ACCOUNT_B, 183);
    let app = HubApp::open(Some(directory.path())).unwrap();
    pair.install_local(&app);
    let staged = pair.stage_then_lose_governance(app.store(), 184);
    let now = hub_core::time::unix_now_ms_saturating();
    let store = app.store().relationships();
    store
        .mark_publication_waiting(
            pair.local.account_id(),
            staged.packet_id,
            now - super::WAITING_HOLD_MS,
        )
        .unwrap();
    assert_eq!(
        store
            .publication_waiting(pair.local.account_id(), staged.packet_id)
            .unwrap()
            .unwrap()
            .1,
        0
    );
    assert!(matches!(
        RelationshipPublicationRecovery::new(&app)
            .reconcile_one_disposition(pair.local.account_id(), staged.packet_id),
        RelationshipPublicationRecoveryDisposition::Retryable(
            RelationshipPublicationError::PeerGovernanceUnavailable
        )
    ));
}
