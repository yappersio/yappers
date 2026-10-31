//! Complete response framing cannot strand a protocol-maximum explicit record.

use super::*;

#[test]
fn maximum_explicit_records_leave_room_for_framing_and_the_latest_head_recheck() {
    let (_directory, store) = fixture();
    let (account, peer) = ids();
    for (mode, record_bytes, job) in [
        (
            AcquisitionMode::ExplicitRetry([11; 16]),
            65 * 1024 * 1024,
            [11; 16],
        ),
        (
            AcquisitionMode::ExplicitRecovery([12; 16]),
            128 * 1024 * 1024,
            [12; 16],
        ),
    ] {
        let mut remaining = record_bytes;
        let mut transferred = 0;
        while remaining > 0 {
            let page = remaining.min(262_000);
            let reservation = store
                .mailbox()
                .reserve_acquisition_bytes(
                    account,
                    peer,
                    mode,
                    1000,
                    RECORD_REPLY_WIRE_BYTES as u64,
                )
                .unwrap();
            let complete_wire = page + RECORD_REPLY_WIRE_BYTES as u64 - 262_000;
            store
                .mailbox()
                .settle_acquisition_bytes(reservation, complete_wire)
                .unwrap();
            transferred += complete_wire;
            remaining -= page;
        }
        let recheck = store
            .mailbox()
            .reserve_acquisition_bytes(account, peer, mode, 2000, RECORD_REPLY_WIRE_BYTES as u64)
            .unwrap();
        store
            .mailbox()
            .settle_acquisition_bytes(recheck, RECORD_REPLY_WIRE_BYTES as u64)
            .unwrap();
        assert_eq!(
            usage(&store, Some(account), Some(peer), Some(job)).bytes,
            transferred + RECORD_REPLY_WIRE_BYTES as u64
        );
    }
    assert_eq!(usage(&store, Some(account), Some(peer), None).bytes, 0);
    assert_eq!(usage(&store, None, None, None).bytes, 0);
}

#[test]
fn explicit_wire_headroom_is_finite_and_cannot_be_renewed_by_reopening() {
    let (directory, store) = fixture();
    let (account, peer) = ids();
    for (job, limit) in [
        ([11; 16], EXPLICIT_AUTHORITY_BYTES),
        ([12; 16], EXPLICIT_RECOVERY_BYTES),
    ] {
        let tx = crate::durable_write(&store.database()).unwrap();
        let mut row = load(&tx, Some(account), Some(peer), Some(job), 0).unwrap();
        row.bytes = limit;
        put(&tx, &row, 0).unwrap();
        tx.commit().unwrap();
    }
    drop(store);
    let store = crate::Store::open(Some(directory.path())).unwrap();
    for mode in [
        AcquisitionMode::ExplicitRetry([11; 16]),
        AcquisitionMode::ExplicitRecovery([12; 16]),
    ] {
        assert!(matches!(
            store
                .mailbox()
                .reserve_acquisition_bytes(account, peer, mode, DAY_MS, 1),
            Err(MailboxError::Capacity(_))
        ));
    }
}
