#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    device_catalog::{
        CatalogEntry, CatalogHubCardHash, CatalogHubCardRef, CatalogIdBody, CatalogPage,
        CatalogPageUnsigned, CatalogRequest, CatalogRequestUnsigned, DeviceCatalogBody,
        MAX_CATALOG_HUB_CARD_BYTES, MAX_CATALOG_HUB_CARDS, MAX_CATALOG_PAGE_HUB_CARDS,
        MAX_CATALOG_SELECTED_BODY_BYTES, MAX_DEVICE_CATALOG_WIRE_BODY_BYTES, PeerGovernanceSummary,
        assemble_catalog_peer_governance_summaries, derive_catalog_hub_card_ref, derive_catalog_id,
        derive_catalog_page_id, derive_catalog_request_id,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{DocumentIdBody, GovernanceRefs, ScopeIdBody, derive_scope_id},
    hub_card::{HubCard, HubCardUnsigned},
    ids::{
        AccountId, CatalogPageId, CatalogRequestId, DeviceId, IrohEndpointId,
        ManifestAuthorityEvidenceSetHash, ManifestId, PeerGovernanceEvidenceSetHash,
    },
    manifest_authority::{
        ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
        ManifestAuthorityCommitment, ManifestAuthoritySubject,
        derive_manifest_authority_binding_id,
    },
    message::MessageType,
    wire::{
        CatalogRequestNonce, DocumentKind, Ed25519PublicKey, Ed25519Signature,
        SyncDocumentDescriptorKind, WireVersion,
    },
};

fn descriptors(account: AccountId) -> Vec<SyncDocumentDescriptor> {
    let scope = derive_scope_id(&ScopeIdBody::account(account)).unwrap();
    let mut values = [0_u32, 2]
        .into_iter()
        .map(|partition| {
            SyncDocumentDescriptor::account(DocumentIdBody {
                version: WireVersion::new(),
                scope_id: scope,
                document_kind: if partition == 0 {
                    DocumentKind::ACCOUNT_CORE
                } else {
                    DocumentKind::NOTE
                },
                partition,
                generation: 1,
            })
        })
        .collect::<Vec<_>>();
    values.sort_by_key(|value| value.derive_document_id().unwrap());
    values
}

fn entries(account: AccountId) -> Vec<CatalogEntry> {
    descriptors(account)
        .into_iter()
        .enumerate()
        .map(|(index, descriptor)| CatalogEntry {
            version: WireVersion::new(),
            document_id: descriptor.derive_document_id().unwrap(),
            descriptor,
            heads: SyncHeads::new(vec![[index as u8 + 1; 32]]).unwrap(),
        })
        .collect()
}

fn summary() -> PeerGovernanceSummary {
    PeerGovernanceSummary {
        version: WireVersion::new(),
        peer_account: AccountId::from_bytes([9; 32]),
        target_manifest_id: Some(ManifestId::from_bytes([13; 32])),
        target_governance_op_ids: GovernanceRefs::new(vec![
            hub_core::ids::GovernanceOpId::from_bytes([14; 32]),
        ])
        .unwrap(),
        evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([8; 32]),
        record_count: 2,
        canonical_bytes: 200,
    }
}

fn hub_card(account_marker: u8) -> HubCard {
    let account_id = AccountId::from_bytes([account_marker; 32]);
    let device_id = DeviceId::from_bytes([account_marker.wrapping_add(1); 32]);
    HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            rotation_epoch: 1,
            signer_device_id: device_id,
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([account_marker; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([account_marker.wrapping_add(2); 32]),
            route: None,
            manifest_id: ManifestId::from_bytes([account_marker.wrapping_add(3); 32]),
            manifest_generation: 1,
            inline_manifest_proof: None,
        },
        device_signature: Ed25519Signature::from_bytes([account_marker.wrapping_add(6); 64]),
    }
}

