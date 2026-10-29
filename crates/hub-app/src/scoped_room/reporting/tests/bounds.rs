use super::super::maintenance::{Maintenance, Request};
use super::*;

fn maintenance(app: &Arc<HubApp>) -> &Maintenance {
    app.scoped_room_runtime
        .report_maintenance
        .get_or_init(|| Maintenance::new(app))
}
/// Holds the dispatcher at its test gate, so later requests stay pending.
fn park(maintenance: &Maintenance) -> std::sync::MutexGuard<'_, ()> {
    eventually(|| maintenance_idle(maintenance));
    let gate = maintenance.gate.lock().unwrap();
    maintenance.request(room_id(0), request(AccountId::from_bytes([1; 32])));
    eventually(|| pending_count(maintenance) == 0);
    gate
}

#[test]
fn reporting_cold_check_runs_once_per_loaded_evaluator() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    submit(&member, room, 1, now().unwrap());
    let maintenance = maintenance(&member.app);
    for reload in [true, false, true] {
        let gate = park(maintenance);
        if reload {
            governance::reload(&member.app, room);
        }
        for _ in 0..3 {
            governance::state(&member.app, room).unwrap();
        }
        assert_eq!(pending_count(maintenance), usize::from(reload));
        drop(gate);
    }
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
    let maintenance = maintenance(&member.app);
    let gate = maintenance.gate.clone();
    eventually(|| maintenance_idle(maintenance));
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
    let maintenance = maintenance(&member.app);
    let store = member.app.store();
    let owner_rooms = owner.app.scoped_rooms();
    let gate = park(maintenance);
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
            .report_maintenance
            .get()
            .is_none()
    );
}
