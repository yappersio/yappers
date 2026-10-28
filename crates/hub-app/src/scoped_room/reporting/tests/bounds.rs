use super::super::{lifecycle::HISTORY_LIMIT, maintenance::Request};
use super::*;

#[test]
fn reporting_history_is_weak_capped_and_removed_on_leave() {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    let state = governance::state(&member.app, room).unwrap();
    let weak = Arc::downgrade(&state);
    let strong = weak.strong_count();
    let runtime = &member.app.scoped_room_runtime.reporting;
    let id = |n: usize| {
        let mut bytes = [71; 32];
        bytes[..8].copy_from_slice(&(n as u64).to_be_bytes());
        RoomId::from_bytes(bytes)
    };
    for n in 0..4 * HISTORY_LIMIT {
        permissions_changed(&member.app, id(n), &state);
    }
    let held = runtime.states.lock().unwrap();
    assert_eq!(
        (0..4 * HISTORY_LIMIT)
            .filter(|n| held.get(&id(*n)).is_some())
            .count(),
        HISTORY_LIMIT
    );
    assert!(held.get(&id(0)).is_none());
    drop(held);
    assert_eq!(weak.strong_count(), strong);
    permissions_changed(&member.app, room, &state);
    member
        .app
        .scoped_rooms()
        .leave_space(member.device(), room, now().unwrap())
        .unwrap();
    assert!(runtime.states.lock().unwrap().get(&room).is_none());
    runtime.forget_history();
    assert!((0..4 * HISTORY_LIMIT).all(|n| runtime.states.lock().unwrap().get(&id(n)).is_none()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reporting_maintenance_coalesces_churn_and_preserves_a_pending_purge() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let report = signed_report(&owner, room, 1, at);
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
    let maintenance = runtime.maintenance.get().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if maintenance.pending.lock().unwrap().is_empty()
                && !maintenance
                    .running
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let gate = runtime.work.lock().unwrap();
    maintenance.request(
        room,
        Request {
            local: member.id,
            purge: false,
            invalidate: false,
        },
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !maintenance.pending.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    owner
        .app
        .scoped_rooms()
        .remove_admin(owner.device(), room, member.id, at + 1)
        .unwrap();
    exchange(&owner, &member, room);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, at + 2)
        .unwrap();
    exchange(&owner, &member, room);
    for _ in 0..10_000 {
        maintenance.request(
            room,
            Request {
                local: member.id,
                purge: false,
                invalidate: false,
            },
        );
    }
    let pending = maintenance.pending.lock().unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending.get(&room).unwrap().purge);
    drop(pending);
    assert!(
        member
            .app
            .store()
            .private_report(room, report.report_id)
            .unwrap()
            .is_some()
    );
    drop(gate);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while member
            .app
            .store()
            .private_report_meta(room, report.report_id)
            .unwrap()
            .is_some()
        {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}
