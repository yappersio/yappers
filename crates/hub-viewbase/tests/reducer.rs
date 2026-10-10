use std::collections::BTreeMap;

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::encode_canonical_body,
    domain::{
        AccountCheckpoint, AccountContactBlocked, AccountContactUnblocked, AccountOperationBody,
        AccountOperationPayload, ContactAccepted, ContactRequested, OperationCausalParents,
        ProfileSet, SpaceDirectoryJoined, SpaceDirectoryLeft,
    },
    governance::{
        DocumentIdBody, DomainOperationPayload, GovernanceRefs, OperationIdBody,
        RootGovernanceEnvelope, ScopeIdBody, SignedOp, SignedOpUnsigned, derive_document_id,
        derive_operation_id, derive_scope_id,
    },
    ids::{
        AccountId, FriendRequestId, GovernanceOpId, IrohEndpointId, MailboxInboxId, OperationId,
        RoomId, RoomOperationId,
    },
    view::derive_account_view_id,
    wire::{
        AccountOperationKind, DeviceOperationKind, DocumentKind, ReducedContactState,
        SpaceDirectoryLeftReason, WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{
    AccountReduceError, AccountReducerInput, AccountReduction, AccountSourceReductions,
    CompleteGovernance, DocumentCatalog, DomainOperationRejectionReason,
    ExternalContactEvidenceCatalog, ManifestCatalog, SourceReduction, SourceRejectionReason,
    SourceSelectorKey, VerifiedSignatures, prepare_account_checkpoint, reduce_account,
    reduce_account_sources, reduce_source_generation, uncovered_activity_operations,
    validate_complete_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const OBSERVER_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

fn for_each_permutation<T>(values: &mut [T], index: usize, callback: &mut impl FnMut(&[T])) {
    if index == values.len() {
        callback(values);
        return;
    }
    for swap_index in index..values.len() {
        values.swap(index, swap_index);
        for_each_permutation(values, index + 1, callback);
        values.swap(index, swap_index);
    }
}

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
            external_contacts: &ExternalContactEvidenceCatalog::empty(),
        }),
        Err(AccountReduceError::GovernanceAccountMismatch)
    );
}

#[test]
fn rotation_gate_requires_latest_accepted_feature_of_every_current_device() {
    use hub_core::domain::{DEVICE_FEATURE_CORE_ROTATION_V1, DeviceFeatures};
    use hub_viewbase::reducer::CoreRotationGateError;
    let fixture = Fixture::new();
    let feature = |device: &DeviceKeyBundle, seq, previous, bits| {
        fixture.domain_operation(
            device,
            seq,
            previous,
            AccountOperationKind::DEVICE_FEATURES,
            &[],
            encode_canonical_body(&DeviceFeatures {
                version: WireVersion::new(),
                features: bits,
                ext: Default::default(),
            })
            .unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    };
    let a = feature(&fixture.device_a, 1, None, DEVICE_FEATURE_CORE_ROTATION_V1);
    let b = feature(
        &fixture.device_b,
        1,
        None,
        DEVICE_FEATURE_CORE_ROTATION_V1 | (1 << 63),
    );
    let fold = |ops: &[SignedOp]| fixture.reduce_sources(&fixture.account_sources(ops));
    let only_a = fold(std::slice::from_ref(&a));
    assert_eq!(
        only_a.core_rotation_readiness(&fixture.governance),
        Err(CoreRotationGateError::MissingDeclaration {
            device_id: fixture.device_b.device_id(),
            device_generation: fixture.device_b.generation(),
        })
    );
    let mut forged_b = b.clone();
    forged_b.device_signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        fold(&[a.clone(), forged_b]).core_rotation_readiness(&fixture.governance),
        only_a.core_rotation_readiness(&fixture.governance),
        "unverified sibling support must not open the gate"
    );
    for ops in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]] {
        let ready = fold(&ops)
            .core_rotation_readiness(&fixture.governance)
            .unwrap();
        assert_eq!(
            ready.manifest_id(),
            fixture
                .governance
                .reduction()
                .manifest
                .as_ref()
                .unwrap()
                .manifest_id
        );
        assert_eq!(ready.declarations().len(), 2);
        assert_eq!(
            ready.declarations()[&(fixture.device_b.device_id(), fixture.device_b.generation())]
                .operation_id,
            operation_id(&b)
        );
    }
    let cleared = feature(&fixture.device_b, 2, Some(operation_id(&b)), 1 << 63);
    for ops in [
        vec![a.clone(), b.clone(), cleared.clone()],
        vec![cleared.clone(), b.clone(), a.clone()],
    ] {
        assert_eq!(
            fold(&ops).core_rotation_readiness(&fixture.governance),
            Err(CoreRotationGateError::Unsupported {
                device_id: fixture.device_b.device_id(),
                device_generation: fixture.device_b.generation(),
                operation_id: operation_id(&cleared),
            }),
            "an older positive declaration or unknown bit cannot enable rotation"
        );
    }
    let stale = fold(&[a.clone(), b]);
    let revoke = fixture
        .root
        .revoke_device(
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            2,
            Some(operation_id(&cleared)),
            GovernanceRefs::new(fixture.governance.reduction().governance_heads.clone()).unwrap(),
            2,
        )
        .unwrap();
    let mut governance_ops = fixture.governance_operations.clone();
    governance_ops.push(revoke);
    let revoked = validate_complete_governance(fixture.account_id, &governance_ops).unwrap();
    assert_eq!(
        stale.core_rotation_readiness(&revoked),
        Err(CoreRotationGateError::StaleGovernance)
    );
    let source_a = reduce_source_generation(
        fixture.account_id,
        fixture.device_a.device_id(),
        fixture.device_a.generation(),
        &revoked,
        &[a],
        &fixture.manifests,
    )
    .unwrap();
    let rebuilt = reduce_account(AccountReducerInput {
        account_id: fixture.account_id,
        governance: &revoked,
        sources: &[source_a],
        documents: &fixture.documents,
        external_contacts: &ExternalContactEvidenceCatalog::empty(),
    })
    .unwrap();
    assert_eq!(
        rebuilt
            .core_rotation_readiness(&revoked)
            .unwrap()
            .declarations()
            .len(),
        1,
        "a revoked device's cleared declaration is no longer a requirement"
    );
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
    let external_contacts = ExternalContactEvidenceCatalog::empty();

    assert_eq!(
        reduce_account(AccountReducerInput {
            account_id: fixture.account_id,
            governance: &post_revoke,
            sources: &stale_sources,
            documents: &fixture.documents,
            external_contacts: &external_contacts,
        }),
        Err(AccountReduceError::StaleSourceReduction)
    );
}

