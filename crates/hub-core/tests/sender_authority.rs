#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    friend::{FriendCarrierError, FriendPacketBody},
    governance::{
        DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceRefs,
        GovernanceUnsigned, derive_governance_op_id,
    },
    ids::{
        AccountId, ArtifactSubjectId, DeliveryId, DeviceId, EncryptionKeyId, GovernanceOpId,
        IrohEndpointId, MailboxInboxId, ManifestId, PacketId,
    },
    manifest::{
        ActiveDeviceEntry, DeviceManifest, ManifestGovernanceProof, ManifestIdBody,
        ManifestProofBytes, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityCommitment, derive_manifest_authority_aggregate_closure_byte_count,
        derive_manifest_authority_evidence_set_hash,
    },
    packet::{PacketAad, PacketEnvelope, PacketIdBody, RecipientKeySlot, derive_packet_id},
    receipt::{Receipt, ReceiptUnsigned},
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidence, ArtifactAuthorityEvidenceSlots,
        ArtifactAuthorityEvidenceSource, ArtifactAuthorityPage, ArtifactAuthorityPageEnvelopes,
        ArtifactAuthorityPagePlan, ArtifactAuthorityPageSequence, ArtifactAuthorityShapeError,
        ArtifactKind, ArtifactSubject, CurrentCarriageProof, CurrentCarriageProofUnsigned,
        CurrentCarriageSlot, HistoricalArtifactAuthorityEvidenceError, PreparedArtifactAuthority,
        prepare_packet_authority, prepare_receipt_authority,
        proofless_artifact_authority_page_wire_allowance,
    },
    wire::{
        ContentType, Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, HpkeEncapsulation,
        KeyWrapSuite, PacketKind, PacketNonce, PayloadClass, ReceiptStatus, WireVersion,
        WrappedKeyCiphertext, X25519PublicKey,
    },
};

const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
const SUBJECT: ArtifactSubject = ArtifactSubject::packet(PacketId::from_bytes([2; 32]));

#[test]
fn shared_and_distinct_current_evidence_refs_are_exact() {
    let shared = commitment([3; 32], 1, 1, 1);
    let shared_carrier = carrier(shared.clone(), 0, Some((shared.clone(), 0)));
    shared_carrier.validate_shape().unwrap();
    assert_eq!(shared_carrier.evidence.len(), 1);

    let left = commitment([4; 32], 1, 1, 1);
    let right = commitment([5; 32], 1, 1, 1);
    let mut evidence = vec![left.clone(), right.clone()];
    evidence.sort_by_key(|value| encode_canonical_body(value).unwrap());
    let historical_ref = evidence.iter().position(|value| value == &left).unwrap() as u8;
    let current_ref = evidence.iter().position(|value| value == &right).unwrap() as u8;
    let distinct =
        carrier_with_evidence(evidence.clone(), historical_ref, Some((right, current_ref)));
    distinct.validate_shape().unwrap();
    assert_eq!(distinct.evidence.len(), 2);

    let mut unreferenced = distinct.clone();
    unreferenced.current.as_mut().unwrap().evidence_ref = historical_ref;
    assert_eq!(
        unreferenced.validate_shape().unwrap_err(),
        ArtifactAuthorityShapeError::InvalidEvidenceReferences
    );

    let mut reversed = distinct.clone();
    reversed.evidence = ArtifactAuthorityEvidenceSlots::new(
        evidence.into_iter().rev().map(evidence_item).collect(),
    )
    .unwrap();
    assert_eq!(
        reversed.validate_shape().unwrap_err(),
        ArtifactAuthorityShapeError::InvalidEvidenceOrder
    );

    let mut duplicate = distinct;
    let duplicated = duplicate.evidence.as_slice()[0].clone();
    duplicate.evidence =
        ArtifactAuthorityEvidenceSlots::new(vec![duplicated.clone(), duplicated]).unwrap();
    assert_eq!(
        duplicate.validate_shape().unwrap_err(),
        ArtifactAuthorityShapeError::InvalidEvidenceOrder
    );
}

