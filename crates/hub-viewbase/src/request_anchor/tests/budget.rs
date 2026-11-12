//! The first exact proof remains usable when a later genuine closure exceeds the shared budget.
use super::*;
use crate::mailbox_request_test_support as canonical_fixture;
#[test]
fn receiver_accepts_first_anchor_without_reducing_a_later_over_budget_closure() {
    let root = root();
    let first = device(10);
    let author = device(20);
    let other = device(30);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let pending = authorize(
        &root,
        &author,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    let certificate = certificate(&root, &author, &pending, true);
    let cheap = proof(&author, &pending, 1);
    let other_auth = authorize(&root, &other, vec![pending.unsigned.governance_op_id], 2, 2);
    let mut operations = vec![genesis, pending.clone(), cheap.clone(), other_auth.clone()];
    let mut parent = other_auth.unsigned.governance_op_id;
    for height in 3..503 {
        let mut unsigned = proof(&other, &other_auth, 1).unsigned;
        unsigned.id_body.parents = hub_core::governance::GovernanceRefs::new(vec![parent]).unwrap();
        unsigned.id_body.logical_height = height;
        unsigned.governance_op_id =
            hub_core::governance::derive_governance_op_id(&unsigned.id_body).unwrap();
        let activation = other.sign_mailbox_activation(unsigned).unwrap();
        parent = activation.unsigned.governance_op_id;
        operations.push(activation);
    }
    let expensive = (2..=255)
        .map(|marker| {
            let mut unsigned = proof(&author, &pending, marker).unsigned;
            unsigned.id_body.parents =
                hub_core::governance::GovernanceRefs::new(vec![parent]).unwrap();
            unsigned.id_body.logical_height = 503;
            unsigned.governance_op_id =
                hub_core::governance::derive_governance_op_id(&unsigned.id_body).unwrap();
            author.sign_mailbox_activation(unsigned).unwrap()
        })
        .find(|proof| proof.unsigned.governance_op_id > cheap.unsigned.governance_op_id)
        .unwrap();
    // The root built on both proofs, so both stand (finding #4); the expensive one roots the
    // whole repeated chain of `other` below it too.
    let cheap_rooted = rooted(&root, &cheap, 100);
    let expensive_rooted = rooted(&root, &expensive, 105);
    operations.push(expensive);
    operations.push(cheap_rooted.clone());
    operations.push(expensive_rooted);
    let current = validate_complete_governance(root.account_id(), &operations).unwrap();
    let mut sender = RequestAnchorSearch::new(&operations, &current, &certificate).unwrap();
    let anchor = sender.canonical(&operations).unwrap();
    assert_eq!(sender.work().frontiers(), 1);
    assert_eq!(sender.work().reductions(), 1);
    let mut request = canonical_fixture::request(
        root.account_id(),
        hub_core::ids::AccountId::from_bytes([7; 32]),
        anchor.manifest_id,
    );
    request.ext.mailbox.as_mut().unwrap().certificate =
        hub_core::codec::CanonicalBytes::from_value(&certificate).unwrap();
    let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.issuer_device = author.device_id();
    ticket.issuer_generation = author.generation();
    request.ext.mailbox.as_mut().unwrap().reply_ticket =
        hub_core::codec::CanonicalBytes::from_value(
            &author
                .sign_mailbox_ticket(request.sender, request.recipient, ticket)
                .unwrap(),
        )
        .unwrap();
    request = author.sign_mailbox_request(request).unwrap();
    let mut receiver = RequestAnchorSearch::new(&operations, &current, &certificate).unwrap();
    let matched = receiver.matching(&operations, anchor.manifest_id).unwrap();
    assert_eq!(receiver.work().frontiers(), 1);
    assert_eq!(receiver.work().reductions(), 1);
    let latest = current.authority_snapshot().unwrap();
    let mut catalog = crate::ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(latest.manifest(), &operations, &current)
        .unwrap();
    catalog
        .validate_and_insert_from_trusted_anchor(&matched, latest.manifest().manifest_id)
        .unwrap();
    let reduced = crate::reduce_relationship_request(crate::RelationshipRequestInput {
        owner: request.recipient,
        peer: request.sender,
        request: &request,
        governance: Some(&current),
        manifests: &catalog,
        quarantine: crate::RelationshipLaneQuarantine::default(),
        freeze_openings: std::sync::Arc::from([]),
    });
    assert_eq!(
        reduced.status(),
        &crate::RelationshipRequestStatus::Accepted
    );
    let expensive_closure = operations
        .iter()
        .filter(|op| {
            op.unsigned.governance_op_id != cheap.unsigned.governance_op_id
                && op.unsigned.governance_op_id != cheap_rooted.unsigned.governance_op_id
        })
        .cloned()
        .collect::<Vec<_>>();
    let expensive_manifest = validate_complete_governance(root.account_id(), &expensive_closure)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .manifest_id;
    // Leave room for collecting/admitting this closure, but no ancestry work.
    // The fixture must not rely on repeated activations doing quadratic work.
    let remaining = 2 * expensive_closure.len();
    assert!(
        receiver
            .work
            .spend(MAX_MANIFEST_GOVERNANCE_OPERATIONS - remaining - receiver.work.steps())
    );
    assert_eq!(
        receiver.matching(&operations, expensive_manifest),
        Err(RequestAnchorError::MissingManifest)
    );
    assert_eq!(receiver.work().steps(), MAX_MANIFEST_GOVERNANCE_OPERATIONS);
    assert_eq!(
        receiver.matching(&operations, anchor.manifest_id).unwrap(),
        anchor
    );
}
