use super::*;
use crate::{InitialVaultProtector, UnlockedLocalDevice};
use hub_core::bounded::BoundedString;
use hub_crypto::VaultPassword;
use std::sync::Arc;
struct Account {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    device: UnlockedLocalDevice,
    id: AccountId,
}
impl Account {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = VaultPassword::new("report-test");
        let created = app
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let id = created.account().identity().account_id();
        let device = app.unlock_local_device_password(&password, 1).unwrap();
        Self {
            _dir: dir,
            app,
            device,
            id,
        }
    }
    fn device(&self) -> &DeviceKeyBundle {
        self.device.signing_device()
    }
}
fn exchange(from: &Account, to: &Account, room: RoomId) {
    let operations =
        authoring::fetch_scope_operations(from.app.store(), authoring::space_scope(room)).unwrap();
    let result = to
        .app
        .scoped_rooms()
        .import_operations(room, operations, vec![])
        .unwrap();
    assert!(result.rejected.is_empty(), "{result:?}");
}
fn joined(owner: &Account, member: &Account) -> RoomId {
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Reports", 1000)
        .unwrap()
        .room_id;
    for (a, b) in [(owner, member), (member, owner)] {
        a.app.scoped_rooms().register_account_authority(
            b.app.scoped_rooms().local_account_authority(room).unwrap(),
        );
    }
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, member.id, 1010)
        .unwrap();
    exchange(owner, member, room);
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1020)
        .unwrap();
    let accepted = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1030)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![accepted], vec![])
        .unwrap();
    exchange(owner, member, room);
    room
}
fn statement(author: &Account, room: RoomId, target: AccountId) -> ReportStatement {
    ReportStatement {
        version: WireVersion::new(),
        room_id: room,
        reporter: author.id,
        device_id: author.device().device_id(),
        device_generation: author.device().generation(),
        author_manifest_id: author
            .app
            .scoped_rooms()
            .resolve_authority(room, author.id)
            .unwrap()
            .current_manifest()
            .manifest_id,
        nonce: [1; 16],
        created_at_ms: 1100,
        target_kind: 2,
        target_account: Some(target),
        channel_id: None,
        message_id: None,
        reason: 2,
        note: BoundedString::new("private evidence".into()).unwrap(),
        evidence: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    }
}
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
        .unwrap()
        .report;
    let uc = owner.app.scoped_rooms();
    assert_eq!(
        uc.receive_report(room, member.id, topic(room).unwrap(), bytes.clone(), 1100)
            .unwrap(),
        id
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
        .receive_report_receipt(room, owner.id, topic(room).unwrap(), id, None)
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
    uc.resolve_report(owner.device(), room, id, 1, 1101)
        .unwrap();
    uc.receive_report(room, member.id, topic(room).unwrap(), bytes, 1102)
        .unwrap();
    assert_eq!(uc.reports(room, None, 1102).unwrap().rows[0].meta.state, 1);
    uc.resolve_report(owner.device(), room, id, 2, 1103)
        .unwrap();
    assert_eq!(uc.reports(room, None, 1103).unwrap().rows[0].meta.state, 2);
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
fn reporting_moderator_demotion_denies_reads_and_purges_other_reporters() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, 1050)
        .unwrap();
    exchange(&owner, &member, room);
    let id = owner
        .app
        .scoped_rooms()
        .submit_report(
            owner.device(),
            statement(&owner, room, AccountId::from_bytes([9; 32])),
            1100,
        )
        .unwrap();
    let bytes = owner
        .app
        .store()
        .private_report(room, id)
        .unwrap()
        .unwrap()
        .report;
    member
        .app
        .scoped_rooms()
        .receive_report(room, owner.id, topic(room).unwrap(), bytes, 1100)
        .unwrap();
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .reports(room, None, 1100)
            .unwrap()
            .rows
            .len(),
        1
    );
    owner
        .app
        .scoped_rooms()
        .remove_admin(owner.device(), room, member.id, 1200)
        .unwrap();
    exchange(&owner, &member, room);
    assert!(member.app.scoped_rooms().reports(room, None, 1201).is_err());
    assert!(
        member
            .app
            .store()
            .private_report_metadata(room, 1201)
            .unwrap()
            .is_empty()
    );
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
    received(
        &owner.app,
        room,
        member.id,
        &first,
        RoomScopedFrameKind::ReportReceipt {
            topic: topic(room).unwrap(),
            reports: BoundedVec::new(vec![id]).unwrap(),
            ext: Default::default(),
        },
    );
    assert!(first.report_known(id));
    assert!(!sibling.report_known(id));
    assert_eq!(first.pending_report_status(hash), Some(id));
    assert!(!first.report_status_known(id, hash));
    member
        .app
        .scoped_rooms()
        .receive_report_status(room, owner.id, topic(room).unwrap(), status, at)
        .unwrap();
    let mut ext = ReportReceiptExt::default();
    ext.status_receipt = Some(true);
    received(
        &owner.app,
        room,
        member.id,
        &first,
        RoomScopedFrameKind::ReportReceipt {
            topic: topic(room).unwrap(),
            reports: BoundedVec::new(vec![hash]).unwrap(),
            ext,
        },
    );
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
    uc.receive_report_receipt(room, owner.id, topic(room).unwrap(), id, None)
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
    uc.receive_report_receipt(room, member.id, topic(room).unwrap(), id, None)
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
    let offers: Vec<_> = (0..4096)
        .filter_map(|n| {
            let id = id(n);
            queue.relay_offer(id, None).then_some(ReportOffer {
                id,
                reporter: AccountId::from_bytes([1; 32]),
                target: None,
                status: None,
            })
        })
        .collect();
    let topic = RoomScopeId::from_bytes([8; 32]);
    super::exchange(&queue, topic, offers, vec![]);
    let mut count = 0;
    while let Ok(frame) = frames.try_recv() {
        if let RoomScopedFrameKind::ReportExchange { offers, .. } = frame.frame.kind {
            assert_eq!(offers.len(), 4);
            count += offers.len();
            assert!(queue.relay_inbound(REPORT_EXCHANGE_BYTES));
        }
    }
    assert_eq!(count, 4096);
    assert!(!queue.relay_offer(id(0), None));
    assert!(queue.relay_offer(id(0), Some(id(5000))));
    let wants: Vec<_> = (0..32)
        .filter_map(|n| queue.relay_request(id(n), None).then_some(id(n)))
        .collect();
    assert_eq!(queue.take_report_wants(), wants);
    super::exchange(&queue, topic, vec![], wants);
    let mut pages = 0;
    while let Ok(frame) = frames.try_recv() {
        if let RoomScopedFrameKind::ReportExchange { want, .. } = frame.frame.kind {
            assert_eq!(want.len(), 16);
            pages += 1;
        }
    }
    assert_eq!(pages, 2);
    assert!(!queue.relay_request(id(0), None));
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
        assert!(receive_stored(&receiver.app, room, peer, &queue, frame.clone()).is_err());
        assert!(!queue.report_ingress_allowed(&frame));
    }
}
#[test]
fn reporting_refusals_retry_report_and_status_versions_after_the_delay() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, 1050)
        .unwrap();
    let queue = WriterQueue::new();
    queue.set_report_access(owner.id, member.id, true, true, true);
    let state = governance::state(&owner.app, room).unwrap();
    let incoming = Incoming {
        uc: owner.app.scoped_rooms(),
        room,
        peer: member.id,
        queue: &queue,
        local: owner.id,
        state,
        at: 2000,
    };
    for (n, delay) in [(1, 60_000), (2, 3_600_000), (3, 60_000)] {
        let id = ReportId::from_bytes([n; 32]);
        let hash = ReportId::from_bytes([n + 10; 32]);
        assert!(queue.relay_offer(id, Some(hash)));
        assert!(queue.relay_request(id, Some(hash)));
        if n == 3 {
            queue.remember_pending_report_status(id, hash);
        }
        let mut ext = ReportReceiptExt::default();
        ext.retry_after_ms = Some(delay);
        ext.status_receipt = (n == 3).then_some(true);
        incoming
            .receipts(
                topic(room).unwrap(),
                vec![if n == 3 { hash } else { id }],
                ext,
            )
            .unwrap();
        assert!(!queue.relay_ready(id, 1999 + u64::from(delay)));
        assert!(queue.relay_retries(1999 + u64::from(delay)).is_empty());
        assert_eq!(queue.relay_retries(2000 + u64::from(delay)), vec![id]);
        queue.report_admitted(Some(id));
        assert_eq!(queue.take_report_changes(), Some(vec![id]));
        assert!(queue.relay_offer(id, Some(hash)));
        assert!(queue.relay_request(id, Some(hash)));
    }
}
#[test]
fn reporting_bulk_statuses_and_receipts_pack_sixteen_and_relay_does_not_echo() {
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
    assert!(queue.report_known(report.report_id));
    while frames.try_recv().is_ok() {}
    offer_changes(
        &owner.app,
        room,
        member.id,
        &queue,
        Some(vec![report.report_id]),
    )
    .unwrap();
    assert!(
        frames.try_recv().is_err(),
        "a relayed report is not offered straight back"
    );
    let mut statuses = Vec::new();
    let mut ids = Vec::new();
    for n in 1..=32 {
        let id = ReportId::from_bytes([n; 32]);
        ids.push(id);
        queue.remember_report_receipt(id);
        queue.relay_target(id, None);
        statuses.push(
            ReportStatusBytes::from_value(
                &owner
                    .device()
                    .sign_space_report_status(ReportStatusStatement {
                        version: WireVersion::new(),
                        room_id: room,
                        report_id: id,
                        moderator: owner.id,
                        device_id: owner.device().device_id(),
                        device_generation: owner.device().generation(),
                        author_manifest_id: owner
                            .app
                            .scoped_rooms()
                            .resolve_authority(room, owner.id)
                            .unwrap()
                            .current_manifest()
                            .manifest_id,
                        state: 2,
                        created_at_ms: 1100,
                        ext: Default::default(),
                    })
                    .unwrap(),
            )
            .unwrap(),
        );
    }
    send_statuses(&queue, topic(room).unwrap(), statuses);
    send_receipts(&queue, topic(room).unwrap(), ids, true, None);
    let (mut statuses, mut receipts) = (0, 0);
    while let Ok(frame) = frames.try_recv() {
        match frame.frame.kind {
            RoomScopedFrameKind::ReportStatusRelay { entries, .. } => {
                assert_eq!(entries.len(), 16);
                statuses += 1;
            }
            RoomScopedFrameKind::ReportReceipt { reports, .. } => {
                assert_eq!(reports.len(), 16);
                receipts += 1;
            }
            _ => panic!("unexpected frame"),
        }
    }
    assert_eq!((statuses, receipts), (2, 2));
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
fn reporting_changes_publish_only_the_dedicated_scope() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let mut events = owner.app.subscribe_state_invalidations();
    invalidate_reports(&owner.app, room);
    let event = events.try_recv().unwrap();
    assert_eq!(
        event.scopes.as_slice(),
        &[StateInvalidationScope::SpaceReports { room_id: room }]
    );
}