#[test]
fn artifact_subject_kind_and_page_sequence_reject_substitution_cursor_count_and_bytes() {
    let operation = operation(7);
    let commitment = exact_commitment(&operation);
    let authority_carrier = carrier(commitment.clone(), 0, None);
    let page = ArtifactAuthorityPage {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: SUBJECT,
        evidence_ref: 0,
        commitment: commitment.clone(),
        page_index: 0,
        envelopes: ArtifactAuthorityPageEnvelopes::new(vec![operation.clone()]).unwrap(),
        next_cursor: None,
        complete: true,
    };
    page.validate_shape().unwrap();
    encode_canonical_body(&page).unwrap();
    let mut sequence = ArtifactAuthorityPageSequence::new(&authority_carrier).unwrap();
    sequence.accept_page(&page).unwrap();
    assert!(sequence.pages_complete());
    assert!(!sequence.is_complete());
    assert_eq!(
        sequence.clone().finalize().unwrap_err(),
        ArtifactAuthorityShapeError::EvidenceNotFinalized
    );
    sequence.accept_eof().unwrap();
    assert!(sequence.is_complete());

    let mut subject_swap = page.clone();
    subject_swap.subject = ArtifactSubject {
        kind: ArtifactKind::RECEIPT,
        id: SUBJECT.id,
    };
    assert_eq!(
        ArtifactAuthorityPageSequence::new(&authority_carrier)
            .unwrap()
            .accept_page(&subject_swap)
            .unwrap_err(),
        ArtifactAuthorityShapeError::SubjectMismatch
    );

    let mut ref_swap = page.clone();
    ref_swap.evidence_ref = 1;
    assert_eq!(
        ArtifactAuthorityPageSequence::new(&authority_carrier)
            .unwrap()
            .accept_page(&ref_swap)
            .unwrap_err(),
        ArtifactAuthorityShapeError::InvalidPageSequence
    );

    let mut cursor = page.clone();
    cursor.complete = false;
    assert_eq!(
        cursor.validate_shape().unwrap_err(),
        ArtifactAuthorityShapeError::InvalidPageCursor
    );

    let mut wrong_count = commitment.clone();
    wrong_count.operation_count = 2;
    let wrong_count_carrier = carrier(wrong_count.clone(), 0, None);
    let mut wrong_count_page = page.clone();
    wrong_count_page.commitment = wrong_count;
    assert_eq!(
        ArtifactAuthorityPageSequence::new(&wrong_count_carrier)
            .unwrap()
            .accept_page(&wrong_count_page)
            .unwrap_err(),
        ArtifactAuthorityShapeError::InvalidPageSequence
    );

    let mut wrong_bytes = commitment;
    wrong_bytes.aggregate_closure_byte_count += 1;
    let wrong_bytes_carrier = carrier(wrong_bytes.clone(), 0, None);
    let mut wrong_bytes_page = page;
    wrong_bytes_page.commitment = wrong_bytes;
    assert_eq!(
        ArtifactAuthorityPageSequence::new(&wrong_bytes_carrier)
            .unwrap()
            .accept_page(&wrong_bytes_page)
            .unwrap_err(),
        ArtifactAuthorityShapeError::InvalidPageSequence
    );
}

#[test]
fn zero_subject_and_current_proof_fields_reject() {
    assert_eq!(
        ArtifactSubject {
            kind: ArtifactKind::PACKET,
            id: ArtifactSubjectId::from_bytes([0; 32]),
        }
        .validate_shape()
        .unwrap_err(),
        ArtifactAuthorityShapeError::InvalidSubject
    );

    let mut zero_device = proof(commitment([11; 32], 1, 1, 1));
    zero_device.unsigned.signer_device_id = DeviceId::from_bytes([0; 32]);
    assert_eq!(
        zero_device.validate_shape().unwrap_err(),
        ArtifactAuthorityShapeError::InvalidCurrentProof
    );

    let mut zero_signature = proof(commitment([12; 32], 1, 1, 1));
    zero_signature.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        zero_signature.validate_shape().unwrap_err(),
        ArtifactAuthorityShapeError::InvalidCurrentProof
    );
}

#[test]
fn page_sequence_requires_exact_ancestor_closure_and_ordered_terminal_eof() {
    let mut operations = vec![operation(13), operation(14)];
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let commitment = exact_commitment_many(&operations);
    let authority_carrier = carrier(commitment.clone(), 0, None);
    let first = ArtifactAuthorityPage {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: SUBJECT,
        evidence_ref: 0,
        commitment: commitment.clone(),
        page_index: 0,
        envelopes: ArtifactAuthorityPageEnvelopes::new(vec![operations[0].clone()]).unwrap(),
        next_cursor: Some(operations[0].unsigned.governance_op_id),
        complete: false,
    };
    let second = ArtifactAuthorityPage {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: SUBJECT,
        evidence_ref: 0,
        commitment: commitment.clone(),
        page_index: 1,
        envelopes: ArtifactAuthorityPageEnvelopes::new(vec![operations[1].clone()]).unwrap(),
        next_cursor: None,
        complete: true,
    };
    let mut sequence = ArtifactAuthorityPageSequence::new(&authority_carrier).unwrap();
    sequence.accept_page(&first).unwrap();
    assert_eq!(
        sequence.accept_eof().unwrap_err(),
        ArtifactAuthorityShapeError::InvalidEof
    );
    assert_eq!(
        sequence.accept_page(&first).unwrap_err(),
        ArtifactAuthorityShapeError::InvalidPageSequence
    );
    sequence.accept_page(&second).unwrap();
    sequence.accept_eof().unwrap();
    assert_eq!(
        sequence.accept_eof().unwrap_err(),
        ArtifactAuthorityShapeError::InvalidEof
    );

    let mut wrong_heads = commitment;
    wrong_heads.target_governance_heads =
        GovernanceRefs::new(vec![GovernanceOpId::from_bytes([99; 32])]).unwrap();
    let wrong_carrier = carrier(wrong_heads.clone(), 0, None);
    let wrong_terminal = ArtifactAuthorityPage {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: SUBJECT,
        evidence_ref: 0,
        commitment: wrong_heads,
        page_index: 0,
        envelopes: ArtifactAuthorityPageEnvelopes::new(operations).unwrap(),
        next_cursor: None,
        complete: true,
    };
    assert_eq!(
        ArtifactAuthorityPageSequence::new(&wrong_carrier)
            .unwrap()
            .accept_page(&wrong_terminal)
            .unwrap_err(),
        ArtifactAuthorityShapeError::InvalidPageSequence
    );
}

