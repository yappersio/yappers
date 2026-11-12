//! Activation anchors remain historical while current governance continues to decide permission.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use super::*;
use crate::{
    governance::test_support::{activate, authorize, device, root, unsigned},
    validate_complete_governance,
};
use hub_core::{codec::encode_canonical_body, wire::WireVersion};

/// A root authorization of a filler device resting on `activation`: the root built on it, so it
/// stands beside other activations of its device generation (finding #4).
fn rooted(
    root: &hub_crypto::RootSigningKey,
    activation: &GovernanceEnvelope,
    seed: u8,
) -> GovernanceEnvelope {
    authorize(
        root,
        &device(seed),
        vec![activation.unsigned.governance_op_id],
        activation.unsigned.id_body.logical_height + 1,
        1,
    )
}

fn certificate(
    root: &hub_crypto::RootSigningKey,
    device: &hub_crypto::DeviceKeyBundle,
    authorization: &GovernanceEnvelope,
    pending: bool,
) -> DeviceCertificate {
    root.sign_mailbox_device_certificate(DeviceCertificate {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_key: device.signing_key().public_key().into_bytes(),
        encryption_key: device.encryption_key().public_key().into_bytes(),
        pending,
        authorization_id: authorization.unsigned.governance_op_id.into_bytes(),
        root_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}
fn anchors(
    ops: &[GovernanceEnvelope],
    cert: &DeviceCertificate,
) -> (
    Result<Vec<DeviceManifest>, RequestAnchorError>,
    RequestAnchorWork,
) {
    let current = validate_complete_governance(ops[0].unsigned.id_body.account_id, ops).unwrap();
    let mut search = match RequestAnchorSearch::new(ops, &current, cert) {
        Ok(search) => search,
        Err(error) => return (Err(error), RequestAnchorWork::default()),
    };
    let _ = search.matching(ops, hub_core::ids::ManifestId::from_bytes([255; 32]));
    let result = if search.manifests.is_empty() {
        Err(RequestAnchorError::MissingManifest)
    } else {
        Ok(search.manifests.clone())
    };
    (result, search.work.clone())
}
fn proof(
    author: &hub_crypto::DeviceKeyBundle,
    pending: &GovernanceEnvelope,
    marker: u8,
) -> GovernanceEnvelope {
    author
        .sign_mailbox_activation(unsigned(
            pending.unsigned.id_body.account_id,
            GovernanceActionKind::DEVICE_ACTIVATED,
            encode_canonical_body(&DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: pending.unsigned.id_body.account_id,
                device_id: author.device_id(),
                device_generation: author.generation(),
                authorization_op_id: pending.unsigned.governance_op_id,
                bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                    [marker; 32],
                ),
                ext: Default::default(),
            })
            .unwrap(),
            vec![pending.unsigned.governance_op_id],
            pending.unsigned.id_body.logical_height + 1,
            1,
        ))
        .unwrap()
}
#[test]
fn schema_one_anchor_is_authorization_and_later_operations_do_not_change_it() {
    let root = root();
    let author = device(10);
    let genesis = authorize(&root, &author, vec![], 0, 1);
    let cert = certificate(&root, &author, &genesis, false);
    let first = anchors(std::slice::from_ref(&genesis), &cert).0;
    let mut operations = vec![genesis];
    for index in 0..50 {
        let next = authorize(
            &root,
            &author,
            vec![operations.last().unwrap().unsigned.governance_op_id],
            index + 1,
            1,
        );
        operations.push(next);
    }
    assert_eq!(anchors(&operations, &cert).0, first);
}
#[test]
fn pending_author_has_no_anchor_until_activation_and_keys_must_match() {
    let root = root();
    let first = device(10);
    let author = device(20);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let pending = authorize(
        &root,
        &author,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    let cert = certificate(&root, &author, &pending, true);
    let mut operations = vec![genesis, pending.clone()];
    let (before, work) = anchors(&operations, &cert);
    assert_eq!(before, Err(RequestAnchorError::MissingActivation));
    assert_eq!(work.reductions(), 0);
    operations.push(activate(&root, &author, &pending));
    let (after, work) = anchors(&operations, &cert);
    assert!(matches!(after, Ok(ref values) if values.len()==1));
    assert_eq!(work.reductions(), 1);
    let mut wrong = cert.clone();
    wrong.signing_key = [99; 32];
    assert_eq!(
        anchors(&operations, &wrong).0,
        Err(RequestAnchorError::Unauthorized)
    );
    wrong = cert;
    wrong.authorization_id = [98; 32];
    assert_eq!(
        anchors(&operations, &wrong).0,
        Err(RequestAnchorError::GovernanceUnavailable)
    );
}
#[test]
fn only_the_four_lowest_accepted_activation_frontiers_share_one_budget() {
    let root = root();
    let first = device(10);
    let author = device(20);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let pending = authorize(
        &root,
        &author,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    let cert = certificate(&root, &author, &pending, true);
    let mut proofs = Vec::new();
    for marker in 1..=8 {
        proofs.push(proof(&author, &pending, marker));
    }
    proofs.sort_by_key(|proof| proof.unsigned.governance_op_id);
    let mut operations = vec![genesis, pending];
    operations.extend(proofs.clone());
    for (index, proof) in proofs.iter().enumerate() {
        operations.push(rooted(&root, proof, 100 + 5 * index as u8));
    }
    let (derived, work) = anchors(&operations, &cert);
    let Ok(values) = derived else {
        panic!("accepted activation anchors");
    };
    assert_eq!(values.len(), 4);
    assert_eq!(work.reductions(), 4);
    assert!(work.steps() <= MAX_MANIFEST_GOVERNANCE_OPERATIONS);
    for (manifest, proof) in values.iter().zip(&proofs) {
        assert_eq!(
            manifest.id_body.governance_heads.as_slice(),
            &[proof.unsigned.governance_op_id]
        );
    }
}

#[test]
fn historical_anchor_survives_freeze_but_conflicting_authorizations_do_no_closure_work() {
    use hub_core::{
        governance::{DeviceRevokedWithLanesPayload, GovernanceRefs},
        wire::SparseMerkleRoot,
    };
    let root = root();
    let initial = device(10);
    let author = device(20);
    let genesis = authorize(&root, &initial, vec![], 0, 1);
    let pending = authorize(
        &root,
        &author,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    let cert = certificate(&root, &author, &pending, true);
    let active = activate(&root, &author, &pending);
    let ops = vec![genesis.clone(), pending.clone(), active.clone()];
    let before = anchors(&ops, &cert).0;
    let revoke = root
        .sign_mailbox_governance(unsigned(
            root.account_id(),
            GovernanceActionKind::REVOKE_WITH_LANES,
            encode_canonical_body(&DeviceRevokedWithLanesPayload {
                version: WireVersion::new(),
                device_id: author.device_id(),
                device_generation: author.generation(),
                frozen_seq: 0,
                frozen_head: None,
                relationship_lane_map_root: SparseMerkleRoot::from_bytes([0; 32]),
                room_lane_map_root: None,
                ext: hub_core::governance::DeviceRevokedExt {
                    revoked_at_ms: Some(1),
                    ..Default::default()
                },
            })
            .unwrap(),
            vec![active.unsigned.governance_op_id],
            3,
            1,
        ))
        .unwrap();
    let mut frozen = ops;
    frozen.push(revoke);
    assert_eq!(anchors(&frozen, &cert).0, before);
    let mut conflicting = pending.unsigned.clone();
    let mut payload: DeviceAuthorizedPayload =
        decode_canonical_body(conflicting.id_body.action_payload.as_slice()).unwrap();
    payload.encryption_public_key = hub_core::wire::X25519PublicKey::from_bytes([99; 32]);
    conflicting.id_body.action_payload = hub_core::governance::GovernanceActionPayload::new(
        encode_canonical_body(&payload).unwrap(),
    )
    .unwrap();
    conflicting.id_body.parents =
        GovernanceRefs::new(vec![genesis.unsigned.governance_op_id]).unwrap();
    conflicting.governance_op_id =
        hub_core::governance::derive_governance_op_id(&conflicting.id_body).unwrap();
    let conflicting = root.sign_mailbox_governance(conflicting).unwrap();
    let (result, work) = anchors(&[genesis, pending, conflicting], &cert);
    assert_eq!(result, Err(RequestAnchorError::GovernanceUnavailable));
    assert_eq!(work.steps(), 0);
}
#[test]
fn exhaustion_is_buffered_without_exceeding_the_aggregate_budget() {
    let root = root();
    let author = device(10);
    let genesis = authorize(&root, &author, vec![], 0, 1);
    let cert = certificate(&root, &author, &genesis, false);
    let current =
        validate_complete_governance(root.account_id(), std::slice::from_ref(&genesis)).unwrap();
    let mut search =
        RequestAnchorSearch::new(std::slice::from_ref(&genesis), &current, &cert).unwrap();
    search.work.steps = MAX_MANIFEST_GOVERNANCE_OPERATIONS - 1;
    assert_eq!(
        search.canonical(&[genesis]),
        Err(RequestAnchorError::MissingManifest)
    );
    assert_eq!(search.work().steps(), MAX_MANIFEST_GOVERNANCE_OPERATIONS);
    assert_eq!(search.work().reductions(), 0);
}

#[test]
fn later_candidate_budget_exhaustion_keeps_an_earlier_exact_anchor() {
    let root = root();
    let first = device(10);
    let author = device(20);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let pending = authorize(
        &root,
        &author,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    let cert = certificate(&root, &author, &pending, true);
    let mut proofs = [proof(&author, &pending, 11), proof(&author, &pending, 12)];
    proofs.sort_by_key(|proof| proof.unsigned.governance_op_id);
    let mut operations = vec![
        genesis,
        pending,
        proofs[0].clone(),
        rooted(&root, &proofs[0], 100),
    ];
    let (first, cost) = anchors(&operations, &cert);
    operations.push(proofs[1].clone());
    operations.push(rooted(&root, &proofs[1], 105));
    let current = validate_complete_governance(root.account_id(), &operations).unwrap();
    let expected = first.unwrap().remove(0);
    let mut search = RequestAnchorSearch::new(&operations, &current, &cert).unwrap();
    search.work.steps = MAX_MANIFEST_GOVERNANCE_OPERATIONS - cost.steps() - 1;
    assert_eq!(
        search.matching(&operations, expected.manifest_id).unwrap(),
        expected
    );
    assert_eq!(search.work().reductions(), 1);
    assert_eq!(search.work().frontiers(), 1);
    assert_eq!(
        search.work().steps(),
        MAX_MANIFEST_GOVERNANCE_OPERATIONS - 1
    );
    assert_eq!(
        search.matching(
            &operations,
            hub_core::ids::ManifestId::from_bytes([254; 32])
        ),
        Err(RequestAnchorError::MissingManifest)
    );
    assert_eq!(
        search.matching(&operations, expected.manifest_id).unwrap(),
        expected
    );
    assert_eq!(search.work().frontiers(), 2);
}

mod budget;
