#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceEntries,
        AccountGovernanceEvidenceEntry, AccountGovernanceEvidenceSetBody, AccountGovernancePage,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        AccountGovernanceRequestUnsigned, AccountGovernanceShapeError,
        AccountGovernanceTargetHeads, MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES,
        MAX_ACCOUNT_GOVERNANCE_COMPACT_EVIDENCE_BODY_BYTES,
        MAX_ACCOUNT_GOVERNANCE_DENSE_APPEND_OVERHEAD_BYTES,
        MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS, MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES,
        MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES, MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES,
        MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES, MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES,
        assemble_account_governance_pages, checked_account_governance_closure_bytes,
        checked_account_governance_page_transfer_bytes, derive_account_governance_closure_id,
        derive_account_governance_evidence_set_hash, derive_account_governance_page_id,
        derive_account_governance_request_id,
    },
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, decode_canonical_body},
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
        derive_governance_op_id,
    },
    ids::{
        AccountGovernancePageId, AccountGovernanceRequestId, AccountId, DeviceId, GovernanceOpId,
        IrohEndpointId, ManifestId,
    },
    pairing_bootstrap::PairingBootstrapHash,
    wire::{AccountGovernanceRequestNonce, Ed25519Signature, GovernanceActionKind, WireVersion},
};

fn envelope(account_id: AccountId, marker: u8) -> GovernanceEnvelope {
    envelope_with_parents(account_id, marker, Vec::new(), 0)
}

