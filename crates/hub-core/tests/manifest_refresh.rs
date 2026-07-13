use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{
        DeviceRevokedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
        RootGovernanceUnsigned, derive_governance_op_id,
    },
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    manifest::{DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned},
    manifest_refresh::{
        ManifestRefreshBody, ManifestRefreshClosureIdBody, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, ManifestRefreshPage, ManifestRefreshPageEnvelopes,
        ManifestRefreshPageUnsigned, ManifestRefreshRequest, ManifestRefreshRequestUnsigned,
        ManifestRefreshShapeError, assemble_manifest_refresh_pages,
        derive_manifest_refresh_closure_id, derive_manifest_refresh_envelope_digest,
        derive_manifest_refresh_evidence_set_hash, derive_manifest_refresh_page_id,
        derive_manifest_refresh_request_id, derive_manifest_refresh_route_hash,
    },
    wire::{
        Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, GovernanceActionKind,
        ManifestRefreshRequestNonce, WireVersion,
    },
};

fn governance_envelope(account: AccountId, marker: u8) -> RootGovernanceEnvelope {
    let payload = DeviceRevokedPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([marker; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
    };
    let id_body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: account,
        parents: GovernanceRefs::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE,
        action_schema_version: 1,
        action_payload: hub_core::bounded::BoundedBytes::new(
            encode_canonical_body(&payload).unwrap(),
        )
        .unwrap(),
    };
    RootGovernanceEnvelope {
        version: WireVersion::new(),
        unsigned: RootGovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        root_signature: Ed25519Signature::from_bytes([marker + 40; 64]),
    }
}

fn route_card(
    account: AccountId,
    device_id: DeviceId,
    endpoint_id: IrohEndpointId,
    manifest_id: ManifestId,
) -> HubCard {
    let binding = TransportBinding {
        version: WireVersion::new(),
        unsigned: TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: account,
            device_id,
            device_generation: 1,
            iroh_endpoint_id: endpoint_id,
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        },
        device_signature: Ed25519Signature::from_bytes([31; 64]),
    };
    HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            version: WireVersion::new(),
            account_id: account,
            rotation_epoch: 0,
            signer_device_id: device_id,
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([32; 32]),
            transport_binding: binding,
            manifest_id,
            manifest_generation: 2,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([33; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([34; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([35; 16]),
        },
        device_signature: Ed25519Signature::from_bytes([36; 64]),
    }
}

fn fixture() -> (ManifestRefreshRequest, Vec<ManifestRefreshPage>) {
    let requester_account = AccountId::from_bytes([1; 32]);
    let responder_account = AccountId::from_bytes([2; 32]);
    let requester_device_id = DeviceId::from_bytes([3; 32]);
    let responder_device_id = DeviceId::from_bytes([4; 32]);
    let initiator_endpoint_id = IrohEndpointId::from_bytes([10; 32]);
    let responder_endpoint_id = IrohEndpointId::from_bytes([11; 32]);
    let target_manifest_id = ManifestId::from_bytes([12; 32]);
    let request_unsigned = ManifestRefreshRequestUnsigned {
        version: WireVersion::new(),
        requester_account,
        requester_device_id,
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([13; 32]),
        initiator_endpoint_id,
        responder_account,
        responder_device_id,
        responder_device_generation: 1,
        responder_endpoint_id,
        request_nonce: ManifestRefreshRequestNonce::from_bytes([14; 32]),
        limit: 1,
    };
    let request = ManifestRefreshRequest {
        version: WireVersion::new(),
        request_id: derive_manifest_refresh_request_id(&request_unsigned).unwrap(),
        unsigned: request_unsigned,
        requester_signature: Ed25519Signature::from_bytes([15; 64]),
    };

    let mut envelopes = vec![
        governance_envelope(responder_account, 20),
        governance_envelope(responder_account, 21),
    ];
    envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
    let target_governance_heads = GovernanceRefs::new(
        envelopes
            .iter()
            .map(|envelope| envelope.unsigned.governance_op_id)
            .collect(),
    )
    .unwrap();
    let card = route_card(
        responder_account,
        responder_device_id,
        responder_endpoint_id,
        target_manifest_id,
    );
    let entries = envelopes
        .iter()
        .map(|envelope| ManifestRefreshEvidenceEntry {
            governance_op_id: envelope.unsigned.governance_op_id,
            envelope_digest: derive_manifest_refresh_envelope_digest(envelope).unwrap(),
        })
        .collect();
    let evidence = ManifestRefreshEvidenceSetHashBody::new(responder_account, entries).unwrap();
    let closure = ManifestRefreshClosureIdBody {
        version: WireVersion::new(),
        responder_account,
        target_manifest_id,
        target_governance_heads: target_governance_heads.clone(),
        evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence).unwrap(),
        route_hash: derive_manifest_refresh_route_hash(&card).unwrap(),
        record_count: 2,
    };
    let closure_id = derive_manifest_refresh_closure_id(&closure).unwrap();

    let pages = envelopes
        .into_iter()
        .enumerate()
        .map(|(index, envelope)| {
            let complete = index == 1;
            let cursor = (!complete).then_some(envelope.unsigned.governance_op_id);
            let unsigned = ManifestRefreshPageUnsigned {
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                requester_account,
                responder_account,
                target_manifest_id,
                target_governance_heads: target_governance_heads.clone(),
                responder_device_id,
                responder_device_generation: 1,
                initiator_endpoint_id,
                responder_endpoint_id,
                closure_id,
                page_index: u32::try_from(index).unwrap(),
                envelopes: ManifestRefreshPageEnvelopes::new(vec![envelope]).unwrap(),
                next_cursor: cursor,
                complete,
                route_card: complete.then_some(card.clone()),
            };
            ManifestRefreshPage {
                version: WireVersion::new(),
                page_id: derive_manifest_refresh_page_id(&unsigned).unwrap(),
                unsigned,
                responder_signature: Ed25519Signature::from_bytes([40 + index as u8; 64]),
            }
        })
        .collect();
    (request, pages)
}

