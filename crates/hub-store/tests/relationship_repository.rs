#![cfg(windows)]

use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
    },
    bounded::{BoundedBytes, BoundedString},
    codec::{decode_canonical_body, encode_canonical_body},
    device_sync::SyncHeads,
    document::RelationshipDocumentIdBody,
    friend::{FRIEND_DECISION_CONTENT_TYPE, FriendDecisionPayload},
    governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::{
        AccountId, DeliveryId, FriendRequestId, GovernanceOpId, IrohEndpointId, ManifestId,
        PacketId, PairingSessionId, RelationshipEventId,
    },
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{
        DeviceManifest, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    receipt::{Receipt, ReceiptUnsigned},
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRemoved,
        RelationshipEventIdBody, RelationshipEventUnsigned, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecords, RelationshipGovernanceEvidence,
        RelationshipPublicationState, RelationshipStaging, RelationshipStagingHashBody,
        derive_relationship_staging_hash,
    },
    relationship_store::{
        RelationshipLaneQuarantineState, RelationshipLaneReductionOutcome, RelationshipPeerHold,
        RelationshipPeerHoldReason, RelationshipPeerSafetyGate, RelationshipQuarantineEntry,
        RelationshipQuarantineFrontier, RelationshipQuarantineSetHashBody,
        derive_relationship_quarantine_set_hash,
    },
    wire::{
        ContentType, DocumentKind, FriendDecisionKind, PacketKind, PairingMode, PairingNonce,
        PayloadClass, ReceiptStatus, RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PacketMetadata, PairingExporterSecret, VaultRecord, VerifiedPacket, VerifiedReceipt,
    create_pairing_authorization_proposal, decrypt_verified_packet, encrypt_packet,
    encrypt_packet_with_nonce, open_pairing_bootstrap, seal_pairing_bootstrap,
    verify_receipt_for_manifest,
};
use hub_store::{
    AccountViewCheckpointStoreError, DocumentDescriptor, InboxReceiveContext, InboxReceiveKind,
    InboxStoreError, PairedIdentity, PairingBootstrapStoreError, PeerGovernanceSnapshot,
    RelationshipStoreError, SenderSelector, StagedRelationshipPublication, Store,
    UntrustedAccountViewEvidence,
};
use hub_viewbase::{
    AccountReducerInput, CompleteGovernance, DocumentCatalog, ManifestCatalog,
    PrivateRelationshipPolicyInput, RelationshipDirectionInput, RelationshipDirectionQuarantine,
    RelationshipDocumentBaseline, RelationshipLaneInput, RelationshipLaneQuarantine,
    RelationshipLaneReduction, RelationshipLaneSelector, RelationshipPairInput,
    ValidatedAccountViewCheckpoint, ValidatedRelationshipDocumentPublication, build_account_view,
    prepare_account_view_checkpoint, prepare_relationship_document_publication,
    project_account_relationship, reduce_account, reduce_private_relationship_policies,
    reduce_relationship_direction, reduce_relationship_lane, reduce_relationship_pair,
    validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTableMetadata, TableDefinition};

use hub_store as store_api;
#[path = "support/relationship_repository.rs"]
mod signed_fixture;
use signed_fixture::*;

#[test]
fn linear_lane_append_is_idempotent_durable_and_usage_accounted() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let second = fixture.event(2, Some(id(&first)), 2);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();

    let first_reduction = fixture.reduce(std::slice::from_ref(&first));
    let first_outcome = store
        .relationships()
        .append_verified_lane(fixture.account(), &first_reduction)
        .unwrap();
    assert_eq!(first_outcome.inserted_events, 1);
    assert!(first_outcome.created_peer_reservation);

    let complete = fixture.reduce(&[second.clone(), first.clone()]);
    let second_outcome = store
        .relationships()
        .append_verified_lane(fixture.account(), &complete)
        .unwrap();
    assert_eq!(second_outcome.inserted_events, 1);
    assert!(!second_outcome.created_peer_reservation);
    let repeated = store
        .relationships()
        .append_verified_lane(fixture.account(), &complete)
        .unwrap();
    assert_eq!(repeated.inserted_events, 0);
    assert!(!repeated.created_peer_reservation);

    let lane = store
        .relationships()
        .load_lane(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(lane.events.len(), 2);
    assert_eq!(
        lane.reduction.outcome,
        RelationshipLaneReductionOutcome::LINEAR
    );
    assert_eq!(lane.reduction.common_seq, 2);
    assert_eq!(lane.reduction.common_head, Some(id(&second)));
    assert_eq!(lane.reduction.raw_heads.as_slice(), &[id(&second)]);
    let usage = store.relationships().usage(fixture.account()).unwrap();
    assert_eq!(usage.event_count, 2);
    assert!(usage.event_bytes > 0);
    assert_eq!(usage.peer_reservation_count, 1);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .unwrap(),
        lane
    );
    assert_eq!(
        reopened.relationships().usage(fixture.account()).unwrap(),
        usage
    );
}

#[test]
fn authored_relationship_publication_is_atomic_restart_safe_and_idempotent() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let authorize = fixture.initial_sender_governance.as_slice()[0].clone();
    store.governance().append(&authorize, &[]).unwrap();
    let event =
        fixture.event_with_manifest(fixture.initial_sender_manifest.manifest_id, 1, None, 3);
    let reduction =
        fixture.reduce_with_governance(&fixture.initial_governance, std::slice::from_ref(&event));
    let records = vec![RelationshipDocumentRecord::relationship_event(&event).unwrap()];

    let first = store
        .relationships()
        .publish_authored_relationship(
            fixture.account(),
            event.unsigned.event_id,
            &reduction,
            &records,
        )
        .unwrap();
    let second = store
        .relationships()
        .publish_authored_relationship(
            fixture.account(),
            event.unsigned.event_id,
            &reduction,
            &records,
        )
        .unwrap();

    assert_eq!(first.target_event_id, event.unsigned.event_id);
    assert_eq!(second.document.revision, first.document.revision);
    assert_eq!(
        store
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .unwrap()
            .events,
        vec![event.clone()]
    );
    assert!(
        store
            .account_views()
            .load_current_checkpoint(fixture.account())
            .unwrap()
            .is_none()
    );

    drop(store);
    let reopened = Store::open(Some(temp.path())).unwrap();
    let lane = reopened
        .relationships()
        .load_lane(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(lane.events, vec![event]);
    assert_eq!(
        reopened
            .relationships()
            .usage(fixture.account())
            .unwrap()
            .event_count,
        1
    );
}