#[test]
fn page_sequence_rejects_count_exhausted_nonterminal_without_retaining_progress() {
    let operation = operation(45);
    let commitment = exact_commitment(&operation);
    let authority_carrier = carrier(commitment.clone(), 0, None);
    let nonterminal = ArtifactAuthorityPage {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: SUBJECT,
        evidence_ref: 0,
        commitment: commitment.clone(),
        page_index: 0,
        envelopes: ArtifactAuthorityPageEnvelopes::new(vec![operation.clone()]).unwrap(),
        next_cursor: Some(operation.unsigned.governance_op_id),
        complete: false,
    };
    let terminal = ArtifactAuthorityPage {
        next_cursor: None,
        complete: true,
        ..nonterminal.clone()
    };
    let mut sequence = ArtifactAuthorityPageSequence::new(&authority_carrier).unwrap();
    assert_eq!(
        sequence.accept_page(&nonterminal).unwrap_err(),
        ArtifactAuthorityShapeError::InvalidPageSequence
    );
    assert!(!sequence.pages_complete());
    sequence.accept_page(&terminal).unwrap();
    sequence.accept_eof().unwrap();
    assert!(sequence.is_complete());
}

#[test]
fn page_sequence_rejects_byte_exhausted_nonterminal_without_retaining_progress() {
    let mut operations = vec![operation(46), operation(47)];
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let commitment = exact_commitment_many(&operations);
    let authority_carrier = carrier(commitment.clone(), 0, None);
    let nonterminal = ArtifactAuthorityPage {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: SUBJECT,
        evidence_ref: 0,
        commitment: commitment.clone(),
        page_index: 0,
        envelopes: ArtifactAuthorityPageEnvelopes::new(operations).unwrap(),
        next_cursor: Some(
            commitment
                .target_governance_heads
                .as_slice()
                .last()
                .copied()
                .unwrap(),
        ),
        complete: false,
    };
    let terminal = ArtifactAuthorityPage {
        next_cursor: None,
        complete: true,
        ..nonterminal.clone()
    };
    let mut sequence = ArtifactAuthorityPageSequence::new(&authority_carrier).unwrap();
    assert_eq!(
        sequence.accept_page(&nonterminal).unwrap_err(),
        ArtifactAuthorityShapeError::InvalidPageSequence
    );
    assert!(!sequence.pages_complete());
    sequence.accept_page(&terminal).unwrap();
    sequence.accept_eof().unwrap();
    assert!(sequence.is_complete());
}

#[test]
fn all_inline_evidence_requires_eof_and_binds_finalized_carrier() {
    let operation = operation(21);
    let (source, manifest) = inline_authority_source(ACCOUNT, &[operation]);
    let prepared =
        prepare_packet_authority(&packet(ACCOUNT, manifest.manifest_id), source, None).unwrap();
    let carrier = prepared.carrier();
    let sequence = ArtifactAuthorityPageSequence::new(carrier).unwrap();
    assert!(sequence.pages_complete());
    assert!(!sequence.is_complete());
    assert_eq!(
        sequence.finalize().unwrap_err(),
        ArtifactAuthorityShapeError::EvidenceNotFinalized
    );

    let mut sequence = ArtifactAuthorityPageSequence::new(carrier).unwrap();
    sequence.accept_eof().unwrap();
    let finalized = sequence.finalize().unwrap();
    let mut modified = carrier.clone();
    modified.subject.id = ArtifactSubjectId::from_bytes([22; 32]);
    assert_eq!(
        finalized.closure_for(&modified, 0).unwrap_err(),
        ArtifactAuthorityShapeError::CommitmentMismatch
    );
}

#[test]
fn historical_closure_selects_inline_and_paged_slots_zero_and_one() {
    let inline_operation = operation(54);
    let (inline_source, inline_manifest) = inline_authority_source(ACCOUNT, &[inline_operation]);
    let inline = prepare_packet_authority(
        &packet(ACCOUNT, inline_manifest.manifest_id),
        inline_source,
        None,
    )
    .unwrap();
    let mut incomplete = ArtifactAuthorityPageSequence::new(inline.carrier()).unwrap();
    assert_eq!(
        incomplete.clone().finalize().unwrap_err(),
        ArtifactAuthorityShapeError::EvidenceNotFinalized
    );
    incomplete.accept_eof().unwrap();
    let inline_finalized = incomplete.finalize().unwrap();
    assert_eq!(
        inline_finalized
            .historical_closure_for(inline.carrier())
            .unwrap()
            .len(),
        1
    );

    let left_operation = operation(55);
    let right_operation = operation(56);
    let (left, left_manifest) = authority_source(ACCOUNT, std::slice::from_ref(&left_operation));
    let (right, right_manifest) = authority_source(ACCOUNT, std::slice::from_ref(&right_operation));
    let mut observed = std::collections::BTreeSet::new();
    for (historical, historical_manifest, current, expected) in [
        (left.clone(), left_manifest, right.clone(), left_operation),
        (right, right_manifest, left, right_operation),
    ] {
        let packet = packet(ACCOUNT, historical_manifest.manifest_id);
        let mut current_proof = proof(current.commitment().clone());
        current_proof.unsigned.subject = ArtifactSubject::packet(packet.packet_id);
        let prepared =
            prepare_packet_authority(&packet, historical, Some((current_proof, current))).unwrap();
        observed.insert(prepared.carrier().historical_evidence_ref);
        let finalized = finalize_prepared(&prepared);
        let closure = finalized
            .historical_closure_for(prepared.carrier())
            .unwrap();
        assert_eq!(
            closure.iter().next().unwrap().unsigned.governance_op_id,
            expected.unsigned.governance_op_id
        );
    }
    assert_eq!(observed, [0_u8, 1].into_iter().collect());
}

