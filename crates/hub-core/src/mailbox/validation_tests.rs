//! Negative vectors for account bindings, reserved authority and bounded records.
//!
//! These pure codec checks prevent invalid identities or impossible declarations
//! from reaching authority/storage decisions; future semantics stay Unknown.
#![allow(clippy::unwrap_used)]

use super::bootstrap::SlotProposal;
use super::bootstrap::SlotProposalBatch;
use super::bootstrap::SlotProposalPurpose;
use super::grants::AuthorityReadGrant;
use super::grants::GrantState;
use super::ids::AllocationId;
use super::ids::GrantId;
use super::ids::SlotId;
use super::ids::StoreId;
use super::provisioning::ActivationRule;
use super::provisioning::RosterSlot;
use super::records::RecordHead;
use super::records::RecordKind;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId},
    wire::Ed25519Signature,
};

fn rule() -> ActivationRule {
    ActivationRule {
        account: AccountId::from_bytes([1; 32]),
        device: DeviceId::from_bytes([2; 32]),
        generation: 1,
        signing_key: [3; 32],
        authorization_id: [4; 32],
        ext: Default::default(),
    }
}

fn proposal(store: u8) -> CanonicalBytes<SlotProposal, 224> {
    CanonicalBytes::from_value(&SlotProposal {
        store_id: StoreId::from_bytes([store; 16]),
        allocation: AllocationId::from_bytes([3; 32]),
        slot: SlotId::from_bytes([4; 16]),
        slot_key: [5; 32],
        slot_signature: Ed25519Signature::from_bytes([6; 64]),
        ext: Default::default(),
    })
    .unwrap()
}

fn batch(stores: &[u8]) -> SlotProposalBatch {
    SlotProposalBatch {
        account: AccountId::from_bytes([1; 32]),
        device: DeviceId::from_bytes([2; 32]),
        generation: 1,
        purpose: SlotProposalPurpose::PAIRING,
        context: [3; 32],
        proposals: BoundedVec::new(stores.iter().copied().map(proposal).collect()).unwrap(),
        device_signature: Ed25519Signature::from_bytes([4; 64]),
        ext: Default::default(),
    }
}

fn head(pages: u32, total: u32) -> RecordHead {
    RecordHead {
        kind: RecordKind::RECOVERY,
        revision: 1,
        record_id: [1; 32],
        page_count: pages,
        total_bytes: total,
        digest: [2; 32],
        plaintext_hash: [3; 32],
        publisher_slot: SlotId::from_bytes([4; 16]),
        expected_current: None,
        signature: Ed25519Signature::from_bytes([5; 64]),
        ext: Default::default(),
    }
}

#[test]
fn activation_rule_rejects_missing_certified_binding() {
    assert!(encode_canonical_body(&rule()).is_ok());
    let mutations: &[fn(&mut ActivationRule)] = &[
        |value| value.account = AccountId::from_bytes([0; 32]),
        |value| value.device = DeviceId::from_bytes([0; 32]),
        |value| value.generation = 0,
        |value| value.signing_key = [0; 32],
        |value| value.authorization_id = [0; 32],
    ];
    for mutate in mutations {
        let mut value = rule();
        mutate(&mut value);
        assert!(encode_canonical_body(&value).is_err());
    }
}

#[test]
fn zero_slot_is_never_a_device_slot_and_pending_rules_are_exact() {
    let mut slot = RosterSlot {
        slot: SlotId::from_bytes([1; 16]),
        slot_key: [2; 32],
        pending: true,
        activation_rule: Some(CanonicalBytes::from_value(&rule()).unwrap()),
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&slot).is_ok());
    slot.slot = SlotId::from_bytes([0; 16]);
    assert!(encode_canonical_body(&slot).is_err());
    slot.slot = SlotId::from_bytes([1; 16]);
    slot.slot_key = [0; 32];
    assert!(encode_canonical_body(&slot).is_err());
    slot.slot_key = [2; 32];
    slot.pending = false;
    assert!(encode_canonical_body(&slot).is_err());
    slot.activation_rule = None;
    assert!(encode_canonical_body(&slot).is_ok());
}

#[test]
fn slot_proposals_require_nonempty_ordered_distinct_stores_and_generation() {
    assert!(encode_canonical_body(&batch(&[1, 2, 3])).is_ok());
    for stores in [&[][..], &[1, 1], &[2, 1]] {
        assert!(encode_canonical_body(&batch(stores)).is_err());
    }
    let mut value = batch(&[1]);
    value.generation = 0;
    assert!(encode_canonical_body(&value).is_err());
    value.purpose = SlotProposalPurpose::from_code(7).unwrap();
    assert!(matches!(
        encode_canonical_body(&value),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(7)))
    ));
}

#[test]
fn authority_read_grant_cannot_repurpose_own_history_zero() {
    let mut grant = AuthorityReadGrant {
        id: GrantId::from_bytes([0; 16]),
        read_key: [1; 32],
        revision: 1,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&grant).is_err());
    grant.state = GrantState::from_code(8).unwrap();
    assert!(matches!(
        encode_canonical_body(&grant),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
    grant.id = GrantId::from_bytes([2; 16]);
    assert!(matches!(
        encode_canonical_body(&grant),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(8)))
    ));
    grant.state = GrantState::REVOKED;
    assert!(encode_canonical_body(&grant).is_ok());
}

#[test]
fn record_head_declares_a_feasible_set_of_nonempty_bounded_pages() {
    for (pages, total) in [(1, 262_000), (2, 262_001), (2, 2)] {
        let bytes = encode_canonical_body(&head(pages, total)).unwrap();
        assert!(decode_canonical_body::<RecordHead>(&bytes).is_ok());
    }
    for (pages, total) in [(0, 1), (1, 0), (2, 1), (1, 262_001), (u32::MAX, 1)] {
        assert!(encode_canonical_body(&head(pages, total)).is_err());
    }
}

#[test]
fn future_activation_rule_field_remains_unknown() {
    let mut value = rule();
    value.ext.unknown.push(3, vec![9; 32]);
    let bytes = encode_canonical_body(&value).unwrap();
    assert!(matches!(
        CanonicalBytes::<ActivationRule, 197>::from_bytes(bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
}