#[test]
fn pairing_catch_up_blocks_authored_relationship_before_mutation() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let authorization = fixture.initial_sender_governance.as_slice()[0].clone();
    let target = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[94; 32], [95; 32], [96; 32]],
            index: 0,
        },
    )
    .unwrap();
    let target_endpoint_secret = IrohEndpointSecret::from_bytes([90; 32]);
    let source_endpoint_id = fixture
        .initial_sender_manifest
        .id_body
        .active_devices
        .as_slice()[0]
        .iroh_endpoint_id;
    let session_id = PairingSessionId::from_bytes([90; 16]);
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(
            &(fixture.initial_sender_manifest.clone()),
        )
        .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(
            fixture.initial_sender_governance.as_slice().to_vec(),
        )
        .unwrap(),
        checkpoint: None,
    };
    let transcript = PairingPreAuthorizationTranscript {
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 300_000,
            initiator_endpoint_id: target_endpoint_secret.endpoint_id(),
            initiator_device_id: target.device_id(),
            proposed_device_generation: target.generation(),
            signing_public_key: target.signing_key().public_key(),
            encryption_public_key: target.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4041".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([91; 32]),
        },
        challenge: PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: fixture.account(),
            approver_endpoint_id: source_endpoint_id,
            approver_device_id: fixture.device.device_id(),
            approver_device_generation: fixture.device.generation(),
            approver_manifest_id: fixture.initial_sender_manifest.manifest_id,
            approver_encryption_public_key: fixture.device.encryption_key().public_key(),
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([92; 32]),
            manifest_authority:
                hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_pairing(
                    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                    session_id,
                    fixture.device.device_id(),
                    fixture.device.generation(),
                    hub_core::wire::Ed25519Signature::from_bytes([93; 64]),
                )
                .unwrap(),

            ext: Default::default(),
        },
    };
    let proposal = create_pairing_authorization_proposal(&target, &transcript, None).unwrap();
    let paired_authorization = fixture
        .root
        .authorize_pending_device(
            &target,
            proposal.stable_device_proof.unsigned.iroh_endpoint_id,
            refs([authorization.unsigned.governance_op_id]),
            1,
        )
        .unwrap();
    let pairing_governance = vec![authorization.clone(), paired_authorization.clone()];
    let pairing_manifest = validate_complete_governance(fixture.account(), &pairing_governance)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let bundle = PairingBootstrapBundle {
        ext: Default::default(),
        version: WireVersion::new(),
        session_id,
        transcript_digest: proposal.transcript_digest,
        authorization_operation_id: paired_authorization.unsigned.governance_op_id,
        authorization_operation: paired_authorization,
        source_device_id: fixture.device.device_id(),
        source_device_generation: fixture.device.generation(),
        source_endpoint_id,
        source_route: None,
        manifest: hub_core::codec::CanonicalBytes::from_value(&(pairing_manifest.clone()))
            .expect("canonical manifest fixture"),
        account_route: None,
        catch_up: PairingBootstrapCatchUpPlan {
            governance_heads: pairing_manifest.id_body.governance_heads.clone(),
            governance_page_records: 512,
            document_catalog_page_records: 256,
            require_complete_governance: true,
            require_complete_document_catalog: true,
        },
        document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
    };
    let vault = VaultRecord::seal_device_windows(
        fixture.account(),
        &target,
        &target_endpoint_secret,
        &mut ScriptEntropy::new(),
    )
    .unwrap();
    let paired = PairedIdentity::new(vault, transcript.clone(), proposal).unwrap();
    store
        .begin_pairing_attempt(paired.transcript().offer.session_id)
        .unwrap();
    store.bind_pairing_attempt(&paired).unwrap();
    store.stage_paired_identity(&paired).unwrap();
    let session = PairingSessionSecret::from_bytes([94; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([95; 32]).unwrap();
    let envelope = seal_pairing_bootstrap(
        &session,
        &exporter,
        &transcript,
        &bundle,
        &mut ScriptEntropy::new(),
    )
    .unwrap();
    let opened = open_pairing_bootstrap(
        target.encryption_key(),
        &session,
        &exporter,
        &transcript,
        &envelope,
    )
    .unwrap();
    store
        .pairing_bootstraps()
        .install_opened_for_pending_identity(&opened, &pairing_governance)
        .unwrap();
    let event =
        fixture.event_with_manifest(fixture.initial_sender_manifest.manifest_id, 1, None, 93);
    let reduction =
        fixture.reduce_with_governance(&fixture.initial_governance, std::slice::from_ref(&event));
    let records = vec![RelationshipDocumentRecord::relationship_event(&event).unwrap()];

    assert!(matches!(
        store.relationships().publish_authored_relationship(
            fixture.account(),
            event.unsigned.event_id,
            &reduction,
            &records,
        ),
        Err(RelationshipStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterCatchingUp
        ))
    ));
    assert!(
        store
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .is_none()
    );
}

#[test]
fn authored_relationship_publication_rejects_governance_race_atomically() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let authorize = fixture.initial_sender_governance.as_slice()[0].clone();
    store.governance().append(&authorize, &[]).unwrap();
    let event =
        fixture.event_with_manifest(fixture.initial_sender_manifest.manifest_id, 1, None, 4);
    let reduction =
        fixture.reduce_with_governance(&fixture.initial_governance, std::slice::from_ref(&event));
    let next = fixture
        .sender_governance
        .as_slice()
        .iter()
        .find(|operation| {
            operation.unsigned.governance_op_id != authorize.unsigned.governance_op_id
        })
        .unwrap()
        .clone();
    store
        .governance()
        .append(&next, &[authorize.unsigned.governance_op_id])
        .unwrap();
    let records = vec![RelationshipDocumentRecord::relationship_event(&event).unwrap()];

    assert!(matches!(
        store.relationships().publish_authored_relationship(
            fixture.account(),
            event.unsigned.event_id,
            &reduction,
            &records,
        ),
        Err(RelationshipStoreError::PublicationCasConflict)
    ));
    assert!(
        store
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.account())
            .unwrap()
            .event_count,
        0
    );
}

#[test]
fn authored_relationship_and_outbox_enqueue_commit_together() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let authorize = fixture.initial_sender_governance.as_slice()[0].clone();
    store.governance().append(&authorize, &[]).unwrap();
    let event =
        fixture.event_with_manifest(fixture.initial_sender_manifest.manifest_id, 1, None, 5);
    let reduction =
        fixture.reduce_with_governance(&fixture.initial_governance, std::slice::from_ref(&event));
    let records = vec![RelationshipDocumentRecord::relationship_event(&event).unwrap()];
    let sender = SenderSelector {
        account_id: fixture.account(),
        device_id: fixture.device.device_id(),
        device_generation: fixture.device.generation(),
    };

    let queued = store
        .outbox()
        .enqueue_new_with_authored_relationship(
            sender,
            fixture.peer,
            &mut PatternEntropy(70),
            |allocation, entropy| {
                let envelope = encrypt_packet_with_nonce(
                    &fixture.device,
                    &fixture.initial_sender_manifest,
                    &fixture.peer_manifest,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 3_000,
                        expires_at_ms: None,
                        kind: PacketKind::FRIEND_DECISION,
                        content_type: ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned())
                            .unwrap(),
                        schema_version: 2,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    b"atomic authored packet",
                    entropy,
                )?;
                Ok((envelope, b"atomic authored source".to_vec()))
            },
            fixture.account(),
            event.unsigned.event_id,
            &reduction,
            &records,
        )
        .unwrap();

    assert_eq!(queued.envelope.from_account, fixture.account());
    assert_eq!(store.outbox().pending_due(3_000, 10).unwrap().len(), 1);
    assert_eq!(
        store
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .unwrap()
            .events,
        vec![event]
    );
}

#[test]
fn authored_relationship_failure_rolls_back_outbox_allocation() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let authorize = fixture.initial_sender_governance.as_slice()[0].clone();
    store.governance().append(&authorize, &[]).unwrap();
    let event =
        fixture.event_with_manifest(fixture.initial_sender_manifest.manifest_id, 1, None, 6);
    let reduction =
        fixture.reduce_with_governance(&fixture.initial_governance, std::slice::from_ref(&event));
    let next = fixture
        .sender_governance
        .as_slice()
        .iter()
        .find(|operation| {
            operation.unsigned.governance_op_id != authorize.unsigned.governance_op_id
        })
        .unwrap()
        .clone();
    store
        .governance()
        .append(&next, &[authorize.unsigned.governance_op_id])
        .unwrap();
    let records = vec![RelationshipDocumentRecord::relationship_event(&event).unwrap()];
    let sender = SenderSelector {
        account_id: fixture.account(),
        device_id: fixture.device.device_id(),
        device_generation: fixture.device.generation(),
    };

    let result = store.outbox().enqueue_new_with_authored_relationship(
        sender,
        fixture.peer,
        &mut PatternEntropy(80),
        |allocation, entropy| {
            let envelope = encrypt_packet_with_nonce(
                &fixture.device,
                &fixture.initial_sender_manifest,
                &fixture.peer_manifest,
                PacketMetadata {
                    delivery_id: allocation.delivery_id,
                    delivery_revision: allocation.delivery_revision,
                    packet_seq: allocation.packet_seq,
                    created_at_ms: 4_000,
                    expires_at_ms: None,
                    kind: PacketKind::FRIEND_DECISION,
                    content_type: ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned())
                        .unwrap(),
                    schema_version: 2,
                    payload_class: PayloadClass::INLINE,
                },
                allocation.nonce,
                b"must roll back",
                entropy,
            )?;
            Ok((envelope, b"must roll back source".to_vec()))
        },
        fixture.account(),
        event.unsigned.event_id,
        &reduction,
        &records,
    );

    assert!(matches!(
        result,
        Err(hub_store::OutboxStoreError::Relationship(
            RelationshipStoreError::PublicationCasConflict
        ))
    ));
    assert!(store.outbox().pending_due(u64::MAX, 10).unwrap().is_empty());
    assert!(
        store
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .is_none()
    );
}

