//! Canonical anchors survive a full unrelated authority advance and retain frozen historical evidence.
use super::*;
use crate::mailbox::test_support::Fixture;

fn advanced_ops(f: &Fixture) -> Vec<GovernanceEnvelope> {
    let paired = DeviceKeyBundle::generate(1, &mut Entropy(191)).unwrap();
    let lost = DeviceKeyBundle::generate(1, &mut Entropy(192)).unwrap();
    let mut ops = f.peer.authority.operations().to_vec();
    for (height, device) in [(1, &lost), (2, &paired)] {
        ops.push(authorize(
            &f.peer.root,
            device,
            hub_core::ids::IrohEndpointId::from_bytes([191; 32]),
            vec![ops.last().unwrap().unsigned.governance_op_id],
            height,
        ));
    }
    ops.push(
        f.peer
            .root
            .revoke_device_with_lanes(
                lost.device_id(),
                lost.generation(),
                0,
                None,
                hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
                None,
                hub_core::governance::GovernanceRefs::new(vec![
                    ops.last().unwrap().unsigned.governance_op_id,
                ])
                .unwrap(),
                3,
                1,
            )
            .unwrap(),
    );
    for height in 4..54 {
        ops.push(authorize(
            &f.peer.root,
            &paired,
            hub_core::ids::IrohEndpointId::from_bytes([191; 32]),
            vec![ops.last().unwrap().unsigned.governance_op_id],
            height,
        ));
    }
    ops
}

#[test]
fn reconstructs_exact_authorization_anchor_after_unrelated_governance_and_persists_it() {
    let (f, _, request) = crate::mailbox::requests::tests::fixture();
    let anchor = ManifestId::from_bytes(request.ext.author_manifest_id.unwrap());
    let ops = advanced_ops(&f);
    let (current, mut catalog) = latest(request.sender, &ops);
    assert!(catalog.manifest(anchor).is_none());
    assert!(
        f.store
            .manifests()
            .get_trusted(request.sender, anchor)
            .unwrap()
            .is_none()
    );
    let id = hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
        .unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .resolve_request_anchor(&request, &ops, &current, &mut catalog)
            .unwrap(),
        RequestAnchorResolution::Ready
    ));
    let node = reduce_relationship_request(RelationshipRequestInput {
        owner: request.recipient,
        peer: request.sender,
        request: &request,
        governance: Some(&current),
        manifests: &catalog,
        quarantine: RelationshipLaneQuarantine::default(),
        freeze_openings: std::sync::Arc::from([]),
    });
    assert_eq!(node.status(), &RelationshipRequestStatus::Accepted);
    assert_eq!(
        node.accepted().unwrap().provenance.author_manifest_id,
        anchor
    );
    assert_eq!(node.accepted().unwrap().event_id, id);
    assert!(
        f.store
            .manifests()
            .get_trusted(request.sender, anchor)
            .unwrap()
            .is_some()
    );
    let before = DERIVATIONS.with(std::cell::Cell::get);
    for _ in 0..100 {
        let (_, mut catalog) = latest(request.sender, &ops);
        assert!(matches!(
            f.store
                .mailbox()
                .resolve_request_anchor(&request, &ops, &current, &mut catalog)
                .unwrap(),
            RequestAnchorResolution::Ready
        ));
    }
    assert_eq!(DERIVATIONS.with(std::cell::Cell::get), before);
}

#[test]
fn deriving_the_author_anchor_after_freeze_retains_history_without_admitting_pending_consent() {
    let (f, _, request) = crate::mailbox::requests::tests::fixture();
    let mut ops = advanced_ops(&f);
    ops.push(
        f.peer
            .root
            .revoke_device_with_lanes(
                f.peer.device.device_id(),
                f.peer.device.generation(),
                0,
                None,
                hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
                None,
                hub_core::governance::GovernanceRefs::new(vec![
                    ops.last().unwrap().unsigned.governance_op_id,
                ])
                .unwrap(),
                54,
                1,
            )
            .unwrap(),
    );
    let (current, mut catalog) = latest(request.sender, &ops);
    let anchor = ManifestId::from_bytes(request.ext.author_manifest_id.unwrap());
    assert!(catalog.manifest(anchor).is_none());
    assert!(
        f.store
            .manifests()
            .get_trusted(request.sender, anchor)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        f.store
            .mailbox()
            .resolve_request_anchor(&request, &ops, &current, &mut catalog)
            .unwrap(),
        RequestAnchorResolution::Ready
    ));
    assert!(catalog.manifest(anchor).is_some());
    assert!(
        f.store
            .manifests()
            .get_trusted(request.sender, anchor)
            .unwrap()
            .is_some()
    );
    let node = reduce_relationship_request(RelationshipRequestInput {
        owner: request.recipient,
        peer: request.sender,
        request: &request,
        governance: Some(&current),
        manifests: &catalog,
        quarantine: RelationshipLaneQuarantine::default(),
        freeze_openings: std::sync::Arc::from([]),
    });
    assert_eq!(
        node.status(),
        &RelationshipRequestStatus::Rejected(
            hub_viewbase::RelationshipLaneRejectionReason::FreezeExcluded
        )
    );
    assert!(node.accepted().is_none());
}