#[test]
fn peer_governance_targets_are_consistent_and_aggregate_bounded() {
    let mut missing_manifest = summary();
    missing_manifest.target_manifest_id = None;
    assert!(encode_canonical_body(&missing_manifest).is_err());

    let mut unsorted = summary();
    unsorted.target_governance_op_ids = GovernanceRefs::new(vec![
        hub_core::ids::GovernanceOpId::from_bytes([2; 32]),
        hub_core::ids::GovernanceOpId::from_bytes([1; 32]),
    ])
    .unwrap();
    assert!(encode_canonical_body(&unsorted).is_err());

    let mut too_many_records = summary();
    too_many_records.record_count =
        u64::try_from(hub_core::peer_governance::MAX_PEER_GOVERNANCE_RECORDS).unwrap() + 1;
    assert!(encode_canonical_body(&too_many_records).is_err());

    let self_account = summary().peer_account;
    let self_summary = CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: self_account,
        entries: BoundedVec::new(Vec::new()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: BoundedVec::new(vec![summary()]).unwrap(),
    };
    assert!(encode_canonical_body(&self_summary).is_err());

    let heads = (0_u8..32)
        .map(|value| hub_core::ids::GovernanceOpId::from_bytes([value + 1; 32]))
        .collect::<Vec<_>>();
    let summaries = (0_u16..129)
        .map(|index| {
            let mut peer = [0_u8; 32];
            peer[..2].copy_from_slice(&index.to_be_bytes());
            PeerGovernanceSummary {
                version: WireVersion::new(),
                peer_account: AccountId::from_bytes(peer),
                target_manifest_id: Some(ManifestId::from_bytes([15; 32])),
                target_governance_op_ids: GovernanceRefs::new(heads.clone()).unwrap(),
                evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([16; 32]),
                record_count: 1,
                canonical_bytes: 1,
            }
        })
        .collect::<Vec<_>>();
    let allowed = CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([17; 32]),
        entries: BoundedVec::new(Vec::new()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: BoundedVec::new(summaries[..128].to_vec()).unwrap(),
    };
    assert!(encode_canonical_body(&allowed).is_ok());
    let exceeded = CatalogIdBody {
        peer_governance_summaries: BoundedVec::new(summaries).unwrap(),
        ..allowed
    };
    assert!(encode_canonical_body(&exceeded).is_err());
}