#[test]
fn request_and_pages_round_trip_and_assemble_exact_closure() {
    let (request, pages) = fixture();
    assert_eq!(
        request.request_id.as_bytes(),
        &[
            0xd0, 0x92, 0xa9, 0xb5, 0x0d, 0xec, 0x0e, 0xf6, 0x35, 0xb2, 0x7a, 0x8e, 0xb9, 0xec,
            0x9c, 0xdb, 0xa7, 0x57, 0xa1, 0x97, 0xe4, 0x6d, 0x9e, 0x2f, 0x4d, 0xa3, 0xf6, 0xa6,
            0x47, 0xc7, 0x7a, 0x4d,
        ]
    );
    assert_eq!(
        pages[0].unsigned.closure_id.as_bytes(),
        &[
            0x33, 0x3e, 0x5b, 0x24, 0xfc, 0x41, 0x91, 0xdb, 0x9e, 0x55, 0x58, 0x39, 0xf5, 0xde,
            0x82, 0xcf, 0xb5, 0x74, 0x38, 0x84, 0xbc, 0x8a, 0xdb, 0x17, 0x92, 0xf2, 0x56, 0x94,
            0xee, 0xb3, 0xa5, 0x41,
        ]
    );
    assert_eq!(
        pages[0].page_id.as_bytes(),
        &[
            0x58, 0x6c, 0x63, 0xaf, 0x50, 0x30, 0xa3, 0x6d, 0x30, 0x64, 0xcd, 0x1b, 0x74, 0x64,
            0xf4, 0xde, 0xf9, 0x76, 0x18, 0x9a, 0x8d, 0x60, 0xad, 0x3a, 0x82, 0x47, 0x8e, 0x24,
            0xf3, 0xa5, 0x08, 0x5f,
        ]
    );
    assert_eq!(
        pages[1].page_id.as_bytes(),
        &[
            0xf8, 0xa0, 0xb7, 0x77, 0x84, 0xb4, 0xeb, 0x7a, 0x61, 0xfd, 0xcb, 0x36, 0xc5, 0x4c,
            0x41, 0x5c, 0xbb, 0x2e, 0x1d, 0x33, 0x75, 0x6c, 0x4f, 0x50, 0x9f, 0x9b, 0x4b, 0x13,
            0xd6, 0x13, 0xc9, 0xa9,
        ]
    );
    let request_body = ManifestRefreshBody::from_request(&request).unwrap();
    let request_bytes = encode_canonical_body(&request_body).unwrap();
    assert_eq!(
        decode_canonical_body::<ManifestRefreshBody>(&request_bytes)
            .unwrap()
            .decode_request()
            .unwrap(),
        request
    );

    for page in &pages {
        let body = ManifestRefreshBody::from_page(page).unwrap();
        let bytes = encode_canonical_body(&body).unwrap();
        assert_eq!(
            decode_canonical_body::<ManifestRefreshBody>(&bytes)
                .unwrap()
                .decode_page()
                .unwrap(),
            *page
        );
    }

    let assembled = assemble_manifest_refresh_pages(&request, &pages).unwrap();
    assert_eq!(
        assembled.closure.evidence_set_hash.as_bytes(),
        &[
            0x4d, 0x58, 0xae, 0x88, 0x4a, 0x8b, 0xea, 0x65, 0x5e, 0xba, 0xc7, 0xba, 0xee, 0x34,
            0x8a, 0x48, 0xe0, 0x5d, 0x3d, 0xad, 0x54, 0x4c, 0xd0, 0x53, 0xe7, 0x14, 0x9b, 0x81,
            0x0b, 0x04, 0xeb, 0x8d,
        ]
    );
    assert_eq!(
        assembled.closure.route_hash.as_bytes(),
        &[
            0x49, 0xf4, 0x18, 0xb4, 0x90, 0x35, 0xaf, 0xa2, 0xd3, 0x10, 0x72, 0x62, 0x48, 0x66,
            0x40, 0x31, 0xd7, 0x53, 0xe0, 0x9f, 0x13, 0x7d, 0xd8, 0xe2, 0x04, 0xd8, 0x4f, 0x94,
            0x25, 0x45, 0xf1, 0x97,
        ]
    );
    assert_eq!(assembled.envelopes.len(), 2);
    assert_eq!(assembled.closure.record_count, 2);
    assert_eq!(
        assembled.route_card,
        pages[1].unsigned.route_card.clone().unwrap()
    );
}

