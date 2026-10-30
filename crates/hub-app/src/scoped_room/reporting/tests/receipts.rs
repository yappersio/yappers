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
                signed_status(author, room, ids[0], ReportDecision::RESOLVED, time),
                signed_status(author, room, ids[1], ReportDecision::RESOLVED, time),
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
                .admit_private_report(&report, at, Ingress::Relayed)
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
        .unwrap();
    assert!(sender.send_report(topic(room).unwrap(), body, at));
    let payload = outgoing.try_recv().unwrap().frame;
    let filler = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::HeadsDigest {
            topic: topic(room).unwrap(),
            digest: hub_core::room_scoped_session::RoomScopedHeadsDigest::from_bytes([1; 32]),
            request: false,
        },
    };
    while receiver.enqueue_bulk(filler.clone()).unwrap() {}
    while receiver.enqueue_required(filler.clone()).unwrap() {}
    deliver(&owner, &member, room, &receiver, payload, at);
    assert!(
        !member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
    receiver.drain_queued_for_test();
    sender
        .reports()
        .tick(at + 60_000, tokio::time::Instant::now());
    offer_changes(
        &member.app,
        room,
        owner.id,
        &sender,
        Some(vec![id]),
        at + 60_000,
    )
    .unwrap();
    while let Ok(frame) = outgoing.try_recv() {
        deliver(&owner, &member, room, &receiver, frame.frame, at + 60_000);
    }
    let receipts = receiver.drain_queued_for_test();
    assert_eq!(receipts.len(), 1);
    for frame in receipts {
        deliver(&member, &owner, room, &sender, frame, at);
    }
    assert!(sender.reports().has_report(id));
    assert!(
        member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
}

#[test]
fn reporting_required_receipts_compact_outbox_and_allow_a_seventeenth_report() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let at = now().unwrap();
    let uc = member.app.scoped_rooms();
    for n in 1..=17 {
        let time = at + n * REPORT_RATE_WINDOW_MS;
        let id = submit(&member, room, n, time);
        uc.receive_report_receipt(room, owner.id, topic(room).unwrap(), id)
            .unwrap();
        let m = member
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .unwrap();
        assert_eq!(m.state, ReportState::Delivered);
        assert_eq!(m.receipts.as_slice(), &[owner.id]);
        assert!(
            member
                .app
                .store()
                .private_report(room, id)
                .unwrap()
                .is_none()
        );
        assert!(uc.report_delivery(room, id).unwrap().0);
    }
}

#[test]
fn reporting_moderator_reporter_keeps_the_row_it_shares() {
    let (owner, member, room) = moderators();
    let id = submit(&owner, room, 1, now().unwrap());
    let uc = owner.app.scoped_rooms();
    uc.receive_report_receipt(room, member.id, topic(room).unwrap(), id)
        .unwrap();
    assert!(uc.report_delivery(room, id).unwrap().0);
    let store = owner.app.store();
    assert_eq!(
        store.private_report_meta(room, id).unwrap().unwrap().state,
        ReportState::Open
    );
    assert!(store.private_report(room, id).unwrap().is_some());
}

#[test]
fn reporting_outbox_compacts_when_required_falls_and_stays_unoffered_when_it_rises() {
    let owner = Account::new();
    let member = Account::new();
    let third = Account::new();
    let room = joined(&owner, &member);
    for (a, b) in [(&member, &third), (&third, &member)] {
        a.app.scoped_rooms().register_account_authority(
            b.app.scoped_rooms().local_account_authority(room).unwrap(),
        );
    }
    join(&owner, &third, room, 1040);
    let admin = |appoint: bool, at| {
        let rooms = owner.app.scoped_rooms();
        if appoint {
            rooms
                .appoint_admin(owner.device(), room, third.id, at)
                .unwrap();
        } else {
            rooms
                .remove_admin(owner.device(), room, third.id, at)
                .unwrap();
        }
        exchange(&owner, &member, room);
    };
    admin(true, 1080);
    let at = now().unwrap();
    let id = submit(&member, room, 1, at);
    let uc = member.app.scoped_rooms();
    uc.receive_report_receipt(room, owner.id, topic(room).unwrap(), id)
        .unwrap();
    let state = || {
        member
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .unwrap()
            .state
    };
    assert_eq!(state(), ReportState::Open);
    admin(false, 1090);
    let (queue, mut frames) = WriterQueue::new_for_test();
    access(&queue, &member, &owner, room);
    offer_changes(&member.app, room, owner.id, &queue, None, at).unwrap();
    assert_eq!(
        state(),
        ReportState::Delivered,
        "one moderator now suffices"
    );
    assert!(
        member
            .app
            .store()
            .private_report(room, id)
            .unwrap()
            .is_none()
    );
    admin(true, 1100);
    access(&queue, &member, &third, room);
    offer_changes(&member.app, room, third.id, &queue, None, at).unwrap();
    assert!(
        frames.try_recv().is_err(),
        "no body is left to serve the new moderator"
    );
}
