#![cfg(windows)]

use crate::{
    DocumentDescriptor, InboxReceiveContext, PeerGovernanceSnapshot, SenderSelector,
    StagedRelationshipPublication, Store, UntrustedAccountViewEvidence,
};
use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers,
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
        ManifestId, PacketId, RelationshipEventId,
    },
    manifest::{DeviceManifest, DirectAddresses, RelayUrls},
    receipt::{Receipt, ReceiptUnsigned},
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRequested,
        RelationshipEventIdBody, RelationshipEventUnsigned, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecords, RelationshipGovernanceEvidence,
        RelationshipStaging, RelationshipStagingHashBody, derive_relationship_staging_hash,
    },
    relationship_store::RelationshipQuarantineFrontier,
    wire::{
        ContentType, DocumentKind, FriendDecisionKind, FriendSubmissionSecret, PacketKind,
        PayloadClass, ReceiptStatus, RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PacketMetadata, VerifiedPacket, VerifiedReceipt, decrypt_verified_packet, encrypt_packet,
    encrypt_packet_with_nonce, verify_receipt_for_manifest,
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
use redb::{ReadableDatabase, ReadableTable, TableDefinition};

use crate as store_api;
use crate as hub_store;
#[path = "../../tests/support/relationship_repository.rs"]
mod signed_fixture;
use signed_fixture::*;

#[test]
fn atomic_retirement_keeps_signed_evidence_rolls_back_failures_and_reopens() {
    use crate::{
        DocumentStoreError, RelationshipDocumentDescriptor, RelationshipRetirementOutcome,
        SourceSelector, SourceStoreError,
    };
    use hub_core::{
        governance::{OperationIdBody, SignedOpUnsigned, derive_operation_id},
        relationship_policy::{
            PrivateOperationParents, PrivateRelationshipParents, PrivateRelationshipPolicyBody,
            PrivateRelationshipPolicyPayload, RelationshipRetired, RequestIgnored,
        },
        wire::{DeviceOperationKind, PrivateRelationshipPolicyCode},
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
        .compare_and_replace(&note, None, &[], b"concurrent-note")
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
    let next_events = [request.clone(), next.clone()];
    let next_lane = fixture.reduce(&next_events);
    let (packet, plaintext) = fixture.relationship_packet_with_evidence(
        &next,
        2,
        173,
        &fixture.sender_manifest,
        &next_events,
    );
    let staging = fixture.staging_with_evidence(
        &packet,
        &next,
        fixture.sender_governance.clone(),
        &next_events,
    );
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
