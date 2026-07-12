use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    device_catalog::{
        CatalogIdBody, CatalogPage, CatalogPageUnsigned, CatalogRequest, CatalogRequestUnsigned,
        DeviceCatalogBody, PeerGovernanceSummary, derive_catalog_id, derive_catalog_page_id,
        derive_catalog_request_id,
    },
    document::SyncDocumentDescriptor,
    governance::{DocumentIdBodyV1, ScopeIdBodyV1, derive_scope_id},
    ids::{
        AccountId, CatalogPageId, CatalogRequestId, DeviceId, IrohEndpointId, ManifestId,
        PeerGovernanceEvidenceSetHashV1,
    },
    wire::{CatalogRequestNonce, DocumentKindV1, Ed25519SignatureV1, WireVersion},
};

fn descriptors(account: AccountId) -> Vec<SyncDocumentDescriptor> {
    let scope = derive_scope_id(&ScopeIdBodyV1::account(account)).unwrap();
    let mut values = [0_u32, 2]
        .into_iter()
        .map(|partition| {
            SyncDocumentDescriptor::account_v1(DocumentIdBodyV1 {
                version: WireVersion::new(),
                scope_id: scope,
                document_kind: if partition == 0 {
                    DocumentKindV1::ACCOUNT_CORE
                } else {
                    DocumentKindV1::NOTE
                },
                partition,
                generation: 1,
            })
        })
        .collect::<Vec<_>>();
    values.sort_by_key(|value| value.derive_document_id().unwrap());
    values
}

fn summary() -> PeerGovernanceSummary {
    PeerGovernanceSummary {
        version: WireVersion::new(),
        peer_account: AccountId::from_bytes([9; 32]),
        evidence_set_hash: PeerGovernanceEvidenceSetHashV1::from_bytes([8; 32]),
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
        device_signature: Ed25519SignatureV1::from_bytes([7; 64]),
    }
}

fn page(request: &CatalogRequest, complete: bool) -> CatalogPage {
    let values = descriptors(request.unsigned.account_id);
    let catalog_body = CatalogIdBody {
        version: WireVersion::new(),
        account_id: request.unsigned.account_id,
        descriptors: BoundedVec::new(values.clone()).unwrap(),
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
        descriptors: BoundedVec::new(values.clone()).unwrap(),
        peer_governance_summaries: BoundedVec::new(vec![summary()]).unwrap(),
        next_cursor: (!complete).then(|| values.last().unwrap().derive_document_id().unwrap()),
        complete,
    };
    CatalogPage {
        version: WireVersion::new(),
        page_id: derive_catalog_page_id(&unsigned).unwrap(),
        unsigned,
        responder_signature: Ed25519SignatureV1::from_bytes([12; 64]),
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
    let mut reversed = descriptors(request.unsigned.account_id);
    reversed.reverse();
    wrong_page.unsigned.descriptors = BoundedVec::new(reversed).unwrap();
    wrong_page.page_id = CatalogPageId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&wrong_page).is_err());
}