#[test]
fn historical_closure_binds_raw_carrier_and_ignores_bound_current_semantics() {
    let historical_operation = operation(57);
    let current_operation = operation(58);
    let (historical, historical_manifest) = authority_source(ACCOUNT, &[historical_operation]);
    let (current, _) = authority_source(ACCOUNT, &[current_operation]);
    let packet = packet(ACCOUNT, historical_manifest.manifest_id);
    let mut current_proof = proof(current.commitment().clone());
    current_proof.unsigned.subject = ArtifactSubject::packet(packet.packet_id);
    // Fixture signature is nonzero and shape-valid but not semantically signed.
    let prepared =
        prepare_packet_authority(&packet, historical, Some((current_proof, current))).unwrap();
    let finalized = finalize_prepared(&prepared);
    finalized
        .historical_closure_for(prepared.carrier())
        .unwrap();

    let mut mutations = Vec::new();
    let mut subject = prepared.carrier().clone();
    subject.subject.id = ArtifactSubjectId::from_bytes([59; 32]);
    mutations.push(subject);
    let mut historical_ref = prepared.carrier().clone();
    historical_ref.historical_evidence_ref ^= 1;
    mutations.push(historical_ref);
    let mut current_proof = prepared.carrier().clone();
    current_proof
        .current
        .as_mut()
        .unwrap()
        .proof
        .device_signature = Ed25519Signature::from_bytes([60; 64]);
    mutations.push(current_proof);
    let mut current_ref = prepared.carrier().clone();
    current_ref.current.as_mut().unwrap().evidence_ref ^= 1;
    mutations.push(current_ref);
    let mut order = prepared.carrier().clone();
    order.evidence = ArtifactAuthorityEvidenceSlots::new(
        order.evidence.as_slice().iter().cloned().rev().collect(),
    )
    .unwrap();
    mutations.push(order);
    for mutation in mutations {
        assert!(matches!(
            finalized.historical_closure_for(&mutation),
            Err(HistoricalArtifactAuthorityEvidenceError::FinalizedCarrierBindingMismatch)
        ));
    }

    let mut malformed = prepared.carrier().clone();
    let historical_ref = usize::from(malformed.historical_evidence_ref);
    let mut malformed_evidence = malformed.evidence.as_slice().to_vec();
    malformed_evidence[historical_ref]
        .commitment
        .operation_count = 0;
    malformed.evidence = ArtifactAuthorityEvidenceSlots::new(malformed_evidence).unwrap();
    assert!(matches!(
        finalized.historical_closure_for(&malformed),
        Err(HistoricalArtifactAuthorityEvidenceError::InvalidHistoricalEvidence(_))
    ));

    let unused_prepared = inline_prepared(61);
    let unused_finalized = finalize_prepared(&unused_prepared);
    let mut unused = unused_prepared.carrier().clone();
    let extra = evidence_item(commitment([62; 32], 1, 1, 62));
    let mut evidence = unused.evidence.as_slice().to_vec();
    evidence.push(extra);
    unused.evidence = ArtifactAuthorityEvidenceSlots::new(evidence).unwrap();
    assert!(matches!(
        unused_finalized.historical_closure_for(&unused),
        Err(HistoricalArtifactAuthorityEvidenceError::FinalizedCarrierBindingMismatch)
    ));
}

#[test]
fn artifact_authority_page_wire_allowance_covers_generated_shared_and_distinct_plans() {
    let shared_operation = operation(41);
    let (shared_source, shared_manifest) = authority_source(ACCOUNT, &[shared_operation]);
    let shared_packet = packet(ACCOUNT, shared_manifest.manifest_id);
    let mut shared_proof = proof(shared_source.commitment().clone());
    shared_proof.unsigned.subject = ArtifactSubject::packet(shared_packet.packet_id);
    let shared = prepare_packet_authority(
        &shared_packet,
        shared_source.clone(),
        Some((shared_proof, shared_source)),
    )
    .unwrap();
    assert!(
        u64::try_from(shared.page_plan().exact_framed_bytes().unwrap()).unwrap()
            <= proofless_artifact_authority_page_wire_allowance(shared.carrier()).unwrap()
    );

    let historical_operation = operation(42);
    let current_operation = operation(43);
    let (historical_source, historical_manifest) =
        authority_source(ACCOUNT, &[historical_operation]);
    let (current_source, _) = authority_source(ACCOUNT, &[current_operation]);
    let distinct_packet = packet(ACCOUNT, historical_manifest.manifest_id);
    let mut current_proof = proof(current_source.commitment().clone());
    current_proof.unsigned.subject = ArtifactSubject::packet(distinct_packet.packet_id);
    let distinct = prepare_packet_authority(
        &distinct_packet,
        historical_source,
        Some((current_proof, current_source)),
    )
    .unwrap();
    assert!(
        u64::try_from(distinct.page_plan().exact_framed_bytes().unwrap()).unwrap()
            <= proofless_artifact_authority_page_wire_allowance(distinct.carrier()).unwrap()
    );
}

