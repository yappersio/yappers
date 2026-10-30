use super::*;

#[allow(clippy::too_many_arguments)]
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
        offer_changes(&account.app, room, peer.id, queue, Some(vec![]), at).unwrap();
    }
    for _ in 0..8 {
        let count = forward(af, b, a, room, bq, at) + forward(bf, a, b, room, aq, at);
        if count == 0 {
            return;
        }
        for (account, peer, queue) in [(a, b, aq), (b, a, bq)] {
            offer_changes(&account.app, room, peer.id, queue, Some(vec![]), at).unwrap();
        }
    }
    panic!("exchange did not settle");
}
fn due(queue: &WriterQueue, at: u64) -> Vec<ReportId> {
    queue.reports().tick(at, tokio::time::Instant::now());
    queue.reports().take_changes().unwrap()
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
                store
                    .admit_private_report(&report, at, Ingress::Relayed)
                    .unwrap();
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
        offer_changes(&member.app, room, owner.id, &a, Some(vec![id]), at).unwrap();
        turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at);
        assert!(!uc.report_delivery(room, id).unwrap().0);
        assert!(store.private_report_meta(room, id).unwrap().is_none());
        if let Some(held) = held {
            owner_uc
                .resolve_report(owner.device(), room, held, ReportDecision::RESOLVED, at + 1)
                .unwrap();
        }
        assert!(due(&a, at + 59_999).is_empty());
        assert_eq!(due(&a, at + 60_000), vec![id]);
        offer_changes(&member.app, room, owner.id, &a, Some(vec![id]), at + 60_000).unwrap();
        turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at + 60_000);
        assert!(uc.report_delivery(room, id).unwrap().0);
        assert!(a.reports().has_report(id));
        assert!(store.private_report(room, id).unwrap().is_some());
        if future_body {
            continue;
        }

        let future = at + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 120_000;
        uc.resolve_report(member.device(), room, id, ReportDecision::RESOLVED, future)
            .unwrap();
        let status = member
            .app
            .store()
            .private_report_status(room, id)
            .unwrap()
            .unwrap();
        let hash = report_status_id(status.decode().unwrap().statement.as_bytes());
        a.send_statuses(topic(room).unwrap(), vec![status], at + 60_000);
        turn(&member, &owner, room, &a, &mut af, &b, &mut bf, at + 60_000);
        assert!(!a.reports().has_version(id, Some(hash)));
        let later = at + 120_000;
        assert!(due(&a, later - 1).is_empty());
        assert_eq!(due(&a, later), vec![id]);
        offer_changes(&member.app, room, owner.id, &a, Some(vec![id]), later).unwrap();
        turn(&member, &owner, room, &a, &mut af, &b, &mut bf, later);
        assert!(a.reports().has_version(id, Some(hash)));
        assert_eq!(
            store.private_report_meta(room, id).unwrap().unwrap().state,
            ReportState::Resolved
        );
    }
}

#[test]
fn reporting_unanswered_offers_back_off_to_a_few_an_hour() {
    for terminal in [true, false] {
        let (owner, member, room) = moderators();
        let at = now().unwrap();
        let id = submit(&owner, room, 1, at);
        if terminal {
            owner
                .app
                .scoped_rooms()
                .resolve_report(owner.device(), room, id, ReportDecision::RESOLVED, at)
                .unwrap();
        }
        let (a, mut af) = WriterQueue::new_for_test();
        let (b, mut bf) = WriterQueue::new_for_test();
        access(&a, &owner, &member, room);
        access(&b, &member, &owner, room);
        let mut sent = 0;
        for step in 0..=120 {
            let now = at + step * 30_000;
            let ids = (step > 0).then(|| due(&a, now));
            offer_changes(&owner.app, room, member.id, &a, ids, now).unwrap();
            while let Ok(frame) = af.try_recv() {
                if matches!(&frame.frame.kind,
                    RoomScopedFrameKind::ReportExchange { offers, .. } if !offers.is_empty())
                {
                    sent += 1;
                }
                // A moderator without the terminal row has nothing to want; an open offer
                // goes unanswered here.
                if terminal {
                    deliver(&member, &owner, room, &b, frame.frame, now);
                }
            }
            assert!(bf.try_recv().is_err());
            if step == 1 {
                assert_eq!(sent, 1, "no re-offer on the next tick");
            }
        }
        assert!(sent <= 7, "{sent} offers in an hour");
    }
}

/// Fills `queue`'s reply classes; what it took stays charged until the caller writes it.
fn saturate(
    queue: &WriterQueue,
    frames: &mut Frames,
    room: RoomId,
) -> Vec<crate::scoped_room::writer::QueuedFrame> {
    let filler = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::HeadsDigest {
            topic: topic(room).unwrap(),
            digest: hub_core::room_scoped_session::RoomScopedHeadsDigest::from_bytes([1; 32]),
            request: false,
        },
    };
    while queue.enqueue_bulk(filler.clone()).unwrap() {}
    std::iter::from_fn(|| frames.try_recv().ok()).collect()
}
fn exchanged(frames: &mut Frames, id: ReportId) -> bool {
    std::iter::from_fn(|| frames.try_recv().ok()).any(|f| {
        matches!(&f.frame.kind, RoomScopedFrameKind::ReportExchange { offers, want, .. }
            if offers.as_slice().iter().any(|o| o.id == id) || want.as_slice().contains(&id))
    })
}

#[test]
fn reporting_offer_and_want_pages_the_writer_refused_retry_on_tick() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let id = submit(&member, room, 1, at);
    let (a, mut af) = WriterQueue::new_for_test();
    let (b, mut bf) = WriterQueue::new_for_test();
    access(&a, &member, &owner, room);
    access(&b, &owner, &member, room);
    let held = saturate(&a, &mut af, room);
    offer_changes(&member.app, room, owner.id, &a, Some(vec![id]), at).unwrap();
    assert!(!exchanged(&mut af, id));
    held.into_iter().for_each(|f| drop(a.written_for_test(f)));
    let later = at + 60_000;
    offer_changes(&member.app, room, owner.id, &a, Some(due(&a, later)), later).unwrap();
    let held = saturate(&b, &mut bf, room);
    forward(&mut af, &owner, &member, room, &b, later);
    offer_changes(&owner.app, room, member.id, &b, Some(vec![]), later).unwrap();
    assert!(!exchanged(&mut bf, id));
    held.into_iter().for_each(|f| drop(b.written_for_test(f)));
    let last = later + 60_000;
    offer_changes(&owner.app, room, member.id, &b, Some(due(&b, last)), last).unwrap();
    assert!(exchanged(&mut bf, id), "the refused want is asked again");
}