fn request() -> CatalogRequest {
    let unsigned = CatalogRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        requester_device_id: DeviceId::from_bytes([2; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([3; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
        request_nonce: CatalogRequestNonce::from_bytes([6; 32]),
        limit: 2,
    };
    CatalogRequest {
        version: WireVersion::new(),
        request_id: derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

fn page(request: &CatalogRequest, complete: bool) -> CatalogPage {
    let values = entries(request.unsigned.account_id);
    let catalog_body = CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: request.unsigned.account_id,
        entries: BoundedVec::new(values.clone()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: BoundedVec::new(vec![summary()]).unwrap(),
    };
    let unsigned = CatalogPageUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request.request_id,
        request_nonce: request.unsigned.request_nonce,
        account_id: request.unsigned.account_id,
        responder_device_id: DeviceId::from_bytes([10; 32]),
        responder_device_generation: 1,
        responder_manifest_id: ManifestId::from_bytes([11; 32]),
        initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
        responder_endpoint_id: request.unsigned.responder_endpoint_id,
        catalog_id: derive_catalog_id(&catalog_body).unwrap(),
        page_index: 0,
        entries: BoundedVec::new(values.clone()).unwrap(),
        manifests: BoundedVec::new(Vec::new()).unwrap(),
        hub_cards: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: BoundedVec::new(vec![summary()]).unwrap(),
        next_cursor: (!complete).then(|| values.last().unwrap().document_id),
        next_manifest_cursor: None,
        next_hub_card_cursor: None,
        complete,
    };
    CatalogPage {
        version: WireVersion::new(),
        page_id: derive_catalog_page_id(&unsigned).unwrap(),
        unsigned,
        responder_signature: Ed25519Signature::from_bytes([12; 64]),
    }
}

#[test]
fn an_unknown_document_kind_with_an_account_body_is_unknown_not_a_catalog_entry() {
    let request = request();
    let page = page(&request, true);
    assert_eq!(
        decode_canonical_body::<CatalogPage>(&encode_canonical_body(&page).unwrap()).unwrap(),
        page
    );

    let mut unknown = page;
    let mut entries = unknown.unsigned.entries.as_slice().to_vec();
    entries[0].descriptor.descriptor_kind = SyncDocumentDescriptorKind::from_code(3).unwrap();
    unknown.unsigned.entries = BoundedVec::new(entries).unwrap();
    assert!(matches!(
        decode_canonical_body::<CatalogPage>(&postcard::to_allocvec(&unknown).unwrap()),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));
}

#[test]
fn leading_summary_pages_are_globally_ordered_bounded_and_cursor_free() {
    fn value(index: u16, targets: usize) -> PeerGovernanceSummary {
        let mut value = summary();
        let mut peer = [0x80; 32];
        peer[..2].copy_from_slice(&index.to_be_bytes());
        value.peer_account = AccountId::from_bytes(peer);
        value.target_governance_op_ids = GovernanceRefs::new(
            (1..=targets)
                .map(|id| hub_core::ids::GovernanceOpId::from_bytes([id as u8; 32]))
                .collect(),
        )
        .unwrap();
        value
    }
    fn sequence(chunks: Vec<Vec<PeerGovernanceSummary>>) -> (CatalogRequest, Vec<CatalogPage>) {
        let request = request();
        let count = chunks.len();
        let pages = chunks
            .into_iter()
            .enumerate()
            .map(|(index, chunk)| {
                let mut result = page(&request, true);
                result.unsigned.entries = BoundedVec::new(vec![]).unwrap();
                result.unsigned.peer_governance_summaries = BoundedVec::new(chunk).unwrap();
                result.unsigned.page_index = index as u32;
                result.unsigned.complete = index + 1 == count;
                result.unsigned.next_cursor = None;
                result.page_id = derive_catalog_page_id(&result.unsigned).unwrap();
                result
            })
            .collect();
        (request, pages)
    }
    let (request, pages) = sequence(vec![vec![value(1, 1)], vec![value(2, 1)]]);
    let result =
        assemble_catalog_peer_governance_summaries(request.unsigned.account_id, &pages).unwrap();
    assert_eq!(result.len(), 2);
    for page in &pages {
        let bytes = encode_canonical_body(page).unwrap();
        assert_eq!(decode_canonical_body::<CatalogPage>(&bytes).unwrap(), *page);
    }
    for duplicate_or_reversed in [value(1, 1), value(0, 1)] {
        let mut damaged = pages.clone();
        damaged[1].unsigned.peer_governance_summaries =
            BoundedVec::new(vec![duplicate_or_reversed]).unwrap();
        assert!(
            assemble_catalog_peer_governance_summaries(request.unsigned.account_id, &damaged)
                .is_err()
        );
    }
    let mut interleaved = pages.clone();
    let data = page(&request, false);
    interleaved[0].unsigned.entries = data.unsigned.entries;
    interleaved[0].unsigned.next_cursor = data.unsigned.next_cursor;
    assert!(
        assemble_catalog_peer_governance_summaries(request.unsigned.account_id, &interleaved)
            .is_err()
    );
    let mut empty = pages.clone();
    empty[0].unsigned.peer_governance_summaries = BoundedVec::new(vec![]).unwrap();
    assert!(
        assemble_catalog_peer_governance_summaries(request.unsigned.account_id, &empty).is_err()
    );
    let mut cursor = pages.clone();
    cursor[0].unsigned.next_cursor = Some(hub_core::ids::DocumentId::from_bytes([9; 32]));
    assert!(
        assemble_catalog_peer_governance_summaries(request.unsigned.account_id, &cursor).is_err()
    );
    // Missing-target summaries isolate the peer bound from the independent
    // aggregate target bound. Each page remains byte bounded.
    let excess_peers = (0..=hub_core::device_catalog::MAX_CATALOG_PEERS)
        .map(|index| {
            let mut summary = value(u16::try_from(index).unwrap(), 0);
            summary.target_manifest_id = None;
            summary.validate_shape().unwrap();
            summary
        })
        .collect::<Vec<_>>();
    let (_, excess_peers) = sequence(
        excess_peers
            .chunks(256)
            .map(|chunk| chunk.to_vec())
            .collect(),
    );
    let mut exact_peers = excess_peers[..excess_peers.len() - 1].to_vec();
    let last = exact_peers.last_mut().unwrap();
    last.unsigned.complete = true;
    last.page_id = derive_catalog_page_id(&last.unsigned).unwrap();
    assert_eq!(
        assemble_catalog_peer_governance_summaries(request.unsigned.account_id, &exact_peers)
            .unwrap()
            .len(),
        hub_core::device_catalog::MAX_CATALOG_PEERS
    );
    assert!(matches!(
        assemble_catalog_peer_governance_summaries(request.unsigned.account_id, &excess_peers),
        Err(hub_core::device_catalog::DeviceCatalogShapeError::InvalidCatalog)
    ));
    let (_, excess_targets) = sequence(vec![
        (0..64).map(|index| value(index, 32)).collect(),
        (64..129).map(|index| value(index, 32)).collect(),
    ]);
    assert!(
        assemble_catalog_peer_governance_summaries(request.unsigned.account_id, &excess_targets)
            .is_err()
    );
}

fn authority(request: &CatalogRequest) -> ManifestAuthorityCarrier {
    let unsigned = ManifestAuthorityBindingUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: ManifestAuthoritySubject::Catalog(request.request_id),
        signer_device_id: request.unsigned.requester_device_id,
        signer_device_generation: request.unsigned.requester_device_generation,
        commitment: ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: request.unsigned.account_id,
            target_manifest_id: request.unsigned.requester_manifest_id,
            target_manifest_generation: 1,
            target_governance_heads: GovernanceRefs::new(vec![
                hub_core::ids::GovernanceOpId::from_bytes([31; 32]),
            ])
            .unwrap(),
            evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([32; 32]),
            operation_count: 1,
            aggregate_closure_byte_count: 1,
        },
    };
    ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding: ManifestAuthorityBinding {
            version: WireVersion::new(),
            binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([33; 64]),
        },
        inline_manifest_proof: None,
    }
}

fn refresh_authority_binding_id(authority: &mut ManifestAuthorityCarrier) {
    authority.binding.binding_id =
        derive_manifest_authority_binding_id(&authority.binding.unsigned).unwrap();
}

fn assert_request_authority_rejected(
    request: &CatalogRequest,
    manifest_authority: ManifestAuthorityCarrier,
) {
    assert!(DeviceCatalogBody::from_request(request, manifest_authority.clone()).is_err());
    let mut body = DeviceCatalogBody::from_request(request, authority(request)).unwrap();
    body.manifest_authority = Some(manifest_authority);
    assert!(body.decode_request().is_err());
}

#[test]
fn request_and_page_round_trip_inside_typed_carriers() {
    let request = request();
    let authority = authority(&request);
    let request_body = DeviceCatalogBody::from_request(&request, authority.clone()).unwrap();
    let bytes = encode_canonical_body(&request_body).unwrap();
    assert_eq!(
        hub_core::limits::max_body_bytes(MessageType::DeviceCatalog),
        MAX_DEVICE_CATALOG_WIRE_BODY_BYTES
    );
    assert_eq!(
        MAX_DEVICE_CATALOG_WIRE_BODY_BYTES,
        MAX_CATALOG_SELECTED_BODY_BYTES
            + hub_core::limits::MANIFEST_AUTHORITY_CARRIER_BODY_BYTES
            + 128
            + hub_core::device_catalog::DEVICE_CATALOG_EXTENSION_BYTES
    );
    assert!(bytes.len() <= MAX_DEVICE_CATALOG_WIRE_BODY_BYTES);
    let decoded = decode_canonical_body::<DeviceCatalogBody>(&bytes).unwrap();
    assert_eq!(decoded.decode_request().unwrap(), request);

    let carrierless = DeviceCatalogBody {
        manifest_authority: None,
        ..request_body.clone()
    };
    assert!(encode_canonical_body(&carrierless).is_err());
    let mut malformed_authority = authority.clone();
    malformed_authority.binding.binding_id =
        hub_core::ids::ManifestAuthorityBindingId::from_bytes([34; 32]);
    assert!(DeviceCatalogBody::from_request(&request, malformed_authority).is_err());

    let page = page(&request, true);
    let page_body = DeviceCatalogBody::from_page(&page).unwrap();
    let bytes = encode_canonical_body(&page_body).unwrap();
    assert_eq!(
        decode_canonical_body::<DeviceCatalogBody>(&bytes)
            .unwrap()
            .decode_page()
            .unwrap(),
        page
    );
    let page_with_authority = DeviceCatalogBody {
        manifest_authority: Some(authority),
        ..page_body
    };
    assert!(encode_canonical_body(&page_with_authority).is_err());
}

#[test]
fn request_authority_cross_binds_catalog_request() {
    let request = request();

    let mut manifest_authority = authority(&request);
    manifest_authority.binding.unsigned.subject =
        ManifestAuthoritySubject::Catalog(CatalogRequestId::from_bytes([40; 32]));
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);

    let mut manifest_authority = authority(&request);
    manifest_authority.binding.unsigned.signer_device_id = DeviceId::from_bytes([41; 32]);
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);

    let mut manifest_authority = authority(&request);
    manifest_authority.binding.unsigned.signer_device_generation = 2;
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);

    let mut manifest_authority = authority(&request);
    manifest_authority.binding.unsigned.commitment.account_id = AccountId::from_bytes([42; 32]);
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);

    let mut manifest_authority = authority(&request);
    manifest_authority
        .binding
        .unsigned
        .commitment
        .target_manifest_id = ManifestId::from_bytes([43; 32]);
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);
}

