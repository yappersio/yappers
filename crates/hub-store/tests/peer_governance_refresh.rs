use hub_core::{
    bounded::BoundedVec,
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{
        AccountId, GovernanceOpId, IrohEndpointId, MailboxInboxId, ManifestId,
        PeerGovernanceRequestId,
    },
    peer_governance::{
        PeerGovernanceEvidenceEntry, PeerGovernanceEvidenceSetHashBody,
        derive_peer_governance_envelope_digest, derive_peer_governance_evidence_set_hash,
    },
    peer_governance_exchange::{
        PeerGovernanceClosureIdBody, PeerGovernancePage, PeerGovernancePageUnsigned,
        PeerGovernanceRequest, PeerGovernanceRequestUnsigned, derive_peer_governance_closure_id,
    },
    wire::{PeerGovernanceRequestNonce, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_store::{PeerGovernanceRefreshStoreError, PeerGovernanceStoreError, Store};
use hub_viewbase::validate_complete_governance;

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

fn peer_closure() -> (AccountId, DeviceKeyBundle, GovernanceEnvelope, ManifestId) {
    let root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let device = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[1; 32], [2; 32], [3; 32]],
            index: 0,
        },
    )
    .unwrap();
    let authorize = root
        .authorize_device(
            &device,
            IrohEndpointId::from_bytes([4; 32]),
            MailboxInboxId::from_bytes([5; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let manifest =
        validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .manifest_id;
    (root.account_id(), device, authorize, manifest)
}

#[test]
fn staged_refresh_is_non_authoritative_and_promotes_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let local_root = AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let local_device = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[6; 32], [7; 32], [8; 32]],
            index: 0,
        },
    )
    .unwrap();
    let local_authorize = local_root
        .authorize_device(
            &local_device,
            IrohEndpointId::from_bytes([9; 32]),
            MailboxInboxId::from_bytes([10; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let local_account = local_root.account_id();
    let (peer_account, responder, authorize, target_manifest_id) = peer_closure();
    let target_manifest =
        validate_complete_governance(peer_account, std::slice::from_ref(&authorize))
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
    let requester = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[11; 32], [12; 32], [13; 32]],
            index: 0,
        },
    )
    .unwrap();
    let request = requester
        .sign_peer_governance_request(PeerGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            local_account,
            peer_account,
            target_manifest_id,
            target_governance_op_ids: BoundedVec::new(vec![authorize.unsigned.governance_op_id])
                .unwrap(),
            requester_device_id: requester.device_id(),
            requester_device_generation: requester.generation(),
            requester_manifest_id: ManifestId::from_bytes([14; 32]),
            initiator_endpoint_id: IrohEndpointId::from_bytes([15; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([16; 32]),
            request_nonce: PeerGovernanceRequestNonce::from_bytes([17; 32]),
            limit: 16,
        })
        .unwrap();
    let entry = PeerGovernanceEvidenceEntry {
        governance_op_id: authorize.unsigned.governance_op_id,
        envelope_digest: derive_peer_governance_envelope_digest(&authorize).unwrap(),
    };
    let closure = PeerGovernanceClosureIdBody {
        version: WireVersion::new(),
        local_account,
        peer_account,
        target_manifest_id,
        target_governance_op_ids: request.unsigned.target_governance_op_ids.clone(),
        evidence_set_hash: derive_peer_governance_evidence_set_hash(
            &PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, vec![entry])
                .unwrap(),
        )
        .unwrap(),
        record_count: 1,
    };
    let page = responder
        .sign_peer_governance_page(PeerGovernancePageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            local_account,
            peer_account,
            target_manifest_id,
            responder_device_id: responder.device_id(),
            responder_device_generation: responder.generation(),
            responder_manifest_id: target_manifest_id,
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: derive_peer_governance_closure_id(&closure).unwrap(),
            page_index: 0,
            envelopes: BoundedVec::new(vec![authorize.clone()]).unwrap(),
            next_cursor: None,
            complete: true,
        })
        .unwrap();

    let store = Store::open(Some(temp.path())).unwrap();
    store
        .peer_governance_refresh()
        .begin(request.clone())
        .unwrap();
    store.peer_governance_refresh().stage_page(&page).unwrap();
    assert!(
        store
            .peer_governance()
            .snapshot(local_account, peer_account)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store.peer_governance().merge_verified_closure(
            local_account,
            peer_account,
            std::slice::from_ref(&authorize),
        ),
        Err(PeerGovernanceStoreError::RefreshInProgress)
    ));
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(
        reopened
            .peer_governance_refresh()
            .refresh_required(local_account, peer_account)
            .unwrap()
    );
    assert!(
        reopened
            .peer_governance()
            .snapshot(local_account, peer_account)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .manifests()
            .get_trusted(peer_account, target_manifest_id)
            .unwrap()
            .is_none()
    );
    let mut wrong = closure.clone();
    wrong.record_count = 2;
    assert!(matches!(
        reopened
            .peer_governance_refresh()
            .complete(local_account, peer_account, &wrong, &[]),
        Err(PeerGovernanceRefreshStoreError::InvalidClosure)
    ));
    let local_frontier = reopened.governance().append(&local_authorize, &[]).unwrap();
    assert!(matches!(
        reopened
            .peer_governance_refresh()
            .complete(local_account, peer_account, &closure, &[]),
        Err(PeerGovernanceRefreshStoreError::LocalAuthorityChanged {
            expected,
            actual,
        }) if expected.is_empty() && actual == local_frontier
    ));
    assert!(
        reopened
            .peer_governance()
            .snapshot(local_account, peer_account)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .manifests()
            .get_trusted(peer_account, target_manifest_id)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .peer_governance_refresh()
            .marker(local_account, peer_account)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reopened
            .peer_governance_refresh()
            .complete(local_account, peer_account, &closure, &local_frontier)
            .unwrap(),
        target_manifest_id
    );
    let snapshot = reopened
        .peer_governance()
        .snapshot(local_account, peer_account)
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.operations, vec![authorize]);
    assert!(!snapshot.frontier.refresh_required);
    assert_eq!(
        reopened
            .manifests()
            .get_trusted(peer_account, target_manifest_id)
            .unwrap(),
        Some(target_manifest.clone())
    );
    assert!(
        reopened
            .peer_governance_refresh()
            .marker(local_account, peer_account)
            .unwrap()
            .is_none()
    );
    drop(reopened);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .manifests()
            .get_trusted(peer_account, target_manifest_id)
            .unwrap(),
        Some(target_manifest)
    );
}