fn envelope_with_parents(
    account_id: AccountId,
    marker: u8,
    parents: Vec<GovernanceOpId>,
    logical_height: u64,
) -> GovernanceEnvelope {
    let payload = DeviceRevokedWithLanesPayload {
        ext: hub_core::governance::DeviceRevokedExt {
            revoked_at_ms: Some(1),
            ..Default::default()
        },
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([marker; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(parents).unwrap(),
        logical_height,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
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
        signature: Ed25519Signature::from_bytes([marker.wrapping_add(20); 64]),
    }
}

struct Fixture {
    request: AccountGovernanceRequest,
    closure: AccountGovernanceClosureBody,
    envelopes: Vec<GovernanceEnvelope>,
}

fn fixture() -> Fixture {
    let account_id = AccountId::from_bytes([1; 32]);
    let mut envelopes = vec![envelope(account_id, 2), envelope(account_id, 3)];
    envelopes.sort_by_key(|value| value.unsigned.governance_op_id);
    let target_heads = AccountGovernanceTargetHeads::new(
        envelopes
            .iter()
            .map(|value| value.unsigned.governance_op_id)
            .collect(),
    )
    .unwrap();
    let evidence =
        AccountGovernanceEvidenceSetBody::from_envelopes(account_id, &envelopes).unwrap();
    let target_manifest_id = ManifestId::from_bytes([4; 32]);
    let bootstrap_hash = PairingBootstrapHash::from_bytes([5; 32]);
    let closure = AccountGovernanceClosureBody::from_evidence(
        account_id,
        target_manifest_id,
        target_heads.clone(),
        bootstrap_hash,
        &evidence,
    )
    .unwrap();
    let unsigned = AccountGovernanceRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        target_manifest_id,
        target_heads,
        bootstrap_hash,
        requester_device_id: DeviceId::from_bytes([6; 32]),
        requester_device_generation: 1,
        requester_manifest_id: target_manifest_id,
        initiator_endpoint_id: IrohEndpointId::from_bytes([8; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([9; 32]),
        request_nonce: AccountGovernanceRequestNonce::from_bytes([10; 32]),
        limit: 2,
    };
    let request = AccountGovernanceRequest {
        version: WireVersion::new(),
        request_id: derive_account_governance_request_id(&unsigned).unwrap(),
        unsigned,
        requester_signature: Ed25519Signature::from_bytes([11; 64]),
    };
    Fixture {
        request,
        closure,
        envelopes,
    }
}

fn make_page(fixture: &Fixture, complete: bool) -> AccountGovernancePage {
    let unsigned = AccountGovernancePageUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: fixture.request.request_id,
        request_nonce: fixture.request.unsigned.request_nonce,
        account_id: fixture.request.unsigned.account_id,
        target_manifest_id: fixture.request.unsigned.target_manifest_id,
        target_heads: fixture.request.unsigned.target_heads.clone(),
        bootstrap_hash: fixture.request.unsigned.bootstrap_hash,
        responder_device_id: DeviceId::from_bytes([12; 32]),
        responder_device_generation: 1,
        responder_manifest_id: ManifestId::from_bytes([13; 32]),
        initiator_endpoint_id: fixture.request.unsigned.initiator_endpoint_id,
        responder_endpoint_id: fixture.request.unsigned.responder_endpoint_id,
        closure: fixture.closure.clone(),
        closure_id: derive_account_governance_closure_id(&fixture.closure).unwrap(),
        page_index: 0,
        envelopes: AccountGovernancePageEnvelopes::new(fixture.envelopes.clone()).unwrap(),
        next_cursor: (!complete)
            .then(|| fixture.envelopes.last().unwrap().unsigned.governance_op_id),
        complete,
    };
    AccountGovernancePage {
        version: WireVersion::new(),
        page_id: derive_account_governance_page_id(&unsigned).unwrap(),
        unsigned,
        responder_signature: Ed25519Signature::from_bytes([14; 64]),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn signed_request_closure_evidence_and_page_round_trip() {
    let fixture = fixture();
    let page = make_page(&fixture, true);
    page.validate_for_request(&fixture.request).unwrap();

    let request_bytes = encode_canonical_body(&fixture.request).unwrap();
    let closure_bytes = encode_canonical_body(&fixture.closure).unwrap();
    let page_bytes = encode_canonical_body(&page).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountGovernanceRequest>(&request_bytes).unwrap(),
        fixture.request
    );
    assert_eq!(
        decode_canonical_body::<AccountGovernanceClosureBody>(&closure_bytes).unwrap(),
        fixture.closure
    );
    assert_eq!(
        decode_canonical_body::<AccountGovernancePage>(&page_bytes).unwrap(),
        page
    );
}

#[test]
fn derived_ids_are_golden_and_domain_separated() {
    let fixture = fixture();
    let evidence = AccountGovernanceEvidenceSetBody::from_envelopes(
        fixture.request.unsigned.account_id,
        &fixture.envelopes,
    )
    .unwrap();
    let page = make_page(&fixture, true);
    let actual = format!(
        "request={}\nevidence={}\nclosure={}\npage={}\n",
        hex(fixture.request.request_id.as_bytes()),
        hex(derive_account_governance_evidence_set_hash(&evidence)
            .unwrap()
            .as_bytes()),
        hex(derive_account_governance_closure_id(&fixture.closure)
            .unwrap()
            .as_bytes()),
        hex(page.page_id.as_bytes()),
    );
    assert_eq!(
        actual,
        include_str!("../../../testdata/wire-protocol/account-governance-vectors.txt")
    );
}

#[test]
fn request_targets_selector_limit_and_id_fail_closed() {
    let fixture = fixture();
    let mut request = fixture.request.clone();
    request.unsigned.limit = 0;
    assert!(encode_canonical_body(&request).is_err());

    let mut request = fixture.request.clone();
    request.unsigned.limit = 513;
    assert!(encode_canonical_body(&request).is_err());

    let mut request = fixture.request.clone();
    request.unsigned.limit = 512;
    request.request_id = derive_account_governance_request_id(&request.unsigned).unwrap();
    request.validate_shape().unwrap();

    let mut request = fixture.request.clone();
    request.unsigned.requester_device_generation = 0;
    assert!(encode_canonical_body(&request).is_err());

    let mut request = fixture.request.clone();
    request.unsigned.request_nonce = AccountGovernanceRequestNonce::from_bytes([0; 32]);
    assert!(encode_canonical_body(&request).is_err());

    let mut request = fixture.request.clone();
    request.unsigned.target_heads = AccountGovernanceTargetHeads::new(Vec::new()).unwrap();
    assert!(encode_canonical_body(&request).is_err());

    let mut request = fixture.request.clone();
    request.unsigned.target_heads = AccountGovernanceTargetHeads::new(
        fixture
            .request
            .unsigned
            .target_heads
            .as_slice()
            .iter()
            .copied()
            .rev()
            .collect(),
    )
    .unwrap();
    assert!(encode_canonical_body(&request).is_err());

    let mut request = fixture.request;
    request.request_id = AccountGovernanceRequestId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&request).is_err());
}

#[test]
fn evidence_is_nonempty_sorted_bounded_and_digest_bound() {
    let fixture = fixture();
    let empty = AccountGovernanceEvidenceSetBody {
        version: WireVersion::new(),
        account_id: fixture.request.unsigned.account_id,
        entries: AccountGovernanceEvidenceEntries::new(Vec::new()).unwrap(),
    };
    assert!(encode_canonical_body(&empty).is_err());

    let valid = AccountGovernanceEvidenceSetBody::from_envelopes(
        fixture.request.unsigned.account_id,
        &fixture.envelopes,
    )
    .unwrap();
    let mut entries = valid.entries.clone().into_inner();
    entries.reverse();
    let reversed = AccountGovernanceEvidenceSetBody {
        version: WireVersion::new(),
        account_id: fixture.request.unsigned.account_id,
        entries: AccountGovernanceEvidenceEntries::new(entries).unwrap(),
    };
    assert!(encode_canonical_body(&reversed).is_err());

    let entry = AccountGovernanceEvidenceEntry::from_envelope(&fixture.envelopes[0]).unwrap();
    assert_ne!(entry.envelope_digest.as_bytes(), &[0; 32]);
    assert!(
        AccountGovernanceEvidenceEntries::new(vec![
            entry;
            MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS + 1
        ])
        .is_err()
    );
}

#[test]
fn closure_count_and_authority_binding_fail_closed() {
    let fixture = fixture();
    let mut closure = fixture.closure.clone();
    closure.evidence_count = 0;
    assert!(derive_account_governance_closure_id(&closure).is_err());

    let mut closure = fixture.closure.clone();
    closure.evidence_count = (MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS + 1) as u32;
    assert!(derive_account_governance_closure_id(&closure).is_err());

    let mut evidence = AccountGovernanceEvidenceSetBody::from_envelopes(
        fixture.request.unsigned.account_id,
        &fixture.envelopes,
    )
    .unwrap();
    evidence.entries =
        AccountGovernanceEvidenceEntries::new(evidence.entries.as_slice()[..1].to_vec()).unwrap();
    assert!(matches!(
        fixture.closure.validate_evidence(&evidence),
        Err(AccountGovernanceShapeError::EvidenceMismatch)
    ));

    let mut page = make_page(&fixture, true);
    page.unsigned.closure.bootstrap_hash = PairingBootstrapHash::from_bytes([99; 32]);
    page.page_id = AccountGovernancePageId::from_bytes([0; 32]);
    assert!(matches!(
        page.unsigned.validate_shape(),
        Err(AccountGovernanceShapeError::AuthorityMismatch)
    ));
}

#[test]
fn page_envelopes_cursor_and_request_binding_fail_closed() {
    let fixture = fixture();

    let mut page = make_page(&fixture, true);
    page.unsigned.request_id = AccountGovernanceRequestId::from_bytes([0; 32]);
    assert!(matches!(
        page.unsigned.validate_shape(),
        Err(AccountGovernanceShapeError::InvalidPage)
    ));

    let mut page = make_page(&fixture, true);
    page.unsigned.request_nonce = AccountGovernanceRequestNonce::from_bytes([0; 32]);
    assert!(matches!(
        page.unsigned.validate_shape(),
        Err(AccountGovernanceShapeError::InvalidPage)
    ));

    let mut page = make_page(&fixture, false);
    page.unsigned.next_cursor = None;
    page.page_id = AccountGovernancePageId::from_bytes([0; 32]);
    assert!(matches!(
        page.unsigned.validate_shape(),
        Err(AccountGovernanceShapeError::InvalidCursor)
    ));

    let mut page = make_page(&fixture, true);
    page.unsigned.envelopes = AccountGovernancePageEnvelopes::new(Vec::new()).unwrap();
    page.page_id = AccountGovernancePageId::from_bytes([0; 32]);
    assert!(matches!(
        page.unsigned.validate_shape(),
        Err(AccountGovernanceShapeError::InvalidEnvelopes)
    ));

    let mut page = make_page(&fixture, true);
    let mut reversed = fixture.envelopes.clone();
    reversed.reverse();
    page.unsigned.envelopes = AccountGovernancePageEnvelopes::new(reversed).unwrap();
    page.page_id = AccountGovernancePageId::from_bytes([0; 32]);
    assert!(matches!(
        page.unsigned.validate_shape(),
        Err(AccountGovernanceShapeError::InvalidEnvelopes)
    ));

    let mut page = make_page(&fixture, true);
    page.unsigned.request_nonce = AccountGovernanceRequestNonce::from_bytes([88; 32]);
    page.page_id = derive_account_governance_page_id(&page.unsigned).unwrap();
    assert!(matches!(
        page.validate_for_request(&fixture.request),
        Err(AccountGovernanceShapeError::RequestMismatch)
    ));
}

#[test]
fn collection_constructors_enforce_page_and_target_caps() {
    let fixture = fixture();
    let operation_id = fixture.envelopes[0].unsigned.governance_op_id;
    assert!(AccountGovernanceTargetHeads::new(vec![operation_id; 33]).is_err());
    assert!(AccountGovernancePageEnvelopes::new(vec![fixture.envelopes[0].clone(); 513]).is_err());
    assert_eq!(
        AccountGovernancePage::MAX_BODY_BYTES,
        MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES
    );
    assert!(
        decode_canonical_body::<AccountGovernancePage>(&vec![
            0;
            MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES
                + 1
        ])
        .is_err()
    );

    let _: GovernanceOpId = operation_id;
}

#[test]
fn closure_and_encoded_transfer_budgets_are_distinct_and_bounded() {
    assert_eq!(
        AccountGovernanceEvidenceSetBody::MAX_BODY_BYTES,
        MAX_ACCOUNT_GOVERNANCE_COMPACT_EVIDENCE_BODY_BYTES
    );
    assert_eq!(MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES, 64 * 1024 * 1024);
    let record_dense_pages =
        MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS.div_ceil(MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES);
    let byte_dense_pages = (2 * MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES).div_ceil(
        MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES
            - MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES
            - MAX_ACCOUNT_GOVERNANCE_DENSE_APPEND_OVERHEAD_BYTES,
    );
    assert_eq!(
        MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES,
        record_dense_pages + byte_dense_pages + 1
    );
    let maximum_metadata_bytes =
        MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES * MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES;
    assert_eq!(
        MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES,
        MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES + maximum_metadata_bytes
    );
    assert_eq!(
        checked_account_governance_closure_bytes(MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES - 1, 1),
        Some(MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES)
    );
    assert_eq!(
        checked_account_governance_closure_bytes(MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES, 1),
        None
    );
    assert_eq!(
        checked_account_governance_closure_bytes(usize::MAX, 1),
        None
    );
    assert_eq!(
        checked_account_governance_page_transfer_bytes(
            MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES,
            maximum_metadata_bytes
        ),
        Some(MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES)
    );
    assert_eq!(
        checked_account_governance_page_transfer_bytes(
            MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES,
            1
        ),
        None
    );
    assert_eq!(
        checked_account_governance_page_transfer_bytes(usize::MAX, 1),
        None
    );
}

#[test]
fn page_sequence_assembly_rejects_sparse_pages_omission_and_reordering() {
    let fixture = fixture();
    let single = make_page(&fixture, true);
    assert!(assemble_account_governance_pages(&fixture.request, &[single]).is_ok());

    let mut first = make_page(&fixture, false);
    first.unsigned.envelopes =
        AccountGovernancePageEnvelopes::new(vec![fixture.envelopes[0].clone()]).unwrap();
    first.unsigned.next_cursor = Some(fixture.envelopes[0].unsigned.governance_op_id);
    first.page_id = derive_account_governance_page_id(&first.unsigned).unwrap();

    let mut second = make_page(&fixture, true);
    second.unsigned.page_index = 1;
    second.unsigned.envelopes =
        AccountGovernancePageEnvelopes::new(vec![fixture.envelopes[1].clone()]).unwrap();
    second.page_id = derive_account_governance_page_id(&second.unsigned).unwrap();

    assert!(matches!(
        assemble_account_governance_pages(&fixture.request, &[first.clone(), second.clone()]),
        Err(AccountGovernanceShapeError::SparsePage)
    ));
    assert!(assemble_account_governance_pages(&fixture.request, &[first.clone()]).is_err());
    assert!(assemble_account_governance_pages(&fixture.request, &[second, first]).is_err());
}

#[test]
fn page_sequence_rejects_target_with_omitted_parent() {
    let base = fixture();
    let parent = base.envelopes[0].unsigned.governance_op_id;
    let child = envelope_with_parents(base.request.unsigned.account_id, 90, vec![parent], 1);
    let heads = AccountGovernanceTargetHeads::new(vec![child.unsigned.governance_op_id]).unwrap();
    let evidence = AccountGovernanceEvidenceSetBody::from_envelopes(
        base.request.unsigned.account_id,
        std::slice::from_ref(&child),
    )
    .unwrap();
    let closure = AccountGovernanceClosureBody::from_evidence(
        base.request.unsigned.account_id,
        base.request.unsigned.target_manifest_id,
        heads.clone(),
        base.request.unsigned.bootstrap_hash,
        &evidence,
    )
    .unwrap();
    let mut request = base.request;
    request.unsigned.target_heads = heads;
    request.request_id = derive_account_governance_request_id(&request.unsigned).unwrap();
    let fixture = Fixture {
        request,
        closure,
        envelopes: vec![child],
    };
    assert!(matches!(
        assemble_account_governance_pages(&fixture.request, &[make_page(&fixture, true)]),
        Err(AccountGovernanceShapeError::IncompleteAncestorClosure)
    ));
}