#[test]
fn artifact_authority_page_wire_allowance_rejects_invalid_carriers() {
    let mut invalid = carrier(commitment([44; 32], 1, 1, 1), 0, None);
    invalid.evidence = ArtifactAuthorityEvidenceSlots::new(Vec::new()).unwrap();
    assert_eq!(
        proofless_artifact_authority_page_wire_allowance(&invalid).unwrap_err(),
        ArtifactAuthorityShapeError::InvalidEvidenceCount
    );
}

#[test]
fn finalized_proofless_evidence_rebuilds_exact_artifact_authority_page_plan() {
    let operation = operation(48);
    let (source, manifest) = authority_source(ACCOUNT, &[operation]);
    let prepared =
        prepare_packet_authority(&packet(ACCOUNT, manifest.manifest_id), source, None).unwrap();
    let mut inbound = ArtifactAuthorityPageSequence::new(prepared.carrier()).unwrap();
    prepared
        .page_plan()
        .for_each_page(|page| inbound.accept_page(page).unwrap())
        .unwrap();
    inbound.accept_eof().unwrap();
    let finalized = inbound.finalize().unwrap();
    let rebuilt =
        ArtifactAuthorityPagePlan::from_finalized_evidence(prepared.carrier(), &finalized).unwrap();
    let mut original_pages = Vec::new();
    prepared
        .page_plan()
        .for_each_page(|page| original_pages.push(page.clone()))
        .unwrap();
    let mut rebuilt_pages = Vec::new();
    rebuilt
        .for_each_page(|page| rebuilt_pages.push(page.clone()))
        .unwrap();
    assert_eq!(rebuilt_pages, original_pages);
    assert_eq!(
        rebuilt.exact_framed_bytes().unwrap(),
        prepared.page_plan().exact_framed_bytes().unwrap()
    );

    let mut modified = prepared.carrier().clone();
    modified.subject.id = ArtifactSubjectId::from_bytes([49; 32]);
    assert_eq!(
        ArtifactAuthorityPagePlan::from_finalized_evidence(&modified, &finalized).unwrap_err(),
        ArtifactAuthorityShapeError::CommitmentMismatch
    );
}

#[test]
fn finalized_evidence_returns_all_carrier_ordered_closures() {
    let historical_operation = operation(52);
    let current_operation = operation(53);
    let (historical, historical_manifest) =
        authority_source(ACCOUNT, std::slice::from_ref(&historical_operation));
    let (current, _) = authority_source(ACCOUNT, std::slice::from_ref(&current_operation));
    let packet = packet(ACCOUNT, historical_manifest.manifest_id);
    let current_proof = CurrentCarriageProof {
        version: WireVersion::new(),
        unsigned: CurrentCarriageProofUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ArtifactSubject::packet(packet.packet_id),
            signer_device_id: DeviceId::from_bytes([24; 32]),
            signer_device_generation: 1,
            current_authority: current.commitment().clone(),
        },
        device_signature: Ed25519Signature::from_bytes([55; 64]),
    };
    let prepared = prepare_packet_authority(
        &packet,
        historical.clone(),
        Some((current_proof, current.clone())),
    )
    .unwrap();
    let mut inbound = ArtifactAuthorityPageSequence::new(prepared.carrier()).unwrap();
    prepared
        .page_plan()
        .for_each_page(|page| inbound.accept_page(page).unwrap())
        .unwrap();
    inbound.accept_eof().unwrap();
    let finalized = inbound.finalize().unwrap();

    let closures = finalized.closures_for(prepared.carrier()).unwrap();
    assert_eq!(closures.len(), prepared.carrier().evidence.len());
    for (index, closure) in closures.iter().enumerate() {
        let expected = if prepared.carrier().evidence.as_slice()[index].commitment
            == *historical.commitment()
        {
            historical_operation.unsigned.governance_op_id
        } else {
            assert_eq!(
                prepared.carrier().evidence.as_slice()[index].commitment,
                *current.commitment()
            );
            current_operation.unsigned.governance_op_id
        };
        assert_eq!(
            closure.iter().next().unwrap().unsigned.governance_op_id,
            expected
        );
    }

    let mut modified = prepared.carrier().clone();
    modified.subject.id = ArtifactSubjectId::from_bytes([56; 32]);
    assert_eq!(
        finalized.closures_for(&modified).unwrap_err(),
        ArtifactAuthorityShapeError::SubjectMismatch
    );
}

