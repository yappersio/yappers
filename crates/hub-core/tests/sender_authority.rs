use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::encode_canonical_body,
    governance::{
        DeviceAuthorizedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
        RootGovernanceUnsigned, derive_governance_op_id,
    },
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, MailboxInboxId, ManifestId, PacketId,
        ReceiptAuthoritySubjectId,
    },
    limits::{
        SENDER_AUTHORITY_COMBINED_CLOSURE_BYTES, SENDER_AUTHORITY_COMBINED_OPERATIONS,
        SENDER_AUTHORITY_SESSION_BYTES,
    },
    manifest::{
        ActiveDeviceEntry, DeviceManifest, DirectAddresses, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, RelayUrls, TransportBinding,
        TransportBindingUnsigned, derive_manifest_id,
    },
    manifest_authority::ManifestAuthorityCommitment,
    sender_authority::{
        AuthorityRole, AuthorityRoleSlot, SelectedTransportEvidence, SenderAuthorityBinding,
        SenderAuthorityBindingUnsigned, SenderAuthorityBundle, SenderAuthorityClosureSource,
        SenderAuthorityEvidence, SenderAuthorityEvidenceSlots, SenderAuthorityEvidenceSource,
        SenderAuthorityPageSequence, SenderAuthoritySessionAccounting, SenderAuthorityShapeError,
        SenderAuthoritySubject, derive_selected_transport_evidence_digest,
        derive_sender_authority_binding_id, prepare_sender_authority,
    },
    wire::{
        Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, WireVersion, X25519PublicKey,
    },
};

const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
const DEVICE: DeviceId = DeviceId::from_bytes([2; 32]);

