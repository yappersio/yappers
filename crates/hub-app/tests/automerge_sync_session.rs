use automerge::{
    AutoCommit, ROOT, ScalarValue,
    sync::{Message, MessageVersion, State, SyncDoc},
    transaction::Transactable,
};
use hub_app::{
    HubApp,
    sync::{
        AccountDocumentDescriptor, AuthorizedDocumentSyncOffer, DocumentActor,
        DocumentCatchUpError, DocumentError, DocumentLimits, DocumentRegistry,
        DocumentSyncSessionError,
    },
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    device_sync::{AutomergeMessageBytes, SyncBudget},
    device_sync::{AutomergeSyncMessage, SyncOpen},
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceRefs, OperationIdBody, ScopeIdBody, SignedOp, SignedOpUnsigned,
        derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, ManifestId, OperationId},
    wire::{DeviceOperationKind, DocumentKind, Ed25519Signature, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::PeerSyncKey;
use hub_viewbase::{DomainOperationRejectionReason, validate_complete_governance};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[cfg(all(test, feature = "scale-lab"))]
#[path = "automerge_sync_session/measurement.rs"]
mod measurement;

struct Fixture {
    app_a: HubApp,
    app_b: HubApp,
    device_a: DeviceKeyBundle,
    device_b: DeviceKeyBundle,
    descriptor: AccountDocumentDescriptor,
    manifest_id: ManifestId,
}

fn fixture(path_a: &std::path::Path, path_b: &std::path::Path) -> Fixture {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let device_a = device(1);
    let device_b = device(2);
    let authorize_a = root
        .authorize_device(
            &device_a,
            stable_endpoint(account_id, &device_a, 11),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let authorize_b = root
        .authorize_device(
            &device_b,
            stable_endpoint(account_id, &device_b, 12),
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let governance = vec![authorize_a.clone(), authorize_b.clone()];
    let manifest_id = validate_complete_governance(account_id, &governance)
        .unwrap()
        .reduction()
        .manifest
        .clone()
        .unwrap()
        .manifest_id;
    let descriptor = account_core_descriptor(account_id);
    let app_a = HubApp::open(Some(path_a)).unwrap();
    let app_b = HubApp::open(Some(path_b)).unwrap();
    for app in [&app_a, &app_b] {
        let first = app.store().governance().append(&authorize_a, &[]).unwrap();
        app.store()
            .governance()
            .append(&authorize_b, &first)
            .unwrap();
        app.rebuild_account(account_id, std::slice::from_ref(&descriptor.body))
            .unwrap();
        app.rebuild_account_view(account_id).unwrap();
    }
    Fixture {
        app_a,
        app_b,
        device_a,
        device_b,
        descriptor,
        manifest_id,
    }
}

#[test]
fn automerge_unsigned_op_has_no_effect() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let operation = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    let local = operation.clone();
    fixture
        .app_b
        .local_documents()
        .publish(
            &local,
            None,
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();

    let mut session_a = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut session_b = open_session_b(&fixture, SyncBudget::profile_maximum());
    for _ in 0..16 {
        let b_to_a = session_b.next_message().unwrap();
        if let Some(message) = &b_to_a {
            session_a.receive_message(message).unwrap();
        }
        let a_to_b = session_a.next_message().unwrap();
        if let Some(message) = &a_to_b {
            session_b.receive_message(message).unwrap();
        }
        if b_to_a.is_none() && a_to_b.is_none() {
            break;
        }
    }
    assert!(session_a.next_message().unwrap().is_none());
    assert!(session_b.next_message().unwrap().is_none());
    drop(session_a);
    drop(session_b);

    let mut persisted = DocumentRegistry::new(fixture.app_a.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        persisted.document_mut().extract().unwrap().operations,
        vec![operation.clone()]
    );
    drop(persisted);
    let trusted_before = fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
        )
        .unwrap();

    let mut invalid_variant = operation;
    invalid_variant.device_signature = Ed25519Signature::from_bytes([77; 64]);
    let unauthorized_device = device(3);
    let unauthorized_operation = signed_operation(
        &unauthorized_device,
        &fixture.descriptor,
        fixture.manifest_id,
    );
    let mut b_document = DocumentRegistry::new(fixture.app_b.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    b_document.document_mut().append(&invalid_variant).unwrap();
    b_document
        .document_mut()
        .append(&unauthorized_operation)
        .unwrap();
    fixture
        .app_b
        .local_documents()
        .persist_candidate(&mut b_document)
        .unwrap();
    drop(b_document);
    let mut variant_session_a = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut variant_session_b = open_session_b(&fixture, SyncBudget::profile_maximum());
    for _ in 0..16 {
        let b_to_a = variant_session_b.next_message().unwrap();
        if let Some(message) = &b_to_a {
            variant_session_a.receive_message(message).unwrap();
        }
        let a_to_b = variant_session_a.next_message().unwrap();
        if let Some(message) = &a_to_b {
            variant_session_b.receive_message(message).unwrap();
        }
        if b_to_a.is_none() && a_to_b.is_none() {
            break;
        }
    }
    drop(variant_session_a);
    drop(variant_session_b);
    let mut replicated_variants = DocumentRegistry::new(fixture.app_a.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        replicated_variants
            .document_mut()
            .extract()
            .unwrap()
            .operations
            .len(),
        3
    );
    drop(replicated_variants);
    let trusted_after = fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
        )
        .unwrap();
    assert_eq!(
        trusted_after.account.snapshot(),
        trusted_before.account.snapshot()
    );
    let source_b = trusted_after
        .sources
        .iter()
        .find(|source| source.device_id() == fixture.device_b.device_id())
        .unwrap();
    assert_eq!(source_b.accepted().len(), 1);
    assert_eq!(
        source_b.accepted()[0].operation().unsigned.operation_id,
        invalid_variant.unsigned.operation_id
    );
    let peer_key = PeerSyncKey::new(
        fixture.descriptor.account_id,
        fixture.descriptor.document_id,
        fixture.device_b.device_id(),
        fixture.device_b.generation(),
    )
    .unwrap();
    assert!(
        fixture
            .app_a
            .store()
            .documents()
            .peer_sync_state(peer_key)
            .unwrap()
            .is_some()
    );

    let account_id = fixture.descriptor.account_id;
    let descriptor = fixture.descriptor.clone();
    let manifest_id = fixture.manifest_id;
    let device_a_id = fixture.device_a.device_id();
    let device_a_generation = fixture.device_a.generation();
    let device_b_id = fixture.device_b.device_id();
    let device_b_generation = fixture.device_b.generation();
    drop(fixture);

    let reopened_a = HubApp::open(Some(dir_a.path())).unwrap();
    let reopened_b = HubApp::open(Some(dir_b.path())).unwrap();
    for app in [&reopened_a, &reopened_b] {
        app.rebuild_account(account_id, std::slice::from_ref(&descriptor.body))
            .unwrap();
    }
    let context_a = reopened_a
        .authorize_sync_peer(
            account_id,
            device_b_id,
            device_b_generation,
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    let context_b = reopened_b
        .authorize_sync_peer(
            account_id,
            device_a_id,
            device_a_generation,
            IrohEndpointId::from_bytes([11; 32]),
        )
        .unwrap();
    let mut resumed_a = reopened_a
        .open_document_sync_session(
            context_a,
            &sync_open(&descriptor, manifest_id, device_b_id, device_b_generation),
            descriptor.clone(),
            DocumentActor::new(device_a_id, device_a_generation).unwrap(),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let mut resumed_b = reopened_b
        .open_document_sync_session(
            context_b,
            &sync_open(&descriptor, manifest_id, device_a_id, device_a_generation),
            descriptor.clone(),
            DocumentActor::new(device_b_id, device_b_generation).unwrap(),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    for _ in 0..8 {
        let b_to_a = resumed_b.next_message().unwrap();
        if let Some(message) = &b_to_a {
            resumed_a.receive_message(message).unwrap();
        }
        let a_to_b = resumed_a.next_message().unwrap();
        if let Some(message) = &a_to_b {
            resumed_b.receive_message(message).unwrap();
        }
        if b_to_a.is_none() && a_to_b.is_none() {
            break;
        }
    }
    drop(resumed_a);
    drop(resumed_b);
    let mut reloaded = DocumentRegistry::new(reopened_a.store())
        .load_or_create(
            descriptor.clone(),
            DocumentActor::new(device_a_id, device_a_generation).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        reloaded.document_mut().extract().unwrap().operations.len(),
        3
    );
    drop(reloaded);
    let trusted_restarted = reopened_a
        .rebuild_account(
            descriptor.account_id,
            std::slice::from_ref(&descriptor.body),
        )
        .unwrap();
    assert_eq!(
        trusted_restarted.account.snapshot(),
        trusted_before.account.snapshot()
    );
}

#[test]
fn automerge_sync_limits_history_growth() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let limits = DocumentLimits::bounded(16 * 1024 * 1024, 3, 32, 16 * 1024 * 1024, 32).unwrap();
    let mut previous = None;
    for source_seq in 1..=2 {
        let operation = opaque_operation(
            &fixture.device_b,
            &fixture.descriptor,
            fixture.manifest_id,
            source_seq,
            previous,
        );
        previous = Some(operation.unsigned.operation_id);
        append_remote_history(&fixture, &operation);
        sync_history_with_limits(&fixture, limits).unwrap();
    }

    let Fixture {
        app_a,
        app_b,
        device_a,
        device_b,
        descriptor,
        manifest_id,
    } = fixture;
    drop(app_a);
    drop(app_b);
    let fixture = Fixture {
        app_a: HubApp::open(Some(dir_a.path())).unwrap(),
        app_b: HubApp::open(Some(dir_b.path())).unwrap(),
        device_a,
        device_b,
        descriptor,
        manifest_id,
    };
    for app in [&fixture.app_a, &fixture.app_b] {
        app.rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
        )
        .unwrap();
    }

    let third = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        3,
        previous,
    );
    previous = Some(third.unsigned.operation_id);
    append_remote_history(&fixture, &third);
    sync_history_with_limits(&fixture, limits).unwrap();
    let baseline = fixture
        .app_a
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap()
        .unwrap();

    let fourth = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        4,
        previous,
    );
    append_remote_history(&fixture, &fourth);
    for _ in 0..2 {
        let error = sync_history_with_limits(&fixture, limits).unwrap_err();
        assert!(matches!(
            *error,
            DocumentSyncSessionError::Document(DocumentError::ChangesLimit {
                actual: 4,
                limit: 3
            })
        ));
        let after = fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id,
            )
            .unwrap()
            .unwrap();
        assert_eq!(after.descriptor, baseline.descriptor);
        assert_eq!(after.heads, baseline.heads);
        assert_eq!(after.bytes, baseline.bytes);
        let mut persisted = DocumentRegistry::new(fixture.app_a.store())
            .load_or_create(fixture.descriptor.clone(), actor(&fixture.device_a), limits)
            .unwrap();
        assert_eq!(persisted.document_mut().metrics().change_count, 3);
    }
}