#[test]
fn external_evidence_catalog_requires_one_validated_view_per_account() {
    let fixture = Fixture::new();
    let operations = fixture.profile_operations();
    let sources = fixture.sources(&operations, false);
    let reduction = fixture.reduce(&sources, &fixture.documents).unwrap();

    assert!(ExternalContactEvidenceCatalog::from_account_reductions(&[&reduction]).is_ok());
    assert!(
        ExternalContactEvidenceCatalog::from_account_reductions(&[&reduction, &reduction]).is_err()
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
            MailboxInboxId::from_bytes([9; 32]),
            GovernanceRefs::new(vec![GovernanceOpId::from_bytes([88; 32])]).unwrap(),
            1,
        )
        .unwrap();
    let mut noisy_governance = fixture.governance_operations.clone();
    noisy_governance.push(foreign.governance_operations[0].clone());
    let governance = validate_complete_governance(fixture.account_id, &noisy_governance).unwrap();
    assert_eq!(governance.reduction().rejected.len(), 1);
    let external_contacts = ExternalContactEvidenceCatalog::empty();
    let noisy = reduce_account(AccountReducerInput {
        account_id: fixture.account_id,
        governance: &governance,
        sources: &sources,
        documents: &fixture.documents,
        external_contacts: &external_contacts,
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
fn signed_contacts_retired_activity_and_external_provenance_converge() {
    let local = Fixture::new();
    let peer = Fixture::with_mnemonic(PEER_MNEMONIC, 21);
    let observer = Fixture::with_mnemonic(OBSERVER_MNEMONIC, 41);
    let request_id = FriendRequestId::from_bytes([7; 16]);
    let observer_request_id = FriendRequestId::from_bytes([8; 16]);
    let profiles = local.profile_operations();
    let requested = local.contact_requested_operation(
        &local.device_a,
        3,
        Some(operation_id(&profiles.device_a_second)),
        request_id,
        peer.account_id,
    );
    let activity =
        local.retired_activity_operation(&local.device_a, 4, Some(operation_id(&requested)));
    let activity_descriptor = local.document_descriptor(DocumentKind::ACTIVITY, 202_607);
    let local_documents = DocumentCatalog::new(local.account_id, &[activity_descriptor]).unwrap();

    let mut local_a_operations = [
        profiles.device_a_first.clone(),
        profiles.device_a_second.clone(),
        requested.clone(),
        activity.clone(),
    ];
    let canonical_sources = vec![
        local.source(&local.device_a, &local_a_operations),
        local.source(&local.device_b, std::slice::from_ref(&profiles.device_b)),
    ];

    let accepted = peer.contact_accepted_operation(
        &peer.device_a,
        1,
        None,
        request_id,
        local.account_id,
        operation_id(&requested),
    );
    let peer_sources = [peer.source(&peer.device_a, std::slice::from_ref(&accepted))];
    let peer_reduction = peer.reduce(&peer_sources, &peer.documents).unwrap();

    let observer_requested = observer.contact_requested_operation(
        &observer.device_a,
        1,
        None,
        observer_request_id,
        local.account_id,
    );
    let observer_sources = [observer.source(
        &observer.device_a,
        std::slice::from_ref(&observer_requested),
    )];
    let observer_reduction = observer
        .reduce(&observer_sources, &observer.documents)
        .unwrap();

    let external_forward = ExternalContactEvidenceCatalog::from_account_reductions(&[
        &peer_reduction,
        &observer_reduction,
    ])
    .unwrap();
    let external_reverse = ExternalContactEvidenceCatalog::from_account_reductions(&[
        &observer_reduction,
        &peer_reduction,
    ])
    .unwrap();
    assert_eq!(external_reverse, external_forward);
    assert!(
        external_forward
            .provenance()
            .windows(2)
            .all(|pair| pair[0].account_id < pair[1].account_id)
    );
    for (fixture, reduction) in [(&peer, &peer_reduction), (&observer, &observer_reduction)] {
        let provenance = external_forward
            .provenance()
            .iter()
            .find(|entry| entry.account_id == fixture.account_id)
            .unwrap();
        assert_eq!(provenance.account_view_id, reduction.snapshot().view_id);
        assert_eq!(
            provenance.manifest_id,
            reduction.snapshot().id_body.manifest.manifest_id
        );
        assert_eq!(provenance.operation_count, 1);
    }

    let canonical = local
        .reduce_with_external(&canonical_sources, &local_documents, &external_forward)
        .unwrap();
    let external_catalogs = [&external_forward, &external_reverse];
    let mut permutation_count = 0;
    for_each_permutation(&mut local_a_operations, 0, &mut |operation_order| {
        let device_a_source = local.source(&local.device_a, operation_order);
        let device_b_source =
            local.source(&local.device_b, std::slice::from_ref(&profiles.device_b));
        for reverse_sources in [false, true] {
            let mut sources = vec![device_a_source.clone(), device_b_source.clone()];
            if reverse_sources {
                sources.reverse();
            }
            for external_contacts in external_catalogs {
                let candidate = local
                    .reduce_with_external(&sources, &local_documents, external_contacts)
                    .unwrap();
                assert_eq!(candidate.snapshot(), canonical.snapshot());
                assert_eq!(candidate.snapshot().view_id, canonical.snapshot().view_id);
                assert_eq!(candidate.domain(), canonical.domain());
                assert_eq!(candidate, canonical);
                permutation_count += 1;
            }
        }
    });
    assert_eq!(permutation_count, 96);
    assert_eq!(
        canonical.snapshot().view_id,
        derive_account_view_id(&canonical.snapshot().id_body).unwrap()
    );

    let contacts = &canonical.snapshot().id_body.contacts;
    let peer_contact = contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer.account_id)
        .unwrap();
    assert_eq!(peer_contact.state, ReducedContactState::ACCEPTED);
    assert_eq!(peer_contact.request_id, Some(request_id));
    assert_eq!(
        peer_contact.requested_operation_id,
        Some(operation_id(&requested))
    );
    assert_eq!(
        peer_contact.accepted_operation_id,
        Some(operation_id(&accepted))
    );
    let observer_contact = contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == observer.account_id)
        .unwrap();
    assert_eq!(observer_contact.state, ReducedContactState::PENDING);
    assert_eq!(observer_contact.request_id, Some(observer_request_id));
    assert_eq!(
        observer_contact.requested_operation_id,
        Some(operation_id(&observer_requested))
    );

    // The retired activity operation keeps its place in the chain and folds into nothing.
    assert!(canonical.domain().rejected.iter().any(|rejected| {
        rejected.operation_id == operation_id(&activity)
            && rejected.reason == DomainOperationRejectionReason::InvalidPayload
    }));
    assert!(canonical.domain().decoded.iter().all(|operation| {
        operation.operation().unsigned.operation_id != operation_id(&activity)
    }));
    canonical.snapshot().validate_integrity().unwrap();
}

#[test]
fn external_contact_closure_preserves_non_contact_causal_intermediaries() {
    let local = Fixture::new();
    let peer = Fixture::with_mnemonic(PEER_MNEMONIC, 21);
    let request_id = FriendRequestId::from_bytes([31; 16]);
    let requested =
        peer.contact_requested_operation(&peer.device_a, 1, None, request_id, local.account_id);
    let old_block = peer.contact_blocked_operation(
        &peer.device_a,
        2,
        Some(operation_id(&requested)),
        local.account_id,
        Some(request_id),
    );
    let profile = peer.profile_operation(
        &peer.device_a,
        3,
        Some(operation_id(&old_block)),
        1,
        &[],
        "peer-profile",
    );
    let activity = peer.retired_activity_operation(&peer.device_a, 4, Some(operation_id(&profile)));
    let new_block = (0_u8..=u8::MAX)
        .map(|candidate| {
            peer.contact_blocked_operation(
                &peer.device_a,
                5,
                Some(operation_id(&activity)),
                local.account_id,
                Some(FriendRequestId::from_bytes([candidate; 16])),
            )
        })
        .find(|candidate| operation_id(candidate) < operation_id(&old_block))
        .expect("a deterministic lower descendant operation id");
    assert!(operation_id(&old_block) > operation_id(&new_block));

    let operations = [
        requested,
        old_block.clone(),
        profile.clone(),
        activity.clone(),
        new_block.clone(),
    ];
    let unrelated_profile =
        peer.profile_operation(&peer.device_b, 1, None, 1, &[], "not-contact-ancestry");
    let mut permuted_operations = operations.clone();
    permuted_operations.reverse();
    let activity_descriptor = peer.document_descriptor(DocumentKind::ACTIVITY, 202_607);
    let peer_documents = DocumentCatalog::new(peer.account_id, &[activity_descriptor]).unwrap();
    let canonical_sources = [
        peer.source(&peer.device_a, &operations),
        peer.source(&peer.device_b, std::slice::from_ref(&unrelated_profile)),
    ];
    let permuted_sources = [
        peer.source(&peer.device_b, std::slice::from_ref(&unrelated_profile)),
        peer.source(&peer.device_a, &permuted_operations),
    ];
    let canonical_peer = peer.reduce(&canonical_sources, &peer_documents).unwrap();
    let permuted_peer = peer.reduce(&permuted_sources, &peer_documents).unwrap();
    assert_eq!(permuted_peer, canonical_peer);

    let canonical_catalog =
        ExternalContactEvidenceCatalog::from_account_reductions(&[&canonical_peer]).unwrap();
    let permuted_catalog =
        ExternalContactEvidenceCatalog::from_account_reductions(&[&permuted_peer]).unwrap();
    assert_eq!(permuted_catalog, canonical_catalog);
    assert_eq!(canonical_catalog.provenance()[0].operation_count, 5);
    let exported_ids: Vec<_> = canonical_catalog
        .operations()
        .iter()
        .map(|operation| operation.operation().unsigned.operation_id)
        .collect();
    assert!(exported_ids.contains(&operation_id(&profile)));
    assert!(!exported_ids.contains(&operation_id(&activity)));
    assert!(
        canonical_catalog
            .causal_nodes()
            .iter()
            .any(|node| node.operation_id() == operation_id(&activity))
    );
    assert!(!exported_ids.contains(&operation_id(&unrelated_profile)));

    let canonical = local
        .reduce_with_external(&[], &local.documents, &canonical_catalog)
        .unwrap();
    let permuted = local
        .reduce_with_external(&[], &local.documents, &permuted_catalog)
        .unwrap();
    assert_eq!(permuted, canonical);
    assert_eq!(canonical.contacts().accepted.len(), 3);
    assert_eq!(canonical.snapshot().id_body.contacts.as_slice().len(), 1);
    assert_eq!(
        canonical.snapshot().id_body.contacts.as_slice()[0].state,
        ReducedContactState::BLOCKED
    );
    assert_eq!(
        canonical.snapshot().id_body.contacts.as_slice()[0].decision_operation_id,
        Some(operation_id(&new_block))
    );
    assert!(canonical.snapshot().id_body.profile.is_none());
}

#[test]
fn domain_invalid_intermediary_preserves_external_contact_causality() {
    let local = Fixture::new();
    let peer = Fixture::with_mnemonic(PEER_MNEMONIC, 21);
    let old_block = peer.contact_blocked_operation(&peer.device_a, 1, None, local.account_id, None);
    let invalid = peer.invalid_domain_operation(&peer.device_a, 2, Some(operation_id(&old_block)));
    let new_block = (0_u8..=u8::MAX)
        .map(|marker| {
            peer.contact_blocked_operation(
                &peer.device_a,
                3,
                Some(operation_id(&invalid)),
                local.account_id,
                Some(FriendRequestId::from_bytes([marker; 16])),
            )
        })
        .find(|candidate| operation_id(candidate) < operation_id(&old_block))
        .expect("deterministic lower descendant block id");
    let unblocked = peer.contact_unblocked_operation(
        &peer.device_a,
        4,
        Some(operation_id(&new_block)),
        local.account_id,
        operation_id(&new_block),
    );
    let operations = [old_block, invalid.clone(), new_block, unblocked];
    let peer_reduction = peer
        .reduce(&[peer.source(&peer.device_a, &operations)], &peer.documents)
        .unwrap();
    assert!(
        peer_reduction
            .domain()
            .rejected
            .iter()
            .any(|item| item.operation_id == operation_id(&invalid))
    );

    let external =
        ExternalContactEvidenceCatalog::from_account_reductions(&[&peer_reduction]).unwrap();
    assert_eq!(external.causal_nodes().len(), 4);
    assert_eq!(external.operations().len(), 3);
    let local_reduction = local
        .reduce_with_external(&[], &local.documents, &external)
        .unwrap();

    assert!(local_reduction.snapshot().id_body.contacts.is_empty());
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

/// P-ACCOUNT-LOG AL5-lite: two devices' chains interleave profile, contact and retired activity
/// operations, and device A checkpoints both. Then a profile edit and a block land above the
/// covered heads, the block right over a pruned covered head.
struct CheckpointWorld {
    fixture: Fixture,
    /// Every operation, in order.
    full: Vec<SignedOp>,
    /// The retired activity operations the checkpoint covers.
    activity: Vec<SignedOp>,
    current: Vec<OperationId>,
    checkpoint: SignedOp,
    profile_edit: SignedOp,
    block: SignedOp,
    peer: AccountId,
    blocked: AccountId,
}

impl CheckpointWorld {
    fn new() -> Self {
        let fixture = Fixture::new();
        let peer = AccountId::from_bytes([61; 32]);
        let blocked = AccountId::from_bytes([62; 32]);
        let (a, b) = (&fixture.device_a, &fixture.device_b);
        let a1 = fixture.profile_operation(a, 1, None, 1, &[], "first");
        let a2 = fixture.retired_activity_operation(a, 2, Some(operation_id(&a1)));
        let a3 = fixture.retired_activity_operation(a, 3, Some(operation_id(&a2)));
        let a4 = fixture.contact_requested_operation(
            a,
            4,
            Some(operation_id(&a3)),
            FriendRequestId::from_bytes([63; 16]),
            peer,
        );
        let a5 = fixture.retired_activity_operation(a, 5, Some(operation_id(&a4)));
        let b1 = fixture.retired_activity_operation(b, 1, None);
        let b2 = fixture.profile_operation(
            b,
            2,
            Some(operation_id(&b1)),
            2,
            &[operation_id(&a1)],
            "second",
        );
        let b3 = fixture.retired_activity_operation(b, 3, Some(operation_id(&b2)));
        let before = vec![
            a1.clone(),
            a2.clone(),
            a3.clone(),
            a4.clone(),
            a5.clone(),
            b1.clone(),
            b2.clone(),
            b3.clone(),
        ];
        let prepared = fixture.account_sources(&before);
        assert!(prepared.checkpoint().is_none());
        let sources = ok_sources(&prepared);
        assert_eq!(uncovered_activity_operations(&sources), 5);
        let body = prepare_account_checkpoint(None, &sources).unwrap();
        let checkpoint = fixture.checkpoint_operation(a, 6, Some(operation_id(&a5)), &body);
        let profile_edit = fixture.profile_operation(
            a,
            7,
            Some(operation_id(&checkpoint)),
            3,
            &[operation_id(&b2)],
            "third",
        );
        let block = fixture.contact_blocked_operation(b, 4, Some(operation_id(&b3)), blocked, None);
        let mut full = before;
        full.extend([checkpoint.clone(), profile_edit.clone(), block.clone()]);
        let mut current = vec![operation_id(&a1), operation_id(&a4), operation_id(&b2)];
        current.sort_unstable();
        Self {
            fixture,
            full,
            activity: vec![a2, a3, a5, b1, b3],
            current,
            checkpoint,
            profile_edit,
            block,
            peer,
            blocked,
        }
    }

    /// The operations a store keeps once it pruned the covered activity.
    fn pruned(&self) -> Vec<SignedOp> {
        self.full
            .iter()
            .filter(|operation| !self.activity.contains(operation))
            .cloned()
            .collect()
    }
}

#[test]
fn verdicts_are_identical_with_and_without_pruned_activity_operations() {
    let world = CheckpointWorld::new();
    let full_sources = world.fixture.account_sources(&world.full);
    let pruned_sources = world.fixture.account_sources(&world.pruned());
    for sources in [&full_sources, &pruned_sources] {
        let applied = sources.checkpoint().expect("the checkpoint is applied");
        assert_eq!(applied.operation_id(), operation_id(&world.checkpoint));
        assert_eq!(applied.checkpoint().current_count, 3);
        assert_eq!(uncovered_activity_operations(&ok_sources(sources)), 0);
    }
    for activity in &world.activity {
        assert!(full_sources.checkpoint().unwrap().prunes(activity));
    }
    for kept in [&world.checkpoint, &world.profile_edit, &world.block] {
        assert!(!full_sources.checkpoint().unwrap().prunes(kept));
    }

    let full = world.fixture.reduce_sources(&full_sources);
    let pruned = world.fixture.reduce_sources(&pruned_sources);
    assert_eq!(full.snapshot(), pruned.snapshot());
    assert_eq!(full.profile(), pruned.profile());
    assert_eq!(full.contacts(), pruned.contacts());

    let profile = pruned.snapshot().id_body.profile.as_ref().unwrap();
    assert_eq!(profile.operation_id, operation_id(&world.profile_edit));
    assert_eq!(profile.revision, 3);
    let contacts = pruned.snapshot().id_body.contacts.as_slice();
    assert_eq!(contacts.len(), 2);
    assert!(contacts.iter().any(|contact| {
        contact.peer_account == world.peer && contact.state == ReducedContactState::PENDING
    }));
    assert!(contacts.iter().any(|contact| {
        contact.peer_account == world.blocked
            && contact.decision_operation_id == Some(operation_id(&world.block))
    }));
    let decoded_current = {
        let mut ids: Vec<_> = pruned
            .domain()
            .decoded
            .iter()
            .map(|operation| operation.operation().unsigned.operation_id)
            .filter(|operation_id| world.current.contains(operation_id))
            .collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(decoded_current, world.current);
}

#[test]
fn checkpoint_with_a_wrong_digest_is_passed_over() {
    let world = CheckpointWorld::new();
    let fixture = &world.fixture;
    let before = ok_sources(&fixture.account_sources(&world.full[..8]));
    let mut body = prepare_account_checkpoint(None, &before).unwrap();
    body.current_digest = [0; 32];
    let a5 = &world.full[4];
    let forged = fixture.checkpoint_operation(&fixture.device_a, 6, Some(operation_id(a5)), &body);
    let mut held = world.full[..8].to_vec();
    held.push(forged.clone());
    let sources = fixture.account_sources(&held);
    assert!(sources.checkpoint().is_none());
    assert_eq!(uncovered_activity_operations(&ok_sources(&sources)), 5);

    // Without its activity a store cannot link device B's profile edit: nothing vouches for the
    // gap.
    let pruned: Vec<_> = held
        .iter()
        .filter(|operation| !world.activity.contains(operation))
        .cloned()
        .collect();
    let sources = fixture.account_sources(&pruned);
    assert!(sources.checkpoint().is_none());
    let device_b = sources
        .reductions()
        .get(&(fixture.device_b.device_id(), fixture.device_b.generation()))
        .unwrap()
        .as_ref()
        .unwrap();
    assert!(device_b.accepted().is_empty());
}

#[test]
fn verified_signatures_are_checked_once_and_never_vouch_for_a_forgery() {
    let world = CheckpointWorld::new();
    let fixture = &world.fixture;
    let first = VerifiedSignatures::default();
    let sources = fixture.account_sources_with(&world.full, &first);
    let (verified, dropped) = first.changes();
    assert_eq!(verified.len(), world.full.len());
    assert!(dropped.is_empty());

    let known = VerifiedSignatures::new(verified.iter().copied());
    let again = fixture.account_sources_with(&world.full, &known);
    assert_eq!(known.changes(), (Vec::new(), Vec::new()));
    assert_eq!(ok_sources(&again), ok_sources(&sources));

    // A cached verdict names the signature it checked: a forged copy is verified afresh.
    let mut forged = world.profile_edit.clone();
    let mut signature_bytes = forged.device_signature.into_bytes();
    signature_bytes[0] ^= 1;
    forged.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature_bytes);
    let held: Vec<_> = world
        .full
        .iter()
        .map(|operation| {
            if *operation == world.profile_edit {
                forged.clone()
            } else {
                operation.clone()
            }
        })
        .collect();
    let known = VerifiedSignatures::new(verified.iter().copied());
    let sources = fixture.account_sources_with(&held, &known);
    // The forgery is checked and refused, and the genuine edit's verdict, unmet, is dropped.
    let (added, dropped) = known.changes();
    assert!(added.is_empty());
    assert_eq!(dropped.len(), 1);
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
fn missing_current_operation_holds_the_checkpoint_back() {
    let world = CheckpointWorld::new();
    let missing = world.current[0];
    let held: Vec<_> = world
        .pruned()
        .into_iter()
        .filter(|operation| operation_id(operation) != missing)
        .collect();
    let sources = world.fixture.account_sources(&held);
    assert!(sources.checkpoint().is_none());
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
            RotatingCheckpointDocument, prepare_rotating_account_checkpoint,
            reduce_account_sources_with_rotation, rotating_current_set,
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
        let current = rotating_current_set(&sources, &[], None);
        assert!(
            current.contains(&operation_id(&left_a)),
            "original signed Left must be carried"
        );
        assert!(
            !current.contains(&operation_id(&joined_a)),
            "ended Joined remains superseded"
        );
        let checkpoint = prepare_rotating_account_checkpoint(None, &sources, &[]).unwrap();
        assert_eq!(
            checkpoint.current_count,
            u64::try_from(current.len()).unwrap()
        );
        let checkpoint_op = fixture.signed_operation(
            &fixture.device_a,
            5,
            Some(operation_id(history.get(3).unwrap())),
            encode_canonical_body(&AccountOperationPayload {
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
                account_document_operation_key(operation_id(op)),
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
        let external = ExternalContactEvidenceCatalog::empty();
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
                let reduced = reduce_account_sources_with_rotation(
                    fixture.account_id,
                    &fixture.governance,
                    &chains,
                    &fixture.manifests,
                    &VerifiedSignatures::default(),
                    &documents,
                    &BTreeMap::from([(2, provenance.clone())]),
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
                        external_contacts: &external,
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
fn generation_three_derives_carried_origins_and_refuses_other_documents() {
    use automerge::{AutoCommit, ROOT, ScalarValue, transaction::Transactable};
    use hub_viewbase::{
        account_document::{
            AccountDocumentDescriptor, DocumentLimits, account_document_operation_key,
            extract_saved_account_document_with_catalog,
        },
        checkpoint::{
            RotatingCheckpointDocument, prepare_rotating_account_checkpoint,
            reduce_account_sources_with_rotation,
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
    let checkpoint =
        prepare_rotating_account_checkpoint(None, &sources, &expected.profile().heads).unwrap();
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
            version: WireVersion::new(),
            operation_kind: AccountOperationKind::ACCOUNT_CHECKPOINT,
            causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: AccountOperationBody::new(encode_canonical_body(&checkpoint).unwrap())
                .unwrap(),
        })
        .unwrap(),
        container.body.clone(),
    );
    let entries = vec![checkpoint_op.clone(), profiles.device_b.clone()];
    let save = |ops: &[SignedOp]| {
        let mut doc = AutoCommit::new();
        for op in ops {
            doc.put(
                ROOT,
                account_document_operation_key(operation_id(op)),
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
    // B1: the origin of a carried operation is derived from the account, so it survives the
    // detach of its document and needs no retained catalog entry.
    let missing = DocumentCatalog::new(fixture.account_id, &[container.body.clone()]).unwrap();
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
    assert_eq!(missing.descriptor(origin.document_id), Some(&origin.body));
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
        &[origin.body, container.body.clone(), future.body],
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
    let reduced = reduce_account_sources_with_rotation(
        fixture.account_id,
        &fixture.governance,
        &chains,
        &fixture.manifests,
        &VerifiedSignatures::default(),
        &catalog,
        &BTreeMap::from([(3, provenance)]),
    );
    let compacted = reduce_account_with_rotation(
        AccountReducerInput {
            account_id: fixture.account_id,
            governance: &fixture.governance,
            sources: &ok_sources(&reduced),
            documents: &catalog,
            external_contacts: &ExternalContactEvidenceCatalog::empty(),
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
    use hub_core::domain::{
        DEVICE_FEATURE_CORE_ROTATION_V1, DeviceFeatures, derive_account_checkpoint_current_digest,
    };
    use hub_viewbase::{
        account_document::{
            AccountDocumentDescriptor, DocumentLimits, account_document_operation_key,
            extract_saved_account_document_with_catalog,
        },
        checkpoint::{
            RotatingCheckpointDocument, prepare_rotating_account_checkpoint,
            reduce_account_sources_with_rotation,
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
        feature_body(DEVICE_FEATURE_CORE_ROTATION_V1),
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
    let checkpoint =
        prepare_rotating_account_checkpoint(None, &before_sources, &before_fold.profile().heads)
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
                account_document_operation_key(operation_id(op)),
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
        profiles.device_b.clone(),
        feature.clone(),
    ];
    let extracted = extract(&carried).unwrap().0;
    assert_eq!(extracted.operations.len(), 3);
    let provenance = RotatingCheckpointDocument::from_extracted(&container, &extracted).unwrap();
    assert_eq!(
        hub_viewbase::account_document::extract_saved_account_document(
            &container,
            &{
                let mut doc = AutoCommit::new();
                for op in &carried {
                    doc.put(
                        ROOT,
                        account_document_operation_key(operation_id(op)),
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
        reduce_account_sources_with_rotation(
            fixture.account_id,
            &fixture.governance,
            &chains,
            &fixture.manifests,
            &VerifiedSignatures::default(),
            &documents,
            &BTreeMap::from([(2, provenance)]),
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
        let entries = vec![bad.clone(), profiles.device_b.clone(), feature.clone()];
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
    let block = fixture.contact_blocked_operation(
        &fixture.device_b,
        4,
        Some(operation_id(&newest_feature)),
        AccountId::from_bytes([77; 32]),
        None,
    );
    let new_profile_body = ProfileSet {
        version: WireVersion::new(),
        revision: 4,
        profile_parents: OperationCausalParents::new(vec![operation_id(&profiles.device_b)])
            .unwrap(),
        display_name: BoundedString::new("new generation profile".to_owned()).unwrap(),
        about: None,
        status: None,
        small_avatar: None,
        banner: None,
        ext: Default::default(),
    };
    let new_profile = fixture.signed_operation(
        &fixture.device_a,
        5,
        Some(operation_id(&late)),
        encode_canonical_body(&AccountOperationPayload {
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
    let external = ExternalContactEvidenceCatalog::empty();
    let fold = |ops: &[SignedOp]| {
        let sources = rotation_sources(ops, provenance.clone());
        let reductions = ok_sources(&sources);
        reduce_account_with_rotation(
            AccountReducerInput {
                account_id: fixture.account_id,
                governance: &fixture.governance,
                sources: &reductions,
                documents: &documents,
                external_contacts: &external,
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
            .contacts()
            .accepted
            .iter()
            .any(|op| op.operation_id == operation_id(&block)),
        "late non-profile policy still applies"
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
        let sources = reduce_account_sources_with_rotation(
            fixture.account_id,
            &revoked,
            &revoked_chains,
            &revoked_manifests,
            &VerifiedSignatures::default(),
            &documents,
            &BTreeMap::from([(2, provenance.clone())]),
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
                external_contacts: &external,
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
    assert!(
        compacted
            .contacts()
            .accepted
            .iter()
            .any(|op| op.operation_id == operation_id(&block))
    );
    // D6: a freeze below a covered head drops only that device's operations past the freeze.
    // B's carried declaration lies past B's freeze, so it leaves the current set while the
    // checkpoint and B's carried profile head stay.
    let (checkpoint, retained) = revoked_fold(&fixture.device_b, &profiles.device_b, &full);
    let (_, compacted) = revoked_fold(&fixture.device_b, &profiles.device_b, &pruned);
    assert_eq!(checkpoint.operation_id(), operation_id(&checkpoint_op));
    let current = checkpoint.rotating_current_ids().unwrap();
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
        !compacted
            .contacts()
            .accepted
            .iter()
            .any(|op| op.operation_id == operation_id(&block)),
        "B's block past its freeze leaves"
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
    governance_operations: Vec<RootGovernanceEnvelope>,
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
        let mailbox = MailboxInboxId::from_bytes([9; 32]);
        let authorize_a = root
            .authorize_device(
                &device_a,
                IrohEndpointId::from_bytes([11; 32]),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_b = root
            .authorize_device(
                &device_b,
                IrohEndpointId::from_bytes([12; 32]),
                mailbox,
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
        let documents = DocumentCatalog::new(account_id, &[]).unwrap();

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
            small_avatar: None,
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

    fn contact_requested_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        request_id: FriendRequestId,
        peer_account: AccountId,
    ) -> SignedOp {
        let body = ContactRequested {
            version: WireVersion::new(),
            request_id,
            peer_account,
            ext: Default::default(),
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::CONTACT_REQUESTED,
            &[],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn contact_accepted_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        request_id: FriendRequestId,
        peer_account: AccountId,
        requested_operation_id: OperationId,
    ) -> SignedOp {
        let body = ContactAccepted {
            version: WireVersion::new(),
            request_id,
            peer_account,
            requested_operation_id,
            ext: Default::default(),
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::CONTACT_ACCEPTED,
            &[requested_operation_id],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    fn contact_blocked_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        peer_account: AccountId,
        request_id: Option<FriendRequestId>,
    ) -> SignedOp {
        let body = AccountContactBlocked {
            version: WireVersion::new(),
            peer_account,
            request_id,
            ext: Default::default(),
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::CONTACT_BLOCKED,
            &[],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    fn contact_unblocked_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        peer_account: AccountId,
        blocked_operation_id: OperationId,
    ) -> SignedOp {
        let body = AccountContactUnblocked {
            version: WireVersion::new(),
            peer_account,
            blocked_operation_id,
            ext: Default::default(),
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::CONTACT_UNBLOCKED,
            &[blocked_operation_id],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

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
        let body = SpaceDirectoryLeft {
            version: WireVersion::new(),
            room_id,
            membership_operation_id,
            reason: SpaceDirectoryLeftReason::LEFT,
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

    fn invalid_domain_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
    ) -> SignedOp {
        let scope_id = derive_scope_id(&ScopeIdBody::account(self.account_id)).unwrap();
        let document_id =
            derive_document_id(&self.document_descriptor(DocumentKind::ACCOUNT_CORE, 0)).unwrap();
        let id_body = OperationIdBody {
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
            payload: DomainOperationPayload::new(vec![0xff]).unwrap(),
        };
        device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    /// An operation of retired kind 10, the former signed packet activity, in an activity
    /// document: stores still hold such operations in their chains.
    fn retired_activity_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
    ) -> SignedOp {
        let body = ContactRequested {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([4; 16]),
            peer_account: AccountId::from_bytes([5; 32]),
            ext: Default::default(),
        };
        let mut payload = encode_canonical_body(&AccountOperationPayload {
            version: WireVersion::new(),
            operation_kind: AccountOperationKind::CONTACT_REQUESTED,
            causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: AccountOperationBody::new(encode_canonical_body(&body).unwrap())
                .unwrap(),
        })
        .unwrap();
        payload[1] = 10;
        self.signed_operation(
            device,
            source_seq,
            previous_operation_id,
            payload,
            self.document_descriptor(DocumentKind::ACTIVITY, 202_607),
        )
    }

    fn checkpoint_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        checkpoint: &AccountCheckpoint,
    ) -> SignedOp {
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::ACCOUNT_CHECKPOINT,
            &[],
            encode_canonical_body(checkpoint).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    /// Every chain of `operations`, reduced under its winning checkpoint.
    fn account_sources(&self, operations: &[SignedOp]) -> AccountSourceReductions {
        self.account_sources_with(operations, &VerifiedSignatures::default())
    }

    /// [`Self::account_sources`], skipping the signatures `signatures` holds verified.
    fn account_sources_with(
        &self,
        operations: &[SignedOp],
        signatures: &VerifiedSignatures,
    ) -> AccountSourceReductions {
        let mut chains = BTreeMap::<SourceSelectorKey, Vec<SignedOp>>::new();
        for operation in operations {
            let body = &operation.unsigned.id_body;
            chains
                .entry((body.author_device_id, body.author_device_generation))
                .or_default()
                .push(operation.clone());
        }
        reduce_account_sources(
            self.account_id,
            &self.governance,
            &chains,
            &self.manifests,
            signatures,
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
        let external_contacts = ExternalContactEvidenceCatalog::empty();
        self.reduce_with_external(sources, documents, &external_contacts)
    }

    fn reduce_with_external(
        &self,
        sources: &[SourceReduction],
        documents: &DocumentCatalog,
        external_contacts: &ExternalContactEvidenceCatalog,
    ) -> Result<AccountReduction, AccountReduceError> {
        reduce_account(AccountReducerInput {
            account_id: self.account_id,
            governance: &self.governance,
            sources,
            documents,
            external_contacts,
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