#[test]
fn roles_have_canonical_order_independent_bindings_and_exact_transport_digest() {
    let fixture = fixture(1, 0);
    let source = evidence_source(&fixture, true);
    let commitment = source.commitment().clone();
    let transport = SelectedTransportEvidence::Baseline(fixture.transport.clone());
    let authorship = binding(
        AuthorityRole::Authorship,
        commitment.clone(),
        None,
        Ed25519Signature::from_bytes([10; 64]),
    );
    let current = binding(
        AuthorityRole::Current,
        commitment,
        Some(derive_selected_transport_evidence_digest(&transport).unwrap()),
        Ed25519Signature::from_bytes([11; 64]),
    );

    let prepared =
        prepare_sender_authority(authorship, current, transport, source.clone(), source).unwrap();
    let bundle = prepared.bundle();
    assert_eq!(bundle.roles[0].role, AuthorityRole::Authorship);
    assert_eq!(bundle.roles[1].role, AuthorityRole::Current);
    assert_ne!(
        bundle.roles[0].binding.binding_id,
        bundle.roles[1].binding.binding_id
    );
    assert_ne!(
        bundle.roles[0].binding.device_signature,
        bundle.roles[1].binding.device_signature
    );
    assert_eq!(bundle.evidence.len(), 1);
    assert_eq!(bundle.roles[0].governance_evidence_ref, 0);
    assert_eq!(bundle.roles[1].governance_evidence_ref, 0);

    let mut reversed = bundle.clone();
    reversed.roles.swap(0, 1);
    assert_eq!(
        reversed.validate_shape().unwrap_err(),
        SenderAuthorityShapeError::InvalidRoleOrder
    );

    let baseline = bundle.roles[1].selected_transport.as_ref().unwrap();
    let mut transport_tampers = Vec::new();
    transport_tampers.push(SelectedTransportEvidence::Dynamic(
        baseline.binding().clone(),
    ));
    let mut changed = baseline.binding().clone();
    changed.device_signature = Ed25519Signature::from_bytes([31; 64]);
    transport_tampers.push(SelectedTransportEvidence::Baseline(changed));
    let mut changed = baseline.binding().clone();
    changed.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes([32; 32]);
    transport_tampers.push(SelectedTransportEvidence::Baseline(changed));
    let mut changed = baseline.binding().clone();
    changed.unsigned.direct_addresses = DirectAddresses::new(vec![
        BoundedString::new("127.0.0.1:443".to_owned()).unwrap(),
    ])
    .unwrap();
    transport_tampers.push(SelectedTransportEvidence::Baseline(changed));
    let mut changed = baseline.binding().clone();
    changed.unsigned.account_id = AccountId::from_bytes([33; 32]);
    transport_tampers.push(SelectedTransportEvidence::Baseline(changed));
    let mut changed = baseline.binding().clone();
    changed.unsigned.device_id = DeviceId::from_bytes([34; 32]);
    transport_tampers.push(SelectedTransportEvidence::Baseline(changed));
    let mut changed = baseline.binding().clone();
    changed.unsigned.device_generation += 1;
    transport_tampers.push(SelectedTransportEvidence::Baseline(changed));
    let mut changed = baseline.binding().clone();
    changed.unsigned.addressing_generation += 1;
    transport_tampers.push(SelectedTransportEvidence::Baseline(changed));
    for selected_transport in transport_tampers {
        let mut tampered = bundle.clone();
        tampered.roles[1].selected_transport = Some(selected_transport);
        assert_eq!(
            tampered.validate_shape().unwrap_err(),
            SenderAuthorityShapeError::TransportMismatch
        );
    }

    let mut wrong_packet_signer = bundle.clone();
    wrong_packet_signer.roles[1]
        .binding
        .unsigned
        .signer_device_id = DeviceId::from_bytes([35; 32]);
    let selected = wrong_packet_signer.roles[1]
        .selected_transport
        .as_mut()
        .unwrap();
    match selected {
        SelectedTransportEvidence::Baseline(binding)
        | SelectedTransportEvidence::Dynamic(binding) => {
            binding.unsigned.device_id = DeviceId::from_bytes([35; 32]);
        }
    }
    wrong_packet_signer.roles[1]
        .binding
        .unsigned
        .selected_transport_digest =
        Some(derive_selected_transport_evidence_digest(selected).unwrap());
    wrong_packet_signer.roles[1].binding.binding_id =
        derive_sender_authority_binding_id(&wrong_packet_signer.roles[1].binding.unsigned).unwrap();
    assert_eq!(
        wrong_packet_signer.validate_shape().unwrap_err(),
        SenderAuthorityShapeError::PacketCurrentSignerMismatch
    );
    let raw = postcard::to_allocvec(&wrong_packet_signer).unwrap();
    assert!(hub_core::codec::decode_canonical_body::<SenderAuthorityBundle>(&raw).is_err());
    let constructor_error = prepare_sender_authority(
        bundle.roles[0].binding.clone(),
        wrong_packet_signer.roles[1].binding.clone(),
        wrong_packet_signer.roles[1]
            .selected_transport
            .clone()
            .unwrap(),
        evidence_source(&fixture, true),
        evidence_source(&fixture, true),
    )
    .unwrap_err();
    assert_eq!(
        constructor_error,
        SenderAuthorityShapeError::PacketCurrentSignerMismatch
    );

    let mut receipt = bundle.clone();
    let receipt_subject =
        SenderAuthoritySubject::Receipt(ReceiptAuthoritySubjectId::from_bytes([22; 32]));
    receipt.roles[0].binding.unsigned.subject = receipt_subject;
    receipt.roles[0].binding.binding_id =
        derive_sender_authority_binding_id(&receipt.roles[0].binding.unsigned).unwrap();
    receipt.roles[1].binding.unsigned.subject = receipt_subject;
    receipt.roles[1].binding.unsigned.signer_device_id = DeviceId::from_bytes([23; 32]);
    let selected = receipt.roles[1].selected_transport.as_mut().unwrap();
    match selected {
        SelectedTransportEvidence::Baseline(binding)
        | SelectedTransportEvidence::Dynamic(binding) => {
            binding.unsigned.device_id = DeviceId::from_bytes([23; 32]);
        }
    }
    receipt.roles[1].binding.unsigned.selected_transport_digest =
        Some(derive_selected_transport_evidence_digest(selected).unwrap());
    receipt.roles[1].binding.binding_id =
        derive_sender_authority_binding_id(&receipt.roles[1].binding.unsigned).unwrap();
    receipt.validate_shape().unwrap();
    receipt.validate_packet_same_author().unwrap();
}