#[test]
fn identifiers_cursor_and_order_fail_closed() {
    let request = request();
    let mut summary_only = page(&request, false);
    summary_only.unsigned.entries = BoundedVec::new(Vec::new()).unwrap();
    summary_only.unsigned.next_cursor = None;
    summary_only.page_id = derive_catalog_page_id(&summary_only.unsigned).unwrap();
    assert!(encode_canonical_body(&summary_only).is_ok());

    let mut wrong_request = request.clone();
    wrong_request.request_id = CatalogRequestId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&wrong_request).is_err());

    let mut wrong_page = page(&request, false);
    wrong_page.unsigned.next_cursor = None;
    wrong_page.page_id = CatalogPageId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&wrong_page).is_err());

    let mut wrong_page = page(&request, true);
    let mut reversed = entries(request.unsigned.account_id);
    reversed.reverse();
    wrong_page.unsigned.entries = BoundedVec::new(reversed).unwrap();
    wrong_page.page_id = CatalogPageId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&wrong_page).is_err());
}

#[test]
fn hub_card_refs_and_pages_are_bounded_canonical_and_exclusive() {
    // The wire allowance stays fixed whatever the friend count; later exchanges carry the rest.
    assert_eq!(MAX_CATALOG_HUB_CARDS, 4_096);
    assert_eq!(
        hub_core::device_catalog::CATALOG_HUB_CARDS_PER_EXCHANGE,
        512
    );
    assert_eq!(MAX_CATALOG_PAGE_HUB_CARDS, 256);
    assert_eq!(MAX_CATALOG_HUB_CARD_BYTES, 8 * 1024 * 1024);

    let first = hub_card(30);
    let second = hub_card(31);
    let first_ref = derive_catalog_hub_card_ref(&first).unwrap();
    let second_ref = derive_catalog_hub_card_ref(&second).unwrap();
    let first_bytes = encode_canonical_body(&first).unwrap();
    assert_eq!(first_ref.account_id, first.unsigned.account_id);
    assert_eq!(
        first_ref.card_hash.as_bytes(),
        &blake3::derive_key("hub.device-catalog-hub-card-hash.v1", &first_bytes)
    );

    let request = request();
    let mut cards_page = page(&request, true).unsigned;
    cards_page.entries = BoundedVec::new(Vec::new()).unwrap();
    cards_page.hub_cards = BoundedVec::new(vec![first.clone(), second.clone()]).unwrap();
    assert!(cards_page.validate_shape().is_ok());

    cards_page.complete = false;
    cards_page.next_hub_card_cursor = Some(second_ref);
    assert!(cards_page.validate_shape().is_ok());

    let mut missing_cursor = cards_page.clone();
    missing_cursor.next_hub_card_cursor = None;
    assert!(missing_cursor.validate_shape().is_err());

    let mut reversed = cards_page.clone();
    reversed.hub_cards = BoundedVec::new(vec![second, first.clone()]).unwrap();
    reversed.next_hub_card_cursor = Some(first_ref);
    assert!(reversed.validate_shape().is_err());

    let mut mixed = cards_page;
    mixed.entries = BoundedVec::new(entries(request.unsigned.account_id)).unwrap();
    assert!(mixed.validate_shape().is_err());

    let own_card = hub_card(request.unsigned.account_id.as_bytes()[0]);
    let mut own_page = page(&request, true).unsigned;
    own_page.entries = BoundedVec::new(Vec::new()).unwrap();
    own_page.hub_cards = BoundedVec::new(vec![own_card]).unwrap();
    assert!(own_page.validate_shape().is_err());

    let refs = (0_u16..MAX_CATALOG_HUB_CARDS as u16)
        .map(|index| {
            let mut account = [0_u8; 32];
            account[..2].copy_from_slice(&index.to_be_bytes());
            let mut hash = [0_u8; 32];
            hash[..2].copy_from_slice(&index.to_be_bytes());
            hash[31] = 1;
            CatalogHubCardRef {
                account_id: AccountId::from_bytes(account),
                card_hash: CatalogHubCardHash::from_bytes(hash),
            }
        })
        .collect::<Vec<_>>();
    let catalog = CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([255; 32]),
        entries: BoundedVec::new(Vec::new()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(refs.clone()).unwrap(),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
    };
    assert!(encode_canonical_body(&catalog).is_ok());

    let mut duplicate = catalog.clone();
    duplicate.hub_card_refs = BoundedVec::new(vec![first_ref, first_ref]).unwrap();
    assert!(encode_canonical_body(&duplicate).is_err());

    let mut duplicate_account = catalog.clone();
    duplicate_account.hub_card_refs = BoundedVec::new(vec![
        first_ref,
        CatalogHubCardRef {
            account_id: first_ref.account_id,
            card_hash: CatalogHubCardHash::from_bytes([255; 32]),
        },
    ])
    .unwrap();
    assert!(encode_canonical_body(&duplicate_account).is_err());

    let mut zero_hash = catalog;
    zero_hash.hub_card_refs = BoundedVec::new(vec![CatalogHubCardRef {
        account_id: first_ref.account_id,
        card_hash: CatalogHubCardHash::from_bytes([0; 32]),
    }])
    .unwrap();
    assert!(encode_canonical_body(&zero_hash).is_err());

    assert!(
        BoundedVec::<CatalogHubCardRef, MAX_CATALOG_HUB_CARDS>::new(
            refs.into_iter().chain(std::iter::once(first_ref)).collect()
        )
        .is_err()
    );
    assert!(BoundedVec::<HubCard, MAX_CATALOG_PAGE_HUB_CARDS>::new(vec![first; 257]).is_err());
}

