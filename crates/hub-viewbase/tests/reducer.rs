use std::collections::BTreeMap;

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::encode_canonical_body,
    domain::{
        AccountCheckpoint, AccountOperationBody, AccountOperationPayload, OperationCausalParents,
        ProfileSet, SpaceDirectoryJoined, SpaceDirectoryLeft,
    },
    governance::{
        DocumentIdBody, DomainOperationPayload, GovernanceEnvelope, GovernanceRefs,
        OperationIdBody, ScopeIdBody, SignedOp, SignedOpUnsigned, derive_document_id,
        derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, GovernanceOpId, IrohEndpointId, OperationId, RoomId, RoomOperationId},
    view::derive_account_view_id,
    wire::{
        AccountOperationKind, DeviceOperationKind, DocumentKind, SpaceDirectoryLeftReason,
        WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{
    AccountReduceError, AccountReducerInput, AccountReduction, AccountSourceReductions,
    CompleteGovernance, DocumentCatalog, ManifestCatalog, SourceReduction, SourceRejectionReason,
    SourceSelectorKey, reduce_account, reduce_source_generation, reduce_verified_account_sources,
    validate_complete_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

#[test]
fn real_signed_inputs_produce_canonical_snapshot() {
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let sources = fixture.sources(&operations, false);

    let result = fixture.reduce(&sources, &fixture.documents).unwrap();
    let snapshot = result.snapshot();
    let profile = snapshot.id_body.profile.as_ref().expect("profile view");
    let heads = snapshot.id_body.source_heads.as_slice();

    assert_eq!(result.domain().decoded.len(), 3);
    assert!(result.domain().rejected.is_empty());
    assert_eq!(profile.operation_id, operation_id(&operations.device_b));
    assert_eq!(profile.revision, 3);
    assert_eq!(profile.display_name.as_str(), "alice-v3");
    assert_eq!(heads.len(), 2);
    assert_eq!(heads[0].device_id, fixture.device_a.device_id());
    assert_eq!(heads[0].source_seq, 2);
    assert_eq!(
        heads[0].operation_id,
        operation_id(&operations.device_a_second)
    );
    assert_eq!(heads[1].device_id, fixture.device_b.device_id());
    assert_eq!(heads[1].source_seq, 1);
    assert_eq!(heads[1].operation_id, operation_id(&operations.device_b));
    assert_eq!(
        snapshot.view_id,
        derive_account_view_id(&snapshot.id_body).unwrap()
    );
    snapshot.validate_integrity().unwrap();
}

#[test]
fn source_and_operation_input_permutations_produce_identical_snapshot() {
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let canonical_sources = fixture.sources(&operations, false);
    let mut permuted_sources = fixture.sources(&operations, true);
    permuted_sources.reverse();

    let canonical = fixture
        .reduce(&canonical_sources, &fixture.documents)
        .unwrap();
    let permuted = fixture
        .reduce(&permuted_sources, &fixture.documents)
        .unwrap();

    assert_eq!(permuted.snapshot(), canonical.snapshot());
    assert_eq!(permuted, canonical);
}

#[test]
fn duplicate_source_selector_is_typed_failure() {
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let sources = fixture.sources(&operations, false);
    let duplicates = [sources[0].clone(), sources[0].clone()];

    assert_eq!(
        fixture.reduce(&duplicates, &fixture.documents),
        Err(AccountReduceError::DuplicateSourceSelector)
    );
}

#[test]
fn account_and_document_boundaries_fail_closed() {
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let sources = fixture.sources(&operations, false);
    let other_account = AccountId::from_bytes([99; 32]);
    let other_documents = DocumentCatalog::new(other_account, &[]).unwrap();

    assert_eq!(
        fixture.reduce(&sources, &other_documents),
        Err(AccountReduceError::DocumentAccountMismatch)
    );
    assert_eq!(
        reduce_account(AccountReducerInput {
            account_id: other_account,
            governance: &fixture.governance,
            sources: &sources,
            documents: &other_documents,
        }),
        Err(AccountReduceError::GovernanceAccountMismatch)
    );
}

#[test]
fn rotation_gate_requires_the_current_governance() {
    use hub_viewbase::reducer::CoreRotationGateError;
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let ops = [
        operations.device_a_first.clone(),
        operations.device_b.clone(),
    ];
    let current = fixture.reduce_sources(&fixture.account_sources(&ops));
    assert_eq!(
        current
            .core_rotation_readiness(&fixture.governance)
            .unwrap()
            .manifest_id(),
        fixture
            .governance
            .reduction()
            .manifest
            .as_ref()
            .unwrap()
            .manifest_id
    );
    let revoke = fixture
        .root
        .revoke_device(
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            2,
            Some(operation_id(&operations.device_b)),
            GovernanceRefs::new(fixture.governance.reduction().governance_heads.clone()).unwrap(),
            2,
        )
        .unwrap();
    let mut governance_ops = fixture.governance_operations.clone();
    governance_ops.push(revoke);
    let revoked = validate_complete_governance(fixture.account_id, &governance_ops).unwrap();
    assert_eq!(
        current.core_rotation_readiness(&revoked),
        Err(CoreRotationGateError::StaleGovernance)
    );
    let source_a = reduce_source_generation(
        fixture.account_id,
        fixture.device_a.device_id(),
        fixture.device_a.generation(),
        &revoked,
        &[operations.device_a_first],
        &fixture.manifests,
    )
    .unwrap();
    let rebuilt = reduce_account(AccountReducerInput {
        account_id: fixture.account_id,
        governance: &revoked,
        sources: &[source_a],
        documents: &fixture.documents,
    })
    .unwrap();
    assert!(rebuilt.core_rotation_readiness(&revoked).is_ok());
}

#[test]
fn stale_pre_revoke_source_reduction_is_rejected() {
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let stale_sources = fixture.sources(&operations, false);
    let authorization_head = fixture
        .governance_operations
        .iter()
        .max_by_key(|operation| operation.unsigned.id_body.logical_height)
        .unwrap();
    let revoke = fixture
        .root
        .revoke_device(
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            1,
            Some(operation_id(&operations.device_b)),
            GovernanceRefs::new(vec![authorization_head.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut post_revoke_operations = fixture.governance_operations.clone();
    post_revoke_operations.push(revoke);
    let post_revoke =
        validate_complete_governance(fixture.account_id, &post_revoke_operations).unwrap();

    assert_eq!(
        reduce_account(AccountReducerInput {
            account_id: fixture.account_id,
            governance: &post_revoke,
            sources: &stale_sources,
            documents: &fixture.documents,
        }),
        Err(AccountReduceError::StaleSourceReduction)
    );
}

#[test]
fn rejected_and_buffered_source_evidence_do_not_change_snapshot_hash() {
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let baseline_sources = fixture.sources(&operations, false);
    let baseline = fixture
        .reduce(&baseline_sources, &fixture.documents)
        .unwrap();

    let second_id = operation_id(&operations.device_a_second);
    let mut bad_signature = fixture.profile_operation(
        &fixture.device_a,
        3,
        Some(second_id),
        3,
        &[second_id],
        "invalid-signature",
    );
    let mut signature_bytes = bad_signature.device_signature.into_bytes();
    signature_bytes[0] ^= 1;
    bad_signature.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature_bytes);
    let missing = OperationId::from_bytes([77; 32]);
    let gap =
        fixture.profile_operation(&fixture.device_a, 4, Some(missing), 4, &[second_id], "gap");
    let noisy_a = reduce_source_generation(
        fixture.account_id,
        fixture.device_a.device_id(),
        fixture.device_a.generation(),
        &fixture.governance,
        &[
            operations.device_a_first.clone(),
            operations.device_a_second.clone(),
            bad_signature,
            gap,
        ],
        &fixture.manifests,
    )
    .unwrap();
    assert_eq!(noisy_a.rejected().len(), 1);
    assert_eq!(noisy_a.buffered().len(), 1);
    let noisy_sources = [noisy_a, baseline_sources[1].clone()];
    let noisy = fixture.reduce(&noisy_sources, &fixture.documents).unwrap();

    assert_eq!(noisy.snapshot(), baseline.snapshot());
    assert_eq!(noisy.snapshot().view_id, baseline.snapshot().view_id);
}

#[test]
fn rejected_governance_does_not_change_hash_and_buffered_governance_blocks_snapshot() {
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let sources = fixture.sources(&operations, false);
    let baseline = fixture.reduce(&sources, &fixture.documents).unwrap();

    let foreign = Fixture::with_mnemonic(PEER_MNEMONIC, 61);
    let extra_device = device(81);
    let buffered = fixture
        .root
        .authorize_device(
            &extra_device,
            IrohEndpointId::from_bytes([82; 32]),
            GovernanceRefs::new(vec![GovernanceOpId::from_bytes([88; 32])]).unwrap(),
            1,
        )
        .unwrap();
    let mut noisy_governance = fixture.governance_operations.clone();
    noisy_governance.push(foreign.governance_operations[0].clone());
    let governance = validate_complete_governance(fixture.account_id, &noisy_governance).unwrap();
    assert_eq!(governance.reduction().rejected.len(), 1);
    let noisy = reduce_account(AccountReducerInput {
        account_id: fixture.account_id,
        governance: &governance,
        sources: &sources,
        documents: &fixture.documents,
    })
    .unwrap();

    assert_eq!(noisy.snapshot(), baseline.snapshot());

    noisy_governance.push(buffered);
    assert!(matches!(
        validate_complete_governance(fixture.account_id, &noisy_governance),
        Err(hub_viewbase::CompleteGovernanceError::Buffered)
    ));
}

#[test]
fn a_later_space_directory_reason_reads_as_removed_on_every_sibling() {
    let fixture = Fixture::new();
    let ended = (
        RoomId::from_bytes([0x41; 32]),
        RoomOperationId::from_bytes([0x42; 32]),
    );
    let joined = fixture.space_directory_joined_operation(&fixture.device_a, 1, None, ended, &[]);
    // Two siblings see a later reason this build does not know: both fold the
    // record as a removal, so neither directory diverges.
    let left_for_one = fixture.space_directory_left_operation_with_reason(
        &fixture.device_b,
        1,
        None,
        ended,
        SpaceDirectoryLeftReason::from_code(3).unwrap(),
    );
    let left_for_another = fixture.space_directory_left_operation_with_reason(
        &fixture.device_b,
        1,
        None,
        ended,
        SpaceDirectoryLeftReason::from_code(4).unwrap(),
    );
    for left in [left_for_one, left_for_another] {
        let reduction = fixture.reduce_sources(&fixture.account_sources(&[joined.clone(), left]));
        assert!(reduction.space_directory().has_left(ended.0, ended.1));
    }
}

#[test]
fn space_directory_folds_both_devices_records_in_any_input_order() {
    let fixture = Fixture::new();
    let first_room = RoomId::from_bytes([70; 32]);
    let first = (first_room, RoomOperationId::from_bytes([71; 32]));
    let second_room = RoomId::from_bytes([72; 32]);
    let second = (second_room, RoomOperationId::from_bytes([73; 32]));
    let hint_endpoint = IrohEndpointId::from_bytes([75; 32]);
    let hint = (AccountId::from_bytes([74; 32]), hint_endpoint);
    let joined_first =
        fixture.space_directory_joined_operation(&fixture.device_a, 1, None, first, &[]);
    let joined_first_id = operation_id(&joined_first);
    let joined_second = fixture.space_directory_joined_operation(
        &fixture.device_a,
        2,
        Some(joined_first_id),
        second,
        &[],
    );
    let left_second = fixture.space_directory_left_operation(&fixture.device_b, 1, None, second);
    let left_second_id = operation_id(&left_second);
    let rejoined_first = fixture.space_directory_joined_operation(
        &fixture.device_b,
        2,
        Some(left_second_id),
        first,
        &[hint],
    );
    let source_a = fixture.source(&fixture.device_a, &[joined_first, joined_second]);
    let source_b = fixture.source(&fixture.device_b, &[left_second, rejoined_first]);
    let canonical = fixture
        .reduce(&[source_a.clone(), source_b.clone()], &fixture.documents)
        .unwrap();
    let permuted = fixture
        .reduce(&[source_b, source_a], &fixture.documents)
        .unwrap();

    assert_eq!(canonical.snapshot(), permuted.snapshot());
    let directory = canonical.space_directory();
    assert_eq!(
        canonical.snapshot().id_body.space_directory.as_slice(),
        directory.entries()
    );
    assert_eq!(directory.entries().len(), 1);
    let entry = &directory.entries()[0];
    assert_eq!((entry.room_id, entry.membership_operation_id), first);
    // The later joined record, device B's, supplies the hints; the earlier
    // one, device A's, the join time.
    assert_eq!(entry.bootstrap.as_slice(), &[hint]);
    assert_eq!(entry.joined_at_ms, 1_000);
    assert!(directory.has_left(second.0, second.1));
}

/// P-SPACE-SCALE R-SPACE-4: more live directory entries than the bound, which
/// devices of the account recording at once can reach together, reduce the
/// account view anyway: the directory keeps the newest and reports the rest.
#[test]
fn account_view_reduces_with_more_than_the_directory_bound() {
    let fixture = Fixture::new();
    let incarnation = |seq: u64| {
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&seq.to_be_bytes());
        (
            RoomId::from_bytes(bytes),
            RoomOperationId::from_bytes([1; 32]),
        )
    };
    let mut operations: Vec<SignedOp> = Vec::new();
    for seq in 1..=1_100 {
        let previous = operations.last().map(operation_id);
        operations.push(fixture.space_directory_joined_operation(
            &fixture.device_a,
            seq,
            previous,
            incarnation(seq),
            &[],
        ));
    }
    let source = fixture.source(&fixture.device_a, &operations);
    let reduction = fixture
        .reduce(std::slice::from_ref(&source), &fixture.documents)
        .expect("the account view reduces past the directory bound");

    let directory = reduction.space_directory();
    assert_eq!(directory.entries().len(), 1_024);
    assert_eq!(directory.dropped(), 76);
    assert_eq!(
        reduction.snapshot().id_body.space_directory.as_slice(),
        directory.entries()
    );
    // Every record was signed one second after the previous one: the
    // newest 1,024 are kept, sorted by incarnation.
    let kept: Vec<_> = directory
        .entries()
        .iter()
        .map(|entry| (entry.room_id, entry.membership_operation_id))
        .collect();
    assert_eq!(kept, (77..=1_100).map(incarnation).collect::<Vec<_>>());
    let (oldest_room, oldest_incarnation) = incarnation(1);
    assert!(directory.is_dropped(oldest_room, oldest_incarnation));
}

#[test]
fn store_admitted_and_verified_input_have_distinct_signature_boundaries() {
    let fixture = &Fixture::new();
    let (a, b) = (&fixture.device_a, &fixture.device_b);
    let first_edit = fixture.profile_operation(a, 1, None, 1, &[], "first");
    let second_edit =
        fixture.profile_operation(b, 1, None, 2, &[operation_id(&first_edit)], "second");
    let profile_edit = fixture.profile_operation(
        a,
        2,
        Some(operation_id(&first_edit)),
        3,
        &[operation_id(&second_edit)],
        "third",
    );
    let full = vec![first_edit, second_edit, profile_edit.clone()];
    let sources = fixture.account_sources(&full);
    let reduce_stored = |operations: &[SignedOp], admitted: &[SignedOp]| {
        hub_viewbase::checkpoint::reduce_store_admitted_account_sources_with_rotation(
            fixture.account_id,
            &fixture.governance,
            &source_chains(operations),
            &source_chains(admitted),
            &fixture.manifests,
            &fixture.documents,
            &BTreeMap::new(),
            1,
        )
    };
    assert_eq!(
        ok_sources(&reduce_stored(&full, &full)),
        ok_sources(&sources)
    );

    let mut forged = profile_edit.clone();
    let mut signature_bytes = forged.device_signature.into_bytes();
    signature_bytes[0] ^= 1;
    forged.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature_bytes);
    let held: Vec<_> = full
        .iter()
        .map(|operation| {
            if *operation == profile_edit {
                forged.clone()
            } else {
                operation.clone()
            }
        })
        .collect();
    let stored = reduce_stored(&held, &held);
    assert_eq!(
        ok_sources(&stored)
            .iter()
            .map(|s| s.accepted().len())
            .sum::<usize>(),
        full.len()
    );
    let sources = fixture.account_sources(&held);
    // A forged replicated variant cannot borrow the journal copy's admission.
    assert_eq!(
        ok_sources(&reduce_stored(&held, &full)),
        ok_sources(&sources)
    );
    let device_a = sources
        .reductions()
        .get(&(fixture.device_a.device_id(), fixture.device_a.generation()))
        .unwrap()
        .as_ref()
        .unwrap();
    assert!(device_a.rejected().iter().any(|rejected| {
        rejected.operation_id == operation_id(&forged)
            && rejected.reason == SourceRejectionReason::InvalidSignature
    }));
}

#[test]
fn rotation_preserves_original_left_against_late_joined_and_rejoin_in_both_orders() {
    use automerge::{AutoCommit, ROOT, ScalarValue, transaction::Transactable};
    use hub_viewbase::{
        account_document::{
            AccountDocumentDescriptor, DocumentError, DocumentLimits,
            account_document_operation_key, extract_saved_account_document_with_catalog,
        },
        checkpoint::{
            RevokedSelectors, RotatingCheckpointDocument, prepare_rotating_account_checkpoint,
            reduce_verified_account_sources_with_rotation, rotating_current_set,
        },
        reducer::reduce_account_with_rotation,
    };

    // Both cases exercise an old-document Joined that the rotation may still accept:
    // above B's covered head, or from B when its selector was not covered at all.
    for covered_b in [false, true] {
        let fixture = Fixture::new();
        let room = RoomId::from_bytes([80; 32]);
        let ended = (room, RoomOperationId::from_bytes([81; 32]));
        let rejoined = (room, RoomOperationId::from_bytes([82; 32]));
        let hint = (
            AccountId::from_bytes([83; 32]),
            IrohEndpointId::from_bytes([84; 32]),
        );
        let joined_a =
            fixture.space_directory_joined_operation(&fixture.device_a, 1, None, ended, &[]);
        let left_a = fixture.space_directory_left_operation(
            &fixture.device_a,
            2,
            Some(operation_id(&joined_a)),
            ended,
        );
        let joined_b = fixture.space_directory_joined_operation(
            &fixture.device_a,
            3,
            Some(operation_id(&left_a)),
            rejoined,
            &[],
        );
        let refreshed_b = fixture.space_directory_joined_operation(
            &fixture.device_a,
            4,
            Some(operation_id(&joined_b)),
            rejoined,
            &[hint],
        );
        let sibling_b =
            fixture.space_directory_joined_operation(&fixture.device_b, 1, None, rejoined, &[]);
        let mut history = vec![joined_a.clone(), left_a.clone(), joined_b, refreshed_b];
        if covered_b {
            history.push(sibling_b.clone());
        }
        let old = AccountDocumentDescriptor::account_core(fixture.account_id).unwrap();
        let container =
            AccountDocumentDescriptor::account_core_generation(fixture.account_id, 2).unwrap();
        let documents = DocumentCatalog::new(
            fixture.account_id,
            &[old.body.clone(), container.body.clone()],
        )
        .unwrap();
        let before = fixture.account_sources(&history);
        let sources = ok_sources(&before);
        let current = rotating_current_set(&sources, &[], None, &RevokedSelectors::new());
        assert!(
            current.contains(&operation_id(&left_a)),
            "original signed Left must be carried"
        );
        assert!(
            !current.contains(&operation_id(&joined_a)),
            "ended Joined remains superseded"
        );
        let (checkpoint, _) =
            prepare_rotating_account_checkpoint(None, &sources, &[], &RevokedSelectors::new())
                .unwrap();
        assert_eq!(
            checkpoint.current_count,
            u64::try_from(current.len()).unwrap()
        );
        let checkpoint_op = fixture.signed_operation(
            &fixture.device_a,
            5,
            Some(operation_id(history.get(3).unwrap())),
            encode_canonical_body(&AccountOperationPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                operation_kind: AccountOperationKind::ACCOUNT_CHECKPOINT,
                causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
                operation_body: AccountOperationBody::new(
                    encode_canonical_body(&checkpoint).unwrap(),
                )
                .unwrap(),
            })
            .unwrap(),
            container.body.clone(),
        );
        let mut carried: Vec<_> = history
            .iter()
            .filter(|op| current.contains(&operation_id(op)))
            .cloned()
            .collect();
        carried.push(checkpoint_op.clone());
        let mut doc = AutoCommit::new();
        for op in &carried {
            doc.put(
                ROOT,
                if op.unsigned.id_body.document_id == old.document_id {
                    hub_viewbase::account_document::carried_account_document_operation_key(
                        operation_id(op),
                        &old,
                    )
                } else {
                    account_document_operation_key(operation_id(op))
                },
                ScalarValue::Bytes(encode_canonical_body(op).unwrap()),
            )
            .unwrap();
        }
        let bytes = doc.save();
        let extracted = extract_saved_account_document_with_catalog(
            &container,
            &bytes,
            DocumentLimits::production(),
            &documents,
        )
        .unwrap()
        .0;
        assert!(
            extracted.operations.contains(&left_a),
            "original bytes/signature survive extraction"
        );
        // A package too small for its complete signed evidence refuses honestly.
        // The selector must never drop Left merely to fit the document budget.
        let tight =
            DocumentLimits::bounded(16 * 1024 * 1024, 131_072, 1, 16 * 1024 * 1024, 1_024).unwrap();
        assert!(matches!(
            extract_saved_account_document_with_catalog(&container, &bytes, tight, &documents,),
            Err(DocumentError::OperationsLimit { .. })
        ));
        let provenance =
            RotatingCheckpointDocument::from_extracted(&container, &extracted).unwrap();
        let late = fixture.space_directory_joined_operation(
            &fixture.device_b,
            if covered_b { 2 } else { 1 },
            covered_b.then(|| operation_id(&sibling_b)),
            ended,
            &[],
        );
        let mut oracle_history = history.clone();
        oracle_history.push(late.clone());
        let oracle = fixture.reduce_sources(&fixture.account_sources(&oracle_history));
        let mut full = oracle_history;
        full.push(checkpoint_op);
        carried.push(late.clone());
        for reverse in [false, true] {
            let fold = |ops: &[SignedOp]| {
                let mut ops = ops.to_vec();
                if reverse {
                    ops.reverse();
                }
                let mut chains = BTreeMap::<SourceSelectorKey, Vec<SignedOp>>::new();
                for op in ops {
                    let body = &op.unsigned.id_body;
                    chains
                        .entry((body.author_device_id, body.author_device_generation))
                        .or_default()
                        .push(op);
                }
                let reduced = reduce_verified_account_sources_with_rotation(
                    fixture.account_id,
                    &fixture.governance,
                    &chains,
                    &fixture.manifests,
                    &documents,
                    &BTreeMap::from([(2, provenance.clone())]),
                    1,
                );
                assert!(
                    ok_sources(&reduced).iter().any(|source| source
                        .accepted()
                        .iter()
                        .any(|op| operation_id(op.operation()) == operation_id(&late))),
                    "late Joined must be accepted, rather than hidden by rejection"
                );
                reduce_account_with_rotation(
                    AccountReducerInput {
                        account_id: fixture.account_id,
                        governance: &fixture.governance,
                        sources: &ok_sources(&reduced),
                        documents: &documents,
                    },
                    reduced.checkpoint().expect("complete carry applies"),
                )
                .unwrap()
            };
            let retained = fold(&full);
            let compacted = fold(&carried);
            assert_eq!(retained.space_directory(), oracle.space_directory());
            assert_eq!(compacted.space_directory(), oracle.space_directory());
            assert!(compacted.space_directory().has_left(ended.0, ended.1));
            assert_eq!(compacted.space_directory().entries().len(), 1);
            let entry = &compacted.space_directory().entries()[0];
            assert_eq!((entry.room_id, entry.membership_operation_id), rejoined);
            assert_eq!(entry.bootstrap.as_slice(), &[hint]);
            assert_eq!(entry.joined_at_ms, if covered_b { 1_000 } else { 3_000 });
        }
    }
}

#[test]
fn generation_three_uses_explicit_carried_origins_and_refuses_other_documents() {
    use automerge::{AutoCommit, ROOT, ScalarValue, transaction::Transactable};
    use hub_viewbase::{
        account_document::{
            AccountDocumentDescriptor, DocumentLimits, account_document_operation_key,
            extract_saved_account_document_with_catalog,
        },
        checkpoint::{
            RevokedSelectors, RotatingCheckpointDocument, prepare_rotating_account_checkpoint,
            reduce_verified_account_sources_with_rotation,
        },
        reducer::reduce_account_with_rotation,
    };
    let fixture = Fixture::new();
    let profiles = fixture.profile_operations();
    let history = vec![
        profiles.device_a_first.clone(),
        profiles.device_a_second.clone(),
        profiles.device_b.clone(),
    ];
    let before = fixture.account_sources(&history);
    let sources = ok_sources(&before);
    let expected = fixture.reduce(&sources, &fixture.documents).unwrap();
    let (checkpoint, _) = prepare_rotating_account_checkpoint(
        None,
        &sources,
        &expected.profile().heads,
        &RevokedSelectors::new(),
    )
    .unwrap();
    let origin = AccountDocumentDescriptor::account_core(fixture.account_id).unwrap();
    let container =
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, 3).unwrap();
    let catalog = DocumentCatalog::new(
        fixture.account_id,
        &[origin.body.clone(), container.body.clone()],
    )
    .unwrap();
    let checkpoint_op = fixture.signed_operation(
        &fixture.device_a,
        3,
        Some(operation_id(&profiles.device_a_second)),
        encode_canonical_body(&AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind: AccountOperationKind::ACCOUNT_CHECKPOINT,
            causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: AccountOperationBody::new(encode_canonical_body(&checkpoint).unwrap())
                .unwrap(),
        })
        .unwrap(),
        container.body.clone(),
    );
    let entries = vec![
        checkpoint_op.clone(),
        profiles.device_a_second.clone(),
        profiles.device_b.clone(),
    ];
    let save = |ops: &[SignedOp]| {
        let mut doc = AutoCommit::new();
        for op in ops {
            doc.put(
                ROOT,
                if op.unsigned.id_body.document_id == origin.document_id {
                    hub_viewbase::account_document::carried_account_document_operation_key(
                        operation_id(op),
                        &origin,
                    )
                } else {
                    account_document_operation_key(operation_id(op))
                },
                ScalarValue::Bytes(encode_canonical_body(op).unwrap()),
            )
            .unwrap();
        }
        doc.save()
    };
    let bytes = save(&entries);
    let extracted = extract_saved_account_document_with_catalog(
        &container,
        &bytes,
        DocumentLimits::production(),
        &catalog,
    )
    .unwrap()
    .0;
    assert!(extracted.operations.contains(&profiles.device_b));
    let provenance = RotatingCheckpointDocument::from_extracted(&container, &extracted).unwrap();
    // B1: the explicit origin carried in the record key survives document detach.
    let missing =
        DocumentCatalog::new(fixture.account_id, std::slice::from_ref(&container.body)).unwrap();
    assert_eq!(
        extract_saved_account_document_with_catalog(
            &container,
            &bytes,
            DocumentLimits::production(),
            &missing
        )
        .unwrap()
        .0,
        extracted
    );
    assert_eq!(
        hub_viewbase::account_document::extract_saved_account_document(
            &container,
            &bytes,
            DocumentLimits::production(),
        )
        .unwrap()
        .0,
        extracted
    );
    assert_eq!(missing.descriptor(origin.document_id), None);
    let sparse =
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, u32::MAX).unwrap();
    let sparse_catalog =
        DocumentCatalog::new(fixture.account_id, std::slice::from_ref(&sparse.body)).unwrap();
    assert!(sparse_catalog.descriptor(origin.document_id).is_none());
    let mut unhinted = AutoCommit::new();
    unhinted
        .put(
            ROOT,
            account_document_operation_key(operation_id(&profiles.device_b)),
            ScalarValue::Bytes(encode_canonical_body(&profiles.device_b).unwrap()),
        )
        .unwrap();
    assert!(
        extract_saved_account_document_with_catalog(
            &sparse,
            &unhinted.save(),
            DocumentLimits::production(),
            &sparse_catalog
        )
        .is_err()
    );
    let hinted = save(std::slice::from_ref(&profiles.device_b));
    assert_eq!(
        extract_saved_account_document_with_catalog(
            &sparse,
            &hinted,
            DocumentLimits::production(),
            &sparse_catalog
        )
        .unwrap()
        .0
        .operations,
        vec![profiles.device_b.clone()]
    );
    // Only account-core generations are origins: an operation of the account's note document
    // cannot be carried.
    let note = AccountDocumentDescriptor::note(fixture.account_id, 1, 1).unwrap();
    let note_op = fixture.signed_operation(
        &fixture.device_b,
        1,
        None,
        profiles
            .device_b
            .unsigned
            .id_body
            .payload
            .as_slice()
            .to_vec(),
        note.body.clone(),
    );
    assert!(
        hub_viewbase::account_document::extract_saved_account_document(
            &container,
            &save(&[checkpoint_op.clone(), note_op]),
            DocumentLimits::production(),
        )
        .is_err()
    );
    let foreign = AccountDocumentDescriptor::account_core(AccountId::from_bytes([90; 32])).unwrap();
    assert!(
        DocumentCatalog::new(fixture.account_id, &[foreign.body, container.body.clone()]).is_err()
    );
    let future = AccountDocumentDescriptor::account_core_generation(fixture.account_id, 4).unwrap();
    let future_op = fixture.signed_operation(
        &fixture.device_b,
        1,
        None,
        profiles
            .device_b
            .unsigned
            .id_body
            .payload
            .as_slice()
            .to_vec(),
        future.body.clone(),
    );
    let future_catalog = DocumentCatalog::new(
        fixture.account_id,
        &[origin.body.clone(), container.body.clone(), future.body],
    )
    .unwrap();
    assert!(
        extract_saved_account_document_with_catalog(
            &container,
            &save(&[checkpoint_op, future_op]),
            DocumentLimits::production(),
            &future_catalog
        )
        .is_err()
    );
    let mut chains = BTreeMap::<SourceSelectorKey, Vec<SignedOp>>::new();
    for op in entries {
        let body = &op.unsigned.id_body;
        chains
            .entry((body.author_device_id, body.author_device_generation))
            .or_default()
            .push(op);
    }
    let reduced = reduce_verified_account_sources_with_rotation(
        fixture.account_id,
        &fixture.governance,
        &chains,
        &fixture.manifests,
        &catalog,
        &BTreeMap::from([(3, provenance)]),
        1,
    );
    let compacted = reduce_account_with_rotation(
        AccountReducerInput {
            account_id: fixture.account_id,
            governance: &fixture.governance,
            sources: &ok_sources(&reduced),
            documents: &catalog,
        },
        reduced
            .checkpoint()
            .expect("signed generation-three carry applies"),
    )
    .unwrap();
    assert_eq!(compacted.profile().profile, expected.profile().profile);
    assert_eq!(compacted.profile().heads, expected.profile().heads);
}