#[test]
fn evidence_dedup_sort_and_reference_failures_are_typed() {
    let historical = fixture(1, 0);
    let current = fixture(2, 0);
    let historical_source = evidence_source(&historical, false);
    let current_source = evidence_source(&current, false);
    let transport = SelectedTransportEvidence::Baseline(current.transport.clone());
    let authorship = binding(
        AuthorityRole::Authorship,
        historical_source.commitment().clone(),
        None,
        Ed25519Signature::from_bytes([12; 64]),
    );
    let current_binding = binding(
        AuthorityRole::Current,
        current_source.commitment().clone(),
        Some(derive_selected_transport_evidence_digest(&transport).unwrap()),
        Ed25519Signature::from_bytes([13; 64]),
    );
    let prepared = prepare_sender_authority(
        authorship,
        current_binding,
        transport,
        historical_source,
        current_source,
    )
    .unwrap();
    let bundle = prepared.bundle();
    assert_eq!(bundle.evidence.len(), 2);
    let encoded = bundle
        .evidence
        .as_slice()
        .iter()
        .map(|value| encode_canonical_body(&value.commitment).unwrap())
        .collect::<Vec<_>>();
    assert!(encoded[0] < encoded[1]);

    let mut duplicate = bundle.clone();
    let mut duplicate_values = duplicate.evidence.clone().into_inner();
    duplicate_values[1] = duplicate_values[0].clone();
    duplicate.evidence = SenderAuthorityEvidenceSlots::new(duplicate_values).unwrap();
    assert_eq!(
        duplicate.validate_shape().unwrap_err(),
        SenderAuthorityShapeError::InvalidEvidenceOrder
    );

    let mut reversed = bundle.clone();
    let mut reversed_values = reversed.evidence.clone().into_inner();
    reversed_values.swap(0, 1);
    reversed.evidence = SenderAuthorityEvidenceSlots::new(reversed_values).unwrap();
    assert_eq!(
        reversed.validate_shape().unwrap_err(),
        SenderAuthorityShapeError::InvalidEvidenceOrder
    );

    let mut dangling = bundle.clone();
    dangling.roles[0].governance_evidence_ref = 2;
    assert_eq!(
        dangling.validate_shape().unwrap_err(),
        SenderAuthorityShapeError::DanglingEvidenceRef
    );

    assert!(
        SenderAuthorityEvidenceSlots::new(vec![
            bundle.evidence.as_slice()[0].clone(),
            bundle.evidence.as_slice()[1].clone(),
            bundle.evidence.as_slice()[0].clone(),
        ])
        .is_err()
    );
}