#[test]
fn fork_candidates_are_preserved_and_arrival_order_converges() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 10);
    let left = fixture.event(2, Some(id(&first)), 11);
    let right = fixture.event(2, Some(id(&first)), 12);
    let orders = [
        vec![right.clone(), first.clone(), left.clone()],
        vec![left.clone(), right.clone(), first.clone()],
    ];
    let mut snapshots = Vec::new();
    for order in orders {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let reduction = fixture.reduce(&order);
        assert_eq!(reduction.verified_events().len(), 3);
        store
            .relationships()
            .append_verified_lane(fixture.account(), &reduction)
            .unwrap();
        let snapshot = store
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .unwrap();
        assert_eq!(
            snapshot.reduction.outcome,
            RelationshipLaneReductionOutcome::FORKED
        );
        assert_eq!(snapshot.reduction.common_seq, 1);
        assert_eq!(snapshot.reduction.common_head, Some(id(&first)));
        assert_eq!(snapshot.reduction.raw_heads.len(), 2);
        snapshots.push(snapshot);
    }
    assert_eq!(snapshots[0], snapshots[1]);
}

#[test]
fn gapped_lane_is_durable_but_invalid_or_stale_capabilities_cannot_mutate() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 20);
    let gap = fixture.event(3, Some(RelationshipEventId::from_bytes([99; 32])), 21);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let gapped = fixture.reduce(&[gap.clone(), first.clone()]);
    store
        .relationships()
        .append_verified_lane(fixture.account(), &gapped)
        .unwrap();
    let before = store.relationships().usage(fixture.account()).unwrap();
    let snapshot = store
        .relationships()
        .load_lane(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(
        snapshot.reduction.outcome,
        RelationshipLaneReductionOutcome::GAPPED
    );

    let stale = fixture.reduce(std::slice::from_ref(&first));
    assert!(matches!(
        store
            .relationships()
            .append_verified_lane(fixture.account(), &stale),
        Err(RelationshipStoreError::StaleLaneReduction)
    ));
    let mut invalid = first;
    invalid.device_signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    let rejected = fixture.reduce(&[invalid]);
    assert!(rejected.verified_events().is_empty());
    assert!(matches!(
        store
            .relationships()
            .append_verified_lane(fixture.account(), &rejected),
        Err(RelationshipStoreError::EmptyLane)
    ));
    assert_eq!(
        store.relationships().usage(fixture.account()).unwrap(),
        before
    );
}

#[test]
fn changed_manifest_anchor_is_persisted_as_gapped_not_linear() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 25);
    let changed =
        fixture.event_with_manifest(fixture.alternate_manifest_id, 2, Some(id(&first)), 26);
    let reduction = fixture.reduce(&[first.clone(), changed.clone()]);
    assert_eq!(reduction.verified_events().len(), 2);
    assert_eq!(reduction.accepted().len(), 1);
    assert_eq!(id(&reduction.accepted()[0]), id(&first));

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .append_verified_lane(fixture.account(), &reduction)
        .unwrap();
    let snapshot = store
        .relationships()
        .load_lane(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(
        snapshot.reduction.outcome,
        RelationshipLaneReductionOutcome::GAPPED
    );
    assert_eq!(snapshot.reduction.common_seq, 1);
    assert_eq!(snapshot.reduction.common_head, Some(id(&first)));
    assert_eq!(snapshot.reduction.raw_heads.len(), 2);
    drop(store);
    Store::open(Some(temp.path())).unwrap();
}

#[test]
fn verified_relationship_receive_stages_receipt_gate_and_restart_atomically() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 31);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (packet, _plaintext) = fixture.relationship_packet(&event, 1, 32);
    let staging = fixture.staging(&packet, &event);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.peer,
            fixture.account(),
            fixture.sender_governance.as_slice(),
        )
        .unwrap();
    let authority_guard = fixture.authority_guard(&store);

    let first = store
        .relationships()
        .receive_staged_relationship_with_authority_guard(
            &packet,
            &authority_guard,
            &staging,
            &reduction,
            |context| Ok(fixture.verified_receipt(context)),
        )
        .unwrap();
    assert_eq!(first.kind, InboxReceiveKind::NewDelivery);
    let frontier = store
        .relationships()
        .quarantine_frontier(fixture.peer)
        .unwrap();
    assert_eq!(frontier.revision, 1);
    assert_eq!(frontier.peer_gate_count, 1);
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        1
    );

    let stale_event = fixture.event(1, None, 99);
    let stale_reduction = fixture.reduce(std::slice::from_ref(&stale_event));
    let duplicate = store
        .relationships()
        .receive_staged_relationship(&packet, &staging, &stale_reduction, |_| {
            panic!("exact packet replay must reuse its persisted receipt")
        })
        .unwrap();
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        frontier
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        frontier
    );
    assert_eq!(
        reopened
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .staging_count,
        1
    );
    assert_eq!(
        reopened
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        Some(first.receipt)
    );
    assert!(
        reopened
            .relationships()
            .load_staged_publication(fixture.peer, packet.envelope().packet_id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn absent_request_guard_rejects_concurrent_first_frontier_without_effects() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 33);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (packet, _plaintext) = fixture.relationship_packet(&event, 1, 34);
    let staging = fixture.staging(&packet, &event);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let authority_guard = fixture.authority_guard(&store);
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.peer,
            fixture.account(),
            fixture.sender_governance.as_slice(),
        )
        .unwrap();
    let frontier_before = store
        .relationships()
        .quarantine_frontier(fixture.peer)
        .unwrap();

    let error = store
        .relationships()
        .receive_staged_relationship_with_authority_guard(
            &packet,
            &authority_guard,
            &staging,
            &reduction,
            |_| panic!("changed absent authority must not build a receipt"),
        )
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::SenderAuthorityChanged));
    assert_eq!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert!(
        store
            .relationships()
            .load_staged_publication(fixture.peer, packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.relationships().usage(fixture.peer).unwrap(),
        Default::default()
    );
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        frontier_before
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert!(
        reopened
            .relationships()
            .load_staged_publication(fixture.peer, packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reopened.relationships().usage(fixture.peer).unwrap(),
        Default::default()
    );
    assert_eq!(
        reopened
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        frontier_before
    );
}

#[test]
fn relationship_decision_guard_rejects_revoke_before_receive_without_effects() {
    let fixture = Fixture::new();
    let request = fixture.event(1, None, 35);
    let decision = fixture.decision_event(&request, 36);
    let reduction = fixture.reduce_decision(&decision);
    let (packet, _plaintext) = fixture.decision_packet(&request, &decision, 1, 37);
    let staging = fixture.decision_staging(&packet, &decision);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.account(),
            fixture.peer,
            std::slice::from_ref(&fixture.peer_authorize),
        )
        .unwrap();
    let authority_guard = store
        .peer_governance()
        .snapshot_with_guard(fixture.account(), fixture.peer)
        .unwrap()
        .1;
    let revoked = fixture.governance_after_peer_revoke();
    store
        .peer_governance()
        .merge_verified_closure(fixture.account(), fixture.peer, &revoked)
        .unwrap();
    let frontier_before = store
        .relationships()
        .quarantine_frontier(fixture.account())
        .unwrap();

    let error = store
        .relationships()
        .receive_staged_relationship_with_authority_guard(
            &packet,
            &authority_guard,
            &staging,
            &reduction,
            |_| panic!("revoked decision authority must not build a receipt"),
        )
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::SenderAuthorityChanged));
    assert_eq!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert!(
        store
            .relationships()
            .load_staged_publication(fixture.account(), packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.relationships().usage(fixture.account()).unwrap(),
        Default::default()
    );
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.account())
            .unwrap(),
        frontier_before
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert!(
        reopened
            .relationships()
            .load_staged_publication(fixture.account(), packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reopened.relationships().usage(fixture.account()).unwrap(),
        Default::default()
    );
    assert_eq!(
        reopened
            .relationships()
            .quarantine_frontier(fixture.account())
            .unwrap(),
        frontier_before
    );
}

