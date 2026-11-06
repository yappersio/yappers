use super::*;

#[test]
fn reporting_exchange_pages_batch_offers_and_wants_and_deduplicate_versions() {
    let (queue, mut frames) = WriterQueue::new_for_test();
    queue.set_report_access(
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
        true,
        true,
        true,
    );
    let id = |n: u64| {
        let mut bytes = [3; 32];
        bytes[..8].copy_from_slice(&n.to_be_bytes());
        ReportId::from_bytes(bytes)
    };
    let offer = |n, status| ReportOffer {
        id: id(n),
        reporter: AccountId::from_bytes([1; 32]),
        target: None,
        status,
    };
    let topic = RoomScopeId::from_bytes([8; 32]);
    let mut offered = |offers: Vec<ReportOffer>| {
        queue.exchange(topic, offers, 0);
        let mut count = 0;
        while let Ok(frame) = frames.try_recv() {
            if let RoomScopedFrameKind::ReportExchange { offers, want, .. } = frame.frame.kind {
                assert!(offers.len() == 4 || want.len() == 16);
                count += offers.len() + want.len();
                assert!(queue.reports().charge(REPORT_EXCHANGE_BYTES));
            }
        }
        count
    };
    assert_eq!(offered((0..4096).map(|n| offer(n, None)).collect()), 4096);
    assert_eq!(offered(vec![offer(0, None)]), 0);
    let wants: Vec<_> = (0..32)
        .filter(|n| queue.reports().request(id(*n), None))
        .collect();
    let terminal = (0..4).map(|n| offer(n, Some(id(5000)))).collect();
    assert_eq!(offered(terminal), 4 + wants.len());
    assert_eq!(offered(vec![]), 0);
    assert!(!queue.reports().request(id(0), None));
}

#[test]
fn reporting_receiver_rejects_offers_to_members_and_wants_from_members() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let queue = WriterQueue::new();
    let offer = ReportOffer {
        id: ReportId::from_bytes([9; 32]),
        reporter: owner.id,
        target: None,
        status: None,
    };
    for (receiver, peer, offers, wants) in [
        (&member, owner.id, vec![offer.clone()], vec![]),
        (&owner, member.id, vec![], vec![offer.id]),
    ] {
        let frame = RoomScopedFrameKind::ReportExchange {
            topic: topic(room).unwrap(),
            offers: BoundedVec::new(offers).unwrap(),
            want: BoundedVec::new(wants).unwrap(),
            ext: Default::default(),
        };
        assert!(receive_stored(&receiver.app, room, peer, &queue, frame.clone(), 1100).is_err());
        assert!(!queue.reports().accepts(&frame));
    }
}

#[test]
fn reporting_successful_relay_is_not_offered_back() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, 1050)
        .unwrap();
    let (queue, mut frames) = WriterQueue::new_for_test();
    let (local, state) =
        session_context(&owner.app.scoped_rooms(), room, member.id, &queue).unwrap();
    let incoming = Incoming {
        uc: owner.app.scoped_rooms(),
        room,
        peer: member.id,
        queue: &queue,
        local,
        state,
        at: 1100,
    };
    let report = member
        .device()
        .sign_space_report(statement(&member, room, AccountId::from_bytes([9; 32])))
        .unwrap();
    incoming
        .reports(
            topic(room).unwrap(),
            vec![ReportBytes::from_value(&report).unwrap()],
        )
        .unwrap();
    assert!(queue.reports().has_report(report.report_id));
    while frames.try_recv().is_ok() {}
    offer_changes(
        &owner.app,
        room,
        member.id,
        &queue,
        Some(vec![report.report_id]),
        1100,
    )
    .unwrap();
    assert!(
        frames.try_recv().is_err(),
        "a relayed report is not offered straight back"
    );
}

#[test]
fn reporting_accused_peer_gets_no_metadata_body_or_status_from_a_known_id() {
    // #49: staff cannot be reported, so the accused is reported first and
    // made an Admin after.
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let at = now().unwrap();
    let mut report = statement(&owner, room, member.id);
    report.created_at_ms = at;
    let id = owner
        .app
        .scoped_rooms()
        .submit_report(owner.device(), report, at)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, at)
        .unwrap();
    exchange(&owner, &member, room);
    owner
        .app
        .scoped_rooms()
        .resolve_report(owner.device(), room, id, ReportDecision::RESOLVED, at)
        .unwrap();
    let (queue, mut frames) = WriterQueue::new_for_test();
    access(&queue, &owner, &member, room);
    let offer = ReportOffer {
        id,
        reporter: owner.id,
        target: None,
        status: None,
    };
    receive_stored(
        &owner.app,
        room,
        member.id,
        &queue,
        RoomScopedFrameKind::ReportExchange {
            topic: topic(room).unwrap(),
            offers: BoundedVec::new(vec![offer]).unwrap(),
            want: BoundedVec::new(vec![id]).unwrap(),
            ext: Default::default(),
        },
        at,
    )
    .unwrap();
    offer_changes(&owner.app, room, member.id, &queue, Some(vec![id]), at).unwrap();
    for report_id in [id, ReportId::from_bytes([88; 32])] {
        let status = signed_status(&owner, room, report_id, ReportDecision::RESOLVED, at);
        receive_stored(
            &owner.app,
            room,
            member.id,
            &queue,
            RoomScopedFrameKind::ReportStatusRelay {
                topic: topic(room).unwrap(),
                entries: BoundedVec::new(vec![status]).unwrap(),
                ext: Default::default(),
            },
            at,
        )
        .unwrap();
    }
    assert!(frames.try_recv().is_err());
}

