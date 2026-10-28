use super::*;

#[test]
fn reporting_repair_requires_durable_session_specific_report_and_status_receipts() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, 1050)
        .unwrap();
    exchange(&owner, &member, room);
    let at = now().unwrap();
    let mut s = statement(&owner, room, AccountId::from_bytes([9; 32]));
    s.created_at_ms = at;
    let id = owner
        .app
        .scoped_rooms()
        .submit_report(owner.device(), s, at)
        .unwrap();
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
        .receive_report(room, owner.id, topic(room).unwrap(), report.clone(), at)
        .unwrap();
    let first = WriterQueue::new();
    let sibling = WriterQueue::new();
    for queue in [&first, &sibling] {
        queue.set_report_access(owner.id, member.id, true, true, true);
        assert!(send_report(queue, topic(room).unwrap(), report.clone()));
        assert!(!queue.report_known(id));
    }
    owner
        .app
        .scoped_rooms()
        .resolve_report(owner.device(), room, id, 2, at)
        .unwrap();
    let status = owner
        .app
        .store()
        .private_report_status(room, id)
        .unwrap()
        .unwrap()
        .status;
    let hash = report_status_id(status.decode().unwrap().statement.as_bytes());
    send_statuses(&first, topic(room).unwrap(), vec![status.clone()]);
    assert_eq!(first.pending_report_status(hash), None);
    receive_stored(
        &owner.app,
        room,
        member.id,
        &first,
        RoomScopedFrameKind::ReportReceipt {
            topic: topic(room).unwrap(),
            reports: BoundedVec::new(vec![id]).unwrap(),
            ext: Default::default(),
        },
        now().unwrap(),
    )
    .unwrap();
    assert!(first.report_known(id));
    assert!(!sibling.report_known(id));
    assert_eq!(first.pending_report_status(hash), None);
    receive_stored(
        &owner.app,
        room,
        member.id,
        &first,
        RoomScopedFrameKind::ReportExchange {
            topic: topic(room).unwrap(),
            offers: BoundedVec::new(vec![]).unwrap(),
            want: BoundedVec::new(vec![id]).unwrap(),
            ext: Default::default(),
        },
        now().unwrap(),
    )
    .unwrap();
    assert_eq!(first.pending_report_status(hash), Some(id));
    assert!(!first.report_status_known(id, hash));
    member
        .app
        .scoped_rooms()
        .receive_report_status(room, owner.id, topic(room).unwrap(), status, at)
        .unwrap();
    let mut ext = ReportReceiptExt::default();
    ext.status_receipt = Some(true);
    receive_stored(
        &owner.app,
        room,
        member.id,
        &first,
        RoomScopedFrameKind::ReportReceipt {
            topic: topic(room).unwrap(),
            reports: BoundedVec::new(vec![hash]).unwrap(),
            ext,
        },
        now().unwrap(),
    )
    .unwrap();
    assert!(first.report_status_known(id, hash));
    assert!(!sibling.report_status_known(id, hash));
    first.mark_report_unsupported();
    assert!(first.report_unsupported());
    assert!(
        !first
            .enqueue_required(RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::ReportRelay {
                    topic: topic(room).unwrap(),
                    entries: BoundedVec::new(vec![report]).unwrap(),
                    ext: Default::default()
                }
            })
            .unwrap()
    );
}

#[test]
fn reporting_wrong_author_manifests_are_refused_for_report_and_status() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let uc = owner.app.scoped_rooms();
    let mut s = statement(&member, room, AccountId::from_bytes([9; 32]));
    s.author_manifest_id = uc
        .resolve_authority(room, owner.id)
        .unwrap()
        .current_manifest()
        .manifest_id;
    let report = member.device().sign_space_report(s).unwrap();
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
    let id = uc
        .submit_report(
            owner.device(),
            statement(&owner, room, AccountId::from_bytes([9; 32])),
            1100,
        )
        .unwrap();
    let status = owner
        .device()
        .sign_space_report_status(ReportStatusStatement {
            version: WireVersion::new(),
            room_id: room,
            report_id: id,
            moderator: owner.id,
            device_id: owner.device().device_id(),
            device_generation: owner.device().generation(),
            author_manifest_id: uc
                .resolve_authority(room, member.id)
                .unwrap()
                .current_manifest()
                .manifest_id,
            state: 2,
            created_at_ms: 1100,
            ext: Default::default(),
        })
        .unwrap();
    assert!(
        uc.receive_report_status(
            room,
            owner.id,
            topic(room).unwrap(),
            ReportStatusBytes::from_value(&status).unwrap(),
            1100
        )
        .is_err()
    );
}

#[test]
fn reporting_current_moderator_relay_preserves_a_decision_from_before_demotion() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let id = owner
        .app
        .scoped_rooms()
        .submit_report(
            owner.device(),
            statement(&owner, room, AccountId::from_bytes([9; 32])),
            1100,
        )
        .unwrap();
    let forged = member
        .device()
        .sign_space_report_status(ReportStatusStatement {
            version: WireVersion::new(),
            room_id: room,
            report_id: id,
            moderator: member.id,
            device_id: member.device().device_id(),
            device_generation: member.device().generation(),
            author_manifest_id: member
                .app
                .scoped_rooms()
                .resolve_authority(room, member.id)
                .unwrap()
                .current_manifest()
                .manifest_id,
            state: 2,
            created_at_ms: 1100,
            ext: Default::default(),
        })
        .unwrap();
    assert!(
        owner
            .app
            .scoped_rooms()
            .receive_report_status(
                room,
                owner.id,
                topic(room).unwrap(),
                ReportStatusBytes::from_value(&forged).unwrap(),
                1100
            )
            .is_err()
    );
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, 1050)
        .unwrap();
    exchange(&owner, &member, room);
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
        .receive_report(room, owner.id, topic(room).unwrap(), report, 1100)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .resolve_report(member.device(), room, id, 2, 1100)
        .unwrap();
    let decision = member
        .app
        .store()
        .private_report_status(room, id)
        .unwrap()
        .unwrap()
        .status;
    owner
        .app
        .scoped_rooms()
        .remove_admin(owner.device(), room, member.id, 1200)
        .unwrap();
    exchange(&owner, &member, room);
    assert!(
        owner
            .app
            .scoped_rooms()
            .receive_report_status(
                room,
                member.id,
                topic(room).unwrap(),
                decision.clone(),
                1300
            )
            .is_err()
    );
    owner
        .app
        .scoped_rooms()
        .receive_report_status(room, owner.id, topic(room).unwrap(), decision, 1300)
        .unwrap();
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .reports(room, None, 1300)
            .unwrap()
            .rows[0]
            .meta
            .state,
        2
    );
}
