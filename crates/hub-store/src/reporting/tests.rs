use super::*;
use hub_core::{
    bounded::BoundedString,
    codec::CanonicalBytes,
    ids::DeviceId,
    wire::{Ed25519Signature, WireVersion},
};
fn signed(nonce: u8, reporter: AccountId, time: u64) -> SignedReport {
    let s = ReportStatement {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        reporter,
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
        author_manifest_id: hub_core::ids::ManifestId::from_bytes([8; 32]),
        nonce: [nonce; 16],
        created_at_ms: time,
        target_kind: 3,
        target_account: None,
        channel_id: None,
        message_id: None,
        reason: 1,
        note: BoundedString::new(String::new()).unwrap(),
        evidence: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    };
    let statement = CanonicalBytes::from_value(&s).unwrap();
    SignedReport {
        report_id: report_id(statement.as_bytes()),
        statement,
        signature: Ed25519Signature::from_bytes([1; 64]),
    }
}
#[test]
fn reporting_receipt_is_durable_and_retry_does_not_charge_rate_again() {
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let dir = tempfile::tempdir().unwrap();
    let reporter = AccountId::from_bytes([2; 32]);
    let r = signed(1, reporter, epoch);
    let room = r.statement.decode().unwrap().room_id;
    {
        let store = Store::open(Some(dir.path())).unwrap();
        assert!(
            store
                .admit_private_report(&r, epoch, Ingress::Direct)
                .unwrap()
        );
        for _ in 0..15 {
            assert!(
                !store
                    .admit_private_report(&r, epoch, Ingress::Direct)
                    .unwrap()
            );
        }
        for n in 2..=10 {
            store
                .admit_private_report(&signed(n, reporter, epoch), epoch, Ingress::Direct)
                .unwrap();
        }
        assert!(matches!(
            store.admit_private_report(&signed(11, reporter, epoch), epoch, Ingress::Direct),
            Err(ReportStoreError::RateLimited)
        ));
        assert!(
            !store
                .receipt_private_report_by(
                    room,
                    r.report_id,
                    AccountId::from_bytes([9; 32]),
                    Some(AccountId::from_bytes([8; 32])),
                    false
                )
                .unwrap()
        );
        assert!(
            store
                .receipt_private_report_by(
                    room,
                    r.report_id,
                    reporter,
                    Some(AccountId::from_bytes([8; 32])),
                    false
                )
                .unwrap()
        );
    }
    let store = Store::open(Some(dir.path())).unwrap();
    assert!(
        !store
            .private_report_meta(room, r.report_id)
            .unwrap()
            .unwrap()
            .receipts
            .is_empty()
    );
    assert!(
        store
            .private_report_metadata_page(
                room,
                None,
                epoch + REPORT_TTL_MS + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1,
                MAX_ROOM_ENTRIES
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reporting_terminal_wins_converges_and_unknown_report_has_no_status() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let reporter = AccountId::from_bytes([2; 32]);
    let r = signed(1, reporter, 1000);
    let room = r.statement.decode().unwrap().room_id;
    let status = |decision, id, at| SignedReportStatus {
        statement: CanonicalBytes::from_value(&ReportStatusStatement {
            version: WireVersion::new(),
            room_id: room,
            report_id: id,
            moderator: reporter,
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            author_manifest_id: hub_core::ids::ManifestId::from_bytes([8; 32]),
            decision,
            created_at_ms: at,
            ext: Default::default(),
        })
        .unwrap(),
        signature: Ed25519Signature::from_bytes([1; 64]),
    };
    assert!(
        store
            .merge_private_report_status(
                &status(ReportDecision::DISMISSED, r.report_id, 1001),
                1001
            )
            .is_err()
    );
    store
        .admit_private_report(&r, 1000, Ingress::Direct)
        .unwrap();
    let late = signed(2, reporter, 1_000_000);
    store
        .admit_private_report(&late, 1_000_000, Ingress::Direct)
        .unwrap();
    let backdated = status(ReportDecision::RESOLVED, late.report_id, 1);
    assert!(
        store
            .merge_private_report_status(&backdated, 1_000_000)
            .is_err()
    );
    assert!(
        store
            .merge_private_report_status(
                &status(ReportDecision::DISMISSED, r.report_id, 1001),
                1001
            )
            .unwrap()
    );
    assert!(
        store
            .merge_private_report_status(&status(ReportDecision::RESOLVED, r.report_id, 1001), 1001)
            .unwrap()
    );
    assert!(
        !store
            .merge_private_report_status(
                &status(ReportDecision::DISMISSED, r.report_id, 1001),
                1001
            )
            .unwrap()
    );
    assert!(
        !store
            .admit_private_report(&r, 1001, Ingress::Direct)
            .unwrap()
    );
    assert_eq!(
        store
            .private_report_status(room, r.report_id)
            .unwrap()
            .unwrap()
            .decode()
            .unwrap()
            .statement
            .decode()
            .unwrap()
            .decision,
        ReportDecision::RESOLVED
    );
    store
        .maintain_private_reports(Some(room), 1001, &[], Some(AccountId::from_bytes([9; 32])))
        .unwrap();
    assert!(
        store
            .private_report_metadata_page(room, None, 1001, MAX_ROOM_ENTRIES)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reporting_receipts_count_distinct_accounts_and_empty_purge_is_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let reporter = AccountId::from_bytes([2; 32]);
    let report = signed(1, reporter, 1000);
    let room = report.statement.decode().unwrap().room_id;
    store
        .admit_private_report(&report, 1000, Ingress::Direct)
        .unwrap();
    let a = AccountId::from_bytes([8; 32]);
    let b = AccountId::from_bytes([9; 32]);
    store
        .receipt_private_report_by(room, report.report_id, reporter, Some(a), false)
        .unwrap();
    store
        .receipt_private_report_by(room, report.report_id, reporter, Some(a), false)
        .unwrap();
    assert_eq!(
        store
            .private_report_meta(room, report.report_id)
            .unwrap()
            .unwrap()
            .receipts
            .len(),
        1
    );
    store
        .receipt_private_report_by(room, report.report_id, reporter, Some(b), false)
        .unwrap();
    assert_eq!(
        store
            .private_report_meta(room, report.report_id)
            .unwrap()
            .unwrap()
            .receipts
            .len(),
        2
    );
    // A repeat receipt still delivers once the threshold is met.
    assert!(
        store
            .receipt_private_report_by(room, report.report_id, reporter, Some(a), true)
            .unwrap()
    );
    let m = store
        .private_report_meta(room, report.report_id)
        .unwrap()
        .unwrap();
    assert_eq!((m.state, m.receipts.len()), (ReportState::Delivered, 2));
    assert!(
        store
            .private_report(room, report.report_id)
            .unwrap()
            .is_none()
    );
    store
        .maintain_private_reports(Some(room), 1001, &[], Some(b))
        .unwrap();
    // An empty purge finishes while another writer is open, so it takes none.
    let held = store.begin_durable_write().unwrap();
    let store = &store;
    std::thread::scope(|scope| {
        let (done, settled) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = done.send(store.maintain_private_reports(Some(room), 1001, &[], Some(b)));
        });
        let settled = settled.recv_timeout(std::time::Duration::from_secs(10));
        drop(held);
        assert_eq!(settled.unwrap().unwrap(), ReportMaintenance::Unchanged);
    });
}

#[test]
fn reporting_rate_housekeeping_does_not_invalidate_report_facts() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let reporter = AccountId::from_bytes([2; 32]);
    let report = signed(1, reporter, 1000);
    let room = report.statement.decode().unwrap().room_id;
    store
        .admit_private_report(&report, 1000, Ingress::Direct)
        .unwrap();
    let before = store.persisted_rows_fingerprint().unwrap();
    let at = 1001 + REPORT_RATE_WINDOW_MS;
    assert_eq!(
        store
            .maintain_private_reports(Some(room), at, &[], None)
            .unwrap(),
        ReportMaintenance::RatesPruned
    );
    assert_ne!(before, store.persisted_rows_fingerprint().unwrap());
    assert!(
        store
            .private_report(room, report.report_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .maintain_private_reports(Some(room), at, &[reporter], None)
            .unwrap(),
        ReportMaintenance::ReportsChanged
    );
    assert!(
        store
            .private_report(room, report.report_id)
            .unwrap()
            .is_none()
    );
}

mod capacity;