#[test]
fn assembly_rejects_reordering_and_route_tamper() {
    let (request, pages) = fixture();
    let mut reordered = pages.clone();
    reordered.swap(0, 1);
    assert_eq!(
        assemble_manifest_refresh_pages(&request, &reordered),
        Err(ManifestRefreshShapeError::InvalidPagination)
    );

    let mut tampered = pages;
    let card = tampered[1].unsigned.route_card.as_mut().unwrap();
    card.unsigned.rotation_epoch += 1;
    tampered[1].page_id = derive_manifest_refresh_page_id(&tampered[1].unsigned).unwrap();
    assert_eq!(
        assemble_manifest_refresh_pages(&request, &tampered),
        Err(ManifestRefreshShapeError::InvalidClosure)
    );
}

#[test]
fn assembly_rejects_target_head_missing_from_closure() {
    let (request, mut pages) = fixture();
    let missing = hub_core::ids::GovernanceOpId::from_bytes([99; 32]);
    let heads = GovernanceRefs::new(vec![missing]).unwrap();
    for page in &mut pages {
        page.unsigned.target_governance_heads = heads.clone();
        page.page_id = derive_manifest_refresh_page_id(&page.unsigned).unwrap();
    }
    assert_eq!(
        assemble_manifest_refresh_pages(&request, &pages),
        Err(ManifestRefreshShapeError::InvalidClosure)
    );
}

#[test]
fn assembly_rejects_unreachable_extra_governance_operation() {
    let (request, mut pages) = fixture();
    let target = pages[1].unsigned.envelopes.as_slice()[0]
        .unsigned
        .governance_op_id;
    let heads = GovernanceRefs::new(vec![target]).unwrap();
    let envelopes = pages
        .iter()
        .flat_map(|page| page.unsigned.envelopes.as_slice().iter())
        .cloned()
        .collect::<Vec<_>>();
    let evidence = ManifestRefreshEvidenceSetHashBody::new(
        request.unsigned.responder_account,
        envelopes
            .iter()
            .map(|envelope| ManifestRefreshEvidenceEntry {
                governance_op_id: envelope.unsigned.governance_op_id,
                envelope_digest: derive_manifest_refresh_envelope_digest(envelope).unwrap(),
            })
            .collect(),
    )
    .unwrap();
    let route_card = pages[1].unsigned.route_card.clone().unwrap();
    let closure = ManifestRefreshClosureIdBody {
        version: WireVersion::new(),
        responder_account: request.unsigned.responder_account,
        target_manifest_id: pages[0].unsigned.target_manifest_id,
        target_governance_heads: heads.clone(),
        evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence).unwrap(),
        route_hash: derive_manifest_refresh_route_hash(&route_card).unwrap(),
        record_count: 2,
    };
    let closure_id = derive_manifest_refresh_closure_id(&closure).unwrap();
    for page in &mut pages {
        page.unsigned.target_governance_heads = heads.clone();
        page.unsigned.closure_id = closure_id;
        page.page_id = derive_manifest_refresh_page_id(&page.unsigned).unwrap();
    }
    assert_eq!(
        assemble_manifest_refresh_pages(&request, &pages),
        Err(ManifestRefreshShapeError::InvalidClosure)
    );
}

#[test]
fn request_rejects_zero_sentinels() {
    let (request, _) = fixture();
    let mut zero_nonce = request.unsigned.clone();
    zero_nonce.request_nonce = ManifestRefreshRequestNonce::from_bytes([0; 32]);
    assert_eq!(
        zero_nonce.validate_shape(),
        Err(ManifestRefreshShapeError::InvalidRequest)
    );
    let mut zero_account = request.unsigned;
    zero_account.requester_account = AccountId::from_bytes([0; 32]);
    assert_eq!(
        zero_account.validate_shape(),
        Err(ManifestRefreshShapeError::InvalidRequest)
    );
}

#[test]
fn same_account_refresh_requires_distinct_device_selector() {
    let (request, _) = fixture();
    let mut same_account = request.unsigned;
    same_account.requester_account = same_account.responder_account;
    assert!(same_account.validate_shape().is_ok());
    same_account.requester_device_id = same_account.responder_device_id;
    same_account.requester_device_generation = same_account.responder_device_generation;
    assert_eq!(
        same_account.validate_shape(),
        Err(ManifestRefreshShapeError::InvalidRequest)
    );
}