/// #6: a local publish keeps a sibling's stored sync state (the append only adds changes), and
/// the next sync from that kept state still converges.
#[test]
fn a_local_publish_keeps_sibling_sync_state_and_sync_still_converges() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let note = AccountDocumentDescriptor::note(fixture.descriptor.account_id, 7, 1).unwrap();
    let first = opaque_operation(&fixture.device_b, &note, fixture.manifest_id, 1, None);
    let first_outcome = fixture
        .app_b
        .local_documents()
        .publish(
            &first,
            None,
            note.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    exchange_document(&fixture, &note);
    let peer_key = PeerSyncKey::new(
        note.account_id,
        note.document_id,
        fixture.device_a.device_id(),
        fixture.device_a.generation(),
    )
    .unwrap();
    let state = |app: &HubApp| app.store().documents().peer_sync_state(peer_key).unwrap();
    let before = state(&fixture.app_b).expect("the sync stored the sibling's state");

    let second = opaque_operation(
        &fixture.device_b,
        &note,
        fixture.manifest_id,
        2,
        Some(first.unsigned.operation_id),
    );
    fixture
        .app_b
        .local_documents()
        .publish(
            &second,
            Some(first_outcome.source_head),
            note.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        state(&fixture.app_b),
        Some(before),
        "the local append kept the sibling's sync state"
    );

    exchange_document(&fixture, &note);
    let mut persisted = DocumentRegistry::new(fixture.app_a.store())
        .load_or_create(
            note.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
        )
        .unwrap();
    let operations = persisted.document_mut().extract().unwrap().operations;
    assert_eq!(
        operations.len(),
        2,
        "the sibling received the new operation"
    );
}