#[test]
fn rotation_carried_authority_digest_barrier_and_freezes_agree_after_compaction() {
    use automerge::{AutoCommit, ROOT, ScalarValue, transaction::Transactable};
    use hub_core::domain::{DeviceFeatures, derive_account_checkpoint_current_digest};
    use hub_viewbase::{
        account_document::{
            AccountDocumentDescriptor, DocumentLimits, account_document_operation_key,
            extract_saved_account_document_with_catalog,
        },
        checkpoint::{
            RevokedSelectors, RotatingCheckpointDocument, prepare_rotating_account_checkpoint,
            reduce_verified_account_sources_with_rotation,
        },
        profile::ProfileRejectionReason,
        reducer::reduce_account_with_rotation,
    };
    let fixture = Fixture::new();
    let profiles = fixture.profile_operations();
    let old = AccountDocumentDescriptor::account_core(fixture.account_id).unwrap();
    let container =
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, 2).unwrap();
    let documents = DocumentCatalog::new(
        fixture.account_id,
        &[old.body.clone(), container.body.clone()],
    )
    .unwrap();
    let feature_body = |features| {
        encode_canonical_body(&AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind: AccountOperationKind::DEVICE_FEATURES,
            causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: AccountOperationBody::new(
                encode_canonical_body(&DeviceFeatures {
                    version: WireVersion::new(),
                    features,
                    ext: Default::default(),
                })
                .unwrap(),
            )
            .unwrap(),
        })
        .unwrap()
    };
    let feature = fixture.signed_operation(
        &fixture.device_b,
        2,
        Some(operation_id(&profiles.device_b)),
        feature_body(0),
        old.body.clone(),
    );
    let old_ops = vec![
        profiles.device_a_first.clone(),
        profiles.device_a_second.clone(),
        profiles.device_b.clone(),
        feature.clone(),
    ];
    let before = fixture.account_sources(&old_ops);
    let before_sources = ok_sources(&before);
    let before_fold = fixture.reduce(&before_sources, &documents).unwrap();
    let (checkpoint, _) = prepare_rotating_account_checkpoint(
        None,
        &before_sources,
        &before_fold.profile().heads,
        &RevokedSelectors::new(),
    )
    .unwrap();
    assert_eq!(
        checkpoint.current_count, 2,
        "only the profile head and newest declaration are current"
    );
    let sign_checkpoint = |body: &AccountCheckpoint| {
        fixture.signed_operation(
            &fixture.device_a,
            3,
            Some(operation_id(&profiles.device_a_second)),
            encode_canonical_body(&AccountOperationPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                operation_kind: AccountOperationKind::ACCOUNT_CHECKPOINT,
                causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
                operation_body: AccountOperationBody::new(encode_canonical_body(body).unwrap())
                    .unwrap(),
            })
            .unwrap(),
            container.body.clone(),
        )
    };
    let checkpoint_op = sign_checkpoint(&checkpoint);
    let extract = |ops: &[SignedOp]| {
        let mut doc = AutoCommit::new();
        for op in ops {
            doc.put(
                ROOT,
                if op.unsigned.id_body.document_id == old.document_id {
                    hub_viewbase::account_document::carried_account_document_operation_key(
                        operation_id(op),
                        &old,
                    )
                } else {
                    account_document_operation_key(operation_id(op))
                },
                ScalarValue::Bytes(encode_canonical_body(op).unwrap()),
            )
            .unwrap();
        }
        let bytes = doc.save();
        extract_saved_account_document_with_catalog(
            &container,
            &bytes,
            DocumentLimits::production(),
            &documents,
        )
    };
    let carried = vec![
        checkpoint_op.clone(),
        profiles.device_a_second.clone(),
        profiles.device_b.clone(),
        feature.clone(),
    ];
    let extracted = extract(&carried).unwrap().0;
    assert_eq!(extracted.operations.len(), 4);
    let provenance = RotatingCheckpointDocument::from_extracted(&container, &extracted).unwrap();
    assert_eq!(
        hub_viewbase::account_document::extract_saved_account_document(
            &container,
            &{
                let mut doc = AutoCommit::new();
                for op in &carried {
                    doc.put(
                        ROOT,
                        if op.unsigned.id_body.document_id == old.document_id {
                            hub_viewbase::account_document::carried_account_document_operation_key(
                                operation_id(op),
                                &old,
                            )
                        } else {
                            account_document_operation_key(operation_id(op))
                        },
                        ScalarValue::Bytes(encode_canonical_body(op).unwrap()),
                    )
                    .unwrap();
                }
                doc.save()
            },
            DocumentLimits::production(),
        )
        .unwrap()
        .0,
        extracted,
        "a core container derives its earlier generations without a catalog (B1)"
    );
    let foreign = Fixture::with_mnemonic(PEER_MNEMONIC, 10)
        .profile_operations()
        .device_a_first;
    assert!(
        extract(&[checkpoint_op.clone(), foreign]).is_err(),
        "another account cannot be carried"
    );
    let rotation_sources = |ops: &[SignedOp], provenance: RotatingCheckpointDocument| {
        let mut chains = BTreeMap::<SourceSelectorKey, Vec<SignedOp>>::new();
        for op in ops {
            let body = &op.unsigned.id_body;
            chains
                .entry((body.author_device_id, body.author_device_generation))
                .or_default()
                .push(op.clone());
        }
        reduce_verified_account_sources_with_rotation(
            fixture.account_id,
            &fixture.governance,
            &chains,
            &fixture.manifests,
            &documents,
            &BTreeMap::from([(2, provenance)]),
            1,
        )
    };
    let missing = extract(std::slice::from_ref(&checkpoint_op)).unwrap().0;
    let mut full = old_ops.clone();
    full.push(checkpoint_op.clone());
    assert!(
        rotation_sources(
            &full,
            RotatingCheckpointDocument::from_extracted(&container, &missing).unwrap()
        )
        .checkpoint()
        .is_none()
    );
    for wrong in [
        {
            let mut wrong = checkpoint.clone();
            wrong.current_count += 1;
            wrong
        },
        {
            let mut wrong = checkpoint.clone();
            wrong.current_digest = derive_account_checkpoint_current_digest(&Default::default());
            wrong
        },
    ] {
        let bad = sign_checkpoint(&wrong);
        let entries = vec![
            bad.clone(),
            profiles.device_a_second.clone(),
            profiles.device_b.clone(),
            feature.clone(),
        ];
        let extraction = extract(&entries).unwrap().0;
        let mut bad_full = old_ops.clone();
        bad_full.push(bad);
        assert!(
            rotation_sources(
                &bad_full,
                RotatingCheckpointDocument::from_extracted(&container, &extraction).unwrap()
            )
            .checkpoint()
            .is_none(),
            "unmatched carried count/digest waits instead of trusting a claim"
        );
    }
    let late = fixture.profile_operation(
        &fixture.device_a,
        4,
        Some(operation_id(&checkpoint_op)),
        4,
        &[operation_id(&profiles.device_b)],
        "losing late profile",
    );
    let newest_feature = fixture.signed_operation(
        &fixture.device_b,
        3,
        Some(operation_id(&feature)),
        feature_body(0),
        container.body.clone(),
    );
    let late_room = (
        RoomId::from_bytes([77; 32]),
        RoomOperationId::from_bytes([78; 32]),
    );
    let block = fixture.space_directory_joined_operation(
        &fixture.device_b,
        4,
        Some(operation_id(&newest_feature)),
        late_room,
        &[],
    );
    let new_profile_body = ProfileSet {
        version: WireVersion::new(),
        revision: 4,
        profile_parents: OperationCausalParents::new(vec![operation_id(&profiles.device_b)])
            .unwrap(),
        display_name: BoundedString::new("new generation profile".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    let new_profile = fixture.signed_operation(
        &fixture.device_a,
        5,
        Some(operation_id(&late)),
        encode_canonical_body(&AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind: AccountOperationKind::PROFILE_SET,
            causal_parents: OperationCausalParents::new(vec![operation_id(&profiles.device_b)])
                .unwrap(),
            operation_body: AccountOperationBody::new(
                encode_canonical_body(&new_profile_body).unwrap(),
            )
            .unwrap(),
        })
        .unwrap(),
        container.body.clone(),
    );
    let later = [
        late.clone(),
        newest_feature.clone(),
        block.clone(),
        new_profile.clone(),
    ];
    full.extend(later.clone());
    let mut pruned = carried.clone();
    pruned.extend(later);
    let fold = |ops: &[SignedOp]| {
        let sources = rotation_sources(ops, provenance.clone());
        let reductions = ok_sources(&sources);
        reduce_account_with_rotation(
            AccountReducerInput {
                account_id: fixture.account_id,
                governance: &fixture.governance,
                sources: &reductions,
                documents: &documents,
            },
            sources
                .checkpoint()
                .expect("complete verified carried checkpoint applies"),
        )
        .unwrap()
    };
    let retained = fold(&full);
    let compacted = fold(&pruned);
    assert_eq!(retained.snapshot(), compacted.snapshot());
    assert_eq!(retained.profile(), compacted.profile());
    assert!(
        compacted
            .profile()
            .rejected
            .iter()
            .any(|op| op.operation_id == operation_id(&late)
                && op.reason == ProfileRejectionReason::LateAfterRotation)
    );
    assert_eq!(
        compacted.profile().profile.as_ref().unwrap().operation_id,
        operation_id(&new_profile)
    );
    assert!(
        compacted
            .space_directory()
            .entries()
            .iter()
            .any(|entry| (entry.room_id, entry.membership_operation_id) == late_room),
        "a late non-profile record still applies"
    );
    assert_eq!(
        compacted.device_features()[&(fixture.device_b.device_id(), fixture.device_b.generation())]
            .features,
        0,
        "newest declaration controls the gate, not the carried old bit"
    );
    // A revocation that freezes the checkpoint's author at the checkpoint keeps it: the author
    // signed it while it was trusted, like every other operation at or below its freeze. Its
    // operations past the freeze leave, so the carried profile head is selected again.
    let revoked_fold = |device: &DeviceKeyBundle, frozen: &SignedOp, ops: &[SignedOp]| {
        let revoke = fixture
            .root
            .revoke_device(
                device.device_id(),
                device.generation(),
                frozen.unsigned.id_body.source_seq,
                Some(operation_id(frozen)),
                GovernanceRefs::new(fixture.governance.reduction().governance_heads.clone())
                    .unwrap(),
                2,
            )
            .unwrap();
        let mut revoked_governance_ops = fixture.governance_operations.clone();
        revoked_governance_ops.push(revoke);
        let revoked =
            validate_complete_governance(fixture.account_id, &revoked_governance_ops).unwrap();
        let mut revoked_manifests = fixture.manifests.clone();
        revoked_manifests
            .validate_and_insert(
                &revoked.reduction().manifest.clone().unwrap(),
                &revoked_governance_ops,
            )
            .unwrap();
        let mut revoked_chains = BTreeMap::<SourceSelectorKey, Vec<SignedOp>>::new();
        for op in ops {
            let body = &op.unsigned.id_body;
            revoked_chains
                .entry((body.author_device_id, body.author_device_generation))
                .or_default()
                .push(op.clone());
        }
        let sources = reduce_verified_account_sources_with_rotation(
            fixture.account_id,
            &revoked,
            &revoked_chains,
            &revoked_manifests,
            &documents,
            &BTreeMap::from([(2, provenance.clone())]),
            1,
        );
        let checkpoint = sources
            .checkpoint()
            .expect("a checkpoint at or below its author's freeze stays authoritative")
            .clone();
        let reduction = reduce_account_with_rotation(
            AccountReducerInput {
                account_id: fixture.account_id,
                governance: &revoked,
                sources: &ok_sources(&sources),
                documents: &documents,
            },
            &checkpoint,
        )
        .unwrap();
        (checkpoint, reduction)
    };
    let (checkpoint, retained) = revoked_fold(&fixture.device_a, &checkpoint_op, &full);
    let (_, compacted) = revoked_fold(&fixture.device_a, &checkpoint_op, &pruned);
    assert_eq!(checkpoint.operation_id(), operation_id(&checkpoint_op));
    assert_eq!(retained.snapshot(), compacted.snapshot());
    assert_eq!(
        compacted.profile().profile.as_ref().unwrap().operation_id,
        operation_id(&profiles.device_b),
        "the frozen-out continuation leaves; the carried head stays current"
    );
    assert!(!compacted.accepts_source_operation(operation_id(&new_profile)));
    assert!(compacted.accepts_source_operation(operation_id(&block)));
    // D6: a freeze below a covered head drops only that device's operations past the freeze.
    // B's carried declaration lies past B's freeze, so it leaves the current set while the
    // checkpoint and B's carried profile head stay.
    let (checkpoint, retained) = revoked_fold(&fixture.device_b, &profiles.device_b, &full);
    let (_, compacted) = revoked_fold(&fixture.device_b, &profiles.device_b, &pruned);
    assert_eq!(checkpoint.operation_id(), operation_id(&checkpoint_op));
    let current = checkpoint.rotating_current_ids();
    assert!(current.contains(&operation_id(&profiles.device_b)));
    assert!(!current.contains(&operation_id(&feature)));
    assert_eq!(retained.snapshot(), compacted.snapshot());
    assert!(
        !compacted
            .device_features()
            .contains_key(&(fixture.device_b.device_id(), fixture.device_b.generation())),
        "every declaration of B lies past its freeze"
    );
    assert!(
        !compacted.accepts_source_operation(operation_id(&block)),
        "B's record past its freeze leaves"
    );
}

