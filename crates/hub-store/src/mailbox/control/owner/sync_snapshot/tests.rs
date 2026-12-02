//! Coherent publication reads preserve exact future fields and independent policy floors.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::test_support::{Fixture, owner_publication_image, owner_service};
use hub_core::codec::{CanonicalWireError, OpaqueExtensions, UnknownPart};

fn install(f: &Fixture, value: MailboxSyncState) -> MailboxResult<()> {
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), value, |_| {
            Some(owner_service().public_key())
        })?;
    f.store.mailbox().install_control_image(prepared)
}

fn extension(field: u8, byte: u8, size: usize) -> OpaqueExtensions {
    let mut entries = vec![field];
    entries.extend(postcard::to_allocvec(&(size as u32)).unwrap());
    entries.extend(vec![byte; size]);
    postcard::from_bytes(&postcard::to_allocvec(&entries).unwrap()).unwrap()
}

fn snapshot(f: &Fixture) -> MailboxSyncState {
    f.store
        .mailbox()
        .current_sync_state(f.local.account())
        .unwrap()
        .unwrap()
}

#[test]
fn no_current_owner_has_no_secret_snapshot() {
    let f = Fixture::new();
    assert!(
        f.store
            .mailbox()
            .current_sync_state(f.local.account())
            .unwrap()
            .is_none()
    );
}

#[test]
fn full_state_keeps_parent_headroom_and_exact_ledger_children() {
    let f = Fixture::new();
    let mut source = owner_publication_image(&f, 2, 1, 1);
    source.ext.unknown = extension(2, 77, 200).unknown;
    let mut ledger = source.grants.as_slice()[0].decode().unwrap();
    ledger.ext.unknown = extension(4, 88, 40).unknown;
    let mut ledgers = source.grants.as_slice().to_vec();
    ledgers[0] = CanonicalBytes::from_value(&ledger).unwrap();
    source.grants = bounded(ledgers).unwrap();
    install(&f, source.clone()).unwrap();
    assert_eq!(
        encode_canonical_body(&snapshot(&f)).unwrap(),
        encode_canonical_body(&source).unwrap()
    );
    let read = f.store.database().begin_read().unwrap();
    for row in read
        .open_table(schema::MAILBOX_CONTROL)
        .unwrap()
        .iter()
        .unwrap()
    {
        assert!(row.unwrap().1.value().len() < 4096);
    }
}

#[test]
fn empty_earlier_reader_envelope_cannot_erase_a_larger_even_region() {
    let f = Fixture::new();
    let mut source = owner_publication_image(&f, 1, 1, 1);
    source.ext.unknown = extension(2, 77, 200).unknown;
    install(&f, source.clone()).unwrap();
    let mut earlier = source.clone();
    earlier.ext = Default::default();
    earlier.publisher_revision += 1;
    install(&f, earlier).unwrap();
    let after = snapshot(&f);
    assert_eq!(after.ext, source.ext);
    assert_eq!(after.publisher_revision, source.publisher_revision + 1);
}

#[test]
fn conflicting_future_envelope_cannot_partially_advance_owner_rows() {
    let f = Fixture::new();
    let mut source = owner_publication_image(&f, 1, 1, 1);
    source.ext.unknown = extension(2, 77, 200).unknown;
    install(&f, source).unwrap();
    let before = encode_canonical_body(&snapshot(&f)).unwrap();
    let mut conflict = owner_publication_image(&f, 2, 1, 1);
    conflict.ext.unknown = extension(2, 78, 200).unknown;
    assert!(matches!(install(&f, conflict), Err(MailboxError::Conflict)));
    assert_eq!(encode_canonical_body(&snapshot(&f)).unwrap(), before);
}

#[test]
fn one_read_snapshot_never_mixes_two_committed_owner_generations() {
    let f = Fixture::new();
    install(&f, owner_publication_image(&f, 1, 1, 1)).unwrap();
    let database = f.store.database();
    let read = database.begin_read().unwrap();
    let before =
        encode_canonical_body(&read_current(&read, f.local.account()).unwrap().unwrap()).unwrap();
    install(&f, owner_publication_image(&f, 2, 1, 1)).unwrap();
    let same =
        encode_canonical_body(&read_current(&read, f.local.account()).unwrap().unwrap()).unwrap();
    assert_eq!(before, same);
    assert_eq!(snapshot(&f).epoch, 2);
}

#[test]
fn future_critical_envelope_stays_exact_and_read_only() {
    let f = Fixture::new();
    let source = owner_publication_image(&f, 1, 1, 1);
    install(&f, source.clone()).unwrap();
    let key = super::super::sync_header::key(f.local.account());
    let tx = crate::durable_write(&f.store.database()).unwrap();
    let mut bytes = tx
        .open_table(schema::MAILBOX_CONTROL)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .unwrap()
        .value()
        .to_vec();
    bytes.extend([3, 3, 1, 42]);
    persistence::put(&tx, schema::MAILBOX_CONTROL, &key, &bytes).unwrap();
    tx.commit().unwrap();
    for _ in 0..2 {
        assert!(matches!(
            f.store.mailbox().current_sync_state(f.local.account()),
            Err(MailboxError::Canonical(CanonicalWireError::Unknown(
                UnknownPart::CriticalField(3)
            )))
        ));
        assert!(matches!(
            install(&f, source.clone()),
            Err(MailboxError::Canonical(CanonicalWireError::Unknown(
                UnknownPart::CriticalField(3)
            )))
        ));
    }
    let read = f.store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MAILBOX_CONTROL)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        bytes
    );
}

#[test]
fn bounded_prefix_scan_refuses_excess_rows_without_truncating() {
    let f = Fixture::new();
    install(&f, owner_publication_image(&f, 1, 1, 1)).unwrap();
    let read = f.store.database().begin_read().unwrap();
    assert!(matches!(
        scan(
            &read,
            schema::MAILBOX_STORE_CONTROL,
            f.local.account().as_bytes(),
            16,
            1,
            ClientStoreControlRow::MAX_BODY_BYTES,
            |_, _| Ok(())
        ),
        Err(MailboxError::Capacity(MailboxPool::Control))
    ));
}

#[test]
fn mixed_discovery_cannot_be_exported_as_a_synthesized_root_binding() {
    let f = Fixture::new();
    install(&f, owner_publication_image(&f, 3, 3, 1)).unwrap();
    install(&f, owner_publication_image(&f, 2, 2, 2)).unwrap();
    assert!(matches!(
        f.store.mailbox().current_sync_state(f.local.account()),
        Err(MailboxError::PendingAuthority)
    ));
    install(&f, owner_publication_image(&f, 3, 3, 2)).unwrap();
    assert_eq!(snapshot(&f).request_epoch, 2);
}
