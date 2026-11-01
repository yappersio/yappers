//! Future consent stays read-only and cannot create an outward positive signal.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::codec::{CanonicalWireError, UnknownPart};

#[test]
fn critical_policy_disables_effects_and_preserves_its_exact_settings_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(dir.path())).unwrap();
    let account = AccountId::from_bytes([11; 32]);
    store
        .mailbox()
        .set_receipt_preference(account, ReceiptPreference::Enabled)
        .unwrap();
    let key = preference_key(account);
    let tx = crate::durable_write(&store.database()).unwrap();
    let mut bytes = tx
        .open_table(schema::MAILBOX_RECEIPT_USAGE)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .unwrap()
        .value()
        .to_vec();
    bytes.extend([3, 3, 1, 9]);
    tx.open_table(schema::MAILBOX_RECEIPT_USAGE)
        .unwrap()
        .insert(key.as_slice(), bytes.as_slice())
        .unwrap();
    tx.commit().unwrap();
    for _ in 0..2 {
        assert!(matches!(
            store.mailbox().receipt_preference(account),
            Err(MailboxError::Canonical(CanonicalWireError::Unknown(
                UnknownPart::CriticalField(3)
            )))
        ));
        assert!(!store.mailbox().receipt_emission_enabled(account).unwrap());
        let write = crate::durable_write(&store.database()).unwrap();
        // Unsupported outward policy does not prevent the private archive read marker.
        note_read_in_write(&write, account, AccountId::from_bytes([12; 32]), 0, 1).unwrap();
        let cursor = [b"receipt-read/".as_slice(), account.as_bytes(), &[12; 32]].concat();
        assert!(
            write
                .open_table(schema::MAILBOX_CONTROL)
                .unwrap()
                .get(cursor.as_slice())
                .unwrap()
                .is_none()
        );
        write.commit().unwrap();
        assert!(matches!(
            store
                .mailbox()
                .set_receipt_preference(account, ReceiptPreference::Disabled),
            Err(MailboxError::Canonical(CanonicalWireError::Unknown(
                UnknownPart::CriticalField(3)
            )))
        ));
    }
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MAILBOX_RECEIPT_USAGE)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        bytes
    );
}

#[test]
fn explicit_disable_and_default_consent_keep_their_existing_meanings() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(dir.path())).unwrap();
    let account = AccountId::from_bytes([11; 32]);
    assert!(store.mailbox().receipt_emission_enabled(account).unwrap());
    store
        .mailbox()
        .set_receipt_preference(account, ReceiptPreference::Disabled)
        .unwrap();
    assert!(!store.mailbox().receipt_emission_enabled(account).unwrap());
}
