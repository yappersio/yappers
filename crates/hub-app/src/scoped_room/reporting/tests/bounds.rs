use super::super::{
    lifecycle::HISTORY_LIMIT,
    maintenance::{Maintenance, PENDING_ROOMS, Request},
};
use super::*;

#[test]
fn reporting_cold_history_is_capped_and_retains_no_governance() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let state = governance::state(&owner.app, room).unwrap();
    let strong = Arc::strong_count(&state);
    let runtime = &owner.app.scoped_room_runtime.reporting;
    for n in 0..4 * HISTORY_LIMIT {
        permissions_changed(&owner.app, room_id(n), None, &state);
    }
    let seen = runtime.seen.lock().unwrap();
    assert_eq!(
        (0..4 * HISTORY_LIMIT)
            .filter(|n| seen.contains(&room_id(*n)))
            .count(),
        HISTORY_LIMIT
    );
    assert!(!seen.contains(&room_id(0)));
    drop(seen);
    assert_eq!(Arc::strong_count(&state), strong);
    runtime.forget_history();
    assert!((0..4 * HISTORY_LIMIT).all(|n| !runtime.seen.lock().unwrap().contains(&room_id(n))));
}

#[test]
fn reporting_cold_cleanup_recovers_an_interrupted_purge_after_reopen() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let report = signed_report(&owner, room, 1, at);
    let id = report.report_id;
    member
        .app
        .scoped_rooms()
        .receive_report(
            room,
            owner.id,
            topic(room).unwrap(),
            ReportBytes::from_value(&report).unwrap(),
            at,
        )
        .unwrap();
    let runtime = &member.app.scoped_room_runtime.reporting;
    let maintenance = runtime
        .maintenance
        .get_or_init(|| Maintenance::new(&member.app));
    eventually(|| maintenance_idle(maintenance));
    let gate = maintenance.gate.clone();
    let held = gate.lock().unwrap();
    maintenance.request(room_id(0), request(member.id));
    eventually(|| pending_count(maintenance) == 0);
    owner
        .app
        .scoped_rooms()
        .remove_admin(owner.device(), room, member.id, at + 1)
        .unwrap();
    exchange(&owner, &member, room);
    assert!(
        member
            .app
            .store()
            .private_report(room, id)
            .unwrap()
            .is_some()
    );
    let Account {
        _dir, app, device, ..
    } = member;
    drop(device);
    drop(app); // The queued purge is lost; the parked worker has only weak store references.
    let reopened = HubApp::open(Some(_dir.path())).unwrap();
    drop(held);
    let mut events = reopened.subscribe_state_invalidations();
    governance::state(&reopened, room).unwrap();
    governance::committed(&reopened, room, &[]);
    eventually(|| {
        reopened
            .store()
            .private_report_meta(room, id)
            .unwrap()
            .is_none()
    });
    assert!(reopened.store().private_report(room, id).unwrap().is_none());
    eventually(|| {
        events.try_recv().is_ok_and(|event| {
            event.scopes.as_ref() == [StateInvalidationScope::SpaceReports { room_id: room }]
        })
    });
}

fn room_id(n: usize) -> RoomId {
    let mut bytes = [71; 32];
    bytes[..8].copy_from_slice(&(n as u64).to_be_bytes());
    RoomId::from_bytes(bytes)
}
fn pending_count(maintenance: &Maintenance) -> usize {
    maintenance.pending.lock().unwrap().as_ref().unwrap().len()
}
fn maintenance_idle(maintenance: &Maintenance) -> bool {
    let pending = maintenance.pending.lock().unwrap();
    pending.as_ref().unwrap().is_empty()
        && !maintenance
            .running
            .load(std::sync::atomic::Ordering::SeqCst)
}
fn request(local: AccountId) -> Request {
    Request {
        local,
        purge: false,
        invalidate: false,
    }
}
#[test]
fn reporting_maintenance_coalesces_churn_and_preserves_purge_across_repromotion() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let report = signed_report(&owner, room, 1, at);
    let id = report.report_id;
    let bytes = ReportBytes::from_value(&report).unwrap();
    let member_rooms = member.app.scoped_rooms();
    member_rooms
        .receive_report(room, owner.id, topic(room).unwrap(), bytes, at)
        .unwrap();
    let runtime = &member.app.scoped_room_runtime.reporting;
    let maintenance = runtime
        .maintenance
        .get_or_init(|| Maintenance::new(&member.app));
    let store = member.app.store();
    let owner_rooms = owner.app.scoped_rooms();
    eventually(|| maintenance_idle(maintenance));
    let gate = maintenance.gate.lock().unwrap();
    maintenance.request(room_id(0), request(member.id));
    eventually(|| pending_count(maintenance) == 0);
    owner_rooms
        .remove_admin(owner.device(), room, member.id, at + 1)
        .unwrap();
    exchange(&owner, &member, room);
    owner_rooms
        .appoint_admin(owner.device(), room, member.id, at + 2)
        .unwrap();
    exchange(&owner, &member, room);
    for _ in 0..10_000 {
        maintenance.request(room, request(member.id));
    }
    {
        let pending = maintenance.pending.lock().unwrap();
        let rooms = pending.as_ref().unwrap();
        assert_eq!(rooms.len(), 1);
        assert!(rooms.front().unwrap().1.purge);
    }
    assert!(store.private_report(room, id).unwrap().is_some());
    drop(gate);
    eventually(|| store.private_report_meta(room, id).unwrap().is_none());
    assert!(store.private_report(room, id).unwrap().is_none());
}
#[test]
fn reporting_maintenance_cross_room_saturation_releases_admission() {
    let account = Account::new();
    let maintenance = Arc::new(Maintenance::new(&account.app));
    let gate = maintenance.gate.lock().unwrap();
    maintenance.request(room_id(0), request(account.id));
    eventually(|| pending_count(&maintenance) == 0);
    for n in 1..=PENDING_ROOMS {
        maintenance.request(room_id(n), request(account.id));
    }
    let (sent, received) = std::sync::mpsc::channel();
    let worker = maintenance.clone();
    let local = account.id;
    let producer = std::thread::spawn(move || {
        sent.send(()).unwrap();
        for n in PENDING_ROOMS + 1..=2 * PENDING_ROOMS {
            worker.request(room_id(n), request(local));
        }
        sent.send(()).unwrap();
    });
    received
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        received
            .recv_timeout(std::time::Duration::from_millis(20))
            .is_err()
    );
    assert_eq!(pending_count(&maintenance), PENDING_ROOMS);
    // Coalescing a privacy purge must also work while new rooms wait for capacity.
    maintenance.request(
        room_id(1),
        Request {
            purge: true,
            ..request(local)
        },
    );
    {
        let pending = maintenance.pending.lock().unwrap();
        assert!(pending.as_ref().unwrap().front().unwrap().1.purge);
    }
    drop(gate);
    received
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    producer.join().unwrap();
    eventually(|| pending_count(&maintenance) == 0);
}

#[test]
fn reporting_empty_demotion_starts_no_background_store_owner() {
    let (owner, member, room) = moderators();
    owner
        .app
        .scoped_rooms()
        .remove_admin(owner.device(), room, member.id, now().unwrap())
        .unwrap();
    exchange(&owner, &member, room);
    assert!(
        member
            .app
            .scoped_room_runtime
            .reporting
            .maintenance
            .get()
            .is_none()
    );
}