#[test]
fn staged_relationship_publishes_document_and_lane_atomically() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 41);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (packet, _plaintext) = fixture.relationship_packet(&event, 1, 42);
    let staging = fixture.staging(&packet, &event);
    let packet_id = packet.envelope().packet_id;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.peer,
            fixture.account(),
            fixture.sender_governance.as_slice(),
        )
        .unwrap();
    store
        .relationships()
        .receive_staged_relationship(&packet, &staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();

    let candidate = store
        .relationships()
        .load_staged_publication(fixture.peer, packet_id)
        .unwrap()
        .unwrap();
    assert!(candidate.document.is_none());
    let publication = prepare_relationship_document_publication(
        staging.relationship_descriptor.clone(),
        None,
        staging.records.as_slice(),
    )
    .unwrap();
    let published = store
        .relationships()
        .publish_staged_relationship(&candidate, &reduction, &publication)
        .unwrap();
    assert_eq!(
        published.marker.state,
        RelationshipPublicationState::PUBLISHED
    );
    assert_eq!(published.marker.published_document_revision, 1);
    assert_eq!(published.document.revision, 1);
    let view_candidate = store
        .account_views()
        .load_publication_candidate(fixture.peer, packet_id)
        .unwrap();
    assert_eq!(view_candidate.publication(), Some(&published.marker));
    assert_eq!(view_candidate.documents().len(), 1);
    assert_eq!(view_candidate.peer_governance().len(), 1);
    assert_eq!(view_candidate.reservations().len(), 1);
    assert_eq!(view_candidate.quarantine_frontier().peer_gate_count, 1);
    assert_eq!(view_candidate.reservations()[0].publication_gate_count, 1);
    assert!(
        store
            .relationships()
            .load_staged_publication(fixture.peer, packet_id)
            .is_err()
    );
    let usage = store.relationships().usage(fixture.peer).unwrap();
    assert_eq!(usage.event_count, 1);
    assert_eq!(usage.materialized_document_count, 1);
    assert_eq!(usage.record_count, 1);
    assert_eq!(usage.staging_count, 0);
    let frontier = store
        .relationships()
        .quarantine_frontier(fixture.peer)
        .unwrap();
    assert_eq!(frontier.peer_gate_count, 1);
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).unwrap();
    let read = database.begin_read().unwrap();
    assert_eq!(
        read.open_table(TableDefinition::<&[u8], &[u8]>::new(
            "peer_governance_frontier",
        ))
        .unwrap()
        .len()
        .unwrap(),
        1
    );
    assert!(
        read.open_table(TableDefinition::<&[u8], &[u8]>::new(
            "peer_governance_evidence",
        ))
        .unwrap()
        .len()
        .unwrap()
            > 0
    );
    drop(read);
    drop(database);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let recovered = reopened
        .relationships()
        .load_published_publication(fixture.peer, packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.marker, published.marker);
    assert_eq!(recovered.document, published.document);
    assert_eq!(recovered.frontier.peer_gate_count, 1);
    let usage = reopened.relationships().usage(fixture.peer).unwrap();
    assert_eq!(usage.materialized_document_count, 1);
    assert_eq!(usage.record_count, 1);
    assert_eq!(usage.staging_count, 0);
}

#[test]
fn validated_account_view_checkpoint_releases_publication_gate_and_survives_restart() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.persist_account_view_evidence(&store, true);
    let (event, reduction, packet_id) = fixture.publish_staged_relationship(&store, 141);
    let candidate = store
        .account_views()
        .load_publication_candidate(fixture.peer, packet_id)
        .unwrap();
    let checkpoint = fixture.validated_checkpoint(&candidate, &reduction);
    let gated_frontier = candidate.quarantine_frontier().clone();
    assert_eq!(gated_frontier.peer_gate_count, 1);
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        1
    );

    store
        .account_views()
        .publish_validated_checkpoint(&candidate, &checkpoint)
        .unwrap();

    assert!(
        store
            .relationships()
            .load_published_publication(fixture.peer, packet_id)
            .unwrap()
            .is_none()
    );
    let released_frontier = store
        .relationships()
        .quarantine_frontier(fixture.peer)
        .unwrap();
    assert_eq!(released_frontier.revision, gated_frontier.revision + 1);
    assert_eq!(released_frontier.peer_gate_count, 0);
    assert_eq!(released_frontier.lane_count, 0);
    assert_eq!(released_frontier.selector_count, 0);
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        0
    );
    assert!(
        store
            .account_views()
            .load_publication_candidate(fixture.peer, packet_id)
            .is_err()
    );
    let expected = checkpoint.checkpoint().clone();
    let path = store.database_path();
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        released_frontier
    );
    assert_eq!(
        reopened
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        0
    );
    assert_eq!(
        reopened
            .account_views()
            .load_current_checkpoint(fixture.peer)
            .unwrap(),
        Some(expected.clone())
    );
    drop(reopened);

    let database = redb::Database::open(&path).unwrap();
    let read = database.begin_read().unwrap();
    let checkpoints = read
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "account_view_checkpoints",
        ))
        .unwrap();
    let stored = checkpoints
        .get(fixture.peer.as_bytes().as_slice())
        .unwrap()
        .unwrap();
    let decoded = decode_canonical_body::<AccountViewCheckpoint>(stored.value()).unwrap();
    assert_eq!(decoded, expected);
    drop(stored);
    drop(checkpoints);
    assert_eq!(decoded.snapshot.id_body.relationship_heads.len(), 1);
    assert_eq!(
        decoded.snapshot.id_body.relationship_heads.as_slice()[0].event_id,
        event.unsigned.event_id
    );
    drop(read);
    drop(database);

    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    let mut checkpoints = write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "account_view_checkpoints",
        ))
        .unwrap();
    let mut corrupt = encode_canonical_body(&expected).unwrap();
    *corrupt.last_mut().unwrap() ^= 1;
    checkpoints
        .insert(fixture.peer.as_bytes().as_slice(), corrupt.as_slice())
        .unwrap();
    drop(checkpoints);
    write.commit().unwrap();
    drop(database);
    // The stored checkpoint is derived: the deferred audit drops the corrupt one, and the next read
    // rebuilds the view.
    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(reopened.run_deferred_audits().iter().any(|finding| {
        finding.table == "account_views" && finding.state == hub_store::StoreTableState::Repaired
    }));
    assert_eq!(
        reopened
            .account_views()
            .load_current_checkpoint(fixture.peer)
            .unwrap(),
        None
    );
}

#[test]
fn stale_manifest_candidate_keeps_publication_marker_and_gate() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.persist_account_view_evidence(&store, false);
    // Staging under the full governance would already trust the alternate manifest below.
    let (reduction, packet_id) = fixture.publish_initially_staged_relationship(&store, 142);
    let candidate = store
        .account_views()
        .load_publication_candidate(fixture.peer, packet_id)
        .unwrap();
    let checkpoint = fixture.validated_checkpoint(&candidate, &reduction);
    let gated_frontier = candidate.quarantine_frontier().clone();

    store
        .manifests()
        .put_trusted(
            &fixture
                .catalog
                .validated_manifest(fixture.alternate_manifest_id)
                .unwrap(),
        )
        .unwrap();
    assert!(matches!(
        store
            .account_views()
            .publish_validated_checkpoint(&candidate, &checkpoint),
        Err(AccountViewCheckpointStoreError::CandidateChanged)
    ));

    assert!(
        store
            .relationships()
            .load_published_publication(fixture.peer, packet_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        gated_frontier
    );
    assert_eq!(gated_frontier.peer_gate_count, 1);
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        1
    );
}