#[test]
fn finalized_inline_evidence_rebuilds_empty_artifact_authority_page_plan() {
    let operation = operation(50);
    let (source, manifest) = inline_authority_source(ACCOUNT, &[operation]);
    let prepared =
        prepare_packet_authority(&packet(ACCOUNT, manifest.manifest_id), source, None).unwrap();
    let mut inbound = ArtifactAuthorityPageSequence::new(prepared.carrier()).unwrap();
    inbound.accept_eof().unwrap();
    let finalized = inbound.finalize().unwrap();
    let rebuilt =
        ArtifactAuthorityPagePlan::from_finalized_evidence(prepared.carrier(), &finalized).unwrap();
    assert_eq!(rebuilt.page_count(), 0);
    assert_eq!(rebuilt.exact_framed_bytes().unwrap(), 0);
}

#[test]
fn evidence_sources_rebuild_exact_proofless_artifact_authority_page_plan() {
    let governance_operation = operation(51);
    let (source, manifest) = authority_source(ACCOUNT, &[governance_operation]);
    let prepared =
        prepare_packet_authority(&packet(ACCOUNT, manifest.manifest_id), source.clone(), None)
            .unwrap();
    let rebuilt =
        ArtifactAuthorityPagePlan::from_evidence_sources(prepared.carrier(), vec![source]).unwrap();
    let mut original_pages = Vec::new();
    prepared
        .page_plan()
        .for_each_page(|page| original_pages.push(page.clone()))
        .unwrap();
    let mut rebuilt_pages = Vec::new();
    rebuilt
        .for_each_page(|page| rebuilt_pages.push(page.clone()))
        .unwrap();
    assert_eq!(rebuilt_pages, original_pages);
    assert_eq!(
        rebuilt.exact_framed_bytes().unwrap(),
        prepared.page_plan().exact_framed_bytes().unwrap()
    );

    let (mismatched, _) = authority_source(ACCOUNT, &[operation(53)]);
    assert_eq!(
        ArtifactAuthorityPagePlan::from_evidence_sources(prepared.carrier(), vec![mismatched],)
            .unwrap_err(),
        ArtifactAuthorityShapeError::CommitmentMismatch
    );
}

#[test]
fn packet_preparer_binds_exact_packet_subject_account_and_sender_manifest() {
    let operation = operation(15);
    let (source, manifest) = authority_source(ACCOUNT, &[operation]);
    let valid_packet = packet(ACCOUNT, manifest.manifest_id);
    let prepared = prepare_packet_authority(&valid_packet, source.clone(), None).unwrap();
    assert_eq!(
        prepared.carrier().subject,
        ArtifactSubject::packet(valid_packet.packet_id)
    );

    let wrong_account = packet(AccountId::from_bytes([16; 32]), manifest.manifest_id);
    assert_eq!(
        prepare_packet_authority(&wrong_account, source.clone(), None).unwrap_err(),
        ArtifactAuthorityShapeError::HistoricalArtifactMismatch
    );
    let wrong_manifest = packet(ACCOUNT, ManifestId::from_bytes([17; 32]));
    assert_eq!(
        prepare_packet_authority(&wrong_manifest, source, None).unwrap_err(),
        ArtifactAuthorityShapeError::HistoricalArtifactMismatch
    );
}

#[test]
fn immutable_friend_wrapper_ignores_current_shape_but_rejects_wrong_role() {
    let operation = operation(63);
    let (source, manifest) = authority_source(ACCOUNT, &[operation]);
    let packet = packet(ACCOUNT, manifest.manifest_id);
    let prepared = prepare_packet_authority(&packet, source, None).unwrap();
    let mut malformed_current = prepared.carrier().clone();
    malformed_current.current = Some(CurrentCarriageSlot {
        version: WireVersion::new(),
        proof: proof(malformed_current.evidence.as_slice()[0].commitment.clone()),
        evidence_ref: 1,
    });
    let body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: malformed_current,
        packet: packet.clone(),
    };
    assert_eq!(body.validate_immutable_shape(), Ok(()));
    assert_eq!(
        body.validate_shape(),
        Err(FriendCarrierError::InvalidManifestAuthority)
    );

    let mut wrong_role = packet;
    wrong_role.kind = PacketKind::FRIEND_REQUEST;
    wrong_role.packet_id = derive_packet_id(&wrong_role.packet_id_body()).unwrap();
    let wrong_role = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: prepared.carrier().clone(),
        packet: wrong_role,
    };
    assert_eq!(
        wrong_role.validate_immutable_shape(),
        Err(FriendCarrierError::PacketRoleMismatch)
    );
}