#[test]
fn note_partition_evidence_rebuilds_one_cross_document_source_chain() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let note = AccountDocumentDescriptor::note(fixture.descriptor.account_id, 7, 1).unwrap();
    let activity = AccountDocumentDescriptor::note(fixture.descriptor.account_id, 8, 1).unwrap();
    let note_operation = opaque_operation(&fixture.device_b, &note, fixture.manifest_id, 1, None);
    let note_outcome = fixture
        .app_b
        .local_documents()
        .publish(
            &note_operation.clone(),
            None,
            note.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    let activity_operation = opaque_operation(
        &fixture.device_b,
        &activity,
        fixture.manifest_id,
        2,
        Some(note_operation.unsigned.operation_id),
    );
    fixture
        .app_b
        .local_documents()
        .publish(
            &activity_operation.clone(),
            Some(note_outcome.source_head),
            activity.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();

    exchange_document(&fixture, &activity);
    exchange_document(&fixture, &note);
    for (descriptor, expected) in [
        (&note, note_operation.unsigned.operation_id),
        (&activity, activity_operation.unsigned.operation_id),
    ] {
        let mut persisted = DocumentRegistry::new(fixture.app_a.store())
            .load_or_create(
                descriptor.clone(),
                actor(&fixture.device_a),
                DocumentLimits::production(),
            )
            .unwrap();
        assert_eq!(
            persisted.document_mut().extract().unwrap().operations[0]
                .unsigned
                .operation_id,
            expected
        );
    }

    let rebuilt = fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            &[
                fixture.descriptor.body.clone(),
                note.body.clone(),
                activity.body.clone(),
            ],
        )
        .unwrap();
    let source_b = rebuilt
        .sources
        .iter()
        .find(|source| source.device_id() == fixture.device_b.device_id())
        .unwrap();
    // The second note's operation links the chain across documents; neither folds.
    assert_eq!(source_b.accepted().len(), 2);
    assert!(rebuilt.account.snapshot().id_body.profile.is_none());
    for operation_id in [
        note_operation.unsigned.operation_id,
        activity_operation.unsigned.operation_id,
    ] {
        assert!(rebuilt.account.domain().rejected.iter().any(|rejected| {
            rejected.operation_id == operation_id
                && rejected.reason == DomainOperationRejectionReason::InvalidPayload
        }));
    }
}

