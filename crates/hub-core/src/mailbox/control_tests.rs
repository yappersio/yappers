//! Canonical control boundaries retain extensions and fail closed on new kinds.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    wire::Ed25519Signature,
};

use super::grants::Grant;
use super::grants::GrantKind;
use super::grants::GrantState;
use super::grants::GrantUpdate;
use super::grants::StoreGrantState;
use super::ids::AllocationId;
use super::ids::GrantId;
use super::ids::SlotId;
use super::ids::StoreId;
use super::provisioning::AllocationCertificate;
use super::provisioning::Plan;
use super::provisioning::RootSlotRoster;
use super::provisioning::RosterSlot;
use super::records::RecordHead;
use super::records::RecordKind;
use super::sync_types::MailboxStatePage;
use crate::codec::CanonicalBytes;

pub(super) fn plan() -> Plan {
    Plan::DEFAULT_CERTIFICATE
}

fn grant(id: u8) -> Grant {
    Grant {
        id: GrantId::from_bytes([id; 16]),
        write_key: [3; 32],
        revision: 1,
        max_items: 2_500,
        max_bytes: 4 * 1024 * 1024,
        message_wakes_per_hour: 120,
        call_wakes_per_hour: 30,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    }
}

fn update(grant: &Grant) -> GrantUpdate {
    GrantUpdate {
        kind: GrantKind::WRITE,
        id: grant.id,
        payload: BoundedBytes::new(encode_canonical_body(grant).unwrap()).unwrap(),
        ext: Default::default(),
    }
}

pub(super) fn roster() -> RootSlotRoster {
    let plan = CanonicalBytes::from_value(&plan()).unwrap();
    let certificate = AllocationCertificate {
        store_id: StoreId::from_bytes([1; 16]),
        allocation: AllocationId::from_bytes([2; 32]),
        recovery_key: [3; 32],
        recovery_encryption_key: [4; 32],
        plan: plan.clone(),
        certificate_id: [5; 16],
        signature: Ed25519Signature::from_bytes([6; 64]),
        ext: Default::default(),
    };
    let slots = [7, 8]
        .into_iter()
        .map(|id| {
            CanonicalBytes::from_value(&RosterSlot {
                slot: SlotId::from_bytes([id; 16]),
                slot_key: [id; 32],
                pending: false,
                activation_rule: None,
                ext: Default::default(),
            })
            .unwrap()
        })
        .collect();
    RootSlotRoster {
        store_id: certificate.store_id,
        allocation: certificate.allocation,
        recovery_key: certificate.recovery_key,
        recovery_encryption_key: certificate.recovery_encryption_key,
        plan,
        certificate: CanonicalBytes::from_value(&certificate).unwrap(),
        revision: 1,
        epoch: 1,
        slots: BoundedVec::new(slots).unwrap(),
        signature: Ed25519Signature::from_bytes([9; 64]),
        ext: Default::default(),
    }
}

#[test]
fn grant_even_extension_survives_the_nested_signed_carrier() {
    let mut inner = grant(1);
    inner.ext.unknown.push(2, vec![7, 8, 9]);
    let update = update(&inner);
    let bytes = encode_canonical_body(&update).unwrap();
    let decoded: GrantUpdate = decode_canonical_body(&bytes).unwrap();
    assert_eq!(
        decoded.payload.as_slice(),
        encode_canonical_body(&inner).unwrap()
    );
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
}

#[test]
fn grant_future_state_and_critical_extension_are_unknown() {
    let mut future = grant(1);
    future.state = GrantState::from_code(7).unwrap();
    assert!(matches!(
        encode_canonical_body(&future),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(7)))
    ));
    let mut critical = grant(1);
    critical.ext.unknown.push(9, vec![1]);
    let retained = encode_canonical_body(&critical).unwrap();
    assert!(matches!(
        decode_canonical_body::<Grant>(&retained),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(9)))
    ));
    assert_eq!(encode_canonical_body(&critical).unwrap(), retained);
}

