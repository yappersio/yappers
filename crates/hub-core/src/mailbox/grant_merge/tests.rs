//! Revisions select complete original policies, including every future even byte.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    bounded::BoundedBytes,
    codec::{OpaqueExtensions, UnknownPart, decode_canonical_body, encode_canonical_body},
    mailbox::grants::{AuthorityReadGrant, Grant, WakeGrant},
};

pub(super) fn extension(full: bool) -> OpaqueExtensions {
    let mut value = OpaqueExtensions::empty();
    if full {
        value.unknown.push(2, vec![7; 61]);
    }
    value
}

pub(super) fn update(
    id: u32,
    revision: u32,
    state: u16,
    full: bool,
) -> CanonicalBytes<GrantUpdate, 219> {
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&id.to_be_bytes());
    let grant = Grant {
        id: GrantId::from_bytes(bytes),
        write_key: [3; 32],
        revision,
        max_items: u16::MAX,
        max_bytes: u32::MAX,
        message_wakes_per_hour: u16::MAX,
        call_wakes_per_hour: u16::MAX,
        state: GrantState::from_code(state).unwrap(),
        ext: crate::mailbox::grants::GrantExtensions {
            unknown: extension(full).unknown,
            ..Default::default()
        },
    };
    CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WRITE,
        id: grant.id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: super::super::allocation_binding::AllocationBindingExtensions {
            allocation_tag: None,
            unknown: extension(full).unknown,
        },
    })
    .unwrap()
}

fn wake_update(id: u32, revision: u32, state: GrantState) -> CanonicalBytes<GrantUpdate, 219> {
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&id.to_be_bytes());
    let grant = WakeGrant {
        id: GrantId::from_bytes(bytes),
        slot: hub_core::mailbox::ids::SlotId::from_bytes([5; 16]),
        waker_endpoint: [4; 32],
        revision,
        wakes_per_hour: 30,
        not_after_ms: 1_900_000_000_000,
        state,
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WAKE,
        id: grant.id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

pub(super) fn state(updates: Vec<CanonicalBytes<GrantUpdate, 219>>) -> StoreGrantState {
    StoreGrantState {
        store_id: StoreId::from_bytes([1; 16]),
        updates: BoundedVec::new(updates).unwrap(),
        ext: crate::mailbox::grants::GrantLedgerExtensions {
            unknown: {
                let mut unknown = OpaqueExtensions::empty().unknown;
                unknown.push(4, vec![7; 61]);
                unknown
            },
            ..Default::default()
        },
    }
}

#[test]
fn higher_revision_keeps_narrower_budgets_and_both_exact_extensions() {
    let old = update(1, 5, 0, true);
    let current = state(vec![old.clone()]);
    let mut new = old.decode().unwrap();
    let mut policy = decode_canonical_body::<Grant>(new.payload.as_slice()).unwrap();
    policy.revision = 6;
    policy.max_items = 3;
    policy.max_bytes = 1_024;
    policy.message_wakes_per_hour = 2;
    policy.call_wakes_per_hour = 1;
    policy.ext = Default::default();
    policy.ext.unknown.push(2, vec![8; 32]);
    new.ext = Default::default();
    new.ext.unknown.push(4, vec![9; 32]);
    new.payload = BoundedBytes::new(encode_canonical_body(&policy).unwrap()).unwrap();
    let newer = CanonicalBytes::from_value(&new).unwrap();
    let merged =
        merge_grant_updates(&current, current.store_id, std::slice::from_ref(&newer)).unwrap();
    assert_eq!(merged.updates.as_slice()[0].as_bytes(), newer.as_bytes());
    assert_eq!(merged.ext, current.ext);
    let stale = merge_grant_updates(&merged, current.store_id, &[old]).unwrap();
    assert_eq!(
        encode_canonical_body(&stale).unwrap(),
        encode_canonical_body(&merged).unwrap()
    );
}

#[test]
fn equal_revision_requires_the_entire_canonical_decision_to_match() {
    let original = update(1, 5, 0, false);
    let current = state(vec![original.clone()]);
    let before = encode_canonical_body(&current).unwrap();
    let identical =
        merge_grant_updates(&current, current.store_id, std::slice::from_ref(&original)).unwrap();
    assert_eq!(encode_canonical_body(&identical).unwrap(), before);
    let mut edited = original.decode().unwrap();
    edited.ext.unknown.push(2, vec![4; 32]);
    let edited = CanonicalBytes::from_value(&edited).unwrap();
    assert!(matches!(
        merge_grant_updates(&current, current.store_id, &[edited]),
        Err(GrantMergeError::Conflict { revision: 5, .. })
    ));
    assert_eq!(encode_canonical_body(&current).unwrap(), before);
    assert!(matches!(
        merge_grant_updates(&current, StoreId::from_bytes([2; 16]), &[]),
        Err(GrantMergeError::StoreMismatch)
    ));
}

#[test]
fn grant_families_are_separate_and_output_has_canonical_identity_order() {
    let ordinary = update(1, 1, 0, false);
    let id = ordinary.decode().unwrap().id;
    let read = AuthorityReadGrant {
        id,
        read_key: [4; 32],
        revision: 5,
        state: GrantState::ACTIVE,
        ext: extension(true),
    };
    let read = CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::AUTHORITY_READ,
        id,
        payload: BoundedBytes::new(encode_canonical_body(&read).unwrap()).unwrap(),
        ext: super::super::allocation_binding::AllocationBindingExtensions {
            allocation_tag: None,
            unknown: extension(true).unknown,
        },
    })
    .unwrap();
    let current = state(vec![]);
    let first = merge_grant_updates(
        &current,
        current.store_id,
        &[read.clone(), ordinary.clone()],
    )
    .unwrap();
    let second = merge_grant_updates(&current, current.store_id, &[ordinary, read]).unwrap();
    assert_eq!(
        encode_canonical_body(&first).unwrap(),
        encode_canonical_body(&second).unwrap()
    );
    assert_eq!(first.updates.len(), 2);
    assert_eq!(
        first.updates.as_slice()[0].decode().unwrap().kind,
        GrantKind::WRITE
    );
    assert_eq!(
        first.updates.as_slice()[1].decode().unwrap().kind,
        GrantKind::AUTHORITY_READ
    );
}