#[test]
fn catch_up_plan_uses_real_heads_and_bounds_peer_offers() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let operation = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    fixture
        .app_b
        .local_documents()
        .publish(
            &operation.clone(),
            None,
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    let remote_open = fixture
        .app_b
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_b,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert!(!remote_open.advertised_heads.is_empty());
    let offer = AuthorizedDocumentSyncOffer::new(
        fixture
            .app_a
            .authorize_sync_peer(
                fixture.descriptor.account_id,
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                IrohEndpointId::from_bytes([12; 32]),
            )
            .unwrap(),
        remote_open.clone(),
    );
    let plan = fixture
        .app_a
        .plan_document_catch_up(
            &fixture.descriptor,
            vec![offer],
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert!(plan.local_heads().is_empty());
    assert_eq!(plan.targets().len(), 1);
    assert_eq!(
        plan.targets()[0].authenticated_endpoint_id(),
        IrohEndpointId::from_bytes([12; 32])
    );

    let duplicate = (0..2)
        .map(|_| {
            AuthorizedDocumentSyncOffer::new(
                fixture
                    .app_a
                    .authorize_sync_peer(
                        fixture.descriptor.account_id,
                        fixture.device_b.device_id(),
                        fixture.device_b.generation(),
                        IrohEndpointId::from_bytes([12; 32]),
                    )
                    .unwrap(),
                remote_open.clone(),
            )
        })
        .collect();
    assert!(matches!(
        fixture.app_a.plan_document_catch_up(
            &fixture.descriptor,
            duplicate,
            SyncBudget::profile_maximum()
        ),
        Err(DocumentCatchUpError::DuplicatePeerOffer {
            device_id,
            device_generation: 1
        }) if device_id == fixture.device_b.device_id()
    ));

    let too_many = (0..=hub_core::limits::ACTIVE_DEVICES)
        .map(|_| {
            AuthorizedDocumentSyncOffer::new(
                fixture
                    .app_a
                    .authorize_sync_peer(
                        fixture.descriptor.account_id,
                        fixture.device_b.device_id(),
                        fixture.device_b.generation(),
                        IrohEndpointId::from_bytes([12; 32]),
                    )
                    .unwrap(),
                remote_open.clone(),
            )
        })
        .collect();
    assert!(matches!(
        fixture.app_a.plan_document_catch_up(
            &fixture.descriptor,
            too_many,
            SyncBudget::profile_maximum()
        ),
        Err(DocumentCatchUpError::OfferLimit { actual, limit })
            if actual == hub_core::limits::ACTIVE_DEVICES + 1
                && limit == hub_core::limits::ACTIVE_DEVICES
    ));

    let mut session_a = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut session_b = open_session_b(&fixture, SyncBudget::profile_maximum());
    exchange_until_idle(&mut session_a, &mut session_b);
    drop(session_a);
    drop(session_b);
    let equal_offer = AuthorizedDocumentSyncOffer::new(
        fixture
            .app_a
            .authorize_sync_peer(
                fixture.descriptor.account_id,
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                IrohEndpointId::from_bytes([12; 32]),
            )
            .unwrap(),
        fixture
            .app_b
            .build_document_sync_open(
                &fixture.descriptor,
                &fixture.device_b,
                SyncBudget::profile_maximum(),
            )
            .unwrap(),
    );
    let equal = fixture
        .app_a
        .plan_document_catch_up(
            &fixture.descriptor,
            vec![equal_offer],
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert!(!equal.local_heads().is_empty());
    assert!(equal.targets().is_empty());
}

#[test]
fn causal_overwrite_sync_rolls_back_document_and_peer_state() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let operation = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    let mut remote = AutoCommit::new();
    let key = operation_key(operation.unsigned.operation_id);
    let bytes = encode_canonical_body(&operation).unwrap();
    let mut overwrite = operation.clone();
    overwrite.device_signature = Ed25519Signature::from_bytes([99; 64]);
    let overwrite_bytes = encode_canonical_body(&overwrite).unwrap();
    remote
        .put(ROOT, key.as_str(), ScalarValue::Bytes(bytes.clone()))
        .unwrap();
    remote.commit();
    let mut remote_state = State::new();
    let initial = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let initial = AutomergeSyncMessage {
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(initial).unwrap(),
    };
    let mut session = open_session_a(&fixture, SyncBudget::profile_maximum());
    session.receive_message(&initial).unwrap();
    let response = session.next_message().unwrap().unwrap();
    remote
        .sync()
        .receive_sync_message(
            &mut remote_state,
            automerge::sync::Message::decode(response.message.as_slice()).unwrap(),
        )
        .unwrap();
    remote_state.their_capabilities = Some(vec![automerge::sync::Capability::MessageV1]);
    let hostile = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let hostile = AutomergeSyncMessage {
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(hostile).unwrap(),
    };
    session.receive_message(&hostile).unwrap();
    let response = session.next_message().unwrap().unwrap();
    remote
        .sync()
        .receive_sync_message(
            &mut remote_state,
            automerge::sync::Message::decode(response.message.as_slice()).unwrap(),
        )
        .unwrap();
    remote_state.their_capabilities = Some(vec![automerge::sync::Capability::MessageV1]);
    remote
        .put(ROOT, key.as_str(), ScalarValue::Bytes(overwrite_bytes))
        .unwrap();
    remote.commit();
    let overwrite = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let overwrite = AutomergeSyncMessage {
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(overwrite).unwrap(),
    };
    let peer_key = PeerSyncKey::new(
        fixture.descriptor.account_id,
        fixture.descriptor.document_id,
        fixture.device_b.device_id(),
        fixture.device_b.generation(),
    )
    .unwrap();
    let baseline_document = fixture
        .app_a
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap();
    let baseline_state = fixture
        .app_a
        .store()
        .documents()
        .peer_sync_state(peer_key)
        .unwrap();
    let before_rejection = session.progress();
    let result = session.receive_message(&overwrite);
    assert!(
        matches!(result, Err(DocumentSyncSessionError::Document(_))),
        "unexpected result: {result:?}"
    );
    let after_rejection = session.progress();
    assert!(after_rejection.transferred_bytes > before_rejection.transferred_bytes);
    assert!(after_rejection.processed_changes > before_rejection.processed_changes);
    assert!(matches!(
        session.receive_message(&overwrite),
        Err(DocumentSyncSessionError::Document(_))
    ));
    assert!(session.progress().transferred_bytes > after_rejection.transferred_bytes);
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id
            )
            .unwrap(),
        baseline_document
    );
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .peer_sync_state(peer_key)
            .unwrap(),
        baseline_state
    );
}