/// Every selector's reduction, each of which must have succeeded.
fn ok_sources(sources: &AccountSourceReductions) -> Vec<SourceReduction> {
    sources
        .reductions()
        .values()
        .map(|reduction| reduction.clone().unwrap())
        .collect()
}

struct Fixture {
    root: RootSigningKey,
    account_id: AccountId,
    device_a: DeviceKeyBundle,
    device_b: DeviceKeyBundle,
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
    documents: DocumentCatalog,
    manifest_id: hub_core::ids::ManifestId,
    governance_operations: Vec<GovernanceEnvelope>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_mnemonic(MNEMONIC, 1)
    }

    fn with_mnemonic(mnemonic: &str, first_device_byte: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let account_id = root.account_id();
        let device_a = device(first_device_byte);
        let device_b = device(first_device_byte + 1);

        let authorize_a = root
            .authorize_device(
                &device_a,
                IrohEndpointId::from_bytes([11; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_b = root
            .authorize_device(
                &device_b,
                IrohEndpointId::from_bytes([12; 32]),
                GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let governance_operations = vec![authorize_b, authorize_a];
        let governance = validate_complete_governance(account_id, &governance_operations).unwrap();
        let manifest = governance.reduction().manifest.clone().unwrap();
        let mut manifests = ManifestCatalog::new();
        manifests
            .validate_and_insert(&manifest, &governance_operations)
            .unwrap();
        let core = hub_viewbase::AccountDocumentDescriptor::account_core(account_id).unwrap();
        let documents = DocumentCatalog::new(account_id, &[core.body]).unwrap();

        Self {
            root,
            account_id,
            device_a,
            device_b,
            governance,
            manifests,
            documents,
            manifest_id: manifest.manifest_id,
            governance_operations,
        }
    }

    fn profile_operations(&self) -> ProfileOperations {
        let device_a_first = self.profile_operation(&self.device_a, 1, None, 1, &[], "alice-v1");
        let first_id = operation_id(&device_a_first);
        let device_a_second = self.profile_operation(
            &self.device_a,
            2,
            Some(first_id),
            2,
            &[first_id],
            "alice-updated",
        );
        let second_id = operation_id(&device_a_second);
        let device_b = self.profile_operation(&self.device_b, 1, None, 3, &[second_id], "alice-v3");
        ProfileOperations {
            device_a_first,
            device_a_second,
            device_b,
        }
    }

    fn profile_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        revision: u64,
        profile_parents: &[OperationId],
        display_name: &str,
    ) -> SignedOp {
        let profile = ProfileSet {
            version: WireVersion::new(),
            revision,
            profile_parents: OperationCausalParents::new(profile_parents.to_vec()).unwrap(),
            display_name: BoundedString::new(display_name.to_owned()).unwrap(),
            about: None,
            status: None,
            banner: None,
            ext: Default::default(),
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::PROFILE_SET,
            profile_parents,
            encode_canonical_body(&profile).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn space_directory_joined_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        (room_id, membership_operation_id): (RoomId, RoomOperationId),
        bootstrap: &[(AccountId, IrohEndpointId)],
    ) -> SignedOp {
        let body = SpaceDirectoryJoined {
            version: WireVersion::new(),
            room_id,
            membership_operation_id,
            bootstrap: BoundedVec::new(bootstrap.to_vec()).unwrap(),
            ext: Default::default(),
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::SPACE_DIRECTORY_JOINED,
            &[],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    fn space_directory_left_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        (room_id, membership_operation_id): (RoomId, RoomOperationId),
    ) -> SignedOp {
        self.space_directory_left_operation_with_reason(
            device,
            source_seq,
            previous_operation_id,
            (room_id, membership_operation_id),
            SpaceDirectoryLeftReason::LEFT,
        )
    }

    fn space_directory_left_operation_with_reason(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        (room_id, membership_operation_id): (RoomId, RoomOperationId),
        reason: SpaceDirectoryLeftReason,
    ) -> SignedOp {
        let body = SpaceDirectoryLeft {
            version: WireVersion::new(),
            room_id,
            membership_operation_id,
            reason,
            ext: Default::default(),
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::SPACE_DIRECTORY_LEFT,
            &[],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    /// Every chain of `operations`, verified without a rotating checkpoint.
    fn account_sources(&self, operations: &[SignedOp]) -> AccountSourceReductions {
        reduce_verified_account_sources(
            self.account_id,
            &self.governance,
            &source_chains(operations),
            &self.manifests,
        )
    }

    fn reduce_sources(&self, sources: &AccountSourceReductions) -> AccountReduction {
        self.reduce(&ok_sources(sources), &self.documents).unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn domain_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        operation_kind: AccountOperationKind,
        causal_parents: &[OperationId],
        operation_body: Vec<u8>,
        document_kind: DocumentKind,
        partition: u32,
    ) -> SignedOp {
        let payload = AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind,
            causal_parents: OperationCausalParents::new(causal_parents.to_vec()).unwrap(),
            operation_body: AccountOperationBody::new(operation_body).unwrap(),
        };
        self.signed_operation(
            device,
            source_seq,
            previous_operation_id,
            encode_canonical_body(&payload).unwrap(),
            self.document_descriptor(document_kind, partition),
        )
    }

    fn signed_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        payload: Vec<u8>,
        document: DocumentIdBody,
    ) -> SignedOp {
        let scope_id = derive_scope_id(&ScopeIdBody::account(self.account_id)).unwrap();
        let document_id = derive_document_id(&document).unwrap();
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account_id,
            scope_id,
            document_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: self.manifest_id,
            source_seq,
            previous_operation_id,
            created_at_ms: source_seq * 1_000,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(payload).unwrap(),
        };
        let unsigned = SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        };
        device.sign_operation(unsigned).unwrap()
    }

    fn document_descriptor(&self, document_kind: DocumentKind, partition: u32) -> DocumentIdBody {
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(self.account_id)).unwrap(),
            document_kind,
            partition,
            generation: 1,
        }
    }

    fn source(&self, device: &DeviceKeyBundle, operations: &[SignedOp]) -> SourceReduction {
        reduce_source_generation(
            self.account_id,
            device.device_id(),
            device.generation(),
            &self.governance,
            operations,
            &self.manifests,
        )
        .unwrap()
    }

    fn sources(&self, operations: &ProfileOperations, permuted: bool) -> Vec<SourceReduction> {
        let device_a_operations = if permuted {
            vec![
                operations.device_a_second.clone(),
                operations.device_a_first.clone(),
            ]
        } else {
            vec![
                operations.device_a_first.clone(),
                operations.device_a_second.clone(),
            ]
        };
        let device_a = self.source(&self.device_a, &device_a_operations);
        let device_b = self.source(&self.device_b, std::slice::from_ref(&operations.device_b));
        vec![device_a, device_b]
    }

    fn reduce(
        &self,
        sources: &[SourceReduction],
        documents: &DocumentCatalog,
    ) -> Result<AccountReduction, AccountReduceError> {
        reduce_account(AccountReducerInput {
            account_id: self.account_id,
            governance: &self.governance,
            sources,
            documents,
        })
    }
}

struct ProfileOperations {
    device_a_first: SignedOp,
    device_a_second: SignedOp,
    device_b: SignedOp,
}

fn device(id_byte: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[id_byte; 32], [id_byte + 50; 32], [id_byte + 100; 32]],
            index: 0,
        },
    )
    .unwrap()
}

fn operation_id(operation: &SignedOp) -> OperationId {
    operation.unsigned.operation_id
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

fn source_chains(operations: &[SignedOp]) -> BTreeMap<SourceSelectorKey, Vec<SignedOp>> {
    let mut chains = BTreeMap::<SourceSelectorKey, Vec<SignedOp>>::new();
    for operation in operations {
        let body = &operation.unsigned.id_body;
        chains
            .entry((body.author_device_id, body.author_device_generation))
            .or_default()
            .push(operation.clone());
    }
    chains
}
