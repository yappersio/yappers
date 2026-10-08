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
    friend::{
        FRIEND_DECISION_CONTENT_TYPE, FRIEND_REQUEST_CONTENT_TYPE, FriendDecisionPayload,
        FriendRequestPayload,
    },
    governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    hub_card::HubCardUnsigned,
    ids::{
        AccountId, DeliveryId, FriendRequestId, GovernanceOpId, IrohEndpointId, MailboxInboxId,
        ManifestId, PacketId, PairingSessionId, RelationshipEventId,
    },
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{
        DeviceManifest, DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof,
        ManifestProofBytes, RelayUrls,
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
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRequested,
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
        ContentType, DocumentKind, FriendDecisionKind, FriendSubmissionSecret, PacketKind,
        PairingMode, PairingNonce, PayloadClass, ReceiptStatus, RelationshipEventKind, WireVersion,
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
    AccountReducerInput, CompleteGovernance, DocumentCatalog, ExternalContactEvidenceCatalog,
    ManifestCatalog, PrivateRelationshipPolicyInput, RelationshipDirectionInput,
    RelationshipDirectionQuarantine, RelationshipDocumentBaseline, RelationshipLaneInput,
    RelationshipLaneQuarantine, RelationshipLaneReduction, RelationshipLaneSelector,
    RelationshipPairInput, ValidatedAccountViewCheckpoint,
    ValidatedRelationshipDocumentPublication, build_account_view, prepare_account_view_checkpoint,
    prepare_relationship_document_publication, project_account_relationship, reduce_account,
    reduce_private_relationship_policies, reduce_relationship_direction, reduce_relationship_lane,
    reduce_relationship_pair, validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};