#[test]
fn revoked_wake_grant_leaves_a_settled_ledger_but_stays_until_acknowledged() {
    let active = wake_update(7, 1, GrantState::ACTIVE);
    let revoked = wake_update(7, 2, GrantState::REVOKED);
    let renewed = wake_update(7, 3, GrantState::ACTIVE);
    let current = state(vec![active]);
    let settled =
        merge_grant_updates(&current, current.store_id, std::slice::from_ref(&revoked)).unwrap();
    assert!(settled.updates.is_empty());
    assert!(
        !super::super::grants::retained_in_ledger(&revoked).unwrap(),
        "a settled ledger never keeps a revoked WAKE"
    );
    let pending =
        merge_pending_grant_updates(&current, current.store_id, std::slice::from_ref(&revoked))
            .unwrap();
    assert_eq!(pending.updates.as_slice()[0].as_bytes(), revoked.as_bytes());
    assert!(super::super::grants::retained_pending_in_ledger(&revoked).unwrap());
    let resumed =
        merge_pending_grant_updates(&pending, current.store_id, std::slice::from_ref(&renewed))
            .unwrap();
    assert_eq!(resumed.updates.as_slice()[0].as_bytes(), renewed.as_bytes());
    assert_eq!(resumed.updates.len(), 1);
}

#[test]
fn duplicate_input_and_unknown_critical_container_never_choose_a_permission() {
    let entry = update(1, 1, 0, false);
    let mut current = state(vec![]);
    assert!(matches!(
        merge_grant_updates(&current, current.store_id, &[entry.clone(), entry]),
        Err(GrantMergeError::DuplicateIdentity { .. })
    ));
    current.ext = Default::default();
    current.ext.unknown.push(3, vec![1]);
    assert!(matches!(
        merge_grant_updates(&current, current.store_id, &[]),
        Err(GrantMergeError::Canonical(CanonicalWireError::Unknown(
            UnknownPart::CriticalField(3)
        )))
    ));
}

#[test]
fn unknown_update_is_retained_without_reinterpreting_a_known_grant() {
    let mut unknown = update(1, 1, 0, false).as_bytes().to_vec();
    unknown[0] = 3;
    let unknown = CanonicalBytes::from_bytes_preserving_unknown(unknown).unwrap();
    let current = state(vec![]);
    let merged =
        merge_grant_updates(&current, current.store_id, std::slice::from_ref(&unknown)).unwrap();
    assert_eq!(merged.updates.as_slice()[0].as_bytes(), unknown.as_bytes());
    assert!(inspect_decision(&unknown).unwrap().1.is_none());
    let encoded = encode_canonical_body(&merged).unwrap();
    assert_eq!(
        decode_canonical_body::<StoreGrantState>(&encoded)
            .unwrap()
            .updates
            .len(),
        1
    );
    assert!(current.updates.is_empty());
}

#[test]
fn revocation_and_new_admission_use_final_counts_independent_of_input_order() {
    let current = state((1..=32_768).map(|id| update(id, 1, 0, false)).collect());
    let addition = update(90_000, 1, 0, false);
    let revocation = update(1, 2, 1, false);
    assert!(matches!(
        merge_grant_updates(&current, current.store_id, std::slice::from_ref(&addition)),
        Err(GrantMergeError::Capacity {
            active: 32_769,
            retired: 0
        })
    ));
    // A revocation in delivery is held until its store applies it.
    let merged = merge_pending_grant_updates(
        &current,
        current.store_id,
        &[addition.clone(), revocation.clone()],
    )
    .unwrap();
    let reverse =
        merge_pending_grant_updates(&current, current.store_id, &[revocation, addition]).unwrap();
    assert_eq!(merged.updates.len(), 32_769);
    assert_eq!(
        encode_canonical_body(&merged).unwrap(),
        encode_canonical_body(&reverse).unwrap()
    );
}

/// Lifetime caps audit 2026-11-29 (L12): a settled ledger keeps no revoked contact decision;
/// dropping one raises the revision floor to its revision, while a pending ledger holds it.
#[test]
fn a_revoked_contact_leaves_a_settled_ledger_and_raises_the_floor() {
    let mut current = state(vec![update(1, 4, 0, false), update(2, 9, 0, false)]);
    current.ext = Default::default();
    let revoked = update(1, 5, 1, false);
    let settled =
        merge_grant_updates(&current, current.store_id, std::slice::from_ref(&revoked)).unwrap();
    assert_eq!(settled.updates.len(), 1);
    assert_eq!(super::super::grants::revision_floor(&settled), 5);
    let pending =
        merge_pending_grant_updates(&current, current.store_id, std::slice::from_ref(&revoked))
            .unwrap();
    assert_eq!(pending.updates.len(), 2);
    assert_eq!(super::super::grants::revision_floor(&pending), 0);
    // A lower floor never replaces a higher one.
    let lower =
        merge_grant_updates(&settled, settled.store_id, &[update(2, 10, 1, false)]).unwrap();
    assert_eq!(super::super::grants::revision_floor(&lower), 10);
    let again = merge_grant_updates(&lower, lower.store_id, &[update(3, 2, 1, false)]).unwrap();
    assert_eq!(super::super::grants::revision_floor(&again), 10);
}
