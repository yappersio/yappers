use super::*;

fn await_report_invalidation(
    events: &mut tokio::sync::broadcast::Receiver<crate::StateInvalidation>,
    room: RoomId,
) {
    eventually(|| {
        std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
            event
                .scopes
                .as_slice()
                .contains(&StateInvalidationScope::SpaceReports { room_id: room })
        })
    });
}

#[test]
fn reporting_moderator_demotion_denies_reads_and_purges_other_reporters() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    let member_store = member.app.store();
    let owner_store = owner.app.store();
    let id = submit(&owner, room, 1, at);
    let report = owner_store.private_report(room, id).unwrap().unwrap();
    member_rooms
        .receive_report(room, owner.id, topic(room).unwrap(), report, at)
        .unwrap();
    assert_eq!(member_rooms.reports(room, None, at).unwrap().rows.len(), 1);
    let mut events = member.app.subscribe_state_invalidations();
    owner_rooms
        .remove_admin(owner.device(), room, member.id, at + 1)
        .unwrap();
    exchange(&owner, &member, room);
    await_report_invalidation(&mut events, room);
    assert!(member_rooms.reports(room, None, at + 2).is_err());
    assert!(member_rooms.report_facts(room, None, at + 2).is_err());
    assert!(
        member_store
            .private_report_meta(room, id)
            .unwrap()
            .is_none()
    );
    assert!(member_store.private_report(room, id).unwrap().is_none());
}

#[test]
fn reporting_ban_closes_open_reports_keeps_them_and_an_unban_reopens_none() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let at = now().unwrap();
    let owner_rooms = owner.app.scoped_rooms();
    let owner_store = owner.app.store();
    let receive = |report: &SignedReport| {
        let report = ReportBytes::from_value(report).unwrap();
        owner_rooms.receive_report(room, member.id, topic(room).unwrap(), report, at)
    };
    let reports = [1, 2].map(|nonce| signed_report(&member, room, nonce, at));
    for report in &reports {
        receive(report).unwrap();
    }
    owner_rooms
        .resolve_report(
            owner.device(),
            room,
            reports[1].report_id,
            ReportDecision::RESOLVED,
            at,
        )
        .unwrap();
    let mut events = owner.app.subscribe_state_invalidations();
    owner_rooms
        .ban_member(owner.device(), room, member.id, None, at + 1)
        .unwrap();
    await_report_invalidation(&mut events, room);
    let states = || {
        reports.each_ref().map(|r| {
            let m = owner_store.private_report_meta(room, r.report_id).unwrap();
            m.unwrap().state
        })
    };
    // The open report closes; both stay in the queue as markers.
    assert_eq!(states(), [ReportState::Dismissed, ReportState::Resolved]);
    let page = owner_rooms.reports(room, None, at + 2).unwrap();
    assert_eq!(page.rows.len(), 2);
    assert!(page.rows.iter().all(|row| row.statement.is_none()));
    assert!(matches!(
        receive(&signed_report(&member, room, 3, at)),
        Err(ReportError::Denied)
    ));
    owner_rooms
        .unban_member(owner.device(), room, member.id, at + 3)
        .unwrap();
    join(&owner, &member, room, at + 4);
    for report in &reports {
        receive(report).unwrap();
    }
    assert_eq!(states(), [ReportState::Dismissed, ReportState::Resolved]);
}

#[test]
fn reporting_delivery_threshold_does_not_enumerate_a_large_roster() {
    let (owner, member, room) = moderators();
    let accounts = (0_u64..5000).map(|n| {
        let mut id = [77; 32];
        id[..8].copy_from_slice(&n.to_be_bytes());
        AccountId::from_bytes(id)
    });
    let state = governance::state(&owner.app, room)
        .unwrap()
        .with_member_roster_for_test(accounts);
    assert!(state.member_count() >= 5000);
    GovernanceState::take_member_visits_for_test();
    let moderators = state.report_moderator_count();
    assert_eq!(moderators, 2);
    for _ in 0..16 {
        assert_eq!(
            required(&state, moderators, AccountId::from_bytes([99; 32]), None),
            2
        );
        assert_eq!(required(&state, moderators, owner.id, None), 1);
        assert_eq!(required(&state, moderators, owner.id, Some(member.id)), 0);
    }
    assert_eq!(GovernanceState::take_member_visits_for_test(), 0);
}