#[test]
fn combined_boundaries_and_framed_accounting_need_no_large_allocations() {
    let mut first = synthetic_commitment([20; 32]);
    first.operation_count = 100_000;
    first.aggregate_closure_byte_count = 64 * 1024 * 1024;
    let mut second = synthetic_commitment([21; 32]);
    second.operation_count = 100_000;
    second.aggregate_closure_byte_count = 64 * 1024 * 1024;
    let mut commitments = [first, second];
    commitments.sort_by_key(|value| encode_canonical_body(value).unwrap());

    let transport = SelectedTransportEvidence::Baseline(transport_binding());
    let authorship = binding(
        AuthorityRole::Authorship,
        commitments[0].clone(),
        None,
        Ed25519Signature::from_bytes([14; 64]),
    );
    let current = binding(
        AuthorityRole::Current,
        commitments[1].clone(),
        Some(derive_selected_transport_evidence_digest(&transport).unwrap()),
        Ed25519Signature::from_bytes([15; 64]),
    );
    let bundle = SenderAuthorityBundle {
        version: WireVersion::new(),
        roles: [
            AuthorityRoleSlot {
                version: WireVersion::new(),
                role: AuthorityRole::Authorship,
                binding: authorship,
                governance_evidence_ref: 0,
                selected_transport: None,
            },
            AuthorityRoleSlot {
                version: WireVersion::new(),
                role: AuthorityRole::Current,
                binding: current,
                governance_evidence_ref: 1,
                selected_transport: Some(transport),
            },
        ],
        evidence: SenderAuthorityEvidenceSlots::new(
            commitments
                .into_iter()
                .map(|commitment| SenderAuthorityEvidence {
                    version: WireVersion::new(),
                    commitment,
                    inline_manifest_proof: None,
                })
                .collect(),
        )
        .unwrap(),
    };
    bundle.validate_shape().unwrap();
    assert_eq!(
        bundle
            .evidence
            .as_slice()
            .iter()
            .map(|value| value.commitment.operation_count as usize)
            .sum::<usize>(),
        SENDER_AUTHORITY_COMBINED_OPERATIONS
    );
    assert_eq!(
        bundle
            .evidence
            .as_slice()
            .iter()
            .map(|value| value.commitment.aggregate_closure_byte_count as usize)
            .sum::<usize>(),
        SENDER_AUTHORITY_COMBINED_CLOSURE_BYTES
    );

    let subject_record = fully_framed_subject(&bundle);
    let mut accounting =
        SenderAuthoritySessionAccounting::with_hard_cap(&bundle, subject_record.len()).unwrap();
    accounting.accept_subject_record(&subject_record).unwrap();
    assert_eq!(accounting.framed_bytes(), subject_record.len());
    assert_eq!(
        accounting
            .accept_subject_record(&subject_record)
            .unwrap_err(),
        hub_core::sender_authority::SenderAuthorityAccountingError::InvalidState
    );
    let mut too_small =
        SenderAuthoritySessionAccounting::with_hard_cap(&bundle, subject_record.len() - 1).unwrap();
    assert_eq!(
        too_small
            .accept_subject_record(&subject_record)
            .unwrap_err(),
        hub_core::sender_authority::SenderAuthorityAccountingError::SessionLimit
    );
    assert!(SENDER_AUTHORITY_SESSION_BYTES > subject_record.len());
}