#[test]
fn terminate_published_with_authority_hold_is_atomic_and_survives_restart() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (_event, _reduction, packet_id) = fixture.publish_staged_relationship(&store, 143);
    let published = store
        .relationships()
        .load_published_publication(fixture.peer, packet_id)
        .unwrap()
        .unwrap();
    let gated_frontier = published.frontier.clone();
    assert_eq!(gated_frontier.peer_gate_count, 1);
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        1
    );

    assert!(
        store
            .relationships()
            .terminate_published_with_hold(
                &published.marker,
                RelationshipPeerHoldReason::AUTHORITY_CHANGED,
            )
            .unwrap()
    );

    let hold = RelationshipPeerHold::new(
        fixture.peer,
        published.marker.document_id,
        fixture.account(),
        RelationshipPeerHoldReason::AUTHORITY_CHANGED,
    )
    .unwrap();
    let gate = RelationshipPeerSafetyGate::new(
        fixture.peer,
        published.marker.document_id,
        fixture.account(),
        0,
        Some(hold),
    )
    .unwrap();
    let hash_body = RelationshipQuarantineSetHashBody::from_entries(
        fixture.peer,
        vec![RelationshipQuarantineEntry::peer_gate(gate)],
    )
    .unwrap();
    let expected_frontier = RelationshipQuarantineFrontier::new(
        fixture.peer,
        gated_frontier.revision + 1,
        derive_relationship_quarantine_set_hash(&hash_body).unwrap(),
        0,
        0,
        1,
    )
    .unwrap();
    assert!(
        store
            .relationships()
            .load_published_publication(fixture.peer, packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        expected_frontier
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        0
    );
    assert!(
        !store
            .relationships()
            .terminate_publication_with_hold(
                &published.marker,
                RelationshipPeerHoldReason::AUTHORITY_CHANGED,
            )
            .unwrap()
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(
        reopened
            .relationships()
            .load_published_publication(fixture.peer, packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reopened
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        expected_frontier
    );
    assert_eq!(
        reopened
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        0
    );
}

#[test]
fn publication_page_is_bounded_ordered_and_account_scoped() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut expected = Vec::new();
    for marker in [151, 152, 153] {
        expected.push(fixture.stage_relationship(&store, marker).packet_id);
    }
    let request = fixture.event(1, None, 154);
    let decision = fixture.decision_event(&request, 155);
    let reduction = fixture.reduce_decision(&decision);
    let (packet, _plaintext) = fixture.decision_packet(&request, &decision, 1, 155);
    let staging = fixture.decision_staging(&packet, &decision);
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.account(),
            fixture.peer,
            std::slice::from_ref(&fixture.peer_authorize),
        )
        .unwrap();
    store
        .relationships()
        .receive_staged_relationship(&packet, &staging, &reduction, |context| {
            Ok(fixture.verified_local_receipt(context))
        })
        .unwrap();

    assert!(matches!(
        store
            .relationships()
            .page_publications(fixture.peer, None, 0),
        Err(RelationshipStoreError::InvalidPageRequest)
    ));
    assert!(matches!(
        store
            .relationships()
            .page_publications(fixture.peer, None, 129),
        Err(RelationshipStoreError::InvalidPageRequest)
    ));
    let first = store
        .relationships()
        .page_publications(fixture.peer, None, 2)
        .unwrap();
    assert_eq!(first.records.len(), 2);
    assert!(
        first
            .records
            .iter()
            .all(|record| record.marker.local_account == fixture.peer
                && record.packet_id == record.marker.packet_id
                && record.state == RelationshipPublicationState::STAGED)
    );
    assert!(first.records[0].packet_id < first.records[1].packet_id);
    let cursor = first.next_cursor.expect("continuation");
    let second = store
        .relationships()
        .page_publications(fixture.peer, Some(cursor), 2)
        .unwrap();
    assert_eq!(second.records.len(), 1);
    assert!(second.next_cursor.is_none());
    let mut seen = first
        .records
        .into_iter()
        .chain(second.records)
        .map(|record| record.packet_id)
        .collect::<Vec<_>>();
    seen.sort();
    expected.sort();
    assert_eq!(seen, expected);
    let foreign = store
        .relationships()
        .page_publications(fixture.account(), None, 128)
        .unwrap();
    assert_eq!(foreign.records.len(), 1);
    assert_eq!(foreign.records[0].packet_id, packet.envelope().packet_id);
}

#[test]
fn corrupt_publication_marker_fails_startup_audit() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let staged = fixture.stage_relationship(&store, 160);
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    let key = [
        fixture.peer.as_bytes().as_slice(),
        staged.packet_id.as_bytes().as_slice(),
    ]
    .concat();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "relationship_publication",
        ))
        .unwrap()
        .insert(key.as_slice(), [255_u8].as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(
        Store::open(Some(temp.path()))
            .unwrap()
            .run_deferred_audits()
            .iter()
            .any(|finding| finding.state == hub_store::StoreTableState::Degraded)
    );
}

#[test]
fn terminate_staged_publication_installs_hold_retires_rows_and_releases_gate() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let staged = fixture.stage_relationship(&store, 156);
    let usage_before = store.relationships().usage(fixture.peer).unwrap();
    assert_eq!(usage_before.active_publication_count, 1);
    assert_eq!(usage_before.staging_count, 1);

    assert!(store
        .relationships()
        .terminate_publication_with_hold(
            &staged,
            RelationshipPeerHoldReason::AUTHORITY_CHANGED,
        )
        .unwrap());
    assert!(
        store
            .relationships()
            .load_staged_publication(fixture.peer, staged.packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .relationships()
            .page_publications(fixture.peer, None, 128)
            .unwrap()
            .records
            .is_empty()
    );
    let usage_after = store.relationships().usage(fixture.peer).unwrap();
    assert_eq!(usage_after.active_publication_count, 0);
    assert_eq!(usage_after.staging_count, 0);
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap()
            .peer_gate_count,
        1
    );
    assert!(!store
        .relationships()
        .terminate_publication_with_hold(
            &staged,
            RelationshipPeerHoldReason::AUTHORITY_CHANGED,
        )
        .unwrap());
}

#[test]
fn terminal_holds_decrement_each_shared_reservation_gate_once() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let first = fixture.stage_relationship(&store, 158);
    let second = fixture.stage_relationship(&store, 159);
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        2
    );

    assert!(
        store
            .relationships()
            .terminate_publication_with_hold(&first, RelationshipPeerHoldReason::AUTHORITY_CHANGED,)
            .unwrap()
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        1
    );
    drop(store);

    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        store
            .relationships()
            .page_publications(fixture.peer, None, 128)
            .unwrap()
            .records
            .len(),
        1
    );
    assert!(store
        .relationships()
        .terminate_publication_with_hold(
            &second,
            RelationshipPeerHoldReason::AUTHORITY_CHANGED,
        )
        .unwrap());
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        0
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(
        reopened
            .relationships()
            .page_publications(fixture.peer, None, 128)
            .unwrap()
            .records
            .is_empty()
    );
}

