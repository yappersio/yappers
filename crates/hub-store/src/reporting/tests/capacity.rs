use super::*;

#[test]
fn reporting_expiry_at_cap_retries_and_reclaims_corrupt_rows() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    for n in 0..MAX_RELAYED_OPEN_PER_ROOM {
        let mut account = [1; 32];
        account[..8].copy_from_slice(&(n as u64 + 1).to_be_bytes());
        store
            .admit_private_report(
                &signed(1, AccountId::from_bytes(account), 1000),
                1000,
                Ingress::Direct,
            )
            .unwrap();
    }
    assert!(matches!(
        store.admit_private_report(
            &signed(2, AccountId::from_bytes([255; 32]), 1000),
            1000,
            Ingress::Direct
        ),
        Err(ReportStoreError::Full)
    ));
    // Other accounts' reports leave room for the local account's own.
    let own = signed(4, AccountId::from_bytes([254; 32]), 1000);
    assert!(
        store
            .admit_private_report(&own, 1000, Ingress::Own)
            .unwrap()
    );
    let write = store.begin_durable_write().unwrap();
    write
        .open_table(META)
        .unwrap()
        .insert(
            key(RoomId::from_bytes([1; 32]), &[0; 32]).as_slice(),
            &[255][..],
        )
        .unwrap();
    store.commit_durable(write).unwrap();
    assert!(
        !store
            .private_report_metadata_page(RoomId::from_bytes([1; 32]), None, 1000, MAX_ROOM_ENTRIES)
            .unwrap()
            .is_empty()
    );
    // A Full admission performs one maintenance pass and retries without restart.
    store
        .admit_private_report(
            &signed(
                3,
                AccountId::from_bytes([255; 32]),
                1000 + REPORT_TTL_MS + 600_000,
            ),
            1000 + REPORT_TTL_MS + 600_000,
            Ingress::Direct,
        )
        .unwrap();
    assert!(
        store
            .private_report_meta(RoomId::from_bytes([1; 32]), ReportId::from_bytes([0; 32]))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(META)
            .unwrap()
            .len()
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .private_report_metadata_page(
                RoomId::from_bytes([1; 32]),
                None,
                1000 + REPORT_TTL_MS + 600_000,
                MAX_ROOM_ENTRIES
            )
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn reporting_reporter_cap_compaction_bans_and_relay_catchup() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let reporter = AccountId::from_bytes([2; 32]);
    let room = RoomId::from_bytes([1; 32]);
    for nonce in 1..=16 {
        // A privileged relay catches up without charging the direct ingress rate.
        store
            .admit_private_report(&signed(nonce, reporter, 1000), 1000, Ingress::Relayed)
            .unwrap();
    }
    let first = store
        .private_report_metadata_page(room, None, 1000, 5)
        .unwrap();
    let second = store
        .private_report_metadata_page(room, Some(first[4].0), 1000, 5)
        .unwrap();
    assert_eq!(first.len(), 5);
    assert_eq!(second.len(), 5);
    assert!(first.iter().all(|(a, _)| second.iter().all(|(b, _)| a < b)));
    assert!(matches!(
        store.admit_private_report(&signed(17, reporter, 1000), 1000, Ingress::Relayed),
        Err(ReportStoreError::Full)
    ));
    let id = signed(1, reporter, 1000).report_id;
    let status = SignedReportStatus {
        statement: CanonicalBytes::from_value(&ReportStatusStatement {
            version: WireVersion::new(),
            room_id: room,
            report_id: id,
            moderator: AccountId::from_bytes([8; 32]),
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            author_manifest_id: hub_core::ids::ManifestId::from_bytes([8; 32]),
            decision: ReportDecision::RESOLVED,
            created_at_ms: 1001,
            ext: Default::default(),
        })
        .unwrap(),
        signature: Ed25519Signature::from_bytes([1; 64]),
    };
    store.merge_private_report_status(&status, 1001).unwrap();
    assert!(
        store.private_report(room, id).unwrap().is_none(),
        "terminal content is compacted"
    );
    assert_eq!(
        store.private_report_meta(room, id).unwrap().unwrap().state,
        ReportState::Resolved
    );
    assert!(
        !store
            .admit_private_report(&signed(1, reporter, 1000), 1001, Ingress::Relayed)
            .unwrap(),
        "marker prevents resurrection"
    );
    store
        .admit_private_report(&signed(17, reporter, 1000), 1001, Ingress::Relayed)
        .unwrap();
    store
        .maintain_private_reports(Some(room), 1001, &[reporter], None)
        .unwrap();
    // A ban closes the reporter's open reports and keeps its decided one, bodies dropped.
    let book = store
        .private_report_metadata_page(room, None, 1001, MAX_ROOM_ENTRIES)
        .unwrap();
    assert_eq!(book.len(), 17);
    for (row, m) in book {
        assert!(store.private_report(room, row).unwrap().is_none());
        let closed = if row == id {
            ReportState::Resolved
        } else {
            ReportState::Dismissed
        };
        assert_eq!(m.state, closed);
    }
    assert!(
        !store
            .admit_private_report(&signed(17, reporter, 1000), 1001, Ingress::Relayed)
            .unwrap(),
        "a closed marker outlives an unban"
    );
}

