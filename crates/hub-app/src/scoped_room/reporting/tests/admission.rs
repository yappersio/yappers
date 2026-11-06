use super::*;

#[test]
fn reporting_member_submission_private_receipt_and_moderator_terminal_catchup() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let target = AccountId::from_bytes([9; 32]);
    let id = member
        .app
        .scoped_rooms()
        .submit_report(member.device(), statement(&member, room, target), 1100)
        .unwrap();
    let bytes = member
        .app
        .store()
        .private_report(room, id)
        .unwrap()
        .unwrap();
    let uc = owner.app.scoped_rooms();
    let mut events = owner.app.subscribe_state_invalidations();
    assert_eq!(
        uc.receive_report(room, member.id, topic(room).unwrap(), bytes.clone(), 1100)
            .unwrap(),
        id
    );
    assert_eq!(
        events.try_recv().unwrap().scopes.as_slice(),
        &[StateInvalidationScope::SpaceReports { room_id: room }]
    );
    assert_eq!(
        uc.receive_report(room, member.id, topic(room).unwrap(), bytes.clone(), 1100)
            .unwrap(),
        id
    );
    assert_eq!(uc.reports(room, None, 1100).unwrap().rows.len(), 1);
    assert!(member.app.scoped_rooms().reports(room, None, 1100).is_err());
    assert!(
        member
            .app
            .scoped_rooms()
            .receive_report(room, owner.id, topic(room).unwrap(), bytes.clone(), 1100)
            .is_err()
    );
    assert!(
        !member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
    member
        .app
        .scoped_rooms()
        .receive_report_receipt(room, owner.id, topic(room).unwrap(), id)
        .unwrap();
    assert_eq!(
        member
            .app
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .unwrap()
            .receipts
            .len(),
        1
    );
    assert!(
        member
            .app
            .scoped_rooms()
            .report_delivery(room, id)
            .unwrap()
            .0
    );
    uc.resolve_report(owner.device(), room, id, ReportDecision::DISMISSED, 1101)
        .unwrap();
    uc.receive_report(room, member.id, topic(room).unwrap(), bytes, 1102)
        .unwrap();
    assert_eq!(
        uc.reports(room, None, 1102).unwrap().rows[0].meta.state,
        ReportState::Dismissed
    );
    uc.resolve_report(owner.device(), room, id, ReportDecision::RESOLVED, 1103)
        .unwrap();
    assert_eq!(
        uc.reports(room, None, 1103).unwrap().rows[0].meta.state,
        ReportState::Resolved
    );
}

#[test]
fn reporting_target_moderator_forgery_cross_topic_and_unverifiable_device_refused() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let uc = owner.app.scoped_rooms();
    let report = member
        .device()
        .sign_space_report(statement(&member, room, owner.id))
        .unwrap();
    assert!(
        uc.receive_report(
            room,
            member.id,
            topic(room).unwrap(),
            ReportBytes::from_value(&report).unwrap(),
            1100
        )
        .is_err()
    );
    let report = member
        .device()
        .sign_space_report(statement(&member, room, AccountId::from_bytes([9; 32])))
        .unwrap();
    assert!(
        uc.receive_report(
            room,
            member.id,
            RoomScopeId::from_bytes([99; 32]),
            ReportBytes::from_value(&report).unwrap(),
            1100
        )
        .is_err()
    );
    let mut forged = report.clone();
    forged.signature = hub_core::wire::Ed25519Signature::from_bytes([5; 64]);
    assert!(
        uc.receive_report(
            room,
            member.id,
            topic(room).unwrap(),
            ReportBytes::from_value(&forged).unwrap(),
            1100
        )
        .is_err()
    );
    let device = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
    let mut s = statement(&member, room, AccountId::from_bytes([9; 32]));
    s.device_id = device.device_id();
    s.device_generation = device.generation();
    let foreign = device.sign_space_report(s).unwrap();
    assert!(
        uc.receive_report(
            room,
            member.id,
            topic(room).unwrap(),
            ReportBytes::from_value(&foreign).unwrap(),
            1100
        )
        .is_err()
    );
    assert!(uc.reports(room, None, 1100).unwrap().rows.is_empty());
}

#[test]
fn reporting_groups_have_no_moderator_transport() {
    let owner = Account::new();
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Group", 1000)
        .unwrap();
    assert!(
        owner
            .app
            .scoped_room_runtime
            .report_maintenance
            .get()
            .is_none()
    );
    assert!(
        owner
            .app
            .scoped_rooms()
            .submit_report(
                owner.device(),
                statement(&owner, group.room_id, AccountId::from_bytes([9; 32])),
                1100
            )
            .is_err()
    );
}