#[test]
fn begin_refresh_survives_restart_before_first_page() {
    let temp = tempfile::tempdir().unwrap();
    let local_account = AccountId::from_bytes([21; 32]);
    let (peer_account, _, authorize, target_manifest_id) = peer_closure();
    let requester = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[22; 32], [23; 32], [24; 32]],
            index: 0,
        },
    )
    .unwrap();
    let request = requester
        .sign_peer_governance_request(PeerGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            local_account,
            peer_account,
            target_manifest_id,
            target_governance_op_ids: BoundedVec::new(vec![authorize.unsigned.governance_op_id])
                .unwrap(),
            requester_device_id: requester.device_id(),
            requester_device_generation: 1,
            requester_manifest_id: ManifestId::from_bytes([25; 32]),
            initiator_endpoint_id: IrohEndpointId::from_bytes([26; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([27; 32]),
            request_nonce: PeerGovernanceRequestNonce::from_bytes([28; 32]),
            limit: 16,
        })
        .unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store.peer_governance_refresh().begin(request).unwrap();
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(
        reopened
            .peer_governance_refresh()
            .refresh_required(local_account, peer_account)
            .unwrap()
    );
}

#[test]
fn begin_refresh_marks_existing_frontier_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let local_account = AccountId::from_bytes([31; 32]);
    let (peer_account, responder, authorize, target_manifest_id) = peer_closure();
    let requester = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[32; 32], [33; 32], [34; 32]],
            index: 0,
        },
    )
    .unwrap();
    let request = requester
        .sign_peer_governance_request(PeerGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            local_account,
            peer_account,
            target_manifest_id,
            target_governance_op_ids: BoundedVec::new(vec![authorize.unsigned.governance_op_id])
                .unwrap(),
            requester_device_id: requester.device_id(),
            requester_device_generation: 1,
            requester_manifest_id: ManifestId::from_bytes([35; 32]),
            initiator_endpoint_id: IrohEndpointId::from_bytes([36; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([37; 32]),
            request_nonce: PeerGovernanceRequestNonce::from_bytes([38; 32]),
            limit: 16,
        })
        .unwrap();
    let entry = PeerGovernanceEvidenceEntry {
        governance_op_id: authorize.unsigned.governance_op_id,
        envelope_digest: derive_peer_governance_envelope_digest(&authorize).unwrap(),
    };
    let closure = PeerGovernanceClosureIdBody {
        version: WireVersion::new(),
        local_account,
        peer_account,
        target_manifest_id,
        target_governance_op_ids: request.unsigned.target_governance_op_ids.clone(),
        evidence_set_hash: derive_peer_governance_evidence_set_hash(
            &PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, vec![entry])
                .unwrap(),
        )
        .unwrap(),
        record_count: 1,
    };
    let page = responder
        .sign_peer_governance_page(PeerGovernancePageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            local_account,
            peer_account,
            target_manifest_id,
            responder_device_id: responder.device_id(),
            responder_device_generation: responder.generation(),
            responder_manifest_id: target_manifest_id,
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: derive_peer_governance_closure_id(&closure).unwrap(),
            page_index: 0,
            envelopes: BoundedVec::new(vec![authorize.clone()]).unwrap(),
            next_cursor: None,
            complete: true,
        })
        .unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let initial = store
        .peer_governance()
        .merge_verified_closure(
            local_account,
            peer_account,
            std::slice::from_ref(&authorize),
        )
        .unwrap();
    store.peer_governance_refresh().begin(request).unwrap();
    let blocked = store
        .peer_governance()
        .snapshot(local_account, peer_account)
        .unwrap()
        .unwrap()
        .frontier;
    assert!(blocked.refresh_required);
    assert_eq!(blocked.revision, initial.revision + 1);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    reopened
        .peer_governance_refresh()
        .stage_page(&page)
        .unwrap();
    reopened
        .peer_governance_refresh()
        .complete(local_account, peer_account, &closure, &[])
        .unwrap();
    let refreshed = reopened
        .peer_governance()
        .snapshot(local_account, peer_account)
        .unwrap()
        .unwrap();
    assert_eq!(refreshed.operations, vec![authorize]);
    assert!(!refreshed.frontier.refresh_required);
    assert_eq!(refreshed.frontier.revision, blocked.revision + 1);
    drop(reopened);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let refreshed = reopened
        .peer_governance()
        .snapshot(local_account, peer_account)
        .unwrap()
        .unwrap();
    assert!(!refreshed.frontier.refresh_required);
    assert_eq!(refreshed.frontier.revision, blocked.revision + 1);
}