#[test]
fn message_and_duration_budgets_fail_without_durable_state() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let mut remote = AutoCommit::new();
    remote.put(ROOT, "untrusted", vec![1_u8; 64]).unwrap();
    let encoded = remote
        .sync()
        .generate_sync_message(&mut State::new())
        .unwrap()
        .encode();
    let incoming = AutomergeSyncMessage {
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(encoded).unwrap(),
    };
    let mut tiny_message = SyncBudget::profile_maximum();
    tiny_message.max_message_bytes = 1;
    let mut outbound_limited = open_session_a(&fixture, tiny_message);
    assert!(matches!(
        outbound_limited.next_message(),
        Err(DocumentSyncSessionError::MessageBytesExceeded)
    ));
    assert!(matches!(
        outbound_limited.next_message(),
        Err(DocumentSyncSessionError::SessionTerminated)
    ));
    drop(outbound_limited);
    let mut session = open_session_a(&fixture, tiny_message);
    assert!(matches!(
        session.receive_message(&incoming),
        Err(DocumentSyncSessionError::MessageBytesExceeded)
    ));
    assert!(matches!(
        session.receive_message(&incoming),
        Err(DocumentSyncSessionError::SessionTerminated)
    ));
    assert!(
        fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id
            )
            .unwrap()
            .is_none()
    );
    drop(session);

    let mut exact_session_bytes = SyncBudget::profile_maximum();
    exact_session_bytes.max_session_bytes = incoming.message.as_slice().len() as u64;
    let mut byte_limited = open_session_a(&fixture, exact_session_bytes);
    byte_limited.receive_message(&incoming).unwrap();
    assert!(matches!(
        byte_limited.receive_message(&incoming),
        Err(DocumentSyncSessionError::SessionBytesExceeded)
    ));
    drop(byte_limited);

    let mut tiny_duration = SyncBudget::profile_maximum();
    tiny_duration.max_session_duration_ms = 1;
    let mut expired = open_session_a(&fixture, tiny_duration);
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert!(matches!(
        expired.next_message(),
        Err(DocumentSyncSessionError::SessionExpired)
    ));
}

#[test]
fn rejected_change_consumes_change_budget() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let mut remote = AutoCommit::new();
    remote.put(ROOT, "untrusted", "value").unwrap();
    let mut remote_state = State::new();
    let initial = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let initial = AutomergeSyncMessage {
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(initial).unwrap(),
    };
    let mut budget = SyncBudget::profile_maximum();
    budget.max_session_changes = 1;
    let mut session = open_session_a(&fixture, budget);
    session.receive_message(&initial).unwrap();
    let response = session.next_message().unwrap().unwrap();
    remote
        .sync()
        .receive_sync_message(
            &mut remote_state,
            automerge::sync::Message::decode(response.message.as_slice()).unwrap(),
        )
        .unwrap();
    remote_state.their_capabilities = Some(vec![automerge::sync::Capability::MessageV1]);
    let rejected = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let rejected = AutomergeSyncMessage {
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(rejected).unwrap(),
    };
    assert!(matches!(
        session.receive_message(&rejected),
        Err(DocumentSyncSessionError::Document(_))
    ));
    assert_eq!(session.progress().processed_changes, 1);
    assert_eq!(session.progress().schema_rejected_messages, 1);
    assert!(matches!(
        session.receive_message(&rejected),
        Err(DocumentSyncSessionError::SessionChangesExceeded)
    ));
    assert!(matches!(
        session.receive_message(&rejected),
        Err(DocumentSyncSessionError::SessionTerminated)
    ));
}

