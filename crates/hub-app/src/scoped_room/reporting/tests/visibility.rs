use super::*;

#[test]
fn reporting_moderator_demotion_denies_reads_and_purges_other_reporters() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let id = submit(&owner, room, 1, at);
    let report = owner
        .app
        .store()
        .private_report(room, id)
        .unwrap()
        .unwrap()
        .report;
    member
        .app
        .scoped_rooms()
        .receive_report(room, owner.id, topic(room).unwrap(), report, at)
        .unwrap();
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .reports(room, None, at)
            .unwrap()
            .rows
            .len(),
        1
    );
    let mut events = member.app.subscribe_state_invalidations();
    owner
        .app
        .scoped_rooms()
        .remove_admin(owner.device(), room, member.id, at + 1)
        .unwrap();
    exchange(&owner, &member, room);
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
        event
            .scopes
            .as_slice()
            .contains(&StateInvalidationScope::SpaceReports { room_id: room })
    }));
    assert!(
        member
            .app
            .scoped_rooms()
            .reports(room, None, at + 2)
            .is_err()
    );
    assert!(
        member
            .app
            .scoped_rooms()
            .report_facts(room, None, at + 2)
            .is_err()
    );
    assert!(
        member
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .is_none()
    );
    assert!(
        member
            .app
            .store()
            .private_report(room, id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn reporting_ban_invalidates_after_compacting_reporter_evidence_and_facts() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let at = now().unwrap();
    let report = signed_report(&member, room, 1, at);
    owner
        .app
        .scoped_rooms()
        .receive_report(
            room,
            member.id,
            topic(room).unwrap(),
            ReportBytes::from_value(&report).unwrap(),
            at,
        )
        .unwrap();
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .report_facts(room, None, at)
            .unwrap()[0]
            .1
            .state,
        0
    );
    let mut events = owner.app.subscribe_state_invalidations();
    owner
        .app
        .scoped_rooms()
        .ban_member(owner.device(), room, member.id, None, at + 1)
        .unwrap();
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
        event
            .scopes
            .as_slice()
            .contains(&StateInvalidationScope::SpaceReports { room_id: room })
    }));
    let page = owner
        .app
        .scoped_rooms()
        .reports(room, None, at + 2)
        .unwrap();
    assert_eq!(page.rows[0].meta.state, 1);
    assert!(page.rows[0].statement.is_none());
    assert!(
        owner
            .app
            .store()
            .private_report(room, report.report_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .report_facts(room, None, at + 2)
            .unwrap()[0]
            .1
            .state,
        1
    );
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
        assert_eq!(required(&state, moderators, owner.id, Some(owner.id)), 1);
    }
    assert_eq!(GovernanceState::take_member_visits_for_test(), 0);
}

#[test]
fn reporting_governance_hook_does_not_write_for_unchanged_non_moderator() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let state = governance::state(&member.app, room).unwrap();
    permissions_changed(&member.app, room, &state);
    let before = member.app.store().persisted_rows_fingerprint().unwrap();
    for _ in 0..20 {
        permissions_changed(&member.app, room, &state);
    }
    assert_eq!(
        before,
        member.app.store().persisted_rows_fingerprint().unwrap()
    );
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
fn reporting_changes_publish_only_the_dedicated_scope() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let mut events = owner.app.subscribe_state_invalidations();
    invalidate_reports(&owner.app, room, None);
    let event = events.try_recv().unwrap();
    assert_eq!(
        event.scopes.as_slice(),
        &[StateInvalidationScope::SpaceReports { room_id: room }]
    );
}