fn peer_root() -> RootSigningKey {
    AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap()
}

fn second_peer_root() -> RootSigningKey {
    AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap()
}

fn test_device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [
                [seed; 32],
                [seed.wrapping_add(1); 32],
                [seed.wrapping_add(2); 32],
            ],
            index: 0,
        },
    )
    .unwrap()
}

fn authorize_peer_device(
    root: &RootSigningKey,
    seed: u8,
    parents: Vec<GovernanceOpId>,
    logical_height: u64,
) -> GovernanceEnvelope {
    root.authorize_device(
        &test_device(seed),
        IrohEndpointId::from_bytes([seed; 32]),
        MailboxInboxId::from_bytes([5; 32]),
        GovernanceRefs::new(parents).unwrap(),
        logical_height,
    )
    .unwrap()
}

fn sorted(mut operations: Vec<GovernanceEnvelope>) -> Vec<GovernanceEnvelope> {
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    operations
}

/// One complete single-page exchange in which a sibling serves `served` for its own target.
fn sibling_exchange(
    local_account: AccountId,
    peer_account: AccountId,
    served: &[GovernanceEnvelope],
    seed: u8,
) -> (
    PeerGovernanceRequest,
    PeerGovernancePage,
    PeerGovernanceClosureIdBody,
) {
    let served = sorted(served.to_vec());
    let target = validate_complete_governance(peer_account, &served)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let requester = test_device(seed);
    let responder = test_device(seed.wrapping_add(10));
    let request = requester
        .sign_peer_governance_request(PeerGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            local_account,
            peer_account,
            target_manifest_id: target.manifest_id,
            target_governance_op_ids: BoundedVec::new(
                target.id_body.governance_heads.as_slice().to_vec(),
            )
            .unwrap(),
            requester_device_id: requester.device_id(),
            requester_device_generation: requester.generation(),
            requester_manifest_id: ManifestId::from_bytes([seed.wrapping_add(20); 32]),
            initiator_endpoint_id: IrohEndpointId::from_bytes([seed.wrapping_add(21); 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([seed.wrapping_add(22); 32]),
            request_nonce: PeerGovernanceRequestNonce::from_bytes([seed.wrapping_add(23); 32]),
            limit: 16,
        })
        .unwrap();
    let entries = served
        .iter()
        .map(|operation| PeerGovernanceEvidenceEntry {
            governance_op_id: operation.unsigned.governance_op_id,
            envelope_digest: derive_peer_governance_envelope_digest(operation).unwrap(),
        })
        .collect();
    let closure = PeerGovernanceClosureIdBody {
        version: WireVersion::new(),
        local_account,
        peer_account,
        target_manifest_id: target.manifest_id,
        target_governance_op_ids: request.unsigned.target_governance_op_ids.clone(),
        evidence_set_hash: derive_peer_governance_evidence_set_hash(
            &PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, entries).unwrap(),
        )
        .unwrap(),
        record_count: served.len() as u64,
    };
    let page = responder
        .sign_peer_governance_page(PeerGovernancePageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            local_account,
            peer_account,
            target_manifest_id: target.manifest_id,
            responder_device_id: responder.device_id(),
            responder_device_generation: responder.generation(),
            responder_manifest_id: target.manifest_id,
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: derive_peer_governance_closure_id(&closure).unwrap(),
            page_index: 0,
            envelopes: BoundedVec::new(served).unwrap(),
            next_cursor: None,
            complete: true,
        })
        .unwrap();
    (request, page, closure)
}