#[test]
fn atomic_retirement_keeps_signed_evidence_rolls_back_failures_and_reopens() {
    use hub_core::{
        document::RelationshipDocumentDescriptor,
        governance::{OperationIdBody, SignedOpUnsigned, derive_operation_id},
        relationship_policy::{
            PrivateOperationParents, PrivateRelationshipParents, PrivateRelationshipPolicyBody,
            PrivateRelationshipPolicyPayload, RelationshipRetired, RequestIgnored,
        },
        wire::{DeviceOperationKind, PrivateRelationshipPolicyCode},
    };
    use hub_store::{
        DocumentStoreError, RelationshipRetirementOutcome, SourceSelector, SourceStoreError,
    };
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.persist_account_view_evidence(&store, true);
    let (request, lane, packet) = fixture.publish_staged_relationship(&store, 169);
    let staged = store
        .account_views()
        .load_publication_candidate(fixture.peer, packet)
        .unwrap();
    store
        .account_views()
        .publish_validated_checkpoint(&staged, &fixture.validated_checkpoint(&staged, &lane))
        .unwrap();
    let core_body = DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(fixture.peer)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let core = DocumentDescriptor::new(fixture.peer, core_body).unwrap();
    let selector = SourceSelector {
        account_id: fixture.peer,
        device_id: fixture.peer_device.device_id(),
        device_generation: fixture.peer_device.generation(),
    };
    let policy = |sequence, previous, kind, body: Vec<u8>| {
        let payload = PrivateRelationshipPolicyPayload {
            version: WireVersion::new(),
            policy_kind: kind,
            operation_parents: PrivateOperationParents::new(vec![]).unwrap(),
            relationship_parents: PrivateRelationshipParents::new(vec![request.unsigned.event_id])
                .unwrap(),
            body: PrivateRelationshipPolicyBody::new(body).unwrap(),
        };
        let body = OperationIdBody {
            version: WireVersion::new(),
            account_id: fixture.peer,
            scope_id: core.id_body.scope_id,
            document_id: core.document_id,
            author_device_id: fixture.peer_device.device_id(),
            author_device_generation: fixture.peer_device.generation(),
            author_manifest_id: fixture.peer_manifest.manifest_id,
            source_seq: sequence,
            previous_operation_id: previous,
            created_at_ms: sequence,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let signed = fixture
            .peer_device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&body).unwrap(),
                id_body: body,
            })
            .unwrap();
        fixture.peer_device.prove_locally_authored(&signed).unwrap()
    };
    let requested: RelationshipContactRequested =
        decode_canonical_body(request.unsigned.id_body.event_body.as_slice()).unwrap();
    let ignore = policy(
        1,
        None,
        PrivateRelationshipPolicyCode::IGNORE,
        encode_canonical_body(&RequestIgnored {
            version: WireVersion::new(),
            request_id: requested.request_id,
            peer_account: fixture.account(),
            requested_event_id: request.unsigned.event_id,
        })
        .unwrap(),
    );
    let old_doc = encode_canonical_body(ignore.operation()).unwrap();
    let initial = store
        .local_sources()
        .append_with_new_document_at_governance_frontier(
            &ignore,
            None,
            fixture.peer_manifest.id_body.governance_heads.as_slice(),
            &core,
            &[[1; 32]],
            &old_doc,
        )
        .unwrap();
    let retire = policy(
        2,
        Some(initial.source.head().operation_id),
        PrivateRelationshipPolicyCode::RETIRE,
        encode_canonical_body(&RelationshipRetired {
            version: WireVersion::new(),
            peer_account: fixture.account(),
            ext: Default::default(),
        })
        .unwrap(),
    );
    // Store documents are opaque bytes at this boundary. Both real signed
    // operations are kept in the proposed document payload and local source.
    let next_doc = postcard::to_allocvec(&vec![
        ignore.operation().clone(),
        retire.operation().clone(),
    ])
    .unwrap();
    let reduce = |candidate: &UntrustedAccountViewEvidence,
                  peer_lane: &RelationshipLaneReduction| {
        let governance =
            validate_complete_governance(candidate.account_id(), candidate.governance()).unwrap();
        let sources = candidate
            .sources()
            .iter()
            .map(|chain| {
                hub_viewbase::reduce_source_generation(
                    candidate.account_id(),
                    chain.selector.device_id,
                    chain.selector.device_generation,
                    &governance,
                    &chain.operations,
                    &fixture.catalog,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let catalog = DocumentCatalog::new(candidate.account_id(), &[]).unwrap();
        let external = ExternalContactEvidenceCatalog::empty();
        let base = reduce_account(AccountReducerInput {
            account_id: candidate.account_id(),
            governance: &governance,
            sources: &sources,
            documents: &catalog,
            external_contacts: &external,
        })
        .unwrap();
        let local = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: fixture.peer,
            peer_account: fixture.account(),
            lanes: &[],
            quarantine: Default::default(),
        })
        .unwrap();
        let peer = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: fixture.account(),
            peer_account: fixture.peer,
            lanes: std::slice::from_ref(peer_lane),
            quarantine: Default::default(),
        })
        .unwrap();
        let pair = reduce_relationship_pair(RelationshipPairInput {
            local_account: fixture.peer,
            peer_account: fixture.account(),
            local_direction: &local,
            peer_direction: &peer,
        })
        .unwrap();
        let operations = sources
            .iter()
            .flat_map(|source| source.accepted().iter())
            .collect::<Vec<_>>();
        let private = reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
            local_account: fixture.peer,
            peer_account: fixture.account(),
            source_operations: &operations,
            public_pair: &pair,
        })
        .unwrap();
        let built = build_account_view(
            &base,
            &[project_account_relationship(&pair, &private).unwrap()],
            candidate.evidence_token(),
        )
        .unwrap();
        let quarantine = if candidate.publication().is_some() {
            let mut next = RelationshipQuarantineFrontier::empty(fixture.peer).unwrap();
            next.revision = candidate.quarantine_frontier().revision + 1;
            next
        } else {
            candidate.quarantine_frontier().clone()
        };
        let frontier = AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: fixture.peer,
            governance_heads: AccountGovernanceHeads::new(candidate.governance_frontier().to_vec())
                .unwrap(),
            source_heads: base.snapshot().id_body.source_heads.clone(),
            quarantine,
            documents: AccountDocumentFrontiers::new(
                candidate
                    .documents()
                    .iter()
                    .map(|doc| AccountDocumentFrontier {
                        document_id: doc.document_id,
                        descriptor: doc.descriptor.clone(),
                        revision: doc.revision,
                        heads: SyncHeads::new(doc.heads.clone()).unwrap(),
                    })
                    .collect(),
            )
            .unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(
                candidate
                    .peer_governance()
                    .iter()
                    .map(|peer| peer.frontier.clone().unwrap())
                    .collect(),
            )
            .unwrap(),
        };
        prepare_account_view_checkpoint(&built, frontier, Default::default()).unwrap()
    };
    let rows = |store: &Store| {
        let read = store.database().begin_read().unwrap();
        [
            "local_source_heads",
            "local_source_log",
            "local_source_usage",
            "documents",
            "document_account_state",
            "relationship_events",
            "relationship_lane_index",
            "relationship_lane_reduction",
            "relationship_peer_reservations",
            "relationship_usage",
            "relationship_directory_usage",
            "relationship_retirements",
            "relationship_retirement_usage",
            "inbox_retention",
        ]
        .into_iter()
        .map(|name| {
            read.open_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
                .iter()
                .unwrap()
                .map(|row| {
                    let (key, value) = row.unwrap();
                    (key.value().to_vec(), value.value().to_vec())
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
    };
    let candidate = store
        .account_views()
        .load_checkpoint_candidate(fixture.peer)
        .unwrap();
    let view = reduce(&candidate, &lane);
    let prepared = store
        .relationships()
        .prepare_authored_retirement(&candidate, &view, &retire, fixture.account())
        .unwrap();
    // A real committed note invalidates the old evidence CAS.
    let note = DocumentDescriptor::new(
        fixture.peer,
        DocumentIdBody {
            document_kind: DocumentKind::NOTE,
            partition: 7,
            ..core.id_body.clone()
        },
    )
    .unwrap();
    store
        .documents()
        .create(&note, &[], b"concurrent-note")
        .unwrap();
    let before = rows(&store);
    let revision = store
        .account_views()
        .evidence_revision(fixture.peer)
        .unwrap();
    assert!(matches!(
        store.local_sources().append_with_retirement_document(
            &retire,
            Some(initial.source.head()),
            fixture.peer_manifest.id_body.governance_heads.as_slice(),
            &core,
            Some(1),
            &[[2; 32]],
            &next_doc,
            &prepared
        ),
        Err(SourceStoreError::RetirementConflict)
    ));
    assert_eq!(rows(&store), before);
    assert_eq!(
        store
            .account_views()
            .evidence_revision(fixture.peer)
            .unwrap(),
        revision
    );
    let candidate = store
        .account_views()
        .load_checkpoint_candidate(fixture.peer)
        .unwrap();
    let view = reduce(&candidate, &lane);
    let prepared = store
        .relationships()
        .prepare_authored_retirement(&candidate, &view, &retire, fixture.account())
        .unwrap();
    // The flag is tentatively written before document CAS: its rollback must
    // restore every source/document/retirement row exactly.
    assert!(matches!(
        store.local_sources().append_with_retirement_document(
            &retire,
            Some(initial.source.head()),
            fixture.peer_manifest.id_body.governance_heads.as_slice(),
            &core,
            Some(99),
            &[[2; 32]],
            &next_doc,
            &prepared
        ),
        Err(SourceStoreError::Document(
            DocumentStoreError::DocumentConflict { .. }
        ))
    ));
    assert_eq!(rows(&store), before);
    assert_eq!(
        store
            .account_views()
            .evidence_revision(fixture.peer)
            .unwrap(),
        revision
    );
    // Inject only metadata saturation in this TempDB; restore its exact old
    // rows before the successful path. No real signed evidence is removed.
    let usage = TableDefinition::<&[u8], &[u8]>::new("relationship_retirement_usage");
    {
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(usage).unwrap();
            table
                .insert(
                    fixture.peer.as_bytes().as_slice(),
                    65536u64.to_be_bytes().as_slice(),
                )
                .unwrap();
            table
                .insert(b"".as_slice(), 65536u64.to_be_bytes().as_slice())
                .unwrap();
        }
        write.commit().unwrap();
    }
    let saturated = rows(&store);
    assert!(matches!(
        store.local_sources().append_with_retirement_document(
            &retire,
            Some(initial.source.head()),
            fixture.peer_manifest.id_body.governance_heads.as_slice(),
            &core,
            Some(1),
            &[[2; 32]],
            &next_doc,
            &prepared
        ),
        Err(SourceStoreError::RetirementConflict)
    ));
    assert_eq!(rows(&store), saturated);
    assert_eq!(
        store
            .account_views()
            .evidence_revision(fixture.peer)
            .unwrap(),
        revision
    );
    {
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(usage).unwrap();
            table.remove(fixture.peer.as_bytes().as_slice()).unwrap();
            table.remove(b"".as_slice()).unwrap();
        }
        write.commit().unwrap();
    }
    assert_eq!(rows(&store), before);
    let pending = store
        .outbox()
        .enqueue_new(
            SenderSelector {
                account_id: fixture.peer,
                device_id: fixture.peer_device.device_id(),
                device_generation: fixture.peer_device.generation(),
            },
            fixture.account(),
            &mut PatternEntropy(121),
            |allocation, entropy| {
                encrypt_packet_with_nonce(
                    &fixture.peer_device,
                    &fixture.peer_manifest,
                    &fixture.sender_manifest,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 4000,
                        expires_at_ms: None,
                        kind: PacketKind::FRIEND_DECISION,
                        content_type: ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned())
                            .unwrap(),
                        schema_version: 2,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    b"pending owned control",
                    entropy,
                )
                .map_err(hub_store::OutboxStoreError::from)
            },
        )
        .unwrap();
    assert!(
        store.outbox().pending_due(0, 10).unwrap().is_empty(),
        "the owned control is outside the ordinary due prefix"
    );
    let candidate = store
        .account_views()
        .load_checkpoint_candidate(fixture.peer)
        .unwrap();
    let view = reduce(&candidate, &lane);
    let pending_guard = store
        .relationships()
        .prepare_authored_retirement(&candidate, &view, &retire, fixture.account())
        .unwrap();
    let pending_before = rows(&store);
    let pending_revision = store
        .account_views()
        .evidence_revision(fixture.peer)
        .unwrap();
    assert!(matches!(
        store.local_sources().append_with_retirement_document(
            &retire,
            Some(initial.source.head()),
            fixture.peer_manifest.id_body.governance_heads.as_slice(),
            &core,
            Some(1),
            &[[2; 32]],
            &next_doc,
            &pending_guard
        ),
        Err(SourceStoreError::RetirementConflict)
    ));
    assert_eq!(rows(&store), pending_before);
    assert_eq!(
        store
            .account_views()
            .evidence_revision(fixture.peer)
            .unwrap(),
        pending_revision
    );
    assert_eq!(
        store
            .outbox()
            .get(pending.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Pending
    );
    store
        .outbox()
        .cancel(pending.envelope.delivery_id, 4001)
        .unwrap();
    let candidate = store
        .account_views()
        .load_checkpoint_candidate(fixture.peer)
        .unwrap();
    let view = reduce(&candidate, &lane);
    let prepared = store
        .relationships()
        .prepare_authored_retirement(&candidate, &view, &retire, fixture.account())
        .unwrap();
    let peer_doc = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.peer,
        peer_account: fixture.account(),
        generation: 1,
    })
    .unwrap();
    let retained_doc = store
        .documents()
        .get_relationship(&peer_doc)
        .unwrap()
        .unwrap();
    let prior_usage = store.relationships().usage(fixture.peer).unwrap();
    let prior_order = store
        .relationships()
        .oldest_pending_inbound(fixture.peer, None, 128)
        .unwrap();
    let committed = store
        .local_sources()
        .append_with_retirement_document(
            &retire,
            Some(initial.source.head()),
            fixture.peer_manifest.id_body.governance_heads.as_slice(),
            &core,
            Some(1),
            &[[2; 32]],
            &next_doc,
            &prepared,
        )
        .unwrap();
    assert_eq!(
        committed.source.head().operation_id,
        retire.operation().unsigned.operation_id
    );
    assert_eq!(committed.document.bytes, next_doc);
    let after = rows(&store);
    for index in [5, 6, 7, 9, 10, 13] {
        assert_eq!(
            after[index], before[index],
            "retirement retained evidence/pins at table index{index}"
        );
    }
    assert_eq!(
        store.documents().get_relationship(&peer_doc).unwrap(),
        Some(retained_doc)
    );
    let usage = store.relationships().usage(fixture.peer).unwrap();
    assert_eq!(usage.peer_reservation_count, 0);
    assert_eq!(usage.retired_peer_reservation_count, 1);
    assert_eq!(usage.retained_peer_reservation_count, 1);
    assert_eq!(usage.event_count, prior_usage.event_count);
    drop(store);
    let store = Store::open(Some(temp.path())).unwrap();
    let candidate = store
        .account_views()
        .load_checkpoint_candidate(fixture.peer)
        .unwrap();
    let view = reduce(&candidate, &lane);
    assert_eq!(
        view.retirements().get(&fixture.account()),
        Some(&retire.operation().unsigned.operation_id)
    );
    assert!(candidate.reservations()[0].retired);
    assert_eq!(
        store
            .local_sources()
            .head(selector)
            .unwrap()
            .unwrap()
            .source_seq,
        2
    );
    let next = fixture.event(2, Some(request.unsigned.event_id), 173);
    let next_lane = fixture.reduce(&[request.clone(), next.clone()]);
    let (packet, plaintext) = fixture.relationship_packet(&next, 2, 173);
    let staging = fixture.staging(&packet, &next);
    store
        .relationships()
        .receive_staged_relationship(&packet, &plaintext, &staging, &next_lane, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    let order = store
        .relationships()
        .oldest_pending_inbound(fixture.peer, None, 128)
        .unwrap();
    assert!(order.entries[0].local_sequence > prior_order.entries[0].local_sequence);
    store
        .relationships()
        .receive_staged_relationship(&packet, &plaintext, &staging, &next_lane, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    assert_eq!(
        store
            .relationships()
            .oldest_pending_inbound(fixture.peer, None, 128)
            .unwrap()
            .entries,
        order.entries
    );
    let staged = store
        .relationships()
        .load_staged_publication(fixture.peer, packet.envelope().packet_id)
        .unwrap()
        .unwrap();
    let baseline = staged
        .document
        .as_ref()
        .map(|document| RelationshipDocumentBaseline {
            revision: document.revision,
            heads: &document.heads,
            bytes: &document.bytes,
        });
    let publication = prepare_relationship_document_publication(
        staging.relationship_descriptor.clone(),
        baseline,
        staging.records.as_slice(),
    )
    .unwrap();
    store
        .relationships()
        .publish_staged_relationship(&staged, &next_lane, &publication)
        .unwrap();
    let candidate = store
        .account_views()
        .load_publication_candidate(fixture.peer, packet.envelope().packet_id)
        .unwrap();
    let view = reduce(&candidate, &next_lane);
    store
        .account_views()
        .publish_validated_checkpoint(&candidate, &view)
        .unwrap();
    let candidate = store
        .account_views()
        .load_checkpoint_candidate(fixture.peer)
        .unwrap();
    let view = reduce(&candidate, &next_lane);
    assert!(!view.retirements().contains_key(&fixture.account()));
    let prepared = store
        .relationships()
        .prepare_retirement(&candidate, &view, fixture.account())
        .unwrap();
    assert_eq!(
        store.relationships().apply_retirement(&prepared).unwrap(),
        RelationshipRetirementOutcome::Reactivated
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.peer)
            .unwrap()
            .peer_reservation_count,
        1
    );
}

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
        version: WireVersion::new(),
        manifest: fixture.initial_sender_manifest.clone(),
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
        },
    };
    let proposal = create_pairing_authorization_proposal(&target, &transcript, None).unwrap();
    let paired_authorization = fixture
        .root
        .authorize_device(
            &target,
            proposal.stable_device_proof.unsigned.iroh_endpoint_id,
            fixture.initial_sender_manifest.id_body.mailbox_inbox_id,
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
        version: WireVersion::new(),
        session_id,
        transcript_digest: proposal.transcript_digest,
        authorization_operation_id: paired_authorization.unsigned.governance_op_id,
        authorization_operation: paired_authorization,
        source_device_id: fixture.device.device_id(),
        source_device_generation: fixture.device.generation(),
        source_endpoint_id,
        source_route: None,
        manifest: pairing_manifest.clone(),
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
                        kind: PacketKind::FRIEND_REQUEST,
                        content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned())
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
                    kind: PacketKind::FRIEND_REQUEST,
                    content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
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
    let (packet, plaintext) = fixture.relationship_packet(&event, 1, 32);
    let staging = fixture.staging(&packet, &event);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let authority_guard = fixture.authority_guard(&store);

    let first = store
        .relationships()
        .receive_staged_relationship_with_authority_guard(
            &packet,
            &authority_guard,
            &plaintext,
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
        .receive_staged_relationship(&packet, &plaintext, &staging, &stale_reduction, |_| {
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
    let (packet, plaintext) = fixture.relationship_packet(&event, 1, 34);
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
            &plaintext,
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
    let (packet, plaintext) = fixture.decision_packet(&request, &decision, 1, 37);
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
            &plaintext,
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
    let (packet, plaintext) = fixture.relationship_packet(&event, 1, 42);
    let staging = fixture.staging(&packet, &event);
    let packet_id = packet.envelope().packet_id;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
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
    let database_path = reopened.database_path();
    drop(reopened);
    let database = redb::Database::open(database_path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "peer_governance_evidence",
        ))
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
            .any(|finding| finding.state == hub_store::StoreTableState::Degraded)
    );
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
    let (packet, plaintext) = fixture.decision_packet(&request, &decision, 1, 155);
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
        .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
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
    let store = Store::open(Some(temp.path())).unwrap();
    let event = fixture.event(1, None, 157);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (packet, plaintext) = fixture.relationship_packet(&event, 1, 157);
    let staging = fixture.staging(&packet, &event);
    store
        .relationships()
        .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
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
    let store = Store::open(Some(temp.path())).unwrap();
    let event = fixture.event(1, None, 161);
    let reduction = fixture.reduce(std::slice::from_ref(&event));
    let (packet, plaintext) = fixture.relationship_packet(&event, 1, 161);
    let staging = fixture.staging(&packet, &event);
    store
        .relationships()
        .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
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
    let store = Store::open(Some(temp.path())).unwrap();

    let (first_packet, first_plaintext) = fixture.relationship_packet(&event, 1, 44);
    let first_staging = fixture.staging(&first_packet, &event);
    store
        .relationships()
        .receive_staged_relationship(
            &first_packet,
            &first_plaintext,
            &first_staging,
            &reduction,
            |context| Ok(fixture.verified_receipt(context)),
        )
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

    let (second_packet, second_plaintext) = fixture.relationship_packet(&event, 2, 45);
    let second_staging = fixture.staging(&second_packet, &event);
    store
        .relationships()
        .receive_staged_relationship(
            &second_packet,
            &second_plaintext,
            &second_staging,
            &reduction,
            |context| Ok(fixture.verified_receipt(context)),
        )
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
    let store = Store::open(Some(temp.path())).unwrap();

    let (full_packet, full_plaintext) = fixture.relationship_packet(&event, 1, 47);
    let full_staging = fixture.staging(&full_packet, &event);
    store
        .relationships()
        .receive_staged_relationship(
            &full_packet,
            &full_plaintext,
            &full_staging,
            &full_reduction,
            |context| Ok(fixture.verified_receipt(context)),
        )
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
    let (subset_packet, subset_plaintext) =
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
            &subset_plaintext,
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
    let (first_packet, first_plaintext) = fixture.relationship_packet(&event, 1, 46);
    let first_staging = fixture.staging(&first_packet, &event);
    let first_id = first_packet.envelope().packet_id;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .receive_staged_relationship(
            &first_packet,
            &first_plaintext,
            &first_staging,
            &reduction,
            |context| Ok(fixture.verified_receipt(context)),
        )
        .unwrap();
    let stale = store
        .relationships()
        .load_staged_publication(fixture.peer, first_id)
        .unwrap()
        .unwrap();

    let (second_packet, second_plaintext) = fixture.relationship_packet(&event, 2, 47);
    let second_staging = fixture.staging(&second_packet, &event);
    store
        .relationships()
        .receive_staged_relationship(
            &second_packet,
            &second_plaintext,
            &second_staging,
            &reduction,
            |context| Ok(fixture.verified_receipt(context)),
        )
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
    let (packet, plaintext) = fixture.relationship_packet(&event, 1, 50);
    let staging = fixture.staging(&packet, &event);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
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
    let store = Store::open(Some(temp.path())).unwrap();

    for sequence in 1..=128_u64 {
        let (packet, plaintext) = fixture.relationship_packet(&event, sequence, sequence as u8);
        let staging = fixture.staging(&packet, &event);
        store
            .relationships()
            .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
                Ok(fixture.verified_receipt(context))
            })
            .unwrap();
    }
    let (rejected, rejected_plaintext) = fixture.relationship_packet(&event, 129, 129);
    let rejected_id = rejected.envelope().packet_id;
    let staging = fixture.staging(&rejected, &event);
    let held = store
        .relationships()
        .receive_staged_relationship(
            &rejected,
            &rejected_plaintext,
            &staging,
            &reduction,
            |context| Ok(fixture.verified_receipt(context)),
        )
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
    let store = Store::open(Some(temp.path())).unwrap();

    let valid_reduction = fixture.reduce(std::slice::from_ref(&staged_event));
    let mut tampered_plaintext = plaintext.clone();
    tampered_plaintext.push(0);
    assert!(matches!(
        store.relationships().receive_staged_relationship(
            &packet,
            &tampered_plaintext,
            &staging,
            &valid_reduction,
            |context| Ok(fixture.verified_receipt(context)),
        ),
        Err(hub_store::InboxStoreError::Relationship(
            RelationshipStoreError::StagingPacketMismatch
        ))
    ));

    assert!(matches!(
        store.relationships().receive_staged_relationship(
            &packet,
            &plaintext,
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
        let (packet, plaintext) = fixture.relationship_packet(&event, 1, 38);
        let staging = fixture.staging(&packet, &event);
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .relationships()
            .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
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
        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| {
                    finding.table == "relationships"
                        && finding.state == hub_store::StoreTableState::Degraded
                }),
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

struct RecoveredPublicationFixture {
    candidate: StagedRelationshipPublication,
    current_peer_governance: PeerGovernanceSnapshot,
    current_lane: RelationshipLaneReduction,
    publication: ValidatedRelationshipDocumentPublication,
}

struct Fixture {
    root: hub_crypto::RootSigningKey,
    device: DeviceKeyBundle,
    peer: AccountId,
    peer_root: hub_crypto::RootSigningKey,
    peer_device: DeviceKeyBundle,
    sender_manifest: DeviceManifest,
    initial_sender_manifest: DeviceManifest,
    peer_manifest: DeviceManifest,
    peer_authorize: RootGovernanceEnvelope,
    sender_governance: RelationshipGovernanceEvidence,
    initial_sender_governance: RelationshipGovernanceEvidence,
    governance: CompleteGovernance,
    initial_governance: CompleteGovernance,
    manifest_id: ManifestId,
    alternate_manifest_id: ManifestId,
    catalog: ManifestCatalog,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut ScriptEntropy::new()).unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([8; 32]);
        let authorize = root
            .authorize_device(
                &device,
                endpoint_secret.endpoint_id(),
                MailboxInboxId::from_bytes([9; 32]),
                refs([]),
                0,
            )
            .unwrap();
        let initial_governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let manifest = initial_governance.reduction().manifest.clone().unwrap();
        let initial_sender_governance =
            RelationshipGovernanceEvidence::new(vec![authorize.clone()]).unwrap();
        let alternate = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[14; 32], [15; 32], [16; 32]],
                index: 0,
            },
        )
        .unwrap();
        let alternate_authorize = root
            .authorize_device(
                &alternate,
                IrohEndpointId::from_bytes([18; 32]),
                MailboxInboxId::from_bytes([19; 32]),
                refs([authorize.unsigned.governance_op_id]),
                1,
            )
            .unwrap();
        let operations = [authorize.clone(), alternate_authorize];
        let governance = validate_complete_governance(root.account_id(), &operations).unwrap();
        let mut sender_governance = operations.to_vec();
        sender_governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let sender_governance = RelationshipGovernanceEvidence::new(sender_governance).unwrap();
        let alternate_manifest = governance.reduction().manifest.clone().unwrap();
        let peer_root = AccountMnemonic::import(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let peer_device = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[24; 32], [25; 32], [26; 32]],
                index: 0,
            },
        )
        .unwrap();
        let peer_authorize = peer_root
            .authorize_device(
                &peer_device,
                IrohEndpointId::from_bytes([28; 32]),
                MailboxInboxId::from_bytes([29; 32]),
                refs([]),
                0,
            )
            .unwrap();
        let peer_governance = validate_complete_governance(
            peer_root.account_id(),
            std::slice::from_ref(&peer_authorize),
        )
        .unwrap();
        let peer_manifest = peer_governance.reduction().manifest.clone().unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, std::slice::from_ref(&authorize))
            .unwrap();
        catalog
            .validate_and_insert(&alternate_manifest, &operations)
            .unwrap();
        catalog
            .validate_and_insert(&peer_manifest, std::slice::from_ref(&peer_authorize))
            .unwrap();
        Self {
            root,
            device,
            peer: peer_root.account_id(),
            peer_root,
            peer_device,
            sender_manifest: alternate_manifest.clone(),
            initial_sender_manifest: manifest.clone(),
            peer_manifest,
            peer_authorize,
            sender_governance,
            initial_sender_governance,
            governance,
            initial_governance,
            manifest_id: manifest.manifest_id,
            alternate_manifest_id: alternate_manifest.manifest_id,
            catalog,
        }
    }

    fn account(&self) -> AccountId {
        self.root.account_id()
    }

    fn prepare_recovered_publication(
        &self,
        store: &Store,
        marker: u8,
    ) -> RecoveredPublicationFixture {
        let event = self.event(1, None, marker);
        let staged_lane =
            self.reduce_with_governance(&self.initial_governance, std::slice::from_ref(&event));
        let (packet, plaintext) = self.relationship_packet_with_manifest(
            &event,
            u64::from(marker),
            marker,
            &self.initial_sender_manifest,
        );
        let staging =
            self.staging_with_governance(&packet, &event, self.initial_sender_governance.clone());
        store
            .relationships()
            .receive_staged_relationship(&packet, &plaintext, &staging, &staged_lane, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        let candidate = store
            .relationships()
            .load_staged_publication(self.peer, packet.envelope().packet_id)
            .unwrap()
            .unwrap();
        store
            .peer_governance()
            .merge_verified_closure(self.peer, self.account(), self.sender_governance.as_slice())
            .unwrap();
        let current_peer_governance = store
            .peer_governance()
            .snapshot(self.peer, self.account())
            .unwrap()
            .unwrap();
        let current_lane = self.reduce(std::slice::from_ref(&event));
        let publication = prepare_relationship_document_publication(
            staging.relationship_descriptor.clone(),
            None,
            staging.records.as_slice(),
        )
        .unwrap();
        RecoveredPublicationFixture {
            candidate,
            current_peer_governance,
            current_lane,
            publication,
        }
    }

    fn sender_governance_after_current(&self) -> Vec<RootGovernanceEnvelope> {
        let device = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[72; 32], [73; 32], [74; 32]],
                index: 0,
            },
        )
        .unwrap();
        let references = GovernanceRefs::new(
            self.sender_manifest
                .id_body
                .governance_heads
                .as_slice()
                .to_vec(),
        )
        .unwrap();
        let authorization = self
            .root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([75; 32]),
                self.sender_manifest.id_body.mailbox_inbox_id,
                references,
                2,
            )
            .unwrap();
        let mut operations = self.sender_governance.as_slice().to_vec();
        operations.push(authorization);
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        operations
    }

    fn authority_guard(&self, store: &Store) -> hub_store::PeerGovernanceFrontierGuard {
        store
            .peer_governance()
            .snapshot_with_guard(self.peer, self.account())
            .unwrap()
            .1
    }

    fn governance_after_peer_revoke(&self) -> Vec<RootGovernanceEnvelope> {
        let replacement = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[61; 32], [62; 32], [63; 32]],
                index: 0,
            },
        )
        .unwrap();
        let authorization = self
            .peer_root
            .authorize_device(
                &replacement,
                IrohEndpointId::from_bytes([64; 32]),
                self.peer_manifest.id_body.mailbox_inbox_id,
                refs([self.peer_authorize.unsigned.governance_op_id]),
                1,
            )
            .unwrap();
        let revoke = self
            .peer_root
            .revoke_device(
                self.peer_device.device_id(),
                self.peer_device.generation(),
                0,
                None,
                refs([authorization.unsigned.governance_op_id]),
                2,
            )
            .unwrap();
        vec![self.peer_authorize.clone(), authorization, revoke]
    }

    fn selector(&self) -> RelationshipLaneSelector {
        RelationshipLaneSelector {
            event_account: self.account(),
            peer_account: self.peer,
            device_id: self.device.device_id(),
            device_generation: 1,
        }
    }

    fn event(
        &self,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEvent {
        self.event_with_manifest(self.manifest_id, sequence, previous, marker)
    }

    fn event_with_manifest(
        &self,
        manifest_id: ManifestId,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let payload = RelationshipContactRequested {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: self.peer,
            display_name: hub_core::bounded::BoundedString::new("Peer".to_owned()).unwrap(),
            avatar_included: false,
        };
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: self.account(),
            peer_account: self.peer,
            author_device_id: self.device.device_id(),
            author_device_generation: 1,
            author_manifest_id: manifest_id,
            lane_seq: sequence,
            previous_event_id: previous,
            causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
            created_at_ms: u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        self.device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body,
            })
            .unwrap()
    }

    fn decision_event(
        &self,
        request: &SignedRelationshipEvent,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let requested = decode_canonical_body::<RelationshipContactRequested>(
            request.unsigned.id_body.event_body.as_slice(),
        )
        .unwrap();
        let payload = RelationshipContactAccepted {
            version: WireVersion::new(),
            request_id: requested.request_id,
            peer_account: self.account(),
            requested_event_id: request.unsigned.event_id,
        };
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: self.peer,
            peer_account: self.account(),
            author_device_id: self.peer_device.device_id(),
            author_device_generation: self.peer_device.generation(),
            author_manifest_id: self.peer_manifest.manifest_id,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(vec![request.unsigned.event_id])
                .unwrap(),
            created_at_ms: u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_ACCEPTED,
            event_body: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        self.peer_device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body,
            })
            .unwrap()
    }

    fn reduce_decision(&self, event: &SignedRelationshipEvent) -> RelationshipLaneReduction {
        let governance =
            validate_complete_governance(self.peer, std::slice::from_ref(&self.peer_authorize))
                .unwrap();
        reduce_relationship_lane(RelationshipLaneInput {
            selector: RelationshipLaneSelector {
                event_account: self.peer,
                peer_account: self.account(),
                device_id: self.peer_device.device_id(),
                device_generation: self.peer_device.generation(),
            },
            governance: &governance,
            events: std::slice::from_ref(event),
            freeze_openings: &[],
            manifests: &self.catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap()
    }

    fn reduce(&self, events: &[SignedRelationshipEvent]) -> RelationshipLaneReduction {
        self.reduce_with_governance(&self.governance, events)
    }

    fn reduce_with_governance(
        &self,
        governance: &CompleteGovernance,
        events: &[SignedRelationshipEvent],
    ) -> RelationshipLaneReduction {
        reduce_relationship_lane(RelationshipLaneInput {
            selector: self.selector(),
            governance,
            events,
            freeze_openings: &[],
            manifests: &self.catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap()
    }

    fn relationship_packet(
        &self,
        event: &SignedRelationshipEvent,
        sequence: u64,
        marker: u8,
    ) -> (VerifiedPacket, Vec<u8>) {
        self.relationship_packet_with_manifest(event, sequence, marker, &self.sender_manifest)
    }

    fn relationship_packet_with_manifest(
        &self,
        event: &SignedRelationshipEvent,
        sequence: u64,
        marker: u8,
        sender_manifest: &DeviceManifest,
    ) -> (VerifiedPacket, Vec<u8>) {
        let selected = decode_canonical_body::<RelationshipContactRequested>(
            event.unsigned.id_body.event_body.as_slice(),
        )
        .unwrap();
        let sender_entry = sender_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.device.device_id())
            .unwrap();
        let card = self
            .device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.account(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: sender_entry.iroh_endpoint_id,
                route: None,
                manifest_id: sender_manifest.manifest_id,
                manifest_generation: sender_manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([50; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: sender_manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
            })
            .unwrap();
        let payload = FriendRequestPayload {
            version: WireVersion::new(),
            request_id: selected.request_id,
            proof: self.proof(event),
            return_hub_card: card,
            display_name: selected.display_name,
            small_avatar: None,
        };
        let plaintext = encode_canonical_body(&payload).unwrap();
        let envelope = encrypt_packet(
            &self.device,
            sender_manifest,
            &self.peer_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: 0,
                packet_seq: sequence,
                created_at_ms: 1_000 + sequence,
                expires_at_ms: None,
                kind: PacketKind::FRIEND_REQUEST,
                content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &plaintext,
            &mut PatternEntropy(marker),
        )
        .unwrap();
        decrypt_verified_packet(
            &self.peer_device,
            &self.peer_manifest,
            sender_manifest,
            &envelope,
            10_000,
        )
        .unwrap()
    }

    fn decision_packet(
        &self,
        request: &SignedRelationshipEvent,
        decision: &SignedRelationshipEvent,
        sequence: u64,
        marker: u8,
    ) -> (VerifiedPacket, Vec<u8>) {
        let requested = decode_canonical_body::<RelationshipContactRequested>(
            request.unsigned.id_body.event_body.as_slice(),
        )
        .unwrap();
        let sender_entry = self
            .peer_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.peer_device.device_id())
            .unwrap();
        let card = self
            .peer_device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.peer,
                rotation_epoch: 1,
                signer_device_id: self.peer_device.device_id(),
                signer_device_generation: self.peer_device.generation(),
                signer_public_key: self.peer_device.signing_key().public_key(),
                iroh_endpoint_id: sender_entry.iroh_endpoint_id,
                route: None,
                manifest_id: self.peer_manifest.manifest_id,
                manifest_generation: self.peer_manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([65; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.peer_manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
            })
            .unwrap();
        let payload = FriendDecisionPayload {
            version: WireVersion::new(),
            request_id: requested.request_id,
            decision_kind: FriendDecisionKind::ACCEPTED,
            proof: self.proof(decision),
            return_hub_card: card,
        };
        let plaintext = encode_canonical_body(&payload).unwrap();
        let envelope = encrypt_packet(
            &self.peer_device,
            &self.peer_manifest,
            &self.sender_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: 0,
                packet_seq: sequence,
                created_at_ms: 1_000 + sequence,
                expires_at_ms: None,
                kind: PacketKind::FRIEND_DECISION,
                content_type: ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &plaintext,
            &mut PatternEntropy(marker),
        )
        .unwrap();
        decrypt_verified_packet(
            &self.device,
            &self.sender_manifest,
            &self.peer_manifest,
            &envelope,
            10_000,
        )
        .unwrap()
    }

    fn proof(&self, event: &SignedRelationshipEvent) -> RelationshipLaneProofCarrier {
        RelationshipLaneProofCarrier::active(hub_core::relationship::RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: hub_core::relationship::RelationshipLaneEvents::new(vec![event.clone()])
                .unwrap(),
        })
    }

    fn staging(
        &self,
        packet: &VerifiedPacket,
        event: &SignedRelationshipEvent,
    ) -> RelationshipStaging {
        self.staging_with_governance(packet, event, self.sender_governance.clone())
    }

    fn staging_with_governance(
        &self,
        packet: &VerifiedPacket,
        event: &SignedRelationshipEvent,
        governance: RelationshipGovernanceEvidence,
    ) -> RelationshipStaging {
        let envelope = packet.envelope();
        let descriptor = RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: self.peer,
            peer_account: self.account(),
            generation: 1,
        };
        let proof = self.proof(event);
        let records = RelationshipDocumentRecords::new(vec![
            RelationshipDocumentRecord::relationship_event(event).unwrap(),
        ])
        .unwrap();
        let body = RelationshipStagingHashBody {
            version: WireVersion::new(),
            local_account: self.peer,
            packet_id: envelope.packet_id,
            delivery_id: envelope.delivery_id,
            delivery_revision: envelope.delivery_revision,
            target_event_id: event.unsigned.event_id,
            relationship_descriptor: descriptor,
            proof,
            governance,
            records,
        };
        let staging_hash = derive_relationship_staging_hash(&body).unwrap();
        RelationshipStaging {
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
        }
    }

    fn decision_staging(
        &self,
        packet: &VerifiedPacket,
        event: &SignedRelationshipEvent,
    ) -> RelationshipStaging {
        let envelope = packet.envelope();
        let descriptor = RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: self.account(),
            peer_account: self.peer,
            generation: 1,
        };
        let proof = self.proof(event);
        let records = RelationshipDocumentRecords::new(vec![
            RelationshipDocumentRecord::relationship_event(event).unwrap(),
        ])
        .unwrap();
        let governance =
            RelationshipGovernanceEvidence::new(vec![self.peer_authorize.clone()]).unwrap();
        let body = RelationshipStagingHashBody {
            version: WireVersion::new(),
            local_account: self.account(),
            packet_id: envelope.packet_id,
            delivery_id: envelope.delivery_id,
            delivery_revision: envelope.delivery_revision,
            target_event_id: event.unsigned.event_id,
            relationship_descriptor: descriptor,
            proof,
            governance,
            records,
        };
        let staging_hash = derive_relationship_staging_hash(&body).unwrap();
        RelationshipStaging {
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
        }
    }

    fn persist_account_view_evidence(&self, store: &Store, include_current_sender: bool) {
        store
            .governance()
            .append(&self.peer_authorize, &[])
            .unwrap();
        let mut peer_catalog = ManifestCatalog::new();
        peer_catalog
            .validate_and_insert(
                &self.peer_manifest,
                std::slice::from_ref(&self.peer_authorize),
            )
            .unwrap();
        store
            .manifests()
            .put_trusted(
                &peer_catalog
                    .validated_manifest(self.peer_manifest.manifest_id)
                    .unwrap(),
            )
            .unwrap();
        store
            .manifests()
            .put_trusted(
                &self
                    .catalog
                    .validated_manifest(self.initial_sender_manifest.manifest_id)
                    .unwrap(),
            )
            .unwrap();
        if include_current_sender {
            store
                .manifests()
                .put_trusted(
                    &self
                        .catalog
                        .validated_manifest(self.sender_manifest.manifest_id)
                        .unwrap(),
                )
                .unwrap();
        }
    }

    fn publish_staged_relationship(
        &self,
        store: &Store,
        marker: u8,
    ) -> (
        SignedRelationshipEvent,
        RelationshipLaneReduction,
        hub_core::ids::PacketId,
    ) {
        let event = self.event(1, None, marker);
        let reduction = self.reduce(std::slice::from_ref(&event));
        let (packet, plaintext) = self.relationship_packet(&event, 1, marker);
        let staging = self.staging(&packet, &event);
        let packet_id = packet.envelope().packet_id;
        store
            .relationships()
            .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        let candidate = store
            .relationships()
            .load_staged_publication(self.peer, packet_id)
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
        (event, reduction, packet_id)
    }

    /// Stages and publishes one relationship carried under the sender's initial governance, so
    /// its later manifest stays untrusted.
    fn publish_initially_staged_relationship(
        &self,
        store: &Store,
        marker: u8,
    ) -> (RelationshipLaneReduction, hub_core::ids::PacketId) {
        let event = self.event(1, None, marker);
        let reduction =
            self.reduce_with_governance(&self.initial_governance, std::slice::from_ref(&event));
        let (packet, plaintext) = self.relationship_packet_with_manifest(
            &event,
            1,
            marker,
            &self.initial_sender_manifest,
        );
        let staging =
            self.staging_with_governance(&packet, &event, self.initial_sender_governance.clone());
        let packet_id = packet.envelope().packet_id;
        store
            .relationships()
            .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        let candidate = store
            .relationships()
            .load_staged_publication(self.peer, packet_id)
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
        (reduction, packet_id)
    }

    fn stage_relationship(
        &self,
        store: &Store,
        marker: u8,
    ) -> hub_core::relationship_publication::RelationshipPublication {
        let event = self.event(1, None, marker);
        let reduction = self.reduce(std::slice::from_ref(&event));
        let (packet, plaintext) = self.relationship_packet(&event, u64::from(marker), marker);
        let staging = self.staging(&packet, &event);
        store
            .relationships()
            .receive_staged_relationship(&packet, &plaintext, &staging, &reduction, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        store
            .relationships()
            .load_staged_publication(self.peer, packet.envelope().packet_id)
            .unwrap()
            .unwrap()
            .marker
    }

    fn validated_checkpoint(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        peer_lane: &RelationshipLaneReduction,
    ) -> ValidatedAccountViewCheckpoint {
        self.validated_checkpoint_with_token(candidate, peer_lane, candidate.evidence_token())
    }

    fn validated_checkpoint_with_token(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        peer_lane: &RelationshipLaneReduction,
        evidence_token: [u8; 32],
    ) -> ValidatedAccountViewCheckpoint {
        let local_governance =
            validate_complete_governance(candidate.account_id(), candidate.governance()).unwrap();
        let documents = DocumentCatalog::new(candidate.account_id(), &[]).unwrap();
        let external_contacts = ExternalContactEvidenceCatalog::empty();
        let base = reduce_account(AccountReducerInput {
            account_id: candidate.account_id(),
            governance: &local_governance,
            sources: &[],
            documents: &documents,
            external_contacts: &external_contacts,
        })
        .unwrap();

        let local_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: candidate.account_id(),
            peer_account: self.account(),
            lanes: &[],
            quarantine: RelationshipDirectionQuarantine::default(),
        })
        .unwrap();
        let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: self.account(),
            peer_account: candidate.account_id(),
            lanes: std::slice::from_ref(peer_lane),
            quarantine: RelationshipDirectionQuarantine::default(),
        })
        .unwrap();
        let pair = reduce_relationship_pair(RelationshipPairInput {
            local_account: candidate.account_id(),
            peer_account: self.account(),
            local_direction: &local_direction,
            peer_direction: &peer_direction,
        })
        .unwrap();
        let source_operations: [&hub_viewbase::AcceptedSourceOperation; 0] = [];
        let private_policies =
            reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
                local_account: candidate.account_id(),
                peer_account: self.account(),
                source_operations: &source_operations,
                public_pair: &pair,
            })
            .unwrap();
        let relationship = project_account_relationship(&pair, &private_policies).unwrap();
        let built = build_account_view(&base, &[relationship], evidence_token).unwrap();

        assert_eq!(candidate.quarantine_frontier().lane_count, 0);
        assert_eq!(candidate.quarantine_frontier().selector_count, 0);
        assert_eq!(candidate.quarantine_frontier().peer_gate_count, 1);
        let mut next_quarantine =
            RelationshipQuarantineFrontier::empty(candidate.account_id()).unwrap();
        next_quarantine.revision = candidate.quarantine_frontier().revision + 1;
        let document_frontiers = candidate
            .documents()
            .iter()
            .map(|document| AccountDocumentFrontier {
                document_id: document.document_id,
                descriptor: document.descriptor.clone(),
                revision: document.revision,
                heads: SyncHeads::new(document.heads.clone()).unwrap(),
            })
            .collect();
        let peer_frontiers = candidate
            .peer_governance()
            .iter()
            .map(|peer| peer.frontier.clone().unwrap())
            .collect();
        let frontier = AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: candidate.account_id(),
            governance_heads: AccountGovernanceHeads::new(candidate.governance_frontier().to_vec())
                .unwrap(),
            source_heads: base.snapshot().id_body.source_heads.clone(),
            quarantine: next_quarantine,
            documents: AccountDocumentFrontiers::new(document_frontiers).unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(peer_frontiers).unwrap(),
        };
        prepare_account_view_checkpoint(&built, frontier, std::collections::BTreeMap::new())
            .unwrap()
    }

    fn verified_receipt(&self, context: InboxReceiveContext<'_>) -> VerifiedReceipt {
        verify_receipt_for_manifest(&self.receipt(context), &self.peer_manifest).unwrap()
    }

    fn verified_local_receipt(&self, context: InboxReceiveContext<'_>) -> VerifiedReceipt {
        let receipt = self
            .device
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.device.device_id(),
                receiving_device_generation: self.device.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000 + context.receipt_seq,
                ext: Default::default(),
            })
            .unwrap();
        verify_receipt_for_manifest(&receipt, &self.sender_manifest).unwrap()
    }

    fn receipt(&self, context: InboxReceiveContext<'_>) -> Receipt {
        self.peer_device
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.peer_device.device_id(),
                receiving_device_generation: self.peer_device.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000 + context.receipt_seq,
                ext: Default::default(),
            })
            .unwrap()
    }
}

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl ScriptEntropy {
    fn new() -> Self {
        Self {
            values: [[4; 32], [5; 32], [6; 32]],
            index: 0,
        }
    }
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        let value = self
            .values
            .get(self.index)
            .ok_or(EntropyError::Unavailable)?;
        for (index, byte) in destination.iter_mut().enumerate() {
            *byte = value[index % value.len()];
        }
        self.index += 1;
        Ok(())
    }
}

fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
    GovernanceRefs::new(ids.into()).unwrap()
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
