use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::encode_canonical_body,
    domain::{
        AccountContactBlocked, AccountContactUnblocked, AccountOperationBody,
        AccountOperationPayload, ActivityRetentionCheckpoint, ContactAccepted, ContactRequested,
        OperationCausalParents, PacketActivity, ProfileSet, RoomMembershipCreated,
        RoomMembershipJoined, RoomMembershipReplaced,
    },
    governance::{
        DocumentIdBody, DomainOperationPayload, GovernanceRefs, OperationIdBody,
        RootGovernanceEnvelope, ScopeIdBody, SignedOp, SignedOpUnsigned, derive_document_id,
        derive_operation_id, derive_scope_id,
    },
    ids::{
        AccountId, DeliveryId, FriendRequestId, GovernanceOpId, IrohEndpointId, MailboxInboxId,
        OperationId, PacketId, RoomId, RoomOperationId,
    },
    limits::ROOM_MEMBERSHIP_FRONTIER_TIPS,
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    room::{RoomGenesis, RoomGenesisIntent, RoomLimitProfile, RoomVisibility, derive_room_id},
    room_join::RoomMembershipWitness,
    view::derive_account_view_id,
    wire::{
        AccountOperationKind, ActivityDirection, ContentType, DeviceOperationKind, DocumentKind,
        PacketKind, ReducedContactState, WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{
    AccountReduceError, AccountReducerInput, AccountReduction, ActivityRejectionReason,
    CompleteGovernance, DecodedDomainBody, DocumentCatalog, ExternalContactEvidenceCatalog,
    ManifestCatalog, SourceReduction, build_account_view, reduce_account, reduce_source_generation,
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
    assert!(result.domain().buffered.is_empty());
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
            transport_binding(fixture.account_id, &extra_device, 82),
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
fn signed_contacts_activity_and_external_provenance_converge() {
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
    let activity = local.packet_activity_operation(
        &local.device_a,
        4,
        Some(operation_id(&requested)),
        peer.account_id,
    );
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

    let activity_views = canonical.snapshot().id_body.activity.as_slice();
    assert_eq!(activity_views.len(), 1);
    assert_eq!(activity_views[0].operation_id, operation_id(&activity));
    assert_eq!(activity_views[0].activity.peer_account, peer.account_id);
    assert_eq!(activity_views[0].activity.byte_count, 512);
    assert!(canonical.activity().rejected.is_empty());
    canonical.snapshot().validate_integrity().unwrap();
}

#[test]
fn retention_floor_is_snapshotted_and_retired_activity_leaves_trusted_domain() {
    let local = Fixture::new();
    let peer = Fixture::with_mnemonic(PEER_MNEMONIC, 21);
    let retired =
        local.packet_activity_operation_at(&local.device_a, 1, None, peer.account_id, 202_606, 9);
    let retained = local.packet_activity_operation_at(
        &local.device_a,
        2,
        Some(operation_id(&retired)),
        peer.account_id,
        202_607,
        3,
    );
    let checkpoint = local.activity_retention_operation(
        &local.device_a,
        3,
        Some(operation_id(&retained)),
        202_607,
        2,
    );
    let operations = [retired.clone(), retained.clone(), checkpoint.clone()];
    let documents = DocumentCatalog::new(
        local.account_id,
        &[
            local.document_descriptor_at_generation(DocumentKind::ACTIVITY, 202_606, 9),
            local.document_descriptor_at_generation(DocumentKind::ACTIVITY, 202_607, 3),
        ],
    )
    .unwrap();
    let reduction = local
        .reduce(&[local.source(&local.device_a, &operations)], &documents)
        .unwrap();

    let retention = reduction
        .snapshot()
        .id_body
        .activity_retention
        .as_ref()
        .unwrap();
    assert_eq!(retention.checkpoint_operation_id, operation_id(&checkpoint));
    assert_eq!(retention.minimum_partition, 202_607);
    assert_eq!(retention.minimum_generation, 2);
    assert_eq!(
        reduction.snapshot().id_body.activity.as_slice()[0].operation_id,
        operation_id(&retained)
    );
    assert!(reduction.activity().rejected.iter().any(|rejected| {
        rejected.operation_id == operation_id(&retired)
            && rejected.reason == ActivityRejectionReason::RetiredDocument
    }));
    assert!(reduction.domain().decoded.iter().all(|operation| {
        operation.operation().unsigned.operation_id != operation_id(&retired)
    }));
    assert!(reduction.domain().decoded.iter().any(|operation| {
        matches!(operation.body(), DecodedDomainBody::PacketActivity(_))
            && operation.operation().unsigned.operation_id == operation_id(&retained)
    }));

    let account_view = build_account_view(&reduction, &[], [7; 32]).unwrap();
    assert_eq!(
        account_view.snapshot().id_body.activity_retention,
        reduction.snapshot().id_body.activity_retention
    );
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
    let activity = peer.packet_activity_operation(
        &peer.device_a,
        4,
        Some(operation_id(&profile)),
        local.account_id,
    );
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
    assert!(exported_ids.contains(&operation_id(&activity)));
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
    assert!(canonical.snapshot().id_body.activity.as_slice().is_empty());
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
fn room_membership_replacement_frontier_is_causal_and_input_order_independent() {
    let fixture = Fixture::new();
    let room_id = RoomId::from_bytes([70; 32]);
    let root = fixture.room_membership_joined_operation(
        &fixture.device_a,
        1,
        None,
        room_id,
        RoomOperationId::from_bytes([71; 32]),
        fixture.account_id,
    );
    let root_id = operation_id(&root);
    let replacement_a = fixture.room_membership_replaced_operation(
        &fixture.device_a,
        2,
        Some(root_id),
        room_id,
        2,
        &[root_id],
        RoomOperationId::from_bytes([72; 32]),
        fixture.account_id,
    );
    let replacement_b = fixture.room_membership_replaced_operation(
        &fixture.device_b,
        1,
        None,
        room_id,
        2,
        &[root_id],
        RoomOperationId::from_bytes([73; 32]),
        fixture.account_id,
    );
    let source_a = fixture.source(&fixture.device_a, &[root.clone(), replacement_a.clone()]);
    let source_b = fixture.source(&fixture.device_b, std::slice::from_ref(&replacement_b));
    let canonical = fixture
        .reduce(&[source_a.clone(), source_b.clone()], &fixture.documents)
        .unwrap();
    let permuted = fixture
        .reduce(&[source_b, source_a], &fixture.documents)
        .unwrap();

    assert_eq!(canonical.snapshot(), permuted.snapshot());
    let frontier = canonical.room_memberships().memberships();
    assert_eq!(frontier.len(), 2);
    assert!(frontier.iter().all(|tip| tip.membership_epoch == 2));
    assert!(frontier.iter().all(|tip| tip.room_id == room_id));

    let replacement_a_id = operation_id(&replacement_a);
    let replacement_b_id = operation_id(&replacement_b);
    let merge = fixture.room_membership_replaced_operation(
        &fixture.device_a,
        3,
        Some(replacement_a_id),
        room_id,
        3,
        &[replacement_a_id, replacement_b_id],
        RoomOperationId::from_bytes([74; 32]),
        fixture.account_id,
    );
    let source_a = fixture.source(&fixture.device_a, &[root, replacement_a, merge.clone()]);
    let source_b = fixture.source(&fixture.device_b, &[replacement_b]);
    let merged = fixture
        .reduce(&[source_a, source_b], &fixture.documents)
        .unwrap();
    assert_eq!(merged.room_memberships().memberships().len(), 1);
    assert_eq!(
        merged.room_memberships().memberships()[0].membership_operation_id,
        operation_id(&merge)
    );
    assert_eq!(
        merged.room_memberships().memberships()[0].membership_epoch,
        3
    );
}

#[test]
fn invalid_room_membership_replacements_are_not_admitted() {
    let fixture = Fixture::new();
    let room_id = RoomId::from_bytes([80; 32]);
    let root = fixture.room_membership_joined_operation(
        &fixture.device_a,
        1,
        None,
        room_id,
        RoomOperationId::from_bytes([81; 32]),
        fixture.account_id,
    );
    let root_id = operation_id(&root);
    let wrong_epoch = fixture.room_membership_replaced_operation(
        &fixture.device_a,
        2,
        Some(root_id),
        room_id,
        3,
        &[root_id],
        RoomOperationId::from_bytes([82; 32]),
        fixture.account_id,
    );
    let missing = fixture.room_membership_replaced_operation(
        &fixture.device_b,
        1,
        None,
        room_id,
        2,
        &[OperationId::from_bytes([83; 32])],
        RoomOperationId::from_bytes([84; 32]),
        fixture.account_id,
    );
    let missing_id = operation_id(&missing);
    let cross_room = fixture.room_membership_replaced_operation(
        &fixture.device_b,
        2,
        Some(missing_id),
        RoomId::from_bytes([85; 32]),
        2,
        &[root_id],
        RoomOperationId::from_bytes([86; 32]),
        fixture.account_id,
    );
    let source_a = fixture.source(&fixture.device_a, &[root.clone(), wrong_epoch.clone()]);
    let source_b = fixture.source(&fixture.device_b, &[missing.clone(), cross_room.clone()]);
    let reduction = fixture
        .reduce(&[source_a, source_b], &fixture.documents)
        .unwrap();

    assert!(reduction.room_memberships().accepts(root_id));
    assert!(
        !reduction
            .room_memberships()
            .accepts(operation_id(&wrong_epoch))
    );
    assert!(!reduction.room_memberships().accepts(operation_id(&missing)));
    assert!(
        !reduction
            .room_memberships()
            .accepts(operation_id(&cross_room))
    );
    assert_eq!(reduction.room_memberships().memberships().len(), 1);
    assert_eq!(
        reduction.room_memberships().memberships()[0].membership_operation_id,
        root_id
    );
}

#[test]
fn semantic_duplicate_membership_aliases_collapse_and_replace_together() {
    let fixture = Fixture::new();
    let room_id = RoomId::from_bytes([90; 32]);
    let grant = RoomOperationId::from_bytes([91; 32]);
    let root_a = fixture.room_membership_joined_operation(
        &fixture.device_a,
        1,
        None,
        room_id,
        grant,
        fixture.account_id,
    );
    let root_b = fixture.room_membership_joined_operation(
        &fixture.device_b,
        1,
        None,
        room_id,
        grant,
        fixture.account_id,
    );
    let root_a_id = operation_id(&root_a);
    let replacement = fixture.room_membership_replaced_operation(
        &fixture.device_a,
        2,
        Some(root_a_id),
        room_id,
        2,
        &[root_a_id],
        RoomOperationId::from_bytes([92; 32]),
        fixture.account_id,
    );
    let source_a = fixture.source(&fixture.device_a, &[root_a, replacement.clone()]);
    let source_b = fixture.source(&fixture.device_b, &[root_b]);
    let reduction = fixture
        .reduce(&[source_a, source_b], &fixture.documents)
        .unwrap();

    let frontier = reduction.room_memberships().memberships();
    assert_eq!(frontier.len(), 1);
    assert_eq!(
        frontier[0].membership_operation_id,
        operation_id(&replacement)
    );
    assert_eq!(frontier[0].membership_epoch, 2);
}

#[test]
fn same_operation_id_with_different_witness_kinds_does_not_alias() {
    let fixture = Fixture::new();
    let room_id = RoomId::from_bytes([93; 32]);
    let operation_id = RoomOperationId::from_bytes([94; 32]);
    let admin = fixture.room_membership_joined_operation_with_witness(
        &fixture.device_a,
        1,
        None,
        room_id,
        RoomMembershipWitness::admin_grant(operation_id),
        fixture.account_id,
    );
    let open = fixture.room_membership_joined_operation_with_witness(
        &fixture.device_b,
        1,
        None,
        room_id,
        RoomMembershipWitness::open_self_join(operation_id),
        fixture.account_id,
    );
    let reduction = fixture
        .reduce(
            &[
                fixture.source(&fixture.device_a, &[admin]),
                fixture.source(&fixture.device_b, &[open]),
            ],
            &fixture.documents,
        )
        .unwrap();

    assert_eq!(reduction.room_memberships().memberships().len(), 2);
}

#[test]
fn maximum_room_membership_frontier_reduces_without_predecessor_clones() {
    let fixture = Fixture::new();
    let room_id = RoomId::from_bytes([93; 32]);
    let mut operations = Vec::with_capacity(ROOM_MEMBERSHIP_FRONTIER_TIPS + 1);
    let mut predecessor_ids = Vec::with_capacity(ROOM_MEMBERSHIP_FRONTIER_TIPS);
    let mut previous_operation_id = None;
    for index in 0..ROOM_MEMBERSHIP_FRONTIER_TIPS {
        let operation = fixture.room_membership_joined_operation(
            &fixture.device_a,
            u64::try_from(index + 1).unwrap(),
            previous_operation_id,
            room_id,
            RoomOperationId::from_bytes([u8::try_from(index + 1).unwrap(); 32]),
            fixture.account_id,
        );
        let operation_id = operation_id(&operation);
        previous_operation_id = Some(operation_id);
        predecessor_ids.push(operation_id);
        operations.push(operation);
    }
    let replacement = fixture.room_membership_replaced_operation(
        &fixture.device_a,
        u64::try_from(ROOM_MEMBERSHIP_FRONTIER_TIPS + 1).unwrap(),
        previous_operation_id,
        room_id,
        2,
        &predecessor_ids,
        RoomOperationId::from_bytes([200; 32]),
        fixture.account_id,
    );
    let replacement_id = operation_id(&replacement);
    operations.push(replacement);

    let source = fixture.source(&fixture.device_a, &operations);
    let reduction = fixture.reduce(&[source], &fixture.documents).unwrap();

    assert!(reduction.room_memberships().accepts(replacement_id));
    assert_eq!(reduction.room_memberships().memberships().len(), 1);
    assert_eq!(
        reduction.room_memberships().memberships()[0].membership_operation_id,
        replacement_id
    );
}

#[test]
fn created_room_requires_exact_trusted_genesis_and_is_input_order_independent() {
    let fixture = Fixture::new();
    let genesis = fixture.room_genesis_operation(&fixture.device_a, 1, None, 94);
    let genesis_id = operation_id(&genesis);
    let room_id = derive_room_id(&RoomGenesis {
        version: WireVersion::new(),
        source_operation: genesis.clone(),
    })
    .unwrap();
    let joined = fixture.room_membership_joined_operation(
        &fixture.device_a,
        2,
        Some(genesis_id),
        room_id,
        RoomOperationId::from_bytes([95; 32]),
        fixture.account_id,
    );
    let joined_id = operation_id(&joined);
    let wrong_carrier = fixture.room_membership_created_operation(
        &fixture.device_a,
        3,
        Some(joined_id),
        RoomId::from_bytes([96; 32]),
        joined_id,
    );
    let wrong_carrier_id = operation_id(&wrong_carrier);
    let wrong_schema_genesis = fixture.room_genesis_operation_with_schema(
        &fixture.device_a,
        4,
        Some(wrong_carrier_id),
        100,
        2,
    );
    let wrong_schema_genesis_id = operation_id(&wrong_schema_genesis);
    let wrong_schema = fixture.room_membership_created_operation(
        &fixture.device_a,
        5,
        Some(wrong_schema_genesis_id),
        RoomId::from_bytes([101; 32]),
        wrong_schema_genesis_id,
    );
    let valid =
        fixture.room_membership_created_operation(&fixture.device_b, 1, None, room_id, genesis_id);
    let valid_id = operation_id(&valid);
    let wrong_room = fixture.room_membership_created_operation(
        &fixture.device_b,
        2,
        Some(valid_id),
        RoomId::from_bytes([97; 32]),
        genesis_id,
    );
    let wrong_room_id = operation_id(&wrong_room);
    let missing = fixture.room_membership_created_operation(
        &fixture.device_b,
        3,
        Some(wrong_room_id),
        RoomId::from_bytes([98; 32]),
        OperationId::from_bytes([99; 32]),
    );
    let source_a = fixture.source(
        &fixture.device_a,
        &[
            genesis,
            joined,
            wrong_carrier,
            wrong_schema_genesis,
            wrong_schema,
        ],
    );
    let source_b = fixture.source(&fixture.device_b, &[valid.clone(), wrong_room, missing]);
    let canonical = fixture
        .reduce(&[source_a.clone(), source_b.clone()], &fixture.documents)
        .unwrap();
    let permuted = fixture
        .reduce(&[source_b, source_a], &fixture.documents)
        .unwrap();

    assert_eq!(canonical.snapshot(), permuted.snapshot());
    assert_eq!(canonical.created_rooms().created_rooms().len(), 1);
    assert_eq!(
        canonical.created_rooms().created_rooms()[0].room_id,
        room_id
    );
    assert_eq!(
        canonical.created_rooms().created_rooms()[0].created_operation_id,
        valid_id
    );
    assert_eq!(canonical.room_memberships().memberships().len(), 1);
    assert_eq!(
        canonical.room_memberships().memberships()[0].room_id,
        room_id
    );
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
                transport_binding(account_id, &device_a, 11),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_b = root
            .authorize_device(
                &device_b,
                transport_binding(account_id, &device_b, 12),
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

    #[allow(clippy::too_many_arguments)]
    fn room_membership_joined_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        room_id: RoomId,
        member_grant_operation_id: RoomOperationId,
        provider_account_id: AccountId,
    ) -> SignedOp {
        self.room_membership_joined_operation_with_witness(
            device,
            source_seq,
            previous_operation_id,
            room_id,
            RoomMembershipWitness::admin_grant(member_grant_operation_id),
            provider_account_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn room_membership_joined_operation_with_witness(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        room_id: RoomId,
        membership_witness: RoomMembershipWitness,
        provider_account_id: AccountId,
    ) -> SignedOp {
        let body = RoomMembershipJoined {
            version: WireVersion::new(),
            room_id,
            membership_witness,
            provider_account_id,
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::ROOM_MEMBERSHIP_JOINED,
            &[],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn room_membership_created_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        room_id: RoomId,
        creator_genesis_operation_id: OperationId,
    ) -> SignedOp {
        let body = RoomMembershipCreated {
            version: WireVersion::new(),
            room_id,
            creator_genesis_operation_id,
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::ROOM_MEMBERSHIP_CREATED,
            &[],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
    }

    fn room_genesis_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
    ) -> SignedOp {
        self.room_genesis_operation_with_schema(
            device,
            source_seq,
            previous_operation_id,
            marker,
            1,
        )
    }

    fn room_genesis_operation_with_schema(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
        schema_version: u16,
    ) -> SignedOp {
        let intent = RoomGenesisIntent {
            version: WireVersion::new(),
            nonce: [marker; 32],
            visibility: RoomVisibility::UNLISTED,
            join_policy: hub_core::room::RoomJoinPolicy::APPROVAL_REQUIRED,
            name: BoundedString::new(format!("Space {marker}")).unwrap(),
            limits: RoomLimitProfile {
                max_channels: 64,
                max_categories: 64,
                segment_max_operations: 2_048,
                segment_max_bytes: 4_194_304,
            },
        };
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
            carrier_kind: DeviceOperationKind::ROOM_GENESIS,
            schema_version,
            payload: DomainOperationPayload::new(encode_canonical_body(&intent).unwrap()).unwrap(),
        };
        device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn room_membership_replaced_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        room_id: RoomId,
        membership_epoch: u32,
        predecessors: &[OperationId],
        member_grant_operation_id: RoomOperationId,
        provider_account_id: AccountId,
    ) -> SignedOp {
        let mut predecessors = predecessors.to_vec();
        predecessors.sort_unstable();
        let body = RoomMembershipReplaced {
            version: WireVersion::new(),
            room_id,
            membership_epoch,
            predecessor_membership_operation_ids: BoundedVec::new(predecessors).unwrap(),
            membership_witness: RoomMembershipWitness::admin_grant(member_grant_operation_id),
            provider_account_id,
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::ROOM_MEMBERSHIP_REPLACED,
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

    fn packet_activity_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        peer_account: AccountId,
    ) -> SignedOp {
        self.packet_activity_operation_at(
            device,
            source_seq,
            previous_operation_id,
            peer_account,
            202_607,
            1,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn packet_activity_operation_at(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        peer_account: AccountId,
        partition: u32,
        document_generation: u32,
    ) -> SignedOp {
        let body = PacketActivity {
            version: WireVersion::new(),
            direction: ActivityDirection::SENT,
            peer_account,
            delivery_id: DeliveryId::from_bytes([4; 16]),
            packet_id: PacketId::from_bytes([5; 32]),
            delivery_revision: 0,
            packet_kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            byte_count: 512,
        };
        self.domain_operation_at_generation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::ACTIVITY_PACKET,
            &[],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACTIVITY,
            partition,
            document_generation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn activity_retention_operation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        minimum_partition: u32,
        minimum_generation: u32,
    ) -> SignedOp {
        let body = ActivityRetentionCheckpoint {
            version: WireVersion::new(),
            minimum_partition,
            minimum_generation,
        };
        self.domain_operation(
            device,
            source_seq,
            previous_operation_id,
            AccountOperationKind::ACTIVITY_RETENTION_CHECKPOINT,
            &[],
            encode_canonical_body(&body).unwrap(),
            DocumentKind::ACCOUNT_CORE,
            0,
        )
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
        self.domain_operation_at_generation(
            device,
            source_seq,
            previous_operation_id,
            operation_kind,
            causal_parents,
            operation_body,
            document_kind,
            partition,
            1,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn domain_operation_at_generation(
        &self,
        device: &DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        operation_kind: AccountOperationKind,
        causal_parents: &[OperationId],
        operation_body: Vec<u8>,
        document_kind: DocumentKind,
        partition: u32,
        document_generation: u32,
    ) -> SignedOp {
        let payload = AccountOperationPayload {
            version: WireVersion::new(),
            operation_kind,
            causal_parents: OperationCausalParents::new(causal_parents.to_vec()).unwrap(),
            operation_body: AccountOperationBody::new(operation_body).unwrap(),
        };
        let scope_id = derive_scope_id(&ScopeIdBody::account(self.account_id)).unwrap();
        let document_id = derive_document_id(&self.document_descriptor_at_generation(
            document_kind,
            partition,
            document_generation,
        ))
        .unwrap();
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
            payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let unsigned = SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        };
        device.sign_operation(unsigned).unwrap()
    }

    fn document_descriptor(&self, document_kind: DocumentKind, partition: u32) -> DocumentIdBody {
        self.document_descriptor_at_generation(document_kind, partition, 1)
    }

    fn document_descriptor_at_generation(
        &self,
        document_kind: DocumentKind,
        partition: u32,
        generation: u32,
    ) -> DocumentIdBody {
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(self.account_id)).unwrap(),
            document_kind,
            partition,
            generation,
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

fn transport_binding(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_byte: u8,
) -> hub_core::manifest::TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_byte; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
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
