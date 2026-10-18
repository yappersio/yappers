use std::fs;

use hub_core::ids::AccountId;

use super::{BackupMarker, MARKER_FILE, decode_marker, encode_marker, ensure_absent, ensure_bound};
use crate::{Store, StoreError};

fn account(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; AccountId::BYTE_LEN])
}

#[test]
fn marker_codec_is_exact_and_rejects_trailing_bytes() {
    let bound = encode_marker(BackupMarker::Bound(account(7)));
    assert_eq!(
        decode_marker(&bound).unwrap(),
        BackupMarker::Bound(account(7))
    );
    let confirmed = encode_marker(BackupMarker::Confirmed(account(7)));
    assert_eq!(
        decode_marker(&confirmed).unwrap(),
        BackupMarker::Confirmed(account(7))
    );

    let mut non_canonical = bound;
    non_canonical.push(0);
    assert!(matches!(
        decode_marker(&non_canonical),
        Err(StoreError::AccountBackupCorrupt(_))
    ));
}

#[test]
fn abandoned_bound_marker_is_removed_when_no_identity_exists() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store.account_backup().begin(account(5)).unwrap();
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(!temp.path().join(MARKER_FILE).exists());
    drop(reopened);
}

#[test]
fn bound_marker_allows_only_its_creation_account() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store.account_backup().begin(account(9)).unwrap();
    ensure_bound(&store, account(9)).unwrap();
    assert!(matches!(
        ensure_bound(&store, account(8)),
        Err(StoreError::AccountBackupConflict)
    ));
    assert!(matches!(
        ensure_absent(&store),
        Err(StoreError::AccountBackupConflict)
    ));
}

#[test]
fn malformed_marker_is_dropped_at_open() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    drop(store);
    fs::write(temp.path().join(MARKER_FILE), b"bad").unwrap();

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(!temp.path().join(MARKER_FILE).exists());
    drop(reopened);
}