#[test]
fn offline_profile_backlog_converges_in_bounded_messages() {
    use hub_core::domain::{
        AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileDisplayName,
        ProfileSet, ProfileText,
    };
    use hub_core::wire::AccountOperationKind;

    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let fixture = fixture(left.path(), right.path());
    let mut persisted = DocumentRegistry::new(fixture.app_b.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    let mut previous = None;
    // One hundred valid profile edits, below production's 256-operation/1-MiB
    // rotation thresholds. Unique legal text avoids an unrealistically compressible fixture.
    for sequence in 1_u64..=100 {
        let text = |field: u8| {
            let mut text = String::new();
            for block in 0_u64..64 {
                let mut input = sequence.to_be_bytes().to_vec();
                input.push(field);
                input.extend_from_slice(&block.to_be_bytes());
                text.push_str(blake3::hash(&input).to_hex().as_str());
            }
            ProfileText::new(text).unwrap()
        };
        let parents = OperationCausalParents::new(previous.into_iter().collect()).unwrap();
        let profile = ProfileSet {
            version: WireVersion::new(),
            revision: sequence,
            profile_parents: parents.clone(),
            display_name: ProfileDisplayName::new("Offline profile".to_owned()).unwrap(),
            about: Some(text(1)),
            status: Some(text(2)),
            banner: None,
            ext: Default::default(),
        };
        let payload = AccountOperationPayload {
            version: WireVersion::new(),
            operation_kind: AccountOperationKind::PROFILE_SET,
            causal_parents: parents,
            operation_body: AccountOperationBody::new(encode_canonical_body(&profile).unwrap())
                .unwrap(),
            ext: Default::default(),
        };
        let mut operation = opaque_operation(
            &fixture.device_b,
            &fixture.descriptor,
            fixture.manifest_id,
            sequence,
            previous,
        );
        operation.unsigned.id_body.payload =
            BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap();
        operation.unsigned.operation_id = derive_operation_id(&operation.unsigned.id_body).unwrap();
        let operation = fixture.device_b.sign_operation(operation.unsigned).unwrap();
        previous = Some(operation.unsigned.operation_id);
        persisted.document_mut().append(&operation).unwrap();
    }
    fixture
        .app_b
        .local_documents()
        .persist_candidate(&mut persisted)
        .unwrap();
    drop(persisted);
    let sender = fixture
        .app_b
        .rebuild_account_view(fixture.descriptor.account_id)
        .unwrap();
    assert!(sender.snapshot.id_body.profile.is_some());

    // The backlog exceeds one wire message; it must arrive over several bounded rounds.
    sync_history_with_limits(&fixture, DocumentLimits::production()).unwrap();
    let stored = |app: &HubApp| {
        app.store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id,
            )
            .unwrap()
            .unwrap()
            .heads
    };
    assert_eq!(stored(&fixture.app_a), stored(&fixture.app_b));
    let receiver = fixture
        .app_a
        .rebuild_account_view(fixture.descriptor.account_id)
        .unwrap();
    assert_eq!(
        receiver.snapshot.id_body.profile,
        sender.snapshot.id_body.profile
    );
    // A later session from the persisted peer state has nothing left to send.
    sync_history_with_limits(&fixture, DocumentLimits::production()).unwrap();
}

#[cfg(feature = "scale-lab")]
#[test]
fn warmed_schema_cache_never_reauthorizes_a_revoked_sync_peer() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let original = opaque_operation(
        &fixture.device_a,
        &fixture.descriptor,
        fixture.manifest_id,
        1,
        None,
    );
    let local = original.clone();
    fixture
        .app_a
        .local_documents()
        .publish(
            &local,
            None,
            fixture.descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
        )
        .unwrap();
    let mut a = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut b = open_session_b(&fixture, SyncBudget::profile_maximum());
    exchange_until_idle(&mut a, &mut b);
    let checkpoint = fixture
        .app_a
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap()
        .unwrap();
    let before = fixture.app_a.document_schema_cache_work();
    assert!(a.next_message().unwrap().is_none());
    let warm = fixture.app_a.document_schema_cache_work();
    assert!(warm.hits > before.hits);
    let mut remote = AutoCommit::load(&checkpoint.bytes).unwrap();
    remote.set_actor(automerge::ActorId::from(vec![222]));
    let signed = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        1,
        None,
    );
    remote
        .put(
            ROOT,
            operation_key(signed.unsigned.operation_id),
            ScalarValue::Bytes(encode_canonical_body(&signed).unwrap()),
        )
        .unwrap();
    remote.commit();
    let change = remote.get_last_local_change().unwrap();
    let incoming = raw_sync_message(&mut remote, vec![change.raw_bytes().to_vec()]);
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let frontier = fixture
        .app_a
        .store()
        .governance()
        .frontier(fixture.descriptor.account_id)
        .unwrap();
    let revoked = root
        .revoke_device(
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            0,
            None,
            GovernanceRefs::new(frontier.clone()).unwrap(),
            2,
        )
        .unwrap();
    fixture
        .app_a
        .store()
        .governance()
        .append(&revoked, &frontier)
        .unwrap();
    fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
        )
        .unwrap();
    let work_before_rejection = fixture.app_a.document_schema_cache_work();
    assert!(matches!(
        a.receive_message(&incoming),
        Err(DocumentSyncSessionError::Authority(_))
    ));
    let work_after_rejection = fixture.app_a.document_schema_cache_work();
    assert_eq!(
        work_after_rejection.candidate_decoded_operations,
        work_before_rejection.candidate_decoded_operations
    );
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id
            )
            .unwrap()
            .unwrap(),
        checkpoint
    );
}