#[test]
fn grant_update_cannot_change_the_inner_identity_or_replay_two_decisions() {
    let mut mismatched = update(&grant(1));
    mismatched.id = GrantId::from_bytes([2; 16]);
    assert!(matches!(
        encode_canonical_body(&mismatched),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
    let update = CanonicalBytes::from_value(&update(&grant(1))).unwrap();
    let duplicate = StoreGrantState {
        store_id: StoreId::from_bytes([1; 16]),
        updates: BoundedVec::new(vec![update.clone(), update]).unwrap(),
        ext: OpaqueExtensions::empty(),
    };
    assert!(matches!(
        encode_canonical_body(&duplicate),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn roster_rejects_unsorted_slots_and_certificate_binding_changes() {
    let mut value = roster();
    let bytes = encode_canonical_body(&value).unwrap();
    assert!(bytes.len() <= RootSlotRoster::MAX_BODY_BYTES);
    assert!(decode_canonical_body::<RootSlotRoster>(&bytes).is_ok());
    let mut reversed = value.slots.clone().into_inner();
    reversed.reverse();
    value.slots = BoundedVec::new(reversed).unwrap();
    assert!(encode_canonical_body(&value).is_err());
    let mut value = roster();
    value.recovery_key = [10; 32];
    assert!(encode_canonical_body(&value).is_err());
}

#[test]
fn roster_plan_cannot_exceed_its_certificate() {
    let mut value = roster();
    let mut raised = plan();
    raised.max_bytes += 1;
    value.plan = CanonicalBytes::from_value(&raised).unwrap();
    assert!(matches!(
        encode_canonical_body(&value),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn state_page_checks_index_and_full_state_budget() {
    let mut value = MailboxStatePage {
        state_id: [1; 32],
        publisher_revision: 1,
        index: 0,
        count: 1,
        total_bytes: 240_000,
        digest: [2; 32],
        payload: BoundedBytes::new(vec![3; 240_000]).unwrap(),
        ext: OpaqueExtensions::empty(),
    };
    let bytes = encode_canonical_body(&value).unwrap();
    assert!(bytes.len() <= MailboxStatePage::MAX_BODY_BYTES);
    value.index = 1;
    assert!(encode_canonical_body(&value).is_err());
    value.index = 0;
    value.total_bytes = 64 * 1024 * 1024 + 1;
    assert!(encode_canonical_body(&value).is_err());
}

#[test]
fn request_policy_head_is_one_page_and_future_record_kinds_are_unknown() {
    let mut head = RecordHead {
        kind: RecordKind::REQUEST_POLICY,
        revision: 1,
        record_id: [1; 32],
        page_count: 1,
        total_bytes: 100,
        digest: [2; 32],
        plaintext_hash: [3; 32],
        publisher_slot: SlotId::from_bytes([4; 16]),
        expected_current: None,
        signature: Ed25519Signature::from_bytes([5; 64]),
        ext: OpaqueExtensions::empty(),
    };
    assert!(encode_canonical_body(&head).is_ok());
    head.page_count = 2;
    assert!(encode_canonical_body(&head).is_err());
    head.kind = RecordKind::from_code(7).unwrap();
    assert!(matches!(
        encode_canonical_body(&head),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(7)))
    ));
}

/// Claim 6: a slot names the device holding its key in ignorable (even) extension fields; an
/// unbound slot is never judged revoked.
#[test]
fn a_slot_bound_to_its_device_round_trips_within_its_bound() {
    let unbound = RosterSlot {
        slot: SlotId::from_bytes([7; 16]),
        slot_key: [7; 32],
        pending: false,
        activation_rule: None,
        ext: Default::default(),
    };
    assert_eq!(unbound.device(), None);
    let device = crate::ids::DeviceId::from_bytes([0xee; 32]);
    let bound = unbound.clone().bound_to(device, u32::MAX);
    let exact = CanonicalBytes::<RosterSlot, 313>::from_value(&bound).unwrap();
    let decoded = exact.decode().unwrap();
    assert_eq!(decoded.device(), Some((device, u32::MAX)));
    assert!(decoded.is_revoked(|known, generation| known == device && generation == u32::MAX));
    assert!(!decoded.is_revoked(|_, _| false));
    assert!(
        !unbound.is_revoked(|_, _| true),
        "an unbound slot is never judged revoked"
    );
}
