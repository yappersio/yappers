use super::*;

fn descending_statuses(
    author: &Account,
    room: RoomId,
    ids: &[ReportId],
    at: u64,
) -> Vec<ReportStatusBytes> {
    let hash = |s: &ReportStatusBytes| report_status_id(s.decode().unwrap().statement.as_bytes());
    (at..at + 1000)
        .find_map(|time| {
            let pair = vec![
                signed_status(author, room, ids[0], 2, time),
                signed_status(author, room, ids[1], 2, time),
            ];
            (hash(&pair[0]) > hash(&pair[1])).then_some(pair)
        })
        .expect("descending signed hashes")
}

#[test]
fn reporting_signed_status_receipts_are_canonical_on_success_and_refusal() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let mut ids = (0..2)
        .map(|n| {
            let report = signed_report(&member, room, n, at);
            owner
                .app
                .store()
                .admit_private_report_from(&report, at, false)
                .unwrap();
            report.report_id
        })
        .collect::<Vec<_>>();
    ids.sort_unstable();
    for (time, retry) in [
        (at, None),
        (
            at + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1000,
            Some(60_000),
        ),
    ] {
        let statuses = descending_statuses(&member, room, &ids, time);
        let mut hashes = statuses
            .iter()
            .map(|s| report_status_id(s.decode().unwrap().statement.as_bytes()))
            .collect::<Vec<_>>();
        assert!(hashes[0] > hashes[1]);
        hashes.sort_unstable();
        let (queue, mut frames) = WriterQueue::new_for_test();
        access(&queue, &owner, &member, room);
        deliver(
            &owner,
            &member,
            room,
            &queue,
            RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::ReportStatusRelay {
                    topic: topic(room).unwrap(),
                    entries: BoundedVec::new(statuses).unwrap(),
                    ext: Default::default(),
                },
            },
            at,
        );
        let encoded =
            hub_core::codec::encode_canonical_body(&frames.try_recv().unwrap().frame).unwrap();
        let frame: RoomScopedFrame = hub_core::codec::decode_canonical_body(&encoded).unwrap();
        let RoomScopedFrameKind::ReportReceipt { reports, ext, .. } = frame.kind else {
            panic!("receipt")
        };
        assert_eq!(reports.as_slice(), hashes);
        assert_eq!(ext.status_receipt, Some(true));
        assert_eq!(ext.retry_after_ms, retry);
        assert!(frames.try_recv().is_err());
    }
}

#[test]
fn reporting_receipt_resumes_after_actual_writer_saturation() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let id = submit(&member, room, 17, at);
    let (sender, mut outgoing) = WriterQueue::new_for_test();
    let receiver = WriterQueue::new();
    access(&sender, &member, &owner, room);
    access(&receiver, &owner, &member, room);
    let body = member
        .app
        .store()
        .private_report(room, id)
        .unwrap()
        .unwrap()
        .report;
    assert!(send_report(&sender, topic(room).unwrap(), body));
    let payload = outgoing.try_recv().unwrap().frame;
    while receiver.enqueue_bulk(payload.clone()).unwrap() {}
    let tiny = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReportReceipt {
            topic: topic(room).unwrap(),
            reports: BoundedVec::new(vec![id]).unwrap(),
            ext: Default::default(),
        },
    };
    while receiver.enqueue_required(tiny.clone()).unwrap() {}
    deliver(&owner, &member, room, &receiver, payload, at);
    assert!(receiver.relay_pending());
    assert!(
        !member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
    receiver.drain_queued_for_test();
    receiver.relay_resume();
    let receipts = receiver.drain_queued_for_test();
    assert_eq!(receipts.len(), 1);
    for frame in receipts {
        deliver(&member, &owner, room, &sender, frame, at);
    }
    assert!(!receiver.relay_pending());
    assert!(sender.report_known(id));
    assert!(
        member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
}
