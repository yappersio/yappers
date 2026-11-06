//! A cached future peer operation stays opaque, counted and isolated from other peers.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::UnknownPart,
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceOpIdBody, GovernanceRefs, GovernanceSigner,
        GovernanceUnsigned, derive_governance_op_id,
    },
    ids::DeviceId,
    wire::{Ed25519Signature, GovernanceActionKind, SparseMerkleRoot},
};

#[test]
fn cached_future_peer_authority_is_read_only_and_does_not_poison_other_peer_reads() {
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let payload = DeviceRevokedWithLanesPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
        ext: hub_core::governance::DeviceRevokedExt {
                revoked_at_ms: Some(1),
                ..Default::default()
            },
    };
    let body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: peer,
        parents: GovernanceRefs::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        ext: postcard::from_bytes(&[3, 3, 1, 0xa5]).unwrap(),
    };
    let operation_id = derive_governance_op_id(&body).unwrap();
    let envelope = GovernanceEnvelope {
        signer: GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: operation_id,
            id_body: body,
        },
        signature: Ed25519Signature::from_bytes([4; 64]),
    };
    let raw = postcard::to_allocvec(&envelope).unwrap();
    let key = evidence_key(local, peer, operation_id);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
        .unwrap()
        .insert(key.as_slice(), raw.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.peer_governance().snapshot(local, peer),
        Err(PeerGovernanceStoreError::Store(StoreError::UnknownBody(
            UnknownPart::CriticalField(3)
        )))
    ));
    assert!(
        store
            .peer_governance()
            .snapshot(local, AccountId::from_bytes([9; 32]))
            .unwrap()
            .is_none()
    );
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::PEER_GOVERNANCE_EVIDENCE)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        raw
    );
}