#[test]
fn receipt_preparer_binds_complete_signed_receipt_subject_and_historical_selector() {
    let operation = operation(18);
    let (source, manifest) = authority_source(ACCOUNT, &[operation]);
    let valid_receipt = receipt(ACCOUNT, manifest.manifest_id, 19);
    let prepared = prepare_receipt_authority(&valid_receipt, source.clone(), None).unwrap();
    assert_eq!(
        prepared.carrier().subject,
        ArtifactSubject::receipt(
            hub_core::manifest_authority::derive_receipt_authority_subject_id(&valid_receipt)
                .unwrap()
        )
    );

    let wrong_account = receipt(AccountId::from_bytes([20; 32]), manifest.manifest_id, 19);
    assert_eq!(
        prepare_receipt_authority(&wrong_account, source.clone(), None).unwrap_err(),
        ArtifactAuthorityShapeError::HistoricalArtifactMismatch
    );
    let wrong_manifest = receipt(ACCOUNT, ManifestId::from_bytes([21; 32]), 19);
    assert_eq!(
        prepare_receipt_authority(&wrong_manifest, source.clone(), None).unwrap_err(),
        ArtifactAuthorityShapeError::HistoricalArtifactMismatch
    );

    let mut signed_field_mutation = valid_receipt.clone();
    signed_field_mutation.unsigned.receipt_seq = 22;
    let changed_field = prepare_receipt_authority(&signed_field_mutation, source.clone(), None)
        .unwrap()
        .carrier()
        .subject;
    assert_ne!(changed_field, prepared.carrier().subject);

    let mut signature_mutation = valid_receipt;
    signature_mutation.device_signature = Ed25519Signature::from_bytes([40; 64]);
    let changed_signature = prepare_receipt_authority(&signature_mutation, source, None)
        .unwrap()
        .carrier()
        .subject;
    assert_ne!(changed_signature, prepared.carrier().subject);
}

fn finalize_prepared(
    prepared: &PreparedArtifactAuthority,
) -> hub_core::sender_authority::FinalizedArtifactAuthorityEvidence {
    let mut sequence = ArtifactAuthorityPageSequence::new(prepared.carrier()).unwrap();
    prepared
        .page_plan()
        .for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}

fn inline_prepared(marker: u8) -> PreparedArtifactAuthority {
    let operation = operation(marker);
    let (source, manifest) = inline_authority_source(ACCOUNT, &[operation]);
    prepare_packet_authority(&packet(ACCOUNT, manifest.manifest_id), source, None).unwrap()
}

fn carrier(
    historical: ManifestAuthorityCommitment,
    historical_ref: u8,
    current: Option<(ManifestAuthorityCommitment, u8)>,
) -> ArtifactAuthorityCarrier {
    let mut evidence = vec![historical.clone()];
    if let Some((commitment, _)) = &current
        && commitment != &historical
    {
        evidence.push(commitment.clone());
    }
    evidence.sort_by_key(|value| encode_canonical_body(value).unwrap());
    let computed_historical_ref = evidence
        .iter()
        .position(|value| value == &historical)
        .unwrap() as u8;
    assert_eq!(historical_ref, computed_historical_ref);
    let current = current.map(|(commitment, _)| CurrentCarriageSlot {
        version: WireVersion::new(),
        evidence_ref: evidence
            .iter()
            .position(|value| value == &commitment)
            .unwrap() as u8,
        proof: proof(commitment),
    });
    carrier_with_evidence(
        evidence,
        historical_ref,
        current.map(|slot| {
            (
                slot.proof.unsigned.current_authority.clone(),
                slot.evidence_ref,
            )
        }),
    )
}

fn carrier_with_evidence(
    evidence: Vec<ManifestAuthorityCommitment>,
    historical_ref: u8,
    current: Option<(ManifestAuthorityCommitment, u8)>,
) -> ArtifactAuthorityCarrier {
    ArtifactAuthorityCarrier {
        version: WireVersion::new(),
        subject: SUBJECT,
        historical_evidence_ref: historical_ref,
        current: current.map(|(commitment, evidence_ref)| CurrentCarriageSlot {
            version: WireVersion::new(),
            proof: proof(commitment),
            evidence_ref,
        }),
        evidence: ArtifactAuthorityEvidenceSlots::new(
            evidence.into_iter().map(evidence_item).collect(),
        )
        .unwrap(),
    }
}

fn evidence_item(commitment: ManifestAuthorityCommitment) -> ArtifactAuthorityEvidence {
    ArtifactAuthorityEvidence {
        version: WireVersion::new(),
        commitment,
        inline_manifest_proof: None,
    }
}

fn proof(current_authority: ManifestAuthorityCommitment) -> CurrentCarriageProof {
    CurrentCarriageProof {
        version: WireVersion::new(),
        unsigned: CurrentCarriageProofUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: SUBJECT,
            signer_device_id: DeviceId::from_bytes([6; 32]),
            signer_device_generation: 1,
            current_authority,
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

fn commitment(
    target: [u8; 32],
    operation_count: u32,
    closure_bytes: u32,
    hash: u8,
) -> ManifestAuthorityCommitment {
    ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id: ACCOUNT,
        target_manifest_id: ManifestId::from_bytes(target),
        target_manifest_generation: 1,
        target_governance_heads: GovernanceRefs::new(vec![GovernanceOpId::from_bytes([8; 32])])
            .unwrap(),
        evidence_set_hash: hub_core::ids::ManifestAuthorityEvidenceSetHash::from_bytes([hash; 32]),
        operation_count,
        aggregate_closure_byte_count: closure_bytes,
    }
}

fn exact_commitment(operation: &GovernanceEnvelope) -> ManifestAuthorityCommitment {
    exact_commitment_many(std::slice::from_ref(operation))
}

fn exact_commitment_many(operations: &[GovernanceEnvelope]) -> ManifestAuthorityCommitment {
    ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id: ACCOUNT,
        target_manifest_id: ManifestId::from_bytes([9; 32]),
        target_manifest_generation: 1,
        target_governance_heads: GovernanceRefs::new(
            operations
                .iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect(),
        )
        .unwrap(),
        evidence_set_hash: derive_manifest_authority_evidence_set_hash(ACCOUNT, operations)
            .unwrap(),
        operation_count: operations.len() as u32,
        aggregate_closure_byte_count: derive_manifest_authority_aggregate_closure_byte_count(
            operations,
        )
        .unwrap(),
    }
}

