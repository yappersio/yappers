//! Rule G (AP-5): a rotating checkpoint's generation lineage and its anchor window.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedString},
    domain::{AccountOperationPayload, OperationCausalParents, ProfileSet},
    governance::{DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::{DocumentId, ManifestId, ScopeId},
    wire::{DeviceOperationKind, Ed25519Signature},
};

fn candidate(generation: u32, previous: Option<u8>) -> Candidate {
    Candidate {
        operation_id: OperationId::from_bytes([60; 32]),
        selector: (DeviceId::from_bytes([1; 32]), 1),
        source_seq: 1,
        checkpoint: AccountCheckpoint {
            version: WireVersion::new(),
            previous: previous.map(|marker| OperationId::from_bytes([marker; 32])),
            covered: BoundedVec::new(Vec::new()).unwrap(),
            current_count: 0,
            current_digest: [0; 32],
            ext: Default::default(),
        },
        core_generation: generation,
    }
}

#[test]
fn a_rotation_rests_on_a_held_previous_checkpoint_of_a_lower_generation() {
    let lineage = BTreeMap::from([(OperationId::from_bytes([50; 32]), 3)]);
    assert!(lineage_holds(&candidate(4, Some(50)), &lineage, 1));
    // A sibling that held newer containers it had not applied opens a later generation.
    assert!(lineage_holds(&candidate(6, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(3, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(2, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(4, Some(77)), &lineage, 1));
    // A restart without a previous checkpoint is legal inside the window.
    assert!(lineage_holds(&candidate(2, None), &lineage, 1));
}

#[test]
fn the_anchor_window_admits_anchor_plus_1024_and_refuses_one_more() {
    assert!(lineage_holds(
        &candidate(3 + 1024, None),
        &BTreeMap::new(),
        3
    ));
    assert!(!lineage_holds(
        &candidate(3 + 1025, None),
        &BTreeMap::new(),
        3
    ));
    assert!(lineage_holds(
        &candidate(u32::MAX, None),
        &BTreeMap::new(),
        u32::MAX
    ));
    assert!(lineage_holds(
        &candidate(u32::MAX, None),
        &BTreeMap::new(),
        u32::MAX - 1
    ));
}

/// A profile operation `index` accepts in a test source: only its id and source sequence matter to
/// checkpoint preparation, and a profile head is never in the rotating current set.
fn profile_operation(account_id: AccountId, index: u16) -> SignedOp {
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: BoundedString::new(format!("device {index}")).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: BoundedBytes::new(encode_canonical_body(&profile).unwrap()).unwrap(),
    };
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        scope_id: ScopeId::from_bytes([1; 32]),
        document_id: DocumentId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([3; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([4; 32]),
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: u64::from(index) + 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let operation_id = derive_operation_id(&id_body).unwrap();
    SignedOp {
        version: WireVersion::new(),
        unsigned: SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([5; 64]),
    }
}

/// Rule H (AP-5): 200 proof-only heads, more than the removed 120-index list cap, are all marked
/// in the bitmap and the rotation still prepares a checkpoint.
#[test]
fn a_checkpoint_with_two_hundred_proof_only_heads_rotates() {
    let account_id = AccountId::from_bytes([9; 32]);
    let manifest_id = ManifestId::from_bytes([8; 32]);
    let sources = (0..200_u16)
        .map(|index| {
            SourceReduction::from_test_evidence(
                account_id,
                DeviceId::from_bytes([u8::try_from(index).unwrap() + 1; 32]),
                manifest_id,
                vec![profile_operation(account_id, index)],
                0,
            )
        })
        .collect::<Vec<_>>();

    let (checkpoint, heads) = prepare_rotating_account_checkpoint(None, &sources, &[]).unwrap();
    assert_eq!(checkpoint.covered.as_slice().len(), 200);
    assert_eq!(heads.len(), 200);
    let proof_only = checkpoint
        .ext
        .proof_only
        .expect("every profile head is proof only");
    assert_eq!(
        proof_only
            .indexes(checkpoint.covered.as_slice().len())
            .count(),
        200
    );
    assert_eq!(checkpoint.current_count, 0);
    let bytes = encode_canonical_body(&checkpoint).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountCheckpoint>(&bytes).unwrap(),
        checkpoint
    );
}