#[test]
fn reporting_creation_membership_survives_departure_but_not_post_departure_authoring() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let signed = member
        .device()
        .sign_space_report(statement(&member, room, AccountId::from_bytes([9; 32])))
        .unwrap();
    let bytes = ReportBytes::from_value(&signed).unwrap();
    owner
        .app
        .scoped_rooms()
        .receive_report(room, member.id, topic(room).unwrap(), bytes.clone(), 1100)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .leave_space(member.device(), room, 1200)
        .unwrap();
    exchange(&member, &owner, room);
    owner
        .app
        .scoped_rooms()
        .receive_report(room, owner.id, topic(room).unwrap(), bytes, 1300)
        .unwrap();
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .reports(room, None, 1300)
            .unwrap()
            .rows
            .len(),
        1
    );
    let mut later = statement(&member, room, AccountId::from_bytes([9; 32]));
    later.created_at_ms = 1_000_000;
    later.nonce = [2; 16];
    let signed = member.device().sign_space_report(later).unwrap();
    assert!(
        owner
            .app
            .scoped_rooms()
            .receive_report(
                room,
                owner.id,
                topic(room).unwrap(),
                ReportBytes::from_value(&signed).unwrap(),
                1_000_000
            )
            .is_err()
    );
}

#[test]
fn reporting_duplicate_short_circuits_signature_work_and_performs_no_write() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let mut signed = member
        .device()
        .sign_space_report(statement(&member, room, AccountId::from_bytes([9; 32])))
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .receive_report(
            room,
            member.id,
            topic(room).unwrap(),
            ReportBytes::from_value(&signed).unwrap(),
            1100,
        )
        .unwrap();
    let before = owner.app.store().persisted_rows_fingerprint().unwrap();
    signed.signature = hub_core::wire::Ed25519Signature::from_bytes([5; 64]);
    for _ in 0..20 {
        owner
            .app
            .scoped_rooms()
            .receive_report(
                room,
                member.id,
                topic(room).unwrap(),
                ReportBytes::from_value(&signed).unwrap(),
                1100,
            )
            .unwrap();
    }
    assert_eq!(
        before,
        owner.app.store().persisted_rows_fingerprint().unwrap()
    );
}

#[test]
fn reporting_moderator_reporters_pay_the_receiver_rate_limit() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let uc = owner.app.scoped_rooms();
    // A rogue moderator files and dismisses in a loop; the decisions free no rate slot.
    for n in 0..=hub_store::reporting::MAX_OPEN_REPORTS_PER_REPORTER as u64 {
        let report = ReportBytes::from_value(&signed_report(&member, room, n, at)).unwrap();
        let received = uc.receive_report(room, member.id, topic(room).unwrap(), report, at);
        if n == 10 {
            assert!(matches!(
                received,
                Err(ReportError::Store(
                    hub_store::reporting::ReportStoreError::RateLimited
                ))
            ));
            return;
        }
        let status = signed_status(
            &member,
            room,
            received.unwrap(),
            ReportDecision::DISMISSED,
            at,
        );
        uc.receive_report_status(room, member.id, topic(room).unwrap(), status, at)
            .unwrap();
    }
    unreachable!("the eleventh report in an hour is refused");
}

#[test]
fn reporting_sibling_copies_of_own_reports_take_no_rate_slot() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let at = now().unwrap();
    for nonce in 0..10 {
        submit(&owner, room, nonce, at);
    }
    let store = owner.app.store();
    assert!(
        !store
            .private_report_rate_available(room, owner.id, at)
            .unwrap()
    );
    // The device that filed it paid the slot; its sibling's copy arrives from the same account.
    let copy = ReportBytes::from_value(&signed_report(&owner, room, 10, at)).unwrap();
    let id = owner
        .app
        .scoped_rooms()
        .receive_report(room, owner.id, topic(room).unwrap(), copy, at)
        .unwrap();
    assert!(store.private_report_meta(room, id).unwrap().is_some());
}

/// #49 (owner decision): the owner, Admins and moderators cannot be
/// reported as members; a plain member stays reportable.
#[test]
fn reporting_staff_targets_are_refused_with_their_own_error() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    // A plain member stays reportable, and reports the owner in vain.
    owner
        .app
        .scoped_rooms()
        .submit_report(owner.device(), statement(&owner, room, member.id), 1100)
        .unwrap();
    let refused = member.app.scoped_rooms().submit_report(
        member.device(),
        statement(&member, room, owner.id),
        1100,
    );
    assert!(
        matches!(refused, Err(ReportError::TargetIsStaff)),
        "{:?}",
        refused.err()
    );
    // Once an Admin, the member is staff too.
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, 1150)
        .unwrap();
    let mut report = statement(&owner, room, member.id);
    report.nonce = [2; 16];
    report.created_at_ms = 1200;
    let refused = owner
        .app
        .scoped_rooms()
        .submit_report(owner.device(), report, 1200);
    assert!(
        matches!(refused, Err(ReportError::TargetIsStaff)),
        "{:?}",
        refused.err()
    );
}