#[test]
fn inline_and_lazy_paged_evidence_sequence_without_retained_page_clones() {
    let inline_fixture = fixture(1, 0);
    let inline_source = evidence_source(&inline_fixture, true);
    let inline_transport = SelectedTransportEvidence::Baseline(inline_fixture.transport.clone());
    let inline = prepare_sender_authority(
        binding(
            AuthorityRole::Authorship,
            inline_source.commitment().clone(),
            None,
            Ed25519Signature::from_bytes([16; 64]),
        ),
        binding(
            AuthorityRole::Current,
            inline_source.commitment().clone(),
            Some(derive_selected_transport_evidence_digest(&inline_transport).unwrap()),
            Ed25519Signature::from_bytes([17; 64]),
        ),
        inline_transport,
        inline_source.clone(),
        inline_source,
    )
    .unwrap();
    assert_eq!(inline.page_plan().page_count(), 0);

    let paged_fixture = fixture(80, 4_000);
    let shared = Arc::clone(&paged_fixture.operations);
    let closure_source = SenderAuthorityClosureSource::from_arc(Arc::clone(&shared));
    let authorship_source = SenderAuthorityEvidenceSource::from_closure_source(
        paged_fixture.manifest.clone(),
        closure_source.clone(),
        None,
    )
    .unwrap();
    let current_source = SenderAuthorityEvidenceSource::from_closure_source(
        paged_fixture.manifest.clone(),
        closure_source.clone(),
        None,
    )
    .unwrap();
    let transport = SelectedTransportEvidence::Baseline(paged_fixture.transport.clone());
    let prepared = prepare_sender_authority(
        binding(
            AuthorityRole::Authorship,
            authorship_source.commitment().clone(),
            None,
            Ed25519Signature::from_bytes([18; 64]),
        ),
        binding(
            AuthorityRole::Current,
            current_source.commitment().clone(),
            Some(derive_selected_transport_evidence_digest(&transport).unwrap()),
            Ed25519Signature::from_bytes([19; 64]),
        ),
        transport,
        authorship_source,
        current_source,
    )
    .unwrap();
    drop(paged_fixture);
    assert!(prepared.page_plan().page_count() > 1);
    assert_eq!(prepared.page_plan().retained_closure_count(), 1);
    assert_eq!(Arc::strong_count(&shared), 2);
    assert!(
        prepared
            .page_plan()
            .shares_closure_source(0, &closure_source)
    );

    let mut sequence = SenderAuthorityPageSequence::new(prepared.bundle()).unwrap();
    let mut accounting = SenderAuthoritySessionAccounting::new(prepared.bundle()).unwrap();
    let subject_record = fully_framed_subject(prepared.bundle());
    accounting.accept_subject_record(&subject_record).unwrap();
    let mut page_count = 0;
    prepared
        .page_plan()
        .for_each_page(|page| {
            assert_eq!(Arc::strong_count(&shared), 2);
            sequence.accept_page(page).unwrap();
            accounting
                .accept_page_record(page, &fully_framed_page(page))
                .unwrap();
            page_count += 1;
        })
        .unwrap();
    assert_eq!(page_count, prepared.page_plan().page_count());
    sequence.accept_eof().unwrap();
    accounting.accept_eof().unwrap();
    assert!(sequence.is_complete());
    assert!(accounting.is_complete());
    assert_eq!(
        sequence.accept_eof().unwrap_err(),
        SenderAuthorityShapeError::InvalidEof
    );
    assert_eq!(
        accounting.accept_eof().unwrap_err(),
        hub_core::sender_authority::SenderAuthorityAccountingError::InvalidState
    );

    let mut omitted = SenderAuthorityPageSequence::new(prepared.bundle()).unwrap();
    assert_eq!(
        omitted.accept_eof().unwrap_err(),
        SenderAuthorityShapeError::InvalidEof
    );
    let mut premature = SenderAuthoritySessionAccounting::new(prepared.bundle()).unwrap();
    premature.accept_subject_record(&subject_record).unwrap();
    assert_eq!(
        premature.accept_eof().unwrap_err(),
        hub_core::sender_authority::SenderAuthorityAccountingError::Shape(
            SenderAuthorityShapeError::InvalidEof
        )
    );
    let mut before_subject = SenderAuthoritySessionAccounting::new(prepared.bundle()).unwrap();
    let mut pages = Vec::new();
    prepared
        .page_plan()
        .for_each_page(|page| pages.push(page.clone()))
        .unwrap();
    let exact_cap = subject_record.len()
        + pages
            .iter()
            .map(|page| fully_framed_page(page).len())
            .sum::<usize>();
    let mut exact =
        SenderAuthoritySessionAccounting::with_hard_cap(prepared.bundle(), exact_cap).unwrap();
    exact.accept_subject_record(&subject_record).unwrap();
    for page in &pages {
        exact
            .accept_page_record(page, &fully_framed_page(page))
            .unwrap();
    }
    exact.accept_eof().unwrap();
    assert_eq!(exact.framed_bytes(), exact_cap);
    let mut one_short =
        SenderAuthoritySessionAccounting::with_hard_cap(prepared.bundle(), exact_cap - 1).unwrap();
    one_short.accept_subject_record(&subject_record).unwrap();
    let mut final_error = None;
    for page in &pages {
        if let Err(error) = one_short.accept_page_record(page, &fully_framed_page(page)) {
            final_error = Some(error);
            break;
        }
    }
    assert_eq!(
        final_error,
        Some(hub_core::sender_authority::SenderAuthorityAccountingError::SessionLimit)
    );
    assert_eq!(
        before_subject
            .accept_page_record(&pages[0], &fully_framed_page(&pages[0]))
            .unwrap_err(),
        hub_core::sender_authority::SenderAuthorityAccountingError::InvalidState
    );
    assert_eq!(
        accounting
            .accept_page_record(&pages[0], &fully_framed_page(&pages[0]))
            .unwrap_err(),
        hub_core::sender_authority::SenderAuthorityAccountingError::InvalidState
    );

    let mut wrong_ref = SenderAuthorityPageSequence::new(prepared.bundle()).unwrap();
    let mut page = pages[0].clone();
    page.governance_evidence_ref += 1;
    assert_eq!(
        wrong_ref.accept_page(&page).unwrap_err(),
        SenderAuthorityShapeError::InvalidPageSequence
    );
    let mut reordered = SenderAuthorityPageSequence::new(prepared.bundle()).unwrap();
    assert_eq!(
        reordered.accept_page(&pages[1]).unwrap_err(),
        SenderAuthorityShapeError::InvalidPageSequence
    );
    let mut duplicated = SenderAuthorityPageSequence::new(prepared.bundle()).unwrap();
    duplicated.accept_page(&pages[0]).unwrap();
    assert_eq!(
        duplicated.accept_page(&pages[0]).unwrap_err(),
        SenderAuthorityShapeError::InvalidPageSequence
    );
    let mut terminal_cursor = pages.last().unwrap().clone();
    terminal_cursor.next_cursor = Some(
        terminal_cursor
            .envelopes
            .as_slice()
            .last()
            .unwrap()
            .unsigned
            .governance_op_id,
    );
    assert_eq!(
        terminal_cursor.validate_shape().unwrap_err(),
        SenderAuthorityShapeError::InvalidPageCursor
    );

    for (index, page) in pages.iter().enumerate() {
        assert!(
            encode_canonical_body(page).unwrap().len()
                <= hub_core::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES
        );
        if !page.complete
            && page.envelopes.len()
                < hub_core::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES
        {
            let mut envelopes = page.envelopes.clone().into_inner();
            envelopes.push(pages[index + 1].envelopes.as_slice()[0].clone());
            let mut larger = page.clone();
            larger.envelopes =
                hub_core::sender_authority::SenderAuthorityPageEnvelopes::new(envelopes).unwrap();
            larger.next_cursor = larger
                .envelopes
                .as_slice()
                .last()
                .map(|value| value.unsigned.governance_op_id);
            assert!(encode_canonical_body(&larger).is_err());
        }
    }

    let mut bad_sequence = SenderAuthorityPageSequence::new(prepared.bundle()).unwrap();
    let mut checked = false;
    prepared
        .page_plan()
        .for_each_page(|page| {
            if checked {
                return;
            }
            let mut bad = page.clone();
            bad.page_index += 1;
            assert_eq!(
                bad_sequence.accept_page(&bad).unwrap_err(),
                SenderAuthorityShapeError::InvalidPageSequence
            );
            let mut bad_cursor = page.clone();
            let mut cursor = bad_cursor.next_cursor.unwrap().into_bytes();
            cursor[0] ^= 0xff;
            bad_cursor.next_cursor = Some(GovernanceOpId::from_bytes(cursor));
            assert_eq!(
                bad_cursor.validate_shape().unwrap_err(),
                SenderAuthorityShapeError::InvalidPageCursor
            );
            checked = true;
        })
        .unwrap();
    assert!(checked);
}