#[test]
fn reporting_governance_hook_does_not_write_for_unchanged_non_moderator() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let state = governance::state(&member.app, room).unwrap();
    permissions_changed(&member.app, room, Some(&state), &state, false);
    let before = member.app.store().persisted_rows_fingerprint().unwrap();
    let strong = Arc::strong_count(&state);
    for _ in 0..20 {
        permissions_changed(&member.app, room, Some(&state), &state, false);
    }
    assert_eq!(
        before,
        member.app.store().persisted_rows_fingerprint().unwrap()
    );
    assert_eq!(Arc::strong_count(&state), strong);
}

#[test]
fn reporting_sibling_acknowledgement_is_not_independent_moderator_delivery() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let uc = owner.app.scoped_rooms();
    let id = uc
        .submit_report(
            owner.device(),
            statement(&owner, room, AccountId::from_bytes([9; 32])),
            1100,
        )
        .unwrap();
    uc.receive_report_receipt(room, owner.id, topic(room).unwrap(), id)
        .unwrap();
    assert_eq!(uc.report_delivery(room, id).unwrap(), (false, false));
    assert!(
        owner
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .unwrap()
            .receipts
            .is_empty()
    );
    uc.appoint_admin(owner.device(), room, member.id, 1050)
        .unwrap();
    uc.receive_report_receipt(room, member.id, topic(room).unwrap(), id)
        .unwrap();
    assert_eq!(uc.report_delivery(room, id).unwrap(), (true, true));
    assert_eq!(
        owner
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .unwrap()
            .receipts
            .len(),
        1
    );
}

#[test]
fn reporting_queue_pages_keep_their_place_when_a_row_changes_between_pages() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let store = owner.app.store();
    // Sixty open reports from distinct reporters, newest last; the store checks no signature.
    let ids: Vec<_> = (0..60u64)
        .map(|n| {
            let mut report = signed_report(&member, room, n, at + n);
            let mut s = report.statement.decode().unwrap();
            let mut reporter = [5; 32];
            reporter[..8].copy_from_slice(&n.to_be_bytes());
            s.reporter = AccountId::from_bytes(reporter);
            report.statement = hub_core::codec::CanonicalBytes::from_value(&s).unwrap();
            report.report_id = report_id(report.statement.as_bytes());
            store
                .admit_private_report(&report, at + 60, Ingress::Relayed)
                .unwrap();
            report.report_id
        })
        .collect();
    let uc = owner.app.scoped_rooms();
    let first = uc.reports(room, None, at + 60).unwrap();
    let page: Vec<_> = first.rows.iter().map(|r| r.report_id).collect();
    assert_eq!(page, ids[10..].iter().rev().copied().collect::<Vec<_>>());
    // The cursor row and an unread row are decided before the next page.
    for id in [ids[10], ids[5]] {
        let status = signed_status(&owner, room, id, ReportDecision::RESOLVED, at + 61);
        store
            .merge_private_report_status(&status.decode().unwrap(), at + 61)
            .unwrap();
    }
    let second = uc.reports(room, first.next, at + 62).unwrap();
    let open: Vec<_> = (0..10).rev().filter(|n| *n != 5).map(|n| ids[n]).collect();
    let rows: Vec<_> = second.rows.iter().map(|r| r.report_id).collect();
    assert_eq!(rows[..9], open[..], "no open row is skipped");
    assert_eq!(
        rows[9..],
        [ids[10], ids[5]],
        "decided rows move to the closed section"
    );
    assert!(second.next.is_none());
}