#[test]
fn terminal_staged_publication_race_cannot_underflow_gate() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = fixture.open_store(temp.path());
    let event = fixture.event(1, None, 157);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (packet, _plaintext) = fixture.relationship_packet(&event, 1, 157);
    let staging = fixture.staging(&packet, &event);
    store
        .relationships()
        .receive_staged_relationship(&packet, &staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let candidate = store
        .relationships()
        .load_staged_publication(fixture.peer, packet.envelope().packet_id)
        .unwrap()
        .unwrap();
    let publication = prepare_relationship_document_publication(
        staging.relationship_descriptor.clone(),
        None,
        staging.records.as_slice(),
    )
    .unwrap();
    assert!(
        store
            .relationships()
            .terminate_publication_with_hold(
                &candidate.marker,
                RelationshipPeerHoldReason::AUTHORITY_CHANGED,
            )
            .unwrap()
    );
    assert!(matches!(
        store
            .relationships()
            .publish_staged_relationship(&candidate, &reduction, &publication),
        Err(RelationshipStoreError::PublicationCasConflict)
    ));
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        0
    );
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap()
            .peer_gate_count,
        1
    );
}

#[test]
fn publication_completion_wins_over_stale_terminal_hold_without_gate_change() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = fixture.open_store(temp.path());
    let event = fixture.event(1, None, 161);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (packet, _plaintext) = fixture.relationship_packet(&event, 1, 161);
    let staging = fixture.staging(&packet, &event);
    store
        .relationships()
        .receive_staged_relationship(&packet, &staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let candidate = store
        .relationships()
        .load_staged_publication(fixture.peer, packet.envelope().packet_id)
        .unwrap()
        .unwrap();
    let publication = prepare_relationship_document_publication(
        staging.relationship_descriptor.clone(),
        None,
        staging.records.as_slice(),
    )
    .unwrap();
    store
        .relationships()
        .publish_staged_relationship(&candidate, &reduction, &publication)
        .unwrap();
    assert!(matches!(
        store.relationships().terminate_publication_with_hold(
            &candidate.marker,
            RelationshipPeerHoldReason::AUTHORITY_CHANGED,
        ),
        Err(RelationshipStoreError::PublicationCasConflict)
    ));
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        1
    );
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap()
            .peer_gate_count,
        1
    );
}

#[test]
fn wrong_checkpoint_evidence_token_preserves_publication_gate() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.persist_account_view_evidence(&store, true);
    let (_event, reduction, packet_id) = fixture.publish_staged_relationship(&store, 144);
    let candidate = store
        .account_views()
        .load_publication_candidate(fixture.peer, packet_id)
        .unwrap();
    let gated_frontier = candidate.quarantine_frontier().clone();
    let mut wrong_token = candidate.evidence_token();
    wrong_token[0] ^= 1;
    let checkpoint = fixture.validated_checkpoint_with_token(&candidate, &reduction, wrong_token);

    assert!(matches!(
        store
            .account_views()
            .publish_validated_checkpoint(&candidate, &checkpoint),
        Err(AccountViewCheckpointStoreError::CandidateMismatch)
    ));
    assert!(
        store
            .relationships()
            .load_published_publication(fixture.peer, packet_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        gated_frontier
    );
    assert_eq!(gated_frontier.peer_gate_count, 1);
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .active_publication_count,
        1
    );
}

#[test]
fn older_published_marker_recovers_after_later_document_publication() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 43);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let temp = tempfile::tempdir().unwrap();
    let store = fixture.open_store(temp.path());

    let (first_packet, _first_plaintext) = fixture.relationship_packet(&event, 1, 44);
    let first_staging = fixture.staging(&first_packet, &event);
    store
        .relationships()
        .receive_staged_relationship(&first_packet, &first_staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let first_candidate = store
        .relationships()
        .load_staged_publication(fixture.peer, first_packet.envelope().packet_id)
        .unwrap()
        .unwrap();
    let first_publication = prepare_relationship_document_publication(
        first_staging.relationship_descriptor.clone(),
        None,
        first_staging.records.as_slice(),
    )
    .unwrap();
    let first = store
        .relationships()
        .publish_staged_relationship(&first_candidate, &reduction, &first_publication)
        .unwrap();

    let (second_packet, _second_plaintext) = fixture.relationship_packet(&event, 2, 45);
    let second_staging = fixture.staging(&second_packet, &event);
    store
        .relationships()
        .receive_staged_relationship(&second_packet, &second_staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let second_candidate = store
        .relationships()
        .load_staged_publication(fixture.peer, second_packet.envelope().packet_id)
        .unwrap()
        .unwrap();
    let baseline = second_candidate.document.as_ref().unwrap();
    let second_publication = prepare_relationship_document_publication(
        second_staging.relationship_descriptor.clone(),
        Some(RelationshipDocumentBaseline {
            revision: baseline.revision,
            heads: &baseline.heads,
            bytes: &baseline.bytes,
        }),
        second_staging.records.as_slice(),
    )
    .unwrap();
    let mut stale_peer_frontier = second_candidate.clone();
    stale_peer_frontier.peer_governance_frontier = None;
    assert!(matches!(
        store.relationships().publish_staged_relationship(
            &stale_peer_frontier,
            &reduction,
            &second_publication,
        ),
        Err(RelationshipStoreError::PublicationCasConflict)
    ));
    let second = store
        .relationships()
        .publish_staged_relationship(&second_candidate, &reduction, &second_publication)
        .unwrap();
    assert!(second.document.revision > first.document.revision);
    assert_eq!(
        store
            .relationships()
            .load_published_publication(fixture.peer, first.marker.packet_id)
            .unwrap()
            .unwrap()
            .document,
        second.document
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(
        reopened
            .relationships()
            .load_published_publication(fixture.peer, first.marker.packet_id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn cached_governance_superset_rejects_stale_sender_before_staging() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 46);
    let full_reduction = fixture.reduce(std::slice::from_ref(&event));
    let temp = tempfile::tempdir().unwrap();
    let store = fixture.open_store(temp.path());

    let (full_packet, _full_plaintext) = fixture.relationship_packet(&event, 1, 47);
    let full_staging = fixture.staging(&full_packet, &event);
    store
        .relationships()
        .receive_staged_relationship(&full_packet, &full_staging, &full_reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let full_candidate = store
        .relationships()
        .load_staged_publication(fixture.peer, full_packet.envelope().packet_id)
        .unwrap()
        .unwrap();
    let full_publication = prepare_relationship_document_publication(
        full_staging.relationship_descriptor.clone(),
        None,
        full_staging.records.as_slice(),
    )
    .unwrap();
    let published = store
        .relationships()
        .publish_staged_relationship(&full_candidate, &full_reduction, &full_publication)
        .unwrap();

    let initial_reduction =
        fixture.reduce_with_governance(&fixture.initial_governance, std::slice::from_ref(&event));
    let (subset_packet, _subset_plaintext) =
        fixture.relationship_packet_with_manifest(&event, 2, 48, &fixture.initial_sender_manifest);
    let subset_staging = fixture.staging_with_governance(
        &subset_packet,
        &event,
        fixture.initial_sender_governance.clone(),
    );
    let error = store
        .relationships()
        .receive_staged_relationship(
            &subset_packet,
            &subset_staging,
            &initial_reduction,
            |context| Ok(fixture.verified_receipt(context)),
        )
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::SenderAuthorityChanged));
    assert!(
        store
            .relationships()
            .load_staged_publication(fixture.peer, subset_packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .relationships()
            .load_published_publication(fixture.peer, full_packet.envelope().packet_id)
            .unwrap()
            .unwrap()
            .document,
        published.document,
    );
}

#[test]
fn recovered_staged_publication_accepts_benign_governance_advance() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let recovery = fixture.prepare_recovered_publication(&store, 162);

    let published = store
        .relationships()
        .publish_recovered_staged_relationship(
            &recovery.candidate,
            &recovery.current_peer_governance,
            &recovery.current_lane,
            &recovery.current_lane,
            &recovery.publication,
        )
        .unwrap();
    assert_eq!(
        published.marker.state,
        RelationshipPublicationState::PUBLISHED
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .event_count,
        1
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .staging_count,
        0
    );
    assert!(matches!(
        store.relationships().publish_recovered_staged_relationship(
            &recovery.candidate,
            &recovery.current_peer_governance,
            &recovery.current_lane,
            &recovery.current_lane,
            &recovery.publication,
        ),
        Err(RelationshipStoreError::PublicationCasConflict)
    ));
}

#[test]
fn recovered_staged_publication_rejects_concurrent_governance_advance_without_effects() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let recovery = fixture.prepare_recovered_publication(&store, 163);
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.peer,
            fixture.account(),
            &fixture.sender_governance_after_current(),
        )
        .unwrap();
    let usage_before = store.relationships().usage(fixture.peer).unwrap();
    let quarantine_before = store
        .relationships()
        .quarantine_frontier(fixture.peer)
        .unwrap();

    assert!(matches!(
        store.relationships().publish_recovered_staged_relationship(
            &recovery.candidate,
            &recovery.current_peer_governance,
            &recovery.current_lane,
            &recovery.current_lane,
            &recovery.publication,
        ),
        Err(RelationshipStoreError::PublicationCasConflict)
    ));
    assert_eq!(
        store.relationships().usage(fixture.peer).unwrap(),
        usage_before
    );
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap(),
        quarantine_before
    );
    let staged = store
        .relationships()
        .load_staged_publication(fixture.peer, recovery.candidate.marker.packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(staged.marker, recovery.candidate.marker);
    assert_eq!(staged.staging, recovery.candidate.staging);
    assert!(staged.document.is_none());
}

