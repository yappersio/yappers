//! Category scans are bounded and legacy settlement cannot consume mailbox replay work.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
mod fair;
use hub_core::mailbox::{
    copy::{SizeClass, Wake},
    ids::{CopyId, GrantId},
};

fn row(number: u8, bytes: usize) -> crate::ParkedUnknown {
    let header = CopyHeader {
        copy_id: CopyId::from_bytes([number; 32]),
        grant_id: GrantId::from_bytes([0; 16]),
        epoch: 1,
        not_after: 900_000,
        wake: Wake::NONE,
        size_class: SizeClass::KIB_272,
        ext: Default::default(),
    };
    // Only repository framing is tested here. No fabricated inner becomes a
    // replay effect: the closed preparation path separately verifies its crypto.
    let body = ClientParkedMailbox {
        account: AccountId::from_bytes([1; 32]),
        peer: AccountId::from_bytes([2; 32]),
        store: StoreId::from_bytes([3; 16]),
        header: CanonicalBytes::from_value(&header).unwrap(),
        inner: BoundedBytes::new(vec![7; bytes]).unwrap(),
        ext: Default::default(),
    };
    crate::ParkedUnknown {
        key: crate::ParkedUnknownKey {
            category: crate::ParkedUnknownCategory::MailboxContent,
            peer: body.peer,
            parked_at_ms: u64::from(number),
            item: [number; 32],
        },
        format_level: 0,
        bytes: encode_canonical_body(&body).unwrap(),
    }
}

fn park(store: &crate::Store, rows: &[crate::ParkedUnknown]) {
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    for row in rows {
        crate::parked_unknown::park_in_write(&write, row).unwrap();
    }
    write.commit().unwrap();
}

#[test]
fn category_scan_checks_both_row_and_complete_key_value_byte_budgets() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    park(&store, &(1..=65).map(|n| row(n, 3)).collect::<Vec<_>>());
    let account = AccountId::from_bytes([1; 32]);
    let first = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    assert_eq!(first.rows.len(), 64);
    assert_eq!(first.scanned, 64);
    assert!(first.more);
    assert!(first.bytes <= MAX_PARKED_MAILBOX_BYTES);
    let second = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, first.next.as_ref(), 64)
        .unwrap();
    assert_eq!(second.rows.len(), 1);
    assert!(!second.more);
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    park(
        &store,
        &(1..=4).map(|n| row(n, 270_000)).collect::<Vec<_>>(),
    );
    let page = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    assert_eq!(page.rows.len(), 3);
    assert!(page.more);
    assert!(page.bytes <= MAX_PARKED_MAILBOX_BYTES);
    let next = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, page.next.as_ref(), 64)
        .unwrap();
    assert_eq!(next.rows.len(), 1);
}

#[test]
fn legacy_settlement_skips_mailbox_category_and_exact_row_cas_keeps_original_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let original = row(1, 3);
    park(&store, std::slice::from_ref(&original));
    store.settle_parked_unknown(hub_core::FORMAT_LEVEL).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let mut page = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    let selected = page.rows.remove(0);
    assert_eq!(selected.format_level(), 0);
    assert_eq!(selected.exact_bytes(), original.bytes);
    store.mailbox().retain_parked_mailbox(&selected).unwrap();
    assert!(matches!(
        store.mailbox().retain_parked_mailbox(&selected),
        Err(MailboxError::StateChanged)
    ));
    assert!(
        store
            .mailbox()
            .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
    let page = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL + 1, None, 64)
        .unwrap();
    assert_eq!(page.rows[0].exact_bytes(), original.bytes);
}

#[test]
fn unknown_critical_metadata_is_retained_without_exposing_a_usable_inner() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let mut original = row(1, 3);
    original.bytes.extend_from_slice(&[3, 3, 1, 9]);
    park(&store, std::slice::from_ref(&original));
    let mut page = store
        .mailbox()
        .parked_mailbox_page(
            AccountId::from_bytes([1; 32]),
            hub_core::FORMAT_LEVEL,
            None,
            64,
        )
        .unwrap();
    let selected = page.rows.remove(0);
    assert!(matches!(
        selected.inner(),
        Err(MailboxError::Unsupported(_))
    ));
    store.mailbox().retain_parked_mailbox(&selected).unwrap();
    let retained = store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            AccountId::from_bytes([2; 32]),
        )
        .unwrap();
    assert_eq!(retained[0].bytes, original.bytes);
}
