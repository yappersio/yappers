#![cfg(windows)]

use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers,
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
    relationship_store::{RelationshipLaneReductionOutcome, RelationshipPeerHoldReason},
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
    DocumentDescriptor, InboxReceiveContext, InboxStoreError, PairedIdentity,
    PairingBootstrapStoreError, PeerGovernanceSnapshot, RelationshipStoreError, SenderSelector,
    StagedRelationshipPublication, Store, UntrustedAccountViewEvidence,
};
use hub_viewbase::{
    AccountReducerInput, CompleteGovernance, DocumentCatalog, ManifestCatalog,
    PrivateRelationshipPolicyInput, RelationshipDirectionInput, RelationshipDocumentBaseline,
    RelationshipLaneInput, RelationshipLaneReduction, RelationshipLaneSelector,
    RelationshipPairInput, ValidatedAccountViewCheckpoint,
    ValidatedRelationshipDocumentPublication, build_account_view, prepare_account_view_checkpoint,
    prepare_relationship_document_publication, project_account_relationship, reduce_account,
    reduce_private_relationship_policies, reduce_relationship_direction, reduce_relationship_lane,
    reduce_relationship_pair, validate_complete_governance,
};
use redb::TableDefinition;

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
        lane.reductions[0].outcome,
        RelationshipLaneReductionOutcome::LINEAR
    );
    assert_eq!(lane.reductions[0].common_seq, 2);
    assert_eq!(lane.reductions[0].common_head, Some(id(&second)));
    assert_eq!(lane.reductions[0].raw_heads.as_slice(), &[id(&second)]);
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
            .materialize_current_checkpoint(fixture.account())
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
            snapshot.reductions[0].outcome,
            RelationshipLaneReductionOutcome::FORKED
        );
        assert_eq!(snapshot.reductions[0].common_seq, 1);
        assert_eq!(snapshot.reductions[0].common_head, Some(id(&first)));
        assert_eq!(snapshot.reductions[0].raw_heads.len(), 2);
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
        snapshot.reductions[0].outcome,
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
        snapshot.reductions[0].outcome,
        RelationshipLaneReductionOutcome::GAPPED
    );
    assert_eq!(snapshot.reductions[0].common_seq, 1);
    assert_eq!(snapshot.reductions[0].common_head, Some(id(&first)));
    assert_eq!(snapshot.reductions[0].raw_heads.len(), 2);
    drop(store);
    Store::open(Some(temp.path())).unwrap();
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

    let database = hub_store::open_database_file(path, false).unwrap();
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

        let database = hub_store::open_database_file(path, false).unwrap();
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