#[test]
fn concurrent_same_peer_session_rejects_stale_peer_revision() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let mut first = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut stale = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut remote = AutoCommit::new();
    let initial = remote
        .sync()
        .generate_sync_message(&mut State::new())
        .unwrap()
        .encode();
    let incoming = AutomergeSyncMessage {
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(initial).unwrap(),
    };
    first.receive_message(&incoming).unwrap();
    assert!(matches!(
        stale.receive_message(&incoming),
        Err(DocumentSyncSessionError::PeerStateChanged {
            expected: None,
            actual: Some(1)
        })
    ));
}

#[test]
fn out_of_order_sync_change_persists_orphan_across_restart() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let mut remote = AutoCommit::new();
    let empty = raw_sync_message(&mut remote, Vec::new());
    let mut session = open_session_a(&fixture, SyncBudget::profile_maximum());
    let created = session.receive_message(&empty).unwrap();
    let checkpoint = fixture
        .app_a
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap()
        .unwrap();
    let handshake = session.receive_message(&empty).unwrap();
    assert_eq!(handshake.applied_changes, 0);
    assert_eq!(handshake.document_revision, created.document_revision);
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id,
            )
            .unwrap()
            .unwrap(),
        checkpoint
    );

    let ancestor = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        1,
        None,
    );
    remote
        .put(
            ROOT,
            operation_key(ancestor.unsigned.operation_id),
            ScalarValue::Bytes(encode_canonical_body(&ancestor).unwrap()),
        )
        .unwrap();
    remote.commit();
    let ancestor_change = remote.get_last_local_change().unwrap().clone();
    let descendant = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        2,
        Some(ancestor.unsigned.operation_id),
    );
    remote
        .put(
            ROOT,
            operation_key(descendant.unsigned.operation_id),
            ScalarValue::Bytes(encode_canonical_body(&descendant).unwrap()),
        )
        .unwrap();
    remote.commit();
    let descendant_change = remote.get_last_local_change().unwrap().clone();
    let orphan = raw_sync_message(&mut remote, vec![descendant_change.raw_bytes().to_vec()]);
    let ancestor = raw_sync_message(&mut remote, vec![ancestor_change.raw_bytes().to_vec()]);
    let remote_heads = remote.get_heads();

    let queued = session.receive_message(&orphan).unwrap();
    assert_eq!(queued.applied_changes, 0);
    assert!(queued.document_revision > checkpoint.revision);
    drop(session);

    let Fixture {
        app_a,
        app_b,
        device_a,
        device_b,
        descriptor,
        manifest_id,
    } = fixture;
    drop(app_a);
    drop(app_b);
    let reopened = HubApp::open(Some(dir_a.path())).unwrap();
    reopened
        .rebuild_account(
            descriptor.account_id,
            std::slice::from_ref(&descriptor.body),
        )
        .unwrap();
    let context = reopened
        .authorize_sync_peer(
            descriptor.account_id,
            device_b.device_id(),
            device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    let mut resumed = reopened
        .open_document_sync_session(
            context,
            &sync_open(
                &descriptor,
                manifest_id,
                device_b.device_id(),
                device_b.generation(),
            ),
            descriptor.clone(),
            actor(&device_a),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert!(resumed.receive_message(&ancestor).unwrap().applied_changes > 0);
    drop(resumed);

    let mut persisted = DocumentRegistry::new(reopened.store())
        .load_or_create(descriptor, actor(&device_a), DocumentLimits::production())
        .unwrap();
    assert_eq!(
        persisted.document_mut().extract().unwrap().operations.len(),
        2
    );
    assert_eq!(persisted.document_mut().heads(), remote_heads);
}

fn exchange_until_idle(
    left: &mut hub_app::sync::DocumentSyncSession,
    right: &mut hub_app::sync::DocumentSyncSession,
) {
    for _ in 0..16 {
        let right_to_left = right.next_message().unwrap();
        if let Some(message) = &right_to_left {
            left.receive_message(message).unwrap();
        }
        let left_to_right = left.next_message().unwrap();
        if let Some(message) = &left_to_right {
            right.receive_message(message).unwrap();
        }
        if right_to_left.is_none() && left_to_right.is_none() {
            assert!(left.next_message().unwrap().is_none());
            assert!(right.next_message().unwrap().is_none());
            return;
        }
    }
    panic!("document sync did not converge within the bounded test loop");
}

fn raw_sync_message(document: &mut AutoCommit, changes: Vec<Vec<u8>>) -> AutomergeSyncMessage {
    let message = Message {
        heads: document.get_heads(),
        need: Vec::new(),
        have: Vec::new(),
        changes: changes.into(),
        flags: None,
        version: MessageVersion::V1,
    };
    AutomergeSyncMessage {
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(message.encode()).unwrap(),
    }
}

fn exchange_document(fixture: &Fixture, descriptor: &AccountDocumentDescriptor) {
    let context_a = fixture
        .app_a
        .authorize_sync_peer(
            descriptor.account_id,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    let open_b = fixture
        .app_b
        .build_document_sync_open(descriptor, &fixture.device_b, SyncBudget::profile_maximum())
        .unwrap();
    let context_b = fixture
        .app_b
        .authorize_sync_peer(
            descriptor.account_id,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
            IrohEndpointId::from_bytes([11; 32]),
        )
        .unwrap();
    let open_a = fixture
        .app_a
        .build_document_sync_open(descriptor, &fixture.device_a, SyncBudget::profile_maximum())
        .unwrap();
    let mut session_a = fixture
        .app_a
        .open_document_sync_session(
            context_a,
            &open_b,
            descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let mut session_b = fixture
        .app_b
        .open_document_sync_session(
            context_b,
            &open_a,
            descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    exchange_until_idle(&mut session_a, &mut session_b);
}

fn append_remote_history(fixture: &Fixture, operation: &SignedOp) {
    let mut persisted = DocumentRegistry::new(fixture.app_b.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    persisted.document_mut().append(operation).unwrap();
    fixture
        .app_b
        .local_documents()
        .persist_candidate(&mut persisted)
        .unwrap();
}

fn sync_history_with_limits(
    fixture: &Fixture,
    limits: DocumentLimits,
) -> Result<(), Box<DocumentSyncSessionError>> {
    let context_a = fixture
        .app_a
        .authorize_sync_peer(
            fixture.descriptor.account_id,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    let context_b = fixture
        .app_b
        .authorize_sync_peer(
            fixture.descriptor.account_id,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
            IrohEndpointId::from_bytes([11; 32]),
        )
        .unwrap();
    let open_a = fixture
        .app_a
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_a,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let open_b = fixture
        .app_b
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_b,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let mut session_a = fixture.app_a.open_document_sync_session(
        context_a,
        &open_b,
        fixture.descriptor.clone(),
        actor(&fixture.device_a),
        limits,
        SyncBudget::profile_maximum(),
    )?;
    let mut session_b = fixture.app_b.open_document_sync_session(
        context_b,
        &open_a,
        fixture.descriptor.clone(),
        actor(&fixture.device_b),
        DocumentLimits::production(),
        SyncBudget::profile_maximum(),
    )?;
    for _ in 0..16 {
        let b_to_a = session_b.next_message()?;
        if let Some(message) = &b_to_a {
            session_a.receive_message(message)?;
        }
        let a_to_b = session_a.next_message()?;
        if let Some(message) = &a_to_b {
            session_b.receive_message(message)?;
        }
        if b_to_a.is_none() && a_to_b.is_none() {
            return Ok(());
        }
    }
    panic!("history sync did not converge within bounded rounds");
}

fn open_session_a(fixture: &Fixture, budget: SyncBudget) -> hub_app::sync::DocumentSyncSession {
    let context = fixture
        .app_a
        .authorize_sync_peer(
            fixture.descriptor.account_id,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    fixture
        .app_a
        .open_document_sync_session(
            context,
            &sync_open(
                &fixture.descriptor,
                fixture.manifest_id,
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
            ),
            fixture.descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
            budget,
        )
        .unwrap()
}

fn open_session_b(fixture: &Fixture, budget: SyncBudget) -> hub_app::sync::DocumentSyncSession {
    let context = fixture
        .app_b
        .authorize_sync_peer(
            fixture.descriptor.account_id,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
            IrohEndpointId::from_bytes([11; 32]),
        )
        .unwrap();
    fixture
        .app_b
        .open_document_sync_session(
            context,
            &sync_open(
                &fixture.descriptor,
                fixture.manifest_id,
                fixture.device_a.device_id(),
                fixture.device_a.generation(),
            ),
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
            budget,
        )
        .unwrap()
}

fn sync_open(
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
) -> SyncOpen {
    SyncOpen {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        document_id: descriptor.document_id,
        document: SyncDocumentDescriptor::account(descriptor.body.clone()),
        manifest_id,
        device_id,
        device_generation,
        advertised_heads: BoundedVec::new(Vec::new()).unwrap(),
        budget: SyncBudget::profile_maximum(),
    }
}

fn signed_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
) -> SignedOp {
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn opaque_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
) -> SignedOp {
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id,
        created_at_ms: source_seq,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn operation_key(operation_id: OperationId) -> String {
    let mut key = String::from("v1/op/");
    for byte in operation_id.as_bytes() {
        use std::fmt::Write as _;
        write!(&mut key, "{byte:02x}").unwrap();
    }
    key
}

fn account_core_descriptor(account_id: AccountId) -> AccountDocumentDescriptor {
    AccountDocumentDescriptor::new(
        account_id,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        },
    )
    .unwrap()
}

fn actor(device: &DeviceKeyBundle) -> DocumentActor {
    DocumentActor::new(device.device_id(), device.generation()).unwrap()
}

fn stable_endpoint(
    _account_id: AccountId,
    _device: &DeviceKeyBundle,
    endpoint_byte: u8,
) -> IrohEndpointId {
    IrohEndpointId::from_bytes([endpoint_byte; 32])
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[seed; 32], [seed + 50; 32], [seed + 100; 32]],
            index: 0,
        },
    )
    .unwrap()
}

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}
