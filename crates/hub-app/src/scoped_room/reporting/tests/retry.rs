use super::*;

#[test]
fn reporting_future_body_retries_when_the_receiver_clock_catches_up() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let future = at + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 60_000;
    let id = submit(&member, room, 18, future);
    let (sender, mut sent) = WriterQueue::new_for_test();
    let (receiver, mut replies) = WriterQueue::new_for_test();
    access(&sender, &member, &owner, room);
    access(&receiver, &owner, &member, room);
    let report = member
        .app
        .store()
        .private_report(room, id)
        .unwrap()
        .unwrap()
        .report;
    assert!(send_report(&sender, topic(room).unwrap(), report));
    turn(
        &member,
        &owner,
        room,
        &sender,
        &mut sent,
        &receiver,
        &mut replies,
        at,
    );
    assert!(
        owner
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .is_none()
    );
    assert!(
        !member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
    assert!(sender.relay_retries(at + 59_999).is_empty());
    assert_eq!(sender.relay_retries(at + 60_000), vec![id]);
    offer_changes(&member.app, room, owner.id, &sender, Some(vec![id])).unwrap();
    turn(
        &member,
        &owner,
        room,
        &sender,
        &mut sent,
        &receiver,
        &mut replies,
        at + 60_000,
    );
    assert!(
        member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
    assert!(sender.report_known(id));
    assert!(
        owner
            .app
            .store()
            .private_report(room, id)
            .unwrap()
            .is_some()
    );
}

fn turn(
    a: &Account,
    b: &Account,
    room: RoomId,
    aq: &WriterQueue,
    af: &mut Frames,
    bq: &WriterQueue,
    bf: &mut Frames,
    at: u64,
) {
    for (account, peer, queue) in [(a, b, aq), (b, a, bq)] {
        offer_changes(&account.app, room, peer.id, queue, Some(vec![])).unwrap();
    }
    for _ in 0..8 {
        let count = forward(af, b, a, room, bq, at) + forward(bf, a, b, room, aq, at);
        if count == 0 {
            return;
        }
        for (account, peer, queue) in [(a, b, aq), (b, a, bq)] {
            offer_changes(&account.app, room, peer.id, queue, Some(vec![])).unwrap();
        }
    }
    panic!("exchange did not settle");
}

#[test]
fn reporting_real_capacity_refusal_retries_body_and_future_status_without_reconnect() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let mut held = Vec::new();
    for n in 0..16 {
        let report = signed_report(&member, room, n, at);
        owner
            .app
            .store()
            .admit_private_report_from(&report, at, false)
            .unwrap();
        held.push(report.report_id);
    }
    let id = submit(&member, room, 17, at);
    let (a, mut af) = WriterQueue::new_for_test();
    let (b, mut bf) = WriterQueue::new_for_test();
    access(&a, &member, &owner, room);
    access(&b, &owner, &member, room);
    offer_changes(&member.app, room, owner.id, &a, Some(vec![id])).unwrap();
    turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at);
    assert!(
        !member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
    assert!(
        owner
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .is_none()
    );
    owner
        .app
        .scoped_rooms()
        .resolve_report(owner.device(), room, held[0], 2, at + 1)
        .unwrap();
    assert!(a.relay_retries(at + 59_999).is_empty());
    assert_eq!(a.relay_retries(at + 60_000), vec![id]);
    offer_changes(&member.app, room, owner.id, &a, Some(vec![id])).unwrap();
    turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at + 60_000);
    assert!(
        member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
    assert!(a.report_known(id));

    let future = at + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 120_000;
    member
        .app
        .scoped_rooms()
        .resolve_report(member.device(), room, id, 2, future)
        .unwrap();
    let status = member
        .app
        .store()
        .private_report_status(room, id)
        .unwrap()
        .unwrap()
        .status;
    let hash = report_status_id(status.decode().unwrap().statement.as_bytes());
    send_statuses(&a, topic(room).unwrap(), vec![status]);
    turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at + 60_000);
    assert!(!a.report_status_known(id, hash));
    let due = at + 120_000;
    assert!(a.relay_retries(due - 1).is_empty());
    assert_eq!(a.relay_retries(due), vec![id]);
    offer_changes(&member.app, room, owner.id, &a, Some(vec![id])).unwrap();
    turn(&member, &owner, room, &a, &mut af, &b, &mut bf, due);
    assert!(a.report_status_known(id, hash));
    assert_eq!(
        owner
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .unwrap()
            .state,
        2
    );
}