#[test]
fn reporting_terminal_holder_repairs_a_later_stale_body_on_the_same_session() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let a_store = owner.app.store();
    let b_store = member.app.store();
    let id = submit(&owner, room, 1, at);
    let stale = a_store.private_report(room, id).unwrap().unwrap();
    owner
        .app
        .scoped_rooms()
        .resolve_report(owner.device(), room, id, ReportDecision::RESOLVED, at + 1)
        .unwrap();
    let (a, mut af) = WriterQueue::new_for_test();
    let (b, mut bf) = WriterQueue::new_for_test();
    access(&a, &owner, &member, room);
    access(&b, &member, &owner, room);
    offer_changes(&owner.app, room, member.id, &a, None, at + 2).unwrap();
    assert_eq!(forward(&mut af, &member, &owner, room, &b, at + 2), 1);
    offer_changes(&member.app, room, owner.id, &b, Some(vec![]), at + 2).unwrap();
    assert!(bf.try_recv().is_err());
    assert!(b_store.private_report_meta(room, id).unwrap().is_none());
    offer_changes(&owner.app, room, member.id, &a, Some(vec![id]), at + 2).unwrap();
    assert!(
        af.try_recv().is_err(),
        "the original terminal offer is already cached"
    );

    member
        .app
        .scoped_rooms()
        .receive_report(room, owner.id, topic(room).unwrap(), stale, at + 3)
        .unwrap();
    assert!(b_store.private_report(room, id).unwrap().is_some());
    offer_changes(&member.app, room, owner.id, &b, Some(vec![id]), at + 3).unwrap();
    assert_eq!(forward(&mut bf, &owner, &member, room, &a, at + 3), 1);
    assert!(forward(&mut af, &member, &owner, room, &b, at + 3) > 0);
    forward(&mut bf, &owner, &member, room, &a, at + 3);
    assert_eq!(
        a_store.private_report_status(room, id).unwrap().unwrap(),
        b_store.private_report_status(room, id).unwrap().unwrap()
    );
    assert_eq!(
        b_store
            .private_report_meta(room, id)
            .unwrap()
            .unwrap()
            .state,
        ReportState::Resolved
    );
    assert!(b_store.private_report(room, id).unwrap().is_none());
}

#[test]
fn reporting_matching_terminal_offer_receipts_stop_tick_retries() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let id = submit(&owner, room, 1, at);
    let body = owner.app.store().private_report(room, id).unwrap().unwrap();
    member
        .app
        .scoped_rooms()
        .receive_report(room, owner.id, topic(room).unwrap(), body, at)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .resolve_report(owner.device(), room, id, ReportDecision::RESOLVED, at)
        .unwrap();
    let status = owner
        .app
        .store()
        .private_report_status(room, id)
        .unwrap()
        .unwrap();
    member
        .app
        .scoped_rooms()
        .receive_report_status(room, owner.id, topic(room).unwrap(), status, at)
        .unwrap();
    let (a, mut af) = WriterQueue::new_for_test();
    let (b, mut bf) = WriterQueue::new_for_test();
    access(&a, &owner, &member, room);
    access(&b, &member, &owner, room);
    offer_changes(&owner.app, room, member.id, &a, Some(vec![id]), at).unwrap();
    assert_eq!(forward(&mut af, &member, &owner, room, &b, at), 1);
    assert_eq!(forward(&mut bf, &owner, &member, room, &a, at), 1);
    assert!(a.reports().has_report(id));
    let later = at + u64::from(transport::RETRY_MIN_MS);
    a.reports().tick(later, tokio::time::Instant::now());
    offer_changes(
        &owner.app,
        room,
        member.id,
        &a,
        a.reports().take_changes(),
        later,
    )
    .unwrap();
    assert!(af.try_recv().is_err());
}