#[test]
fn reporting_expired_other_rooms_do_not_block_the_global_cap() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let record = |n: usize, room: u8, now| {
        let mut reporter = [2; 32];
        reporter[..8].copy_from_slice(&(n as u64).to_be_bytes());
        let mut report = signed(1, AccountId::from_bytes(reporter), now);
        let mut statement = report.statement.decode().unwrap();
        statement.room_id = RoomId::from_bytes([room; 32]);
        report.statement = CanonicalBytes::from_value(&statement).unwrap();
        report.report_id = report_id(report.statement.as_bytes());
        report
    };
    for n in 0..MAX_REPORTS {
        store
            .admit_private_report(
                &record(n, (n / MAX_RELAYED_OPEN_PER_ROOM + 1) as u8, 1000),
                1000,
                Ingress::Relayed,
            )
            .unwrap();
    }
    assert!(matches!(
        store.admit_private_report(&record(MAX_REPORTS, 9, 1000), 1000, Ingress::Relayed),
        Err(ReportStoreError::Full)
    ));
    for n in MAX_REPORTS + 1..MAX_REPORTS + 10 {
        assert!(matches!(
            store.admit_private_report(&record(n, 9, 1000), 1000, Ingress::Relayed),
            Err(ReportStoreError::Full)
        ));
    }
    // Spaces that filled the store cannot stop the local account's own report elsewhere.
    assert!(
        store
            .admit_private_report(&record(MAX_REPORTS + 20, 9, 1000), 1000, Ingress::Submitted)
            .unwrap()
    );
    assert_eq!(
        store
            .report_global_scans
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    let after_expiry = 1001 + REPORT_TTL_MS + hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    assert!(
        store
            .admit_private_report(
                &record(MAX_REPORTS, 9, after_expiry),
                after_expiry,
                Ingress::Relayed
            )
            .unwrap()
    );
    assert_eq!(
        store
            .report_global_scans
            .load(std::sync::atomic::Ordering::Relaxed),
        2
    );
    let read = store.database().begin_read().unwrap();
    assert_eq!(read.open_table(REPORTS).unwrap().len().unwrap(), 1);
    assert_eq!(read.open_table(META).unwrap().len().unwrap(), 1);
}

#[test]
fn reporting_unchanged_reporter_full_does_not_sweep_other_rooms() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let reporter = AccountId::from_bytes([2; 32]);
    for nonce in 1..=MAX_OPEN_REPORTS_PER_REPORTER as u8 {
        store
            .admit_private_report(&signed(nonce, reporter, 1000), 1000, Ingress::Relayed)
            .unwrap();
    }
    for nonce in 17..100 {
        assert!(matches!(
            store.admit_private_report(&signed(nonce, reporter, 1000), 1000, Ingress::Relayed),
            Err(ReportStoreError::Full)
        ));
    }
    assert_eq!(
        store
            .report_room_scans
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert_eq!(
        store
            .report_global_scans
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