#[test]
fn offline_sibling_refresh_from_an_older_sibling_keeps_the_newer_closure() {
    let temp = tempfile::tempdir().unwrap();
    let local_account = AccountId::from_bytes([41; 32]);
    let root = peer_root();
    let peer_account = root.account_id();
    let first = authorize_peer_device(&root, 42, Vec::new(), 0);
    let second = authorize_peer_device(&root, 52, vec![first.unsigned.governance_op_id], 1);
    let newer = sorted(vec![first.clone(), second]);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .peer_governance()
        .merge_verified_closure(local_account, peer_account, &newer)
        .unwrap();
    let (request, page, closure) = sibling_exchange(
        local_account,
        peer_account,
        std::slice::from_ref(&first),
        60,
    );
    store.peer_governance_refresh().begin(request).unwrap();
    store.peer_governance_refresh().stage_page(&page).unwrap();

    let manifest_id = store
        .peer_governance_refresh()
        .complete(local_account, peer_account, &closure, &[])
        .expect("an older sibling target completes without rolling the closure back");

    let kept = store
        .peer_governance()
        .snapshot(local_account, peer_account)
        .unwrap()
        .unwrap();
    assert_eq!(kept.operations, newer);
    assert!(!kept.frontier.refresh_required);
    assert_eq!(
        manifest_id,
        validate_complete_governance(peer_account, &newer)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .manifest_id
    );
    assert!(
        store
            .peer_governance_refresh()
            .marker(local_account, peer_account)
            .unwrap()
            .is_none()
    );
}