#[test]
fn maximum_catalog_head_set_fits_catalog_id_body_bound() {
    let account_id = AccountId::from_bytes([21; 32]);
    let scope = derive_scope_id(&ScopeIdBody::account(account_id)).unwrap();
    let heads = (0_u16..1024)
        .map(|value| {
            let mut head = [0_u8; 32];
            head[..2].copy_from_slice(&value.to_be_bytes());
            head
        })
        .collect::<Vec<_>>();
    // 960 maximum-head entries (1,024 heads each, never a realistic document) fit the 32 MiB byte
    // guard; widened catalog counts still obey it.
    let entry_count = u32::try_from(hub_core::device_catalog::MAX_CATALOG_ENTRIES).unwrap();
    let entry = |partition| {
        let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
            version: WireVersion::new(),
            scope_id: scope,
            document_kind: DocumentKind::NOTE,
            partition,
            generation: 1,
        });
        CatalogEntry {
            version: WireVersion::new(),
            document_id: descriptor.derive_document_id().unwrap(),
            descriptor,
            heads: SyncHeads::new(heads.clone()).unwrap(),
        }
    };
    let mut entries = (0_u32..960).map(entry).collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.document_id);
    let mut body = CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        entries: BoundedVec::new(entries).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
    };
    let encoded = encode_canonical_body(&body).unwrap();
    assert!(encoded.len() <= hub_core::device_catalog::MAX_CATALOG_ID_BODY_BYTES);
    derive_catalog_id(&body).unwrap();
    drop(encoded);
    let mut entries = body.entries.into_inner();
    entries.extend((960..entry_count).map(entry));
    entries.sort_by_key(|entry| entry.document_id);
    body.entries = BoundedVec::new(entries).unwrap();
    assert!(matches!(
        encode_canonical_body(&body),
        Err(hub_core::codec::CanonicalWireError::BodyTooLarge { max, actual, .. })
            if max == hub_core::device_catalog::MAX_CATALOG_ID_BODY_BYTES && actual > max
    ));
    assert!(derive_catalog_id(&body).is_err());
}