#[test]
fn live_staged_publication_still_rejects_benignly_stale_governance() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let recovery = fixture.prepare_recovered_publication(&store, 164);

    assert!(matches!(
        store.relationships().publish_staged_relationship(
            &recovery.candidate,
            &recovery.current_lane,
            &recovery.publication,
        ),
        Err(RelationshipStoreError::InvalidStagingAuthority)
    ));
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .event_count,
        0
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .staging_count,
        1
    );
}

#[test]
fn recovered_staged_publication_rejects_marker_packet_mismatch() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let recovery = fixture.prepare_recovered_publication(&store, 165);
    let mut mismatched = recovery.candidate.clone();
    mismatched.marker.packet_id = PacketId::from_bytes([254; 32]);
    let usage_before = store.relationships().usage(fixture.peer).unwrap();

    assert!(matches!(
        store.relationships().publish_recovered_staged_relationship(
            &mismatched,
            &recovery.current_peer_governance,
            &recovery.current_lane,
            &recovery.current_lane,
            &recovery.publication,
        ),
        Err(RelationshipStoreError::InvalidDocumentPublication)
    ));
    assert_eq!(
        store.relationships().usage(fixture.peer).unwrap(),
        usage_before
    );
    assert!(
        store
            .relationships()
            .load_staged_publication(fixture.peer, recovery.candidate.marker.packet_id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn changed_frontier_rejects_stale_publication_before_writes() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 45);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (first_packet, _first_plaintext) = fixture.relationship_packet(&event, 1, 46);
    let first_staging = fixture.staging(&first_packet, &event);
    let first_id = first_packet.envelope().packet_id;
    let temp = tempfile::tempdir().unwrap();
    let store = fixture.open_store(temp.path());
    store
        .relationships()
        .receive_staged_relationship(&first_packet, &first_staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let stale = store
        .relationships()
        .load_staged_publication(fixture.peer, first_id)
        .unwrap()
        .unwrap();

    let (second_packet, _second_plaintext) = fixture.relationship_packet(&event, 2, 47);
    let second_staging = fixture.staging(&second_packet, &event);
    store
        .relationships()
        .receive_staged_relationship(&second_packet, &second_staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let publication = prepare_relationship_document_publication(
        first_staging.relationship_descriptor.clone(),
        None,
        first_staging.records.as_slice(),
    )
    .unwrap();
    assert!(matches!(
        store
            .relationships()
            .publish_staged_relationship(&stale, &reduction, &publication),
        Err(RelationshipStoreError::PublicationCasConflict)
    ));
    let usage = store.relationships().usage(fixture.peer).unwrap();
    assert_eq!(usage.event_count, 0);
    assert_eq!(usage.staging_count, 2);
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.peer)
            .unwrap()
            .peer_gate_count,
        1
    );
}

#[test]
fn publication_capability_is_bound_to_exact_staged_records() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 48);
    let alternate = fixture.event(1, None, 49);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (packet, _plaintext) = fixture.relationship_packet(&event, 1, 50);
    let staging = fixture.staging(&packet, &event);
    let temp = tempfile::tempdir().unwrap();
    let store = fixture.open_store(temp.path());
    store
        .relationships()
        .receive_staged_relationship(&packet, &staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let candidate = store
        .relationships()
        .load_staged_publication(fixture.peer, packet.envelope().packet_id)
        .unwrap()
        .unwrap();
    let alternate_record = RelationshipDocumentRecord::relationship_event(&alternate).unwrap();
    let mismatched = prepare_relationship_document_publication(
        staging.relationship_descriptor.clone(),
        None,
        std::slice::from_ref(&alternate_record),
    )
    .unwrap();
    assert!(matches!(
        store
            .relationships()
            .publish_staged_relationship(&candidate, &reduction, &mismatched),
        Err(RelationshipStoreError::InvalidDocumentPublication)
    ));
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .event_count,
        0
    );
}

#[test]
fn publication_quota_installs_hold_but_keeps_inbox_receipt_and_reopens() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 33);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let temp = tempfile::tempdir().unwrap();
    let store = fixture.open_store(temp.path());

    for sequence in 1..=128_u64 {
        let (packet, _plaintext) = fixture.relationship_packet(&event, sequence, sequence as u8);
        let staging = fixture.staging(&packet, &event);
        store
            .relationships()
            .receive_staged_relationship(&packet, &staging, &reduction, |context| {
                Ok(fixture.verified_receipt(context))
            })
            .unwrap();
    }
    let (rejected, _rejected_plaintext) = fixture.relationship_packet(&event, 129, 129);
    let rejected_id = rejected.envelope().packet_id;
    let staging = fixture.staging(&rejected, &event);
    let held = store
        .relationships()
        .receive_staged_relationship(&rejected, &staging, &reduction, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    assert_eq!(held.kind, InboxReceiveKind::NewDelivery);
    assert!(store.inbox().lookup_receipt(rejected_id).unwrap().is_some());
    let usage = store.relationships().usage(fixture.peer).unwrap();
    assert_eq!(usage.active_publication_count, 128);
    assert_eq!(usage.staging_count, 128);
    let frontier = store
        .relationships()
        .quarantine_frontier(fixture.peer)
        .unwrap();
    assert_eq!(frontier.revision, 129);
    assert_eq!(frontier.peer_gate_count, 1);
    drop(store);
    Store::open(Some(temp.path())).unwrap();
}