#[test]
fn offline_sibling_incomparable_refresh_converges_to_the_union() {
    let temp = tempfile::tempdir().unwrap();
    let local_account = AccountId::from_bytes([71; 32]);
    let root = peer_root();
    let peer_account = root.account_id();
    let first = authorize_peer_device(&root, 72, Vec::new(), 0);
    let local_branch = authorize_peer_device(&root, 82, vec![first.unsigned.governance_op_id], 1);
    let remote_branch = authorize_peer_device(&root, 92, vec![first.unsigned.governance_op_id], 1);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .peer_governance()
        .merge_verified_closure(
            local_account,
            peer_account,
            &sorted(vec![first.clone(), local_branch.clone()]),
        )
        .unwrap();
    let (request, page, closure) = sibling_exchange(
        local_account,
        peer_account,
        &[first.clone(), remote_branch.clone()],
        100,
    );
    store.peer_governance_refresh().begin(request).unwrap();
    store.peer_governance_refresh().stage_page(&page).unwrap();

    let manifest_id = store
        .peer_governance_refresh()
        .complete(local_account, peer_account, &closure, &[])
        .expect("incomparable sibling histories converge by union");

    let union = sorted(vec![first, local_branch, remote_branch]);
    let merged = store
        .peer_governance()
        .snapshot(local_account, peer_account)
        .unwrap()
        .unwrap();
    assert_eq!(merged.operations, union);
    assert!(!merged.frontier.refresh_required);
    assert_eq!(
        manifest_id,
        validate_complete_governance(peer_account, &union)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .manifest_id
    );
    assert_ne!(manifest_id, closure.target_manifest_id);
    drop(store);
    Store::open(Some(temp.path())).expect("the union passes the reopen audit");
}

#[test]
fn offline_sibling_abort_removes_only_its_own_marker_and_reopens_the_frontier() {
    let temp = tempfile::tempdir().unwrap();
    let local_account = AccountId::from_bytes([111; 32]);
    let root = peer_root();
    let peer_account = root.account_id();
    let first = authorize_peer_device(&root, 112, Vec::new(), 0);
    let store = Store::open(Some(temp.path())).unwrap();
    let initial = store
        .peer_governance()
        .merge_verified_closure(local_account, peer_account, std::slice::from_ref(&first))
        .unwrap();
    let (request, page, _) = sibling_exchange(
        local_account,
        peer_account,
        std::slice::from_ref(&first),
        120,
    );
    store
        .peer_governance_refresh()
        .begin(request.clone())
        .unwrap();
    store.peer_governance_refresh().stage_page(&page).unwrap();

    assert!(
        !store
            .peer_governance_refresh()
            .abort(
                local_account,
                peer_account,
                PeerGovernanceRequestId::from_bytes([130; 32]),
            )
            .unwrap(),
        "another request's abort leaves this marker alone"
    );
    assert!(
        store
            .peer_governance_refresh()
            .marker(local_account, peer_account)
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .peer_governance_refresh()
            .abort(local_account, peer_account, request.request_id)
            .unwrap()
    );
    assert!(
        !store
            .peer_governance_refresh()
            .abort(local_account, peer_account, request.request_id)
            .unwrap(),
        "abort is idempotent"
    );
    let reopened_frontier = store
        .peer_governance()
        .snapshot(local_account, peer_account)
        .unwrap()
        .unwrap();
    assert_eq!(reopened_frontier.operations, vec![first]);
    assert!(!reopened_frontier.frontier.refresh_required);
    assert_eq!(reopened_frontier.frontier.revision, initial.revision + 2);
    assert!(
        store
            .peer_governance_refresh()
            .marker(local_account, peer_account)
            .unwrap()
            .is_none()
    );
    drop(store);
    let reopened = Store::open(Some(temp.path())).expect("the audit holds after an abort");
    assert!(
        !reopened
            .peer_governance()
            .snapshot(local_account, peer_account)
            .unwrap()
            .unwrap()
            .frontier
            .refresh_required
    );
}