/// Test round #13: contacts' profiles ride the catalog body's extension region. An empty region
/// leaves the encoding as before; the request names revisions, a page carries cards, never the
/// other way round.
#[test]
fn catalog_bodies_carry_contact_profiles_in_their_extension_region() {
    use hub_core::{
        bounded::BoundedBytes,
        device_catalog::{
            CatalogProfileCardPage, CatalogProfileRevision, CatalogProfileRevisionPage,
            CatalogProfileRevisions,
        },
        profile_card::{ProfileCard, ProfileCardExt, ProfileCardUnsigned},
    };
    let request = request();
    let plain = DeviceCatalogBody::from_request(&request, authority(&request)).unwrap();
    let plain_bytes = encode_canonical_body(&plain).unwrap();
    let mut asking = plain.clone();
    asking.ext.profile_revisions = Some(Default::default());
    let revisions = CatalogProfileRevisionPage {
        request_id: request.request_id,
        page_index: 0,
        complete: true,
        revisions: BoundedVec::new(
            [3_u8, 4]
                .map(|marker| CatalogProfileRevision {
                    account_id: AccountId::from_bytes([marker; 32]),
                    manifest_generation: 1,
                    profile_revision: u64::from(marker),
                })
                .to_vec(),
        )
        .unwrap(),
    };
    let asking_bytes = encode_canonical_body(&asking).unwrap();
    assert!(asking_bytes.starts_with(&plain_bytes));
    assert_eq!(
        decode_canonical_body::<DeviceCatalogBody>(&asking_bytes).unwrap(),
        asking
    );
    let body = DeviceCatalogBody::from_profile_revision_page(&revisions).unwrap();
    assert_eq!(
        decode_canonical_body::<DeviceCatalogBody>(&encode_canonical_body(&body).unwrap())
            .unwrap()
            .decode_profile_revision_page()
            .unwrap(),
        revisions
    );
    let mut unsorted = revisions;
    let mut reversed = unsorted.revisions.as_slice().to_vec();
    reversed.reverse();
    unsorted.revisions = BoundedVec::new(reversed).unwrap();
    assert!(DeviceCatalogBody::from_profile_revision_page(&unsorted).is_err());

    let card = ProfileCard {
        version: WireVersion::new(),
        device_signature: Ed25519Signature::from_bytes([7; 64]),
        unsigned: ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([3; 32]),
            manifest_id: ManifestId::from_bytes([5; 32]),
            manifest_generation: 1,
            signer_device_id: DeviceId::from_bytes([6; 32]),
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([8; 32]),
            profile_revision: 2,
            display_name: hub_core::domain::ProfileDisplayName::new("Friend".to_owned()).unwrap(),
            about: None,
            status: None,
            issued_at_ms: 1_000,
            ext: ProfileCardExt::default(),
        },
    };
    let cards = BoundedVec::new(vec![
        BoundedBytes::new(encode_canonical_body(&card).unwrap()).unwrap(),
    ])
    .unwrap();
    let page_body = DeviceCatalogBody::from_profile_card_page(&CatalogProfileCardPage {
        request_id: request.request_id,
        page_index: 0,
        complete: true,
        cards,
    })
    .unwrap();
    let bytes = encode_canonical_body(&page_body).unwrap();
    assert_eq!(
        decode_canonical_body::<DeviceCatalogBody>(&bytes).unwrap(),
        page_body
    );
    let mut asking_page = page_body;
    asking_page.ext = Default::default();
    asking_page.ext.profile_revisions = Some(CatalogProfileRevisions::new(Vec::new()).unwrap());
    assert!(encode_canonical_body(&asking_page).is_err());
}