#[test]
fn mismatched_verified_lane_rejects_before_receipt_persistence() {
    let fixture = Fixture::new();
    let staged_event = fixture.event(1, None, 34);
    let different_event = fixture.event(1, None, 35);
    let reduction = fixture.reduce(std::slice::from_ref(&different_event));
    let (packet, plaintext) = fixture.relationship_packet(&staged_event, 1, 36);
    let packet_id = packet.envelope().packet_id;
    let staging = fixture.staging(&packet, &staged_event);
    let temp = tempfile::tempdir().unwrap();
    let store = fixture.open_store(temp.path());

    let valid_reduction = fixture.reduce(std::slice::from_ref(&staged_event));
    let mut tampered_plaintext = plaintext.clone();
    tampered_plaintext.push(0);
    // Plaintext cannot be replaced independently now; bind the same invalid bytes into a packet.
    let (tampered_packet, _) = fixture.relationship_packet_with_evidence(
        &staged_event,
        1,
        36,
        &fixture.sender_manifest,
        std::slice::from_ref(&staged_event),
        &[0],
    );
    assert_eq!(tampered_packet.plaintext(), tampered_plaintext);
    let tampered_staging = fixture.staging(&tampered_packet, &staged_event);
    assert!(matches!(
        store.relationships().receive_staged_relationship(
            &tampered_packet,
            &tampered_staging,
            &valid_reduction,
            |context| Ok(fixture.verified_receipt(context)),
        ),
        Err(hub_store::InboxStoreError::Relationship(
            RelationshipStoreError::StagingPacketMismatch
        ))
    ));
    assert!(
        store
            .inbox()
            .lookup_receipt(tampered_packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );

    assert!(matches!(
        store.relationships().receive_staged_relationship(
            &packet,
            &staging,
            &reduction,
            |context| Ok(fixture.verified_receipt(context)),
        ),
        Err(hub_store::InboxStoreError::Relationship(
            RelationshipStoreError::InvalidStagingAuthority
        ))
    ));
    assert!(store.inbox().lookup_receipt(packet_id).unwrap().is_none());
    let frontier = store
        .relationships()
        .quarantine_frontier(fixture.peer)
        .unwrap();
    assert_eq!(frontier.revision, 0);
    assert_eq!(frontier.peer_gate_count, 0);
}

#[test]
fn restart_rejects_missing_relationship_publication_cross_evidence() {
    for table_name in [
        "relationship_publication",
        "relationship_staging",
        "relationship_event_publication",
        "inbox_receipts",
    ] {
        let fixture = Fixture::new();
        let event = fixture.event(1, None, 37);
        let reduction = fixture.reduce(std::slice::from_ref(&event));
        let (packet, _plaintext) = fixture.relationship_packet(&event, 1, 38);
        let staging = fixture.staging(&packet, &event);
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .peer_governance()
            .merge_verified_closure(
                fixture.peer,
                fixture.account(),
                fixture.sender_governance.as_slice(),
            )
            .unwrap();
        store
            .relationships()
            .receive_staged_relationship(&packet, &staging, &reduction, |context| {
                Ok(fixture.verified_receipt(context))
            })
            .unwrap();
        let path = store.database_path();
        drop(store);

        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(table_name))
            .unwrap()
            .retain(|_, _| false)
            .unwrap();
        write.commit().unwrap();
        drop(database);
        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == hub_store::StoreTableState::Degraded),
            "lost {table_name}"
        );
    }
}

#[test]
fn lane_overflow_quarantine_is_idempotent_durable_and_denial_only() {
    let fixture = Fixture::new();
    let events = overflow_events(&fixture);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .append_verified_lane(fixture.account(), &fixture.reduce(&events[..64]))
        .unwrap();
    let overflow = fixture.reduce(&events);
    assert!(overflow.overflow_witness().is_some());

    let inserted = store
        .relationships()
        .quarantine_lane_overflow(fixture.account(), &overflow)
        .unwrap();
    assert!(inserted.inserted);
    assert_eq!(inserted.frontier.revision, 1);
    assert_eq!(inserted.frontier.lane_count, 1);
    let duplicate = store
        .relationships()
        .quarantine_lane_overflow(fixture.account(), &overflow)
        .unwrap();
    assert!(!duplicate.inserted);
    assert_eq!(duplicate.frontier, inserted.frontier);
    let usage = store.relationships().usage(fixture.account()).unwrap();
    assert_eq!(usage.event_count, 64);
    assert_eq!(usage.lane_quarantine_count, 1);

    let snapshot = store
        .relationships()
        .load_lane_quarantine(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(
        snapshot.record.state,
        RelationshipLaneQuarantineState::UNPUBLISHED
    );
    let denied = reduce_relationship_lane(RelationshipLaneInput {
        selector: fixture.selector(),
        governance: &fixture.governance,
        events: &events[..64],
        freeze_openings: &[],
        manifests: &fixture.catalog,
        quarantine: snapshot.denial,
    })
    .unwrap();
    assert!(denied.accepted().is_empty());
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .relationships()
            .quarantine_frontier(fixture.account())
            .unwrap(),
        inserted.frontier
    );
    assert!(
        reopened
            .relationships()
            .load_lane_quarantine(fixture.account(), fixture.selector())
            .unwrap()
            .is_some()
    );
}

#[test]
fn stale_lane_overflow_cannot_quarantine_or_advance_frontier() {
    let fixture = Fixture::new();
    let persisted = fixture.event(1, None, 200);
    let candidates = (1..=65_u8)
        .map(|marker| fixture.event(1, None, marker))
        .collect::<Vec<_>>();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .append_verified_lane(fixture.account(), &fixture.reduce(&[persisted]))
        .unwrap();
    let overflow = fixture.reduce(&candidates);
    assert!(matches!(
        store
            .relationships()
            .quarantine_lane_overflow(fixture.account(), &overflow),
        Err(RelationshipStoreError::StaleOverflowReduction)
    ));
    let usage = store.relationships().usage(fixture.account()).unwrap();
    assert_eq!(usage.lane_quarantine_count, 0);
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.account())
            .unwrap()
            .revision,
        0
    );
}

#[test]
fn restart_audit_rejects_quarantine_row_or_frontier_loss() {
    for table_name in [
        "relationship_lane_quarantine",
        "relationship_quarantine_frontier",
    ] {
        let fixture = Fixture::new();
        let events = overflow_events(&fixture);
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .relationships()
            .append_verified_lane(fixture.account(), &fixture.reduce(&events[..64]))
            .unwrap();
        store
            .relationships()
            .quarantine_lane_overflow(fixture.account(), &fixture.reduce(&events))
            .unwrap();
        let path = store.database_path();
        drop(store);
        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(table_name))
            .unwrap()
            .retain(|_, _| false)
            .unwrap();
        write.commit().unwrap();
        drop(database);
        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == hub_store::StoreTableState::Degraded),
            "accepted loss of {table_name}"
        );
    }
}

#[test]
fn each_cross_index_and_usage_loss_opens_with_relationships_degraded() {
    for table_name in [
        "relationship_events",
        "relationship_lane_index",
        "relationship_lane_reduction",
        "relationship_peer_reservations",
        "relationship_usage",
        "relationship_directory_usage",
        "relationship_quarantine_frontier",
    ] {
        let fixture = Fixture::new();
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let first = fixture.event(1, None, 30);
        store
            .relationships()
            .append_verified_lane(fixture.account(), &fixture.reduce(&[first]))
            .unwrap();
        let path = store.database_path();
        drop(store);

        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(table_name))
            .unwrap()
            .retain(|_, _| false)
            .unwrap();
        write.commit().unwrap();
        drop(database);
        // Test round #43: the lane caches derive from the signed event rows and are rebuilt.
        let expected = if table_name.starts_with("relationship_lane_") {
            hub_store::StoreTableState::Repaired
        } else {
            hub_store::StoreTableState::Degraded
        };
        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.table == "relationships" && finding.state == expected),
            "unreported loss of {table_name}"
        );
    }
}

#[test]
fn relationship_reservation_requires_the_published_account_document_reserve() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    for partition in 0..=512_u32 {
        let descriptor = DocumentDescriptor::new(
            fixture.account(),
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(fixture.account())).unwrap(),
                document_kind: DocumentKind::NOTE,
                partition,
                generation: 1,
            },
        )
        .unwrap();
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[], &[])
            .unwrap();
    }
    let event = fixture.event(1, None, 40);
    assert!(matches!(
        store
            .relationships()
            .append_verified_lane(fixture.account(), &fixture.reduce(&[event])),
        Err(RelationshipStoreError::AccountDocumentReserveUnavailable)
    ));
    assert_eq!(
        store.relationships().usage(fixture.account()).unwrap(),
        Default::default()
    );
}

fn id(event: &SignedRelationshipEvent) -> RelationshipEventId {
    event.unsigned.event_id
}

fn overflow_events(fixture: &Fixture) -> Vec<SignedRelationshipEvent> {
    let mut events = Vec::new();
    for sequence in 1..=63_u16 {
        let previous = events.last().map(id);
        events.push(fixture.event(sequence, previous, sequence as u8));
    }
    let previous = events.last().map(id);
    events.push(fixture.event(64, previous, 64));
    events.push(fixture.event(64, previous, 65));
    events
}