fn operation(marker: u8) -> GovernanceEnvelope {
    let payload = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([marker; 32]),
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([marker.wrapping_add(1); 32]),
        encryption_public_key: X25519PublicKey::from_bytes([marker.wrapping_add(2); 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([marker.wrapping_add(3); 32]),
        mailbox_inbox_id: MailboxInboxId::from_bytes([marker.wrapping_add(4); 32]),
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: ACCOUNT,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([marker.wrapping_add(5); 64]),
    }
}

fn authority_source(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
) -> (ArtifactAuthorityEvidenceSource, DeviceManifest) {
    let manifest_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(
            operations
                .iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect(),
        )
        .unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
            device_id: DeviceId::from_bytes([24; 32]),
            device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([25; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([26; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([27; 32]),
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([28; 32]),
    };
    let manifest = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&manifest_body).unwrap(),
        id_body: manifest_body,
    };
    let source = ArtifactAuthorityEvidenceSource::new(
        manifest.clone(),
        Arc::from(operations.to_vec()),
        None,
    )
    .unwrap();
    (source, manifest)
}

fn inline_authority_source(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
) -> (ArtifactAuthorityEvidenceSource, DeviceManifest) {
    let (_, manifest) = authority_source(account_id, operations);
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: manifest.clone(),
        governance_operations: BoundedVec::new(operations.to_vec()).unwrap(),
        checkpoint: None,
    };
    let proof = ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();
    let source = ArtifactAuthorityEvidenceSource::new(
        manifest.clone(),
        Arc::from(operations.to_vec()),
        Some(proof),
    )
    .unwrap();
    (source, manifest)
}

fn packet(from_account: AccountId, sender_manifest_id: ManifestId) -> PacketEnvelope {
    let packet_aad = PacketAad {
        ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([29; 16]),
        delivery_revision: 1,
        from_account,
        from_device: DeviceId::from_bytes([30; 32]),
        from_device_generation: 1,
        to_account: AccountId::from_bytes([31; 32]),
        packet_seq: 1,
        nonce: PacketNonce::from_bytes([32; 24]),
        created_at_ms: 1,
        expires_at_ms: Some(2),
        sender_manifest_id,
        recipient_manifest_id: ManifestId::from_bytes([33; 32]),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
        key_wrap_suite: KeyWrapSuite::new(),
    };
    let recipient_key_slots = BoundedVec::new(vec![RecipientKeySlot {
        target_device: DeviceId::from_bytes([34; 32]),
        target_device_generation: 1,
        encryption_key_id: EncryptionKeyId::from_bytes([35; 32]),
        hpke_enc: HpkeEncapsulation::from_bytes([36; 32]),
        wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([37; 48]),
    }])
    .unwrap();
    let ciphertext = BoundedBytes::new(vec![38; 16]).unwrap();
    let id_body = PacketIdBody {
        version: WireVersion::new(),
        packet_aad: packet_aad.clone(),
        recipient_key_slots: recipient_key_slots.clone(),
        ciphertext: ciphertext.clone(),
    };
    PacketEnvelope {
        aad_ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: packet_aad.delivery_id,
        delivery_revision: packet_aad.delivery_revision,
        from_account: packet_aad.from_account,
        from_device: packet_aad.from_device,
        from_device_generation: packet_aad.from_device_generation,
        to_account: packet_aad.to_account,
        packet_seq: packet_aad.packet_seq,
        nonce: packet_aad.nonce,
        created_at_ms: packet_aad.created_at_ms,
        expires_at_ms: packet_aad.expires_at_ms,
        sender_manifest_id: packet_aad.sender_manifest_id,
        recipient_manifest_id: packet_aad.recipient_manifest_id,
        kind: packet_aad.kind,
        content_type: packet_aad.content_type,
        schema_version: packet_aad.schema_version,
        payload_class: packet_aad.payload_class,
        key_wrap_suite: packet_aad.key_wrap_suite,
        recipient_key_slots,
        ciphertext,
        packet_id: derive_packet_id(&id_body).unwrap(),
        device_signature: Ed25519Signature::from_bytes([39; 64]),
    }
}

fn receipt(receiver_account: AccountId, recipient_manifest_id: ManifestId, marker: u8) -> Receipt {
    Receipt {
        version: WireVersion::new(),
        unsigned: ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: DeliveryId::from_bytes([marker; 16]),
            delivery_revision: 1,
            packet_id: PacketId::from_bytes([marker.wrapping_add(1); 32]),
            sender_account: AccountId::from_bytes([marker.wrapping_add(2); 32]),
            receiver_account,
            receiving_device: DeviceId::from_bytes([marker.wrapping_add(3); 32]),
            receiving_device_generation: 1,
            recipient_manifest_id,
            receipt_seq: 1,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 1,
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([marker.wrapping_add(4); 64]),
    }
}