#[test]
fn offline_sibling_leftover_markers_are_aborted_at_startup() {
    let temp = tempfile::tempdir().unwrap();
    let local_account = AccountId::from_bytes([141; 32]);
    let root = peer_root();
    let peer_account = root.account_id();
    let first = authorize_peer_device(&root, 142, Vec::new(), 0);
    let fresh_root = second_peer_root();
    let fresh_peer = fresh_root.account_id();
    let fresh_first = authorize_peer_device(&fresh_root, 162, Vec::new(), 0);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .peer_governance()
        .merge_verified_closure(local_account, peer_account, std::slice::from_ref(&first))
        .unwrap();
    let (request, page, _) = sibling_exchange(
        local_account,
        peer_account,
        std::slice::from_ref(&first),
        150,
    );
    store.peer_governance_refresh().begin(request).unwrap();
    store.peer_governance_refresh().stage_page(&page).unwrap();
    let (fresh_request, _, _) = sibling_exchange(local_account, fresh_peer, &[fresh_first], 170);
    store
        .peer_governance_refresh()
        .begin(fresh_request)
        .unwrap();
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("leftover markers pass the audit");
    assert!(
        reopened
            .peer_governance()
            .snapshot(local_account, peer_account)
            .unwrap()
            .unwrap()
            .frontier
            .refresh_required
    );
    assert_eq!(
        reopened
            .peer_governance_refresh()
            .abort_leftover()
            .unwrap()
            .aborted,
        2
    );
    assert_eq!(
        reopened
            .peer_governance_refresh()
            .abort_leftover()
            .unwrap()
            .aborted,
        0
    );
    for peer in [peer_account, fresh_peer] {
        assert!(
            reopened
                .peer_governance_refresh()
                .marker(local_account, peer)
                .unwrap()
                .is_none()
        );
    }
    let cleaned = reopened
        .peer_governance()
        .snapshot(local_account, peer_account)
        .unwrap()
        .unwrap();
    assert_eq!(cleaned.operations, vec![first]);
    assert!(!cleaned.frontier.refresh_required);
    drop(reopened);
    Store::open(Some(temp.path())).expect("the audit holds after startup cleanup");
}

/// One leftover marker that does not decode is skipped and kept; the valid
/// leftover beside it is still aborted.
#[test]
fn an_unreadable_leftover_marker_does_not_stop_the_startup_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let local_account = AccountId::from_bytes([181; 32]);
    let root = second_peer_root();
    let peer = root.account_id();
    let first = authorize_peer_device(&root, 182, Vec::new(), 0);
    let store = Store::open(Some(temp.path())).unwrap();
    let (request, _, _) = sibling_exchange(local_account, peer, &[first], 190);
    store.peer_governance_refresh().begin(request).unwrap();
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
            "peer_governance_refresh",
        ))
        .unwrap()
        .insert([0_u8; 64].as_slice(), [1_u8, 2, 3].as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let cleanup = reopened.peer_governance_refresh().abort_leftover().unwrap();

    assert_eq!((cleanup.aborted, cleanup.skipped), (1, 1));
    assert!(
        reopened
            .peer_governance_refresh()
            .marker(local_account, peer)
            .unwrap()
            .is_none()
    );
}
