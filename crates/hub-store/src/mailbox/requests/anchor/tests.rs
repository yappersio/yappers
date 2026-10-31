//! Historical reconstruction is exact, cached, and independent of current permissions.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::{Entropy, authorize};
use hub_crypto::DeviceKeyBundle;
use hub_viewbase::{
    RelationshipLaneQuarantine, RelationshipRequestInput, RelationshipRequestStatus,
    reduce_relationship_request,
};
fn latest(account: AccountId, ops: &[GovernanceEnvelope]) -> (CompleteGovernance, ManifestCatalog) {
    let current = hub_viewbase::validate_complete_governance(account, ops).unwrap();
    let manifest = current.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&manifest, ops, &current)
        .unwrap();
    (current, catalog)
}
#[test]
fn reconstructs_exact_authorization_anchor_after_unrelated_governance_and_persists_it() {
    let (f, _, request) = super::super::tests::fixture();
    let anchor = ManifestId::from_bytes(request.ext.author_manifest_id.unwrap());
    let device = DeviceKeyBundle::generate(1, &mut Entropy(191)).unwrap();
    let first = &f.peer.authority.operations()[0];
    let next = authorize(
        &f.peer.root,
        &device,
        hub_core::ids::IrohEndpointId::from_bytes([191; 32]),
        vec![first.unsigned.governance_op_id],
        1,
    );
    let ops = vec![first.clone(), next];
    let (current, mut catalog) = latest(request.sender, &ops);
    assert!(catalog.manifest(anchor).is_none());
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
fn random_foreign_and_noncanonical_manifests_never_trigger_subset_search_or_insert() {
    let (f, _, mut request) = super::super::tests::fixture();
    let mut ops = f.peer.authority.operations().to_vec();
    let device = DeviceKeyBundle::generate(1, &mut Entropy(193)).unwrap();
    ops.push(authorize(
        &f.peer.root,
        &device,
        hub_core::ids::IrohEndpointId::from_bytes([192; 32]),
        vec![ops.last().unwrap().unsigned.governance_op_id],
        1,
    ));
    let older = latest(request.sender, &ops)
        .0
        .authority_snapshot()
        .unwrap()
        .manifest()
        .manifest_id;
    let other = DeviceKeyBundle::generate(1, &mut Entropy(194)).unwrap();
    ops.push(authorize(
        &f.peer.root,
        &other,
        hub_core::ids::IrohEndpointId::from_bytes([193; 32]),
        vec![ops.last().unwrap().unsigned.governance_op_id],
        2,
    ));
    let (current, catalog) = latest(request.sender, &ops);
    for anchor in [
        ManifestId::from_bytes([91; 32]),
        f.local.manifest().manifest_id,
        older,
    ] {
        request.ext.author_manifest_id = Some(anchor.into_bytes());
        request = f.peer.device.sign_mailbox_request(request).unwrap();
        let mut candidate = catalog.clone();
        assert!(matches!(
            f.store
                .mailbox()
                .resolve_request_anchor(&request, &ops, &current, &mut candidate)
                .unwrap(),
            RequestAnchorResolution::Buffered
        ));
        assert!(candidate.manifest(anchor).is_none());
        assert!(
            f.store
                .manifests()
                .get_trusted(request.sender, anchor)
                .unwrap()
                .is_none()
        );
    }
}
#[test]
fn outgoing_intent_refuses_a_signed_noncanonical_anchor() {
    let (f, mut request, recipient) = super::super::outbox_tests::outgoing();
    request.ext.author_manifest_id = Some([83; 32]);
    request = f.local.device.sign_mailbox_request(request).unwrap();
    assert!(matches!(
        f.store.mailbox().prepare_request_intent(
            request,
            &recipient,
            1100,
            |_| Some(crate::mailbox::test_support::owner_service().public_key()),
            &mut Entropy(195)
        ),
        Err(MailboxError::PendingAuthority | MailboxError::InvalidInput(_))
    ));
}

#[test]
fn one_hundred_negative_reductions_share_work_and_new_heads_invalidate_the_memo() {
    let f = crate::mailbox::test_support::Fixture::with_accounts(207, 208, false);
    let (_, _, mut request) = super::super::tests::fixture();
    request.sender = f.peer.account();
    request.certificate = CanonicalBytes::from_value(&f.peer.certificate).unwrap();
    request.ext.author_manifest_id = Some([231; 32]);
    let mut operations = f.peer.authority.operations().to_vec();
    let before = DERIVATIONS.with(std::cell::Cell::get);
    for _ in 0..100 {
        let (current, mut catalog) = latest(request.sender, &operations);
        assert!(matches!(
            f.store
                .mailbox()
                .resolve_request_anchor(&request, &operations, &current, &mut catalog)
                .unwrap(),
            RequestAnchorResolution::Buffered
        ));
    }
    assert_eq!(DERIVATIONS.with(std::cell::Cell::get), before + 1);
    let next = DeviceKeyBundle::generate(1, &mut Entropy(232)).unwrap();
    operations.push(authorize(
        &f.peer.root,
        &next,
        hub_core::ids::IrohEndpointId::from_bytes([233; 32]),
        vec![operations[0].unsigned.governance_op_id],
        1,
    ));
    let (current, mut catalog) = latest(request.sender, &operations);
    assert!(matches!(
        f.store
            .mailbox()
            .resolve_request_anchor(&request, &operations, &current, &mut catalog)
            .unwrap(),
        RequestAnchorResolution::Buffered
    ));
    assert_eq!(DERIVATIONS.with(std::cell::Cell::get), before + 2);
}

mod activation;

#[test]
fn a_known_anchor_does_not_waive_the_certified_authorization_binding() {
    let (f, _, original) = super::super::tests::fixture();
    let extra = DeviceKeyBundle::generate(1, &mut Entropy(235)).unwrap();
    let first = f.peer.authority.operations()[0].clone();
    let other = authorize(
        &f.peer.root,
        &extra,
        hub_core::ids::IrohEndpointId::from_bytes([236; 32]),
        vec![first.unsigned.governance_op_id],
        1,
    );
    let operations = vec![first.clone(), other.clone()];
    let (current, mut catalog) = latest(original.sender, &operations);
    let historical = latest(original.sender, &[first])
        .0
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    catalog
        .validate_and_insert_from_trusted_anchor(
            &historical,
            current.authority_snapshot().unwrap().manifest().manifest_id,
        )
        .unwrap();
    for authorization in [[237; 32], other.unsigned.governance_op_id.into_bytes()] {
        let mut request = original.clone();
        let mut certificate = request.certificate.decode().unwrap();
        certificate.authorization_id = authorization;
        request.certificate = CanonicalBytes::from_value(
            &f.peer
                .root
                .sign_mailbox_device_certificate(certificate)
                .unwrap(),
        )
        .unwrap();
        request = f.peer.device.sign_mailbox_request(request).unwrap();
        let resolution = f
            .store
            .mailbox()
            .resolve_request_anchor(&request, &operations, &current, &mut catalog)
            .unwrap();
        if authorization == [237; 32] {
            assert!(matches!(
                resolution,
                RequestAnchorResolution::GovernanceUnavailable
            ));
        } else {
            assert!(matches!(resolution, RequestAnchorResolution::Unauthorized));
        }
    }
}

#[test]
fn alternating_complete_governance_views_reuse_both_negative_memos() {
    let (f, _, mut request) = super::super::tests::fixture();
    request.ext.author_manifest_id = Some([231; 32]);
    request = f.peer.device.sign_mailbox_request(request).unwrap();
    let mut ops = f.peer.authority.operations().to_vec();
    let device = DeviceKeyBundle::generate(1, &mut Entropy(232)).unwrap();
    ops.push(authorize(
        &f.peer.root,
        &device,
        hub_core::ids::IrohEndpointId::from_bytes([233; 32]),
        vec![ops.last().unwrap().unsigned.governance_op_id],
        1,
    ));
    let first_ops = ops.clone();
    let first = latest(request.sender, &first_ops);
    let other = DeviceKeyBundle::generate(1, &mut Entropy(234)).unwrap();
    ops.push(authorize(
        &f.peer.root,
        &other,
        hub_core::ids::IrohEndpointId::from_bytes([235; 32]),
        vec![ops.last().unwrap().unsigned.governance_op_id],
        2,
    ));
    let second = latest(request.sender, &ops);
    for ((current, catalog), operations) in [(&first, &first_ops), (&second, &ops)] {
        f.store
            .mailbox()
            .resolve_request_anchor(&request, operations, current, &mut catalog.clone())
            .unwrap();
    }
    let before = DERIVATIONS.with(std::cell::Cell::get);
    for _ in 0..100 {
        for ((current, catalog), operations) in [(&first, &first_ops), (&second, &ops)] {
            assert!(matches!(
                f.store
                    .mailbox()
                    .resolve_request_anchor(&request, operations, current, &mut catalog.clone())
                    .unwrap(),
                RequestAnchorResolution::Buffered
            ));
        }
    }
    assert_eq!(DERIVATIONS.with(std::cell::Cell::get), before);
}

#[test]
fn a_known_anchor_checks_binding_without_creating_a_frontier_search() {
    let (f, _, request) = super::super::tests::fixture();
    let operations = f.peer.authority.operations();
    let (current, mut catalog) = latest(request.sender, operations);
    let before = DERIVATIONS.with(std::cell::Cell::get);
    assert!(matches!(
        f.store
            .mailbox()
            .resolve_request_anchor(&request, operations, &current, &mut catalog)
            .unwrap(),
        RequestAnchorResolution::Ready
    ));
    assert_eq!(DERIVATIONS.with(std::cell::Cell::get), before);
}