#[derive(Clone)]
struct Fixture {
    manifest: DeviceManifest,
    operations: Arc<[RootGovernanceEnvelope]>,
    transport: TransportBinding,
}

fn fixture(operation_count: usize, payload_bytes: usize) -> Fixture {
    let transport = transport_binding();
    let mut operations = Vec::new();
    let mut parent = None;
    for index in 0..operation_count {
        let parents = parent.into_iter().collect::<Vec<_>>();
        let id_body = GovernanceOpIdBody {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            parents: BoundedVec::new(parents).unwrap(),
            logical_height: index as u64,
            action_kind: GovernanceActionKind::AUTHORIZE,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(
                encode_canonical_body(&DeviceAuthorizedPayload {
                    version: WireVersion::new(),
                    device_id: DEVICE,
                    device_generation: 1,
                    signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
                    encryption_public_key: X25519PublicKey::from_bytes([4; 32]),
                    initial_transport_binding: if payload_bytes == 0 {
                        transport.clone()
                    } else {
                        padded_transport_binding(index)
                    },
                    mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
                })
                .unwrap(),
            )
            .unwrap(),
        };
        let governance_op_id = derive_governance_op_id(&id_body).unwrap();
        operations.push(RootGovernanceEnvelope {
            version: WireVersion::new(),
            unsigned: RootGovernanceUnsigned {
                version: WireVersion::new(),
                governance_op_id,
                id_body,
            },
            root_signature: Ed25519Signature::from_bytes([30; 64]),
        });
        parent = Some(governance_op_id);
    }
    operations.sort_by_key(|value| value.unsigned.governance_op_id);
    let manifest_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: ACCOUNT,
        generation: operation_count as u32,
        governance_heads: GovernanceRefs::new(vec![parent.unwrap()]).unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
            device_id: DEVICE,
            device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([4; 32]),
            transport_binding: transport.clone(),
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
    };
    let manifest = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&manifest_body).unwrap(),
        id_body: manifest_body,
    };
    Fixture {
        manifest,
        operations: operations.into(),
        transport,
    }
}

