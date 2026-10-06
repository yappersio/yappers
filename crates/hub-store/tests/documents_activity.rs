use hub_core::{
    governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
    ids::AccountId,
    wire::{DocumentKind, WireVersion},
};
use hub_store::{
    CheckpointKind, DocumentDescriptor, DocumentStoreError, LocalDiagnosticDirection,
    LocalDiagnosticObservation, LocalDiagnosticOutcome, LocalDiagnosticProtocol,
    LocalDiagnosticStoreError, MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT, Store, StoreTableState,
};
use redb::TableDefinition;

fn diagnostic(marker: u64) -> LocalDiagnosticObservation {
    LocalDiagnosticObservation {
        direction: LocalDiagnosticDirection::Inbound,
        protocol: LocalDiagnosticProtocol::FriendPacket,
        outcome: LocalDiagnosticOutcome::Rejected,
        room_sync_failure: None,
        byte_count: marker,
        provider_detail: None,
        stream_detail: None,
    }
}

fn descriptor(account: u8, partition: u32) -> DocumentDescriptor {
    let account_id = AccountId::from_bytes([account; 32]);
    DocumentDescriptor::new(
        account_id,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::NOTE,
            partition,
            generation: 1,
        },
    )
    .unwrap()
}

#[test]
fn document_and_checkpoint_cas_survive_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let descriptor = descriptor(7, 1);
    let heads = [[1; 32], [2; 32]];
    let store = Store::open(Some(temp.path())).expect("store");

    let first = store
        .documents()
        .compare_and_replace(&descriptor, None, &heads, b"doc-v1")
        .expect("create document");
    let checkpoint = store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            first.revision,
            &heads,
            CheckpointKind::AutomergeSave,
            b"checkpoint-v1",
        )
        .expect("create checkpoint");
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(first)
    );
    assert_eq!(
        reopened
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(checkpoint)
    );
}

#[test]
fn stale_document_and_checkpoint_cas_do_not_mutate_rows() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let descriptor = descriptor(8, 1);
    let heads = [[1; 32]];
    let document = store
        .documents()
        .compare_and_replace(&descriptor, None, &heads, b"trusted bytes")
        .unwrap();
    let checkpoint = store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            document.revision,
            &heads,
            CheckpointKind::TrustedView,
            b"trusted checkpoint",
        )
        .unwrap();

    assert!(matches!(
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[[2; 32]], b"overwrite"),
        Err(DocumentStoreError::DocumentConflict { .. })
    ));
    assert!(matches!(
        store.documents().replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            document.revision,
            &heads,
            CheckpointKind::AutomergeSave,
            b"overwrite checkpoint",
        ),
        Err(DocumentStoreError::CheckpointConflict { .. })
    ));
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(document)
    );
    assert_eq!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(checkpoint)
    );
}

#[test]
fn local_diagnostics_are_redacted_newest_first_and_survive_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([9; 32]);
    let store = Store::open(Some(temp.path())).expect("store");
    for marker in 1_u8..=3 {
        let record = store
            .local_diagnostics()
            .append(
                account_id,
                1_000 + u64::from(marker),
                diagnostic(u64::from(marker)),
            )
            .expect("append diagnostic");
        assert_eq!(record.sequence, u64::from(marker));
    }
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let recent = reopened.local_diagnostics().recent(account_id, 2).unwrap();
    assert_eq!(
        recent
            .iter()
            .map(|record| (record.sequence, record.observation.byte_count))
            .collect::<Vec<_>>(),
        vec![(3, 3), (2, 2)]
    );
    assert!(matches!(
        reopened.local_diagnostics().recent(account_id, 51),
        Err(LocalDiagnosticStoreError::InvalidLimit)
    ));
}

#[test]
fn local_diagnostic_retention_is_bounded_and_restart_safe() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([10; 32]);
    let store = Store::open(Some(temp.path())).expect("store");
    for index in 0..=MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
        store
            .local_diagnostics()
            .append(account_id, index as u64, diagnostic(index as u64))
            .expect("append bounded diagnostic");
    }

    let newest = store.local_diagnostics().recent(account_id, 50).unwrap();
    assert_eq!(
        store
            .local_diagnostics()
            .retained_count(account_id)
            .unwrap(),
        MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT
    );
    assert_eq!(newest.len(), 50);
    assert_eq!(newest[0].sequence, 1_001);
    assert_eq!(newest[49].sequence, 952);
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let newest = reopened.local_diagnostics().recent(account_id, 50).unwrap();
    assert_eq!(
        reopened
            .local_diagnostics()
            .retained_count(account_id)
            .unwrap(),
        MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT
    );
    assert_eq!(newest[0].sequence, 1_001);
    assert_eq!(newest[49].sequence, 952);
}

/// Diagnostics are only local logs: a damaged table opens and is emptied by
/// the checks after open.
fn assert_local_diagnostics_repaired(path: &std::path::Path, account_id: AccountId) {
    let store = Store::open(Some(path)).unwrap();
    store.run_deferred_audits();
    let health = store.health().unwrap();
    assert!(health.tables.iter().any(|entry| {
        entry.table == "local_diagnostics" && entry.state == StoreTableState::Repaired
    }));
    assert_eq!(
        store
            .local_diagnostics()
            .retained_count(account_id)
            .unwrap(),
        0
    );
}

#[test]
fn local_diagnostic_corruption_is_repaired_after_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([11; 32]);
    let store = Store::open(Some(temp.path())).expect("store");
    store
        .local_diagnostics()
        .append(account_id, 1, diagnostic(1))
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    let mut table = write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("local_diagnostics"))
        .unwrap();
    let mut key = Vec::from(account_id.as_bytes());
    key.extend_from_slice(&1_u64.to_be_bytes());
    let mut invalid = [0_u8; 112];
    invalid[..2].copy_from_slice(&1_u16.to_be_bytes());
    invalid[10] = u8::MAX;
    invalid[11] = 1;
    invalid[12] = 1;
    table.insert(key.as_slice(), invalid.as_slice()).unwrap();
    drop(table);
    write.commit().unwrap();
    drop(database);

    assert_local_diagnostics_repaired(temp.path(), account_id);
}

#[test]
fn local_diagnostic_gap_is_repaired_after_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([12; 32]);
    let store = Store::open(Some(temp.path())).expect("store");
    for sequence in 1..=3 {
        store
            .local_diagnostics()
            .append(account_id, sequence, diagnostic(sequence))
            .unwrap();
    }
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    let mut table = write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("local_diagnostics"))
        .unwrap();
    let mut key = Vec::from(account_id.as_bytes());
    key.extend_from_slice(&2_u64.to_be_bytes());
    assert!(table.remove(key.as_slice()).unwrap().is_some());
    drop(table);
    write.commit().unwrap();
    drop(database);

    assert_local_diagnostics_repaired(temp.path(), account_id);
}
