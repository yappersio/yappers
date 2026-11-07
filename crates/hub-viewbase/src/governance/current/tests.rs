//! Current account payloads share causal activation/revocation rules with the existing reducer.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::governance::test_support::{activate, authorize, device, root, unsigned};
use hub_core::{
    governance::{DeviceRevokedWithLanesPayload, derive_governance_op_id},
    wire::{SparseMerkleRoot, WireVersion},
};
#[test]
fn pending_device_requires_its_accepted_activation_and_revocation_survives_union() {
    let root = root();
    let first = device(10);
    let second = device(20);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let pending = authorize(
        &root,
        &second,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    let before = ValidatedMailboxAuthority::validate(
        root.account_id(),
        vec![pending.clone(), genesis.clone()],
    )
    .unwrap();
    assert_eq!(before.manifest().unwrap().id_body.active_devices.len(), 1);
    let active = activate(&root, &second, &pending);
    let current = ValidatedMailboxAuthority::validate(
        root.account_id(),
        vec![active.clone(), genesis.clone(), pending.clone()],
    )
    .unwrap();
    assert_eq!(current.manifest().unwrap().id_body.active_devices.len(), 2);
    let revoke = root
        .sign_mailbox_governance(unsigned(
            root.account_id(),
            GovernanceActionKind::REVOKE_WITH_LANES,
            encode_canonical_body(&DeviceRevokedWithLanesPayload {
                version: WireVersion::new(),
                device_id: second.device_id(),
                device_generation: 1,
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
    let newer = ValidatedMailboxAuthority::validate(
        root.account_id(),
        vec![genesis, pending, active, revoke],
    )
    .unwrap();
    for union in [
        current.union(&newer).unwrap(),
        newer.union(&current).unwrap(),
    ] {
        assert!(union.known_revoked(second.device_id(), 1));
        assert!(!union.known_revoked(second.device_id(), 2));
        assert_eq!(union.manifest().unwrap().id_body.active_devices.len(), 1);
        assert_eq!(union.fingerprint(), newer.fingerprint());
    }
}
#[test]
fn incomplete_or_bad_signature_evidence_never_produces_a_closed_witness() {
    let root = root();
    let first = device(30);
    let second = device(40);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let pending = authorize(
        &root,
        &second,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    assert!(matches!(
        ValidatedMailboxAuthority::validate(root.account_id(), vec![pending]),
        Err(MailboxAuthorityError::Incomplete)
    ));
    let mut invalid = genesis;
    invalid.signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert!(matches!(
        ValidatedMailboxAuthority::validate(root.account_id(), vec![invalid]),
        Err(MailboxAuthorityError::Rejected)
    ));
}
#[test]
fn manually_constructed_future_critical_manifest_and_operations_stay_unknown() {
    let root = root();
    let first = device(50);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let witness =
        ValidatedMailboxAuthority::validate(root.account_id(), vec![genesis.clone()]).unwrap();
    let mut manifest = witness.manifest().unwrap().clone();
    let mut raw = encode_canonical_body(&manifest.id_body).unwrap();
    raw.extend_from_slice(&[3, 3, 1, 7]);
    manifest.id_body = hub_core::codec::decode_canonical_body_preserving_unknown(&raw)
        .unwrap()
        .0;
    manifest.manifest_id = hub_core::manifest::derive_manifest_id(&manifest.id_body).unwrap();
    assert!(matches!(
        witness.with_manifest(manifest),
        Err(MailboxAuthorityError::Canonical(
            CanonicalWireError::Unknown(_)
        ))
    ));
    let mut operation = genesis;
    let mut raw = encode_canonical_body(&operation.unsigned.id_body).unwrap();
    raw.extend_from_slice(&[3, 3, 1, 8]);
    operation.unsigned.id_body = hub_core::codec::decode_canonical_body_preserving_unknown(&raw)
        .unwrap()
        .0;
    operation.unsigned.governance_op_id =
        derive_governance_op_id(&operation.unsigned.id_body).unwrap();
    assert!(matches!(
        ValidatedMailboxAuthority::validate(root.account_id(), vec![operation]),
        Err(MailboxAuthorityError::Canonical(
            CanonicalWireError::Unknown(_)
        ))
    ));
}
