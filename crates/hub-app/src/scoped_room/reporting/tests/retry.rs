use super::*;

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
fn reporting_body_and_status_refusals_retry_without_reconnect() {
    for future_body in [false, true] {
        let (owner, member, room) = moderators();
        let at = now().unwrap();
        let store = owner.app.store();
        let uc = member.app.scoped_rooms();
        let owner_uc = owner.app.scoped_rooms();
        let mut held = None;
        if !future_body {
            for n in 0..16 {
                let report = signed_report(&member, room, n, at);
                store.admit_private_report_from(&report, at, false).unwrap();
                held = Some(report.report_id);
            }
        }
        let created = if future_body {
            at + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 60_000
        } else {
            at
        };
        let id = submit(&member, room, 17, created);
        let (a, mut af) = WriterQueue::new_for_test();
        let (b, mut bf) = WriterQueue::new_for_test();
        access(&a, &member, &owner, room);
        access(&b, &owner, &member, room);
        offer_changes(&member.app, room, owner.id, &a, Some(vec![id])).unwrap();
        turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at);
        assert!(!uc.report_delivery(room, id).unwrap().0);
        assert!(store.private_report_meta(room, id).unwrap().is_none());
        if let Some(held) = held {
            owner_uc
                .resolve_report(owner.device(), room, held, ReportState::Resolved, at + 1)
                .unwrap();
        }
        assert!(a.reports().retries(at + 59_999).is_empty());
        assert_eq!(a.reports().retries(at + 60_000), vec![id]);
        offer_changes(&member.app, room, owner.id, &a, Some(vec![id])).unwrap();
        turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at + 60_000);
        assert!(uc.report_delivery(room, id).unwrap().0);
        assert!(a.reports().has_report(id));
        assert!(store.private_report(room, id).unwrap().is_some());
        if future_body {
            continue;
        }

        let future = at + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 120_000;
        uc.resolve_report(member.device(), room, id, ReportState::Resolved, future)
            .unwrap();
        let status = member
            .app
            .store()
            .private_report_status(room, id)
            .unwrap()
            .unwrap();
        let hash = report_status_id(status.decode().unwrap().statement.as_bytes());
        send_statuses(&a, topic(room).unwrap(), vec![status]);
        turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at + 60_000);
        assert!(!a.reports().has_version(id, Some(hash)));
        let due = at + 120_000;
        assert!(a.reports().retries(due - 1).is_empty());
        assert_eq!(a.reports().retries(due), vec![id]);
        offer_changes(&member.app, room, owner.id, &a, Some(vec![id])).unwrap();
        turn(&member, &owner, room, &a, &mut af, &b, &mut bf, due);
        assert!(a.reports().has_version(id, Some(hash)));
        assert_eq!(
            store.private_report_meta(room, id).unwrap().unwrap().state,
            ReportState::Resolved
        );
    }
}
