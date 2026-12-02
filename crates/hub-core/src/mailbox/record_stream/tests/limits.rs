//! The complete stream counts operations across page boundaries independently of bytes.

use super::*;
use crate::{
    bounded::BoundedVec,
    governance::{
        DeviceAuthorizedPayload, GovernanceActionKind, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceUnsigned, derive_governance_op_id,
    },
    governance::{GovernanceActionPayload, GovernanceRefs, GovernanceSigner},
    ids::{AccountId, DeviceId, IrohEndpointId},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion, X25519PublicKey},
};

fn operation() -> CanonicalBytes<GovernanceEnvelope, 262000> {
    let authorization = DeviceAuthorizedPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([1; 32]),
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([2; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([3; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        ext: Default::default(),
    };
    let body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([5; 32]),
        parents: GovernanceRefs::new(vec![]).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: GovernanceActionPayload::new(
            encode_canonical_body(&authorization).unwrap(),
        )
        .unwrap(),
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&GovernanceEnvelope {
        signer: GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&body).unwrap(),
            id_body: body,
        },
        signature: Ed25519Signature::from_bytes([0; 64]),
    })
    .unwrap()
}

#[test]
#[ignore = "boundary at the reachability ceiling: builds a million operations; run with --ignored"]
fn exact_operation_ceiling_succeeds_and_one_extra_operation_is_refused() {
    let operation = operation();
    let count = MAX_GOVERNANCE_OPERATIONS.div_ceil(512);
    let mut pages = (0..count)
        .map(|index| {
            let remaining = MAX_GOVERNANCE_OPERATIONS - index * 512;
            GovernancePageBytes::from_value(&GovernancePage {
                index: u32::try_from(index).unwrap(),
                operations: BoundedVec::new(vec![operation.clone(); remaining.min(512)]).unwrap(),
                last: index + 1 == count,
                ext: Default::default(),
            })
            .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        governance_summary(&pages).unwrap().pages,
        u32::try_from(count).unwrap()
    );
    let final_page = pages.last_mut().unwrap();
    let mut body = final_page.decode().unwrap();
    let mut operations = body.operations.into_inner();
    operations.push(operation);
    body.operations = BoundedVec::new(operations).unwrap();
    *final_page = GovernancePageBytes::from_value(&body).unwrap();
    assert!(matches!(
        governance_summary(&pages),
        Err(RecordFramingError::Bounds)
    ));
}