fn backup_page_vector() -> Vec<u8> {
    use hub_core::{
        account_backup_buddy::{BackupTrustUnsigned, SignedBackupTrust},
        device_catalog::CatalogBackupStatements,
    };
    let request = request();
    let account = request.unsigned.account_id;
    let peer = AccountId::from_bytes([0xf0; 32]);
    let mut page = page(&request, true);
    page.unsigned.entries = BoundedVec::new(vec![]).unwrap();
    page.unsigned.manifests = BoundedVec::new(vec![]).unwrap();
    page.unsigned.hub_cards = BoundedVec::new(vec![]).unwrap();
    page.unsigned.peer_governance_summaries = BoundedVec::new(vec![]).unwrap();
    page.unsigned.ext.backup_statements = Some(
        CatalogBackupStatements::new(vec![SignedBackupTrust {
            version: WireVersion::new(),
            unsigned: BackupTrustUnsigned {
                version: WireVersion::new(),
                grantor: account,
                grantee: peer,
                sequence: 2,
                granted: false,
                ext: Default::default(),
            },
            root_signature: Ed25519Signature::from_bytes([0x39; 64]),
        }])
        .unwrap(),
    );
    page.page_id = derive_catalog_page_id(&page.unsigned).unwrap();
    let encoded = hub_core::codec::encode_canonical_body(&page).unwrap();
    assert_eq!(
        decode_canonical_body::<CatalogPage>(&encoded).unwrap(),
        page
    );
    let mut wrong = page.clone();
    wrong.unsigned.account_id = AccountId::from_bytes([0xfe; 32]);
    assert!(wrong.unsigned.validate_shape().is_err());
    encoded
}
fn backup_page_hex() -> String {
    use std::fmt::Write;
    let mut hex = String::new();
    for byte in backup_page_vector() {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex.push('\n');
    hex
}
#[test]
fn buddy_statement_extension_has_exact_codec_vector() {
    assert_eq!(
        backup_page_hex(),
        include_str!("../../../testdata/wire-v1/catalog-backup-trust.hex")
    );
}

#[test]
fn empty_profile_page_v2_has_exact_vector_and_rejects_old_schema() {
    let page = hub_core::device_catalog::CatalogProfileCardPage {
        request_id: CatalogRequestId::from_bytes([0x11; 32]),
        page_index: 0,
        complete: true,
        cards: Default::default(),
    };
    let mut body = DeviceCatalogBody::from_profile_card_page(&page).unwrap();
    let bytes = hub_core::codec::encode_canonical_body(&body).unwrap();
    let expected = include_str!("../../../testdata/wire-v1/catalog-profile-empty-v2.hex").trim();
    let actual = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(actual, expected);
    assert_eq!(
        decode_canonical_body::<DeviceCatalogBody>(&bytes)
            .unwrap()
            .decode_profile_card_page()
            .unwrap(),
        page
    );
    body.schema_version = 1;
    assert!(hub_core::codec::encode_canonical_body(&body).is_err());
}
#[test]
#[ignore = "manual buddy statement catalog vector regeneration"]
fn print_catalog_backup_trust_vector() {
    std::fs::write(
        std::env::var_os("HUB_GOLDEN_OUTPUT").unwrap(),
        backup_page_hex(),
    )
    .unwrap();
}

fn current_profile_request_vector() -> String {
    let request = request();
    let mut body = DeviceCatalogBody::from_request(&request, authority(&request)).unwrap();
    body.ext.profile_revisions = Some(Default::default());
    let bytes = hub_core::codec::encode_canonical_body(&body).unwrap();
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
        + "\n"
}
#[test]
fn current_profile_request_has_exact_vector() {
    assert_eq!(
        current_profile_request_vector(),
        include_str!("../../../testdata/wire-v1/catalog-profile-request-v2.hex")
    );
}
#[test]
#[ignore = "manual current catalog profile vector regeneration"]
fn regenerate_current_profile_vectors() {
    let root = std::path::PathBuf::from(std::env::var_os("HUB_GOLDEN_OUTPUT_DIR").unwrap());
    std::fs::write(
        root.join("catalog-profile-request-v2.hex"),
        current_profile_request_vector(),
    )
    .unwrap();
    let page = hub_core::device_catalog::CatalogProfileCardPage {
        request_id: CatalogRequestId::from_bytes([0x11; 32]),
        page_index: 0,
        complete: true,
        cards: Default::default(),
    };
    let bytes = hub_core::codec::encode_canonical_body(
        &DeviceCatalogBody::from_profile_card_page(&page).unwrap(),
    )
    .unwrap();
    std::fs::write(
        root.join("catalog-profile-empty-v2.hex"),
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            + "\n",
    )
    .unwrap();
}

#[test]
fn catalog_request_known_id_shape_and_round_trip() {
    use hub_core::{codec::encode_canonical_body, ids::CatalogId};

    let mut unsigned = CatalogRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        requester_device_id: DeviceId::from_bytes([2; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([3; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
        request_nonce: CatalogRequestNonce::from_bytes([6; 32]),
        limit: 16,
    };
    assert_eq!(unsigned.validate_shape(), Ok(()));
    unsigned.ext.known_catalog_id = Some(CatalogId::from_bytes([0; 32]));
    assert!(unsigned.validate_shape().is_err());
    assert!(
        encode_canonical_body(&unsigned).is_err(),
        "an all-zero known catalog id is not a valid request"
    );
    unsigned.ext.known_catalog_id = Some(CatalogId::from_bytes([9; 32]));
    assert_eq!(unsigned.validate_shape(), Ok(()));
    let request = CatalogRequest {
        version: WireVersion::new(),
        request_id: derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    };
    let bytes = encode_canonical_body(&request).unwrap();
    assert_eq!(
        decode_canonical_body::<CatalogRequest>(&bytes).unwrap(),
        request
    );
}
