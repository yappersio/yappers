use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    device_catalog::{
        CatalogEntry, CatalogIdBody, CatalogPage, CatalogPageUnsigned, CatalogRequest,
        CatalogRequestUnsigned, DeviceCatalogBody, PeerGovernanceSummary, derive_catalog_id,
        derive_catalog_page_id, derive_catalog_request_id,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
    ids::{
        AccountId, CatalogPageId, CatalogRequestId, DeviceId, IrohEndpointId, ManifestId,
        PeerGovernanceEvidenceSetHash,
    },
    wire::{CatalogRequestNonce, DocumentKind, Ed25519Signature, WireVersion},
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
        evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([8; 32]),
        record_count: 2,
        canonical_bytes: 200,
    }
}

fn request() -> CatalogRequest {
    let unsigned = CatalogRequestUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        requester_device_id: DeviceId::from_bytes([2; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([3; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
        request_nonce: CatalogRequestNonce::from_bytes([6; 32]),
        peer_governance_summaries: BoundedVec::new(vec![summary()]).unwrap(),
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
        version: WireVersion::new(),
        account_id: request.unsigned.account_id,
        entries: BoundedVec::new(values.clone()).unwrap(),
        peer_governance_summaries: BoundedVec::new(vec![summary()]).unwrap(),
    };
    let unsigned = CatalogPageUnsigned {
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
        peer_governance_summaries: BoundedVec::new(vec![summary()]).unwrap(),
        next_cursor: (!complete).then(|| values.last().unwrap().document_id),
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
fn request_and_page_round_trip_inside_typed_carriers() {
    let request = request();
    let request_body = DeviceCatalogBody::from_request(&request).unwrap();
    let bytes = encode_canonical_body(&request_body).unwrap();
    let decoded = decode_canonical_body::<DeviceCatalogBody>(&bytes).unwrap();
    assert_eq!(decoded.decode_request().unwrap(), request);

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
}

#[test]
fn identifiers_cursor_and_order_fail_closed() {
    let request = request();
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
    let mut entries = (0_u32..1024)
        .map(|partition| {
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
        })
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.document_id);
    let body = CatalogIdBody {
        version: WireVersion::new(),
        account_id,
        entries: BoundedVec::new(entries).unwrap(),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
    };
    let encoded = encode_canonical_body(&body).unwrap();
    assert!(encoded.len() <= hub_core::device_catalog::MAX_CATALOG_ID_BODY_BYTES);
    derive_catalog_id(&body).unwrap();
}
