//! Actor shape checks apply before any signature or control mutation.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    codec::{CanonicalBytes, encode_canonical_body},
    governance::{
        DeviceActivatedPayload, GovernanceActionPayload, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceRefs, GovernanceSigner, GovernanceUnsigned, derive_governance_op_id,
    },
    ids::{AccountId, DeviceId, GovernanceOpId},
    mailbox::provisioning::ActivationRule,
    pairing_bootstrap::PairingBootstrapHash,
    wire::{Ed25519PublicKey, GovernanceActionKind, WireVersion},
};

fn activation() -> CanonicalBytes<GovernanceEnvelope, 2048> {
    let payload = DeviceActivatedPayload {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes([2; 32]),
        device_generation: 1,
        authorization_op_id: GovernanceOpId::from_bytes([3; 32]),
        bootstrap_hash: PairingBootstrapHash::from_bytes([4; 32]),
        ext: Default::default(),
    };
    let id_body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: payload.account_id,
        parents: GovernanceRefs::new(vec![payload.authorization_op_id]).unwrap(),
        logical_height: 1,
        action_kind: GovernanceActionKind::DEVICE_ACTIVATED,
        action_schema_version: 1,
        action_payload: GovernanceActionPayload::new(encode_canonical_body(&payload).unwrap())
            .unwrap(),
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&GovernanceEnvelope {
        signer: GovernanceSigner::Device {
            signing_public_key: Ed25519PublicKey::from_bytes([5; 32]),
        },
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([6; 64]),
    })
    .unwrap()
}

fn roster(pending: bool) -> CanonicalBytes<RootSlotRoster, 11368> {
    let mut roster = super::super::control_tests::roster();
    if pending {
        let mut slots = roster.slots.into_inner();
        let mut actor = slots[0].decode().unwrap();
        actor.pending = true;
        actor.activation_rule = Some(
            CanonicalBytes::from_value(&ActivationRule {
                account: AccountId::from_bytes([1; 32]),
                device: DeviceId::from_bytes([2; 32]),
                generation: 1,
                signing_key: [5; 32],
                authorization_id: [3; 32],
                ext: Default::default(),
            })
            .unwrap(),
        );
        slots[0] = CanonicalBytes::from_value(&actor).unwrap();
        roster.slots = BoundedVec::new(slots).unwrap();
    }
    CanonicalBytes::from_value(&roster).unwrap()
}

#[test]
fn plan_set_requires_an_included_active_actor() {
    let mut value = PlanSet {
        roster: roster(false),
        actor_slot: SlotId::from_bytes([7; 16]),
        signature: Ed25519Signature::from_bytes([6; 64]),
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&value).is_ok());
    value.actor_slot = SlotId::from_bytes([9; 16]);
    assert!(encode_canonical_body(&value).is_err());
    value.actor_slot = SlotId::from_bytes([7; 16]);
    value.roster = roster(true);
    assert!(encode_canonical_body(&value).is_err());
}

#[test]
fn control_mutation_requires_activation_exactly_for_pending_actor() {
    let mut value = ControlMutation {
        roster: roster(false),
        actor_slot: SlotId::from_bytes([7; 16]),
        activation: None,
        signature: Ed25519Signature::from_bytes([6; 64]),
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&value).is_ok());
    value.activation = Some(activation());
    assert!(encode_canonical_body(&value).is_err());
    value.roster = roster(true);
    assert!(encode_canonical_body(&value).is_ok());
    value.activation = None;
    assert!(encode_canonical_body(&value).is_err());
}