fn padded_transport_binding(index: usize) -> TransportBinding {
    let direct_addresses = (0..8)
        .map(|hint| {
            BoundedString::new(format!("{index:04}-{hint:02}-{}", "a".repeat(240))).unwrap()
        })
        .collect();
    let relay_urls = (0..4)
        .map(|hint| {
            BoundedString::new(format!(
                "https://{index:04}-{hint:02}.invalid/{}",
                "b".repeat(470)
            ))
            .unwrap()
        })
        .collect();
    TransportBinding {
        version: WireVersion::new(),
        unsigned: TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            device_id: DEVICE,
            device_generation: 1,
            iroh_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(direct_addresses).unwrap(),
            relay_urls: RelayUrls::new(relay_urls).unwrap(),
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

fn evidence_source(fixture: &Fixture, inline: bool) -> SenderAuthorityEvidenceSource {
    let proof = inline.then(|| {
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: fixture.manifest.clone(),
            governance_operations: GovernanceProofOperations::new(fixture.operations.to_vec())
                .unwrap(),
            checkpoint: None,
        };
        ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap()
    });
    SenderAuthorityEvidenceSource::new(
        fixture.manifest.clone(),
        Arc::clone(&fixture.operations),
        proof,
    )
    .unwrap()
}

fn binding(
    role: AuthorityRole,
    commitment: ManifestAuthorityCommitment,
    selected_transport_digest: Option<hub_core::ids::SelectedTransportEvidenceDigest>,
    device_signature: Ed25519Signature,
) -> SenderAuthorityBinding {
    let unsigned = SenderAuthorityBindingUnsigned {
        version: WireVersion::new(),
        role,
        subject: SenderAuthoritySubject::Packet(PacketId::from_bytes([9; 32])),
        signer_device_id: DEVICE,
        signer_device_generation: 1,
        commitment,
        selected_transport_digest,
    };
    SenderAuthorityBinding {
        version: WireVersion::new(),
        binding_id: derive_sender_authority_binding_id(&unsigned).unwrap(),
        unsigned,
        device_signature,
    }
}

fn transport_binding() -> TransportBinding {
    TransportBinding {
        version: WireVersion::new(),
        unsigned: TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            device_id: DEVICE,
            device_generation: 1,
            iroh_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

fn synthetic_commitment(manifest_id: [u8; 32]) -> ManifestAuthorityCommitment {
    ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id: ACCOUNT,
        target_manifest_id: ManifestId::from_bytes(manifest_id),
        target_manifest_generation: 1,
        target_governance_heads: GovernanceRefs::new(vec![GovernanceOpId::from_bytes([8; 32])])
            .unwrap(),
        evidence_set_hash: hub_core::ids::ManifestAuthorityEvidenceSetHash::from_bytes([9; 32]),
        operation_count: 1,
        aggregate_closure_byte_count: 1,
    }
}

fn fully_framed_subject(bundle: &SenderAuthorityBundle) -> Vec<u8> {
    let bundle_body = encode_canonical_body(bundle).unwrap();
    let subject_body = [0xc3; 32];
    let mut record = vec![0xa1; 12];
    record.extend_from_slice(
        &u32::try_from(subject_body.len() + bundle_body.len())
            .unwrap()
            .to_be_bytes(),
    );
    record.extend_from_slice(&subject_body);
    record.extend_from_slice(&bundle_body);
    record
}

fn fully_framed_page(page: &hub_core::sender_authority::SenderAuthorityPage) -> Vec<u8> {
    let body = encode_canonical_body(page).unwrap();
    let mut record = vec![0xb2; 8];
    record.extend_from_slice(&(body.len() as u32).to_be_bytes());
    record.extend_from_slice(&body);
    record
}
