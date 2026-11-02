//! Record signature vectors pin account/store/head binding and Postcard scalars.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::{
        ids::{AllocationId, StoreId},
        records::RecoveryMetadata,
    },
};

#[test]
fn record_head_uses_active_slot_store_and_allocation_context() {
    let store = StoreId::from_bytes([0x11; 16]);
    let allocation = AllocationId::from_bytes([0x22; 32]);
    let slot = MailboxSigningKey::from_seed([0x55; 32].into());
    let head = slot
        .sign_record_head(store, allocation, typed_record_fixtures::head())
        .unwrap();
    typed_vectors::check(
        "record",
        &[0x55; 32],
        &[store.as_bytes(), allocation.as_bytes()],
        &head.unsigned_bytes().unwrap(),
        head.signature,
    );
    verify_record_head(slot.public_key(), store, allocation, &head).unwrap();
    assert!(
        verify_record_head(
            slot.public_key(),
            store,
            AllocationId::from_bytes([0x23; 32]),
            &head
        )
        .is_err()
    );
    assert!(
        verify_record_head(
            slot.public_key(),
            StoreId::from_bytes([0x12; 16]),
            allocation,
            &head
        )
        .is_err()
    );
    let other = MailboxSigningKey::from_seed([0x56; 32].into());
    assert!(
        other
            .sign_record_head(store, allocation, head.clone())
            .is_err()
    );
    let mut critical = head;
    critical.ext = postcard::from_bytes(&[3, 3, 1, 3]).unwrap();
    assert!(matches!(
        slot.sign_record_head(store, allocation, critical.clone()),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    assert_eq!(
        verify_record_head(slot.public_key(), store, allocation, &critical),
        Err(CryptoError::UnsupportedMailboxBody)
    );
}

#[test]
fn recovery_context_golden_binds_exact_metadata_and_head_revision() {
    let store = StoreId::from_bytes([0x11; 16]);
    let head = typed_record_fixtures::head();
    let (root, device, start) = typed_record_fixtures::recovery();
    let start = device
        .sign_mailbox_recovery_start(root.account_id(), store, &head, start)
        .unwrap();
    let (seed, _) = device.secret_parts();
    typed_vectors::check(
        "recovery-record",
        &seed,
        &[
            root.account_id().as_bytes(),
            store.as_bytes(),
            &head.record_id,
            &[0x80, 0x80, 0x01],
            blake3::hash(start.metadata.as_slice()).as_bytes(),
            &[0x81, 0x01],
            &[0x80, 0x80, 0x01],
            &start.governance_digest,
        ],
        &start.unsigned_bytes().unwrap(),
        start.signature,
    );
    verify_recovery_start(root.account_id(), store, &head, &start).unwrap();
    let alien = crate::DeviceKeyBundle::from_secret_parts(
        device.device_id(),
        device.generation(),
        [0x42; 32].into(),
        [0x43; 32].into(),
    )
    .unwrap();
    assert!(matches!(
        alien.sign_mailbox_recovery_start(root.account_id(), store, &head, start.clone()),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    let mut other_revision = head.clone();
    other_revision.revision += 1;
    assert!(verify_recovery_start(root.account_id(), store, &other_revision, &start).is_err());
    assert!(
        verify_recovery_start(
            root.account_id(),
            StoreId::from_bytes([0x12; 16]),
            &head,
            &start
        )
        .is_err()
    );
    let mut other_record = head.clone();
    other_record.record_id = [0x24; 32];
    assert!(verify_recovery_start(root.account_id(), store, &other_record, &start).is_err());
    let mut metadata =
        decode_canonical_body::<RecoveryMetadata>(start.metadata.as_slice()).unwrap();
    metadata.ext = postcard::from_bytes(&[3, 2, 1, 7]).unwrap();
    let mut changed = start.clone();
    changed.metadata = BoundedBytes::new(encode_canonical_body(&metadata).unwrap()).unwrap();
    assert!(verify_recovery_start(root.account_id(), store, &head, &changed).is_err());
    let mut critical = start;
    critical.ext = postcard::from_bytes(&[3, 3, 1, 1]).unwrap();
    assert!(matches!(
        device.sign_mailbox_recovery_start(root.account_id(), store, &head, critical.clone()),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    assert_eq!(
        verify_recovery_start(root.account_id(), store, &head, &critical),
        Err(CryptoError::UnsupportedMailboxBody)
    );
}

#[test]
fn authority_start_golden_requires_account_publisher_and_compact_body() {
    let (root, device, start) = typed_record_fixtures::authority();
    let start = device.sign_mailbox_account_authority_start(start).unwrap();
    let (seed, _) = device.secret_parts();
    typed_vectors::check(
        "account-authority",
        &seed,
        &[],
        &start.unsigned_bytes().unwrap(),
        start.signature,
    );
    verify_account_authority_start(root.account_id(), &start).unwrap();
    let alien = crate::DeviceKeyBundle::from_secret_parts(
        device.device_id(),
        device.generation(),
        [0x42; 32].into(),
        [0x43; 32].into(),
    )
    .unwrap();
    assert!(matches!(
        alien.sign_mailbox_account_authority_start(start.clone()),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    assert!(
        verify_account_authority_start(hub_core::ids::AccountId::from_bytes([0x32; 32]), &start)
            .is_err()
    );
    let mut changed = start.clone();
    changed.revision += 1;
    assert!(verify_account_authority_start(root.account_id(), &changed).is_err());
    let mut critical = start;
    critical.ext = postcard::from_bytes(&[3, 3, 1, 1]).unwrap();
    assert!(matches!(
        device.sign_mailbox_account_authority_start(critical.clone()),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    assert_eq!(
        verify_account_authority_start(root.account_id(), &critical),
        Err(CryptoError::UnsupportedMailboxBody)
    );
}
