use super::*;
fn owner() -> ObservationOwner {
    ObservationOwner {
        account_id: AccountId::from_bytes([1; 32]),
        local_device_id: DeviceId::from_bytes([2; 32]),
        local_device_generation: 1,
    }
}
fn peer(index: u8) -> DeviceId {
    DeviceId::from_bytes([index; 32])
}

#[test]
fn restart_unknown_is_not_a_device_route_or_added_time_and_generations_stay_separate() {
    let book = Arc::new(DeviceConnectionObservations::default());
    let actor = book.activate(owner());
    assert_eq!(book.last_seen(owner(), peer(3), 1), None);
    assert!(actor.sync_succeeded(owner().account_id, peer(3), 1, 1000));
    assert_eq!(book.last_seen(owner(), peer(3), 1), Some(1000));
    assert_eq!(book.last_seen(owner(), peer(3), 2), None);
    let restarted = Arc::new(DeviceConnectionObservations::default());
    let _new = restarted.activate(owner());
    assert_eq!(restarted.last_seen(owner(), peer(3), 1), None);
}

#[test]
fn late_old_actor_cannot_write_or_retire_a_new_same_owner_activation() {
    let book = Arc::new(DeviceConnectionObservations::default());
    let old = book.activate(owner());
    assert!(old.sync_succeeded(owner().account_id, peer(3), 1, 1000));
    let fresh = book.activate(owner());
    assert!(!old.sync_succeeded(owner().account_id, peer(3), 1, 9000));
    drop(old);
    assert!(fresh.sync_succeeded(owner().account_id, peer(3), 1, 2000));
    assert_eq!(book.last_seen(owner(), peer(3), 1), Some(2000));
}

#[test]
fn account_or_local_device_generation_change_clears_prior_history_and_rejects_old_identity() {
    let book = Arc::new(DeviceConnectionObservations::default());
    let old = book.activate(owner());
    old.sync_succeeded(owner().account_id, peer(3), 1, 1000);
    let changed = ObservationOwner {
        local_device_generation: 2,
        ..owner()
    };
    let _fresh = book.activate(changed);
    assert_eq!(book.last_seen(changed, peer(3), 1), None);
    assert_eq!(book.last_seen(owner(), peer(3), 1), None);
    assert!(!old.sync_succeeded(owner().account_id, peer(3), 1, 2000));
    let other = ObservationOwner {
        account_id: AccountId::from_bytes([9; 32]),
        ..changed
    };
    let _other = book.activate(other);
    assert_eq!(book.last_seen(changed, peer(3), 1), None);
}

#[test]
fn retired_actor_and_unbound_physical_read_cannot_create_a_new_contact_time() {
    let book = Arc::new(DeviceConnectionObservations::default());
    let actor = book.activate(owner());
    assert!(book.note_live(owner(), peer(3), 1, 1000));
    actor.retire();
    assert!(!actor.sync_succeeded(owner().account_id, peer(3), 1, 3000));
    assert!(!book.note_live(owner(), peer(3), 1, 2000));
    assert_eq!(book.last_seen(owner(), peer(3), 1), Some(1000));
    assert!(!book.note_live(
        ObservationOwner {
            account_id: AccountId::from_bytes([8; 32]),
            ..owner()
        },
        peer(3),
        1,
        2000
    ));
}

#[test]
fn wrong_account_self_zero_generation_and_invalid_time_are_never_observations() {
    let book = Arc::new(DeviceConnectionObservations::default());
    let actor = book.activate(owner());
    assert!(!actor.sync_succeeded(AccountId::from_bytes([9; 32]), peer(3), 1, 1000));
    assert!(!actor.sync_succeeded(owner().account_id, owner().local_device_id, 1, 1000));
    assert!(!actor.sync_succeeded(owner().account_id, peer(3), 0, 1000));
    assert!(!actor.sync_succeeded(owner().account_id, peer(3), 1, u64::MAX));
    assert_eq!(book.last_seen(owner(), peer(3), 1), None);
}

#[test]
fn memory_is_bounded_and_same_device_clock_reversal_cannot_move_known_history_backwards() {
    let book = Arc::new(DeviceConnectionObservations::default());
    let actor = book.activate(owner());
    for index in 3..=67 {
        assert!(actor.sync_succeeded(owner().account_id, peer(index), 1, u64::from(index)));
    }
    assert_eq!(book.state.lock().unwrap().seen.len(), 64);
    assert_eq!(book.last_seen(owner(), peer(3), 1), None);
    assert_eq!(book.last_seen(owner(), peer(67), 1), Some(67));
    actor.sync_succeeded(owner().account_id, peer(67), 1, 1);
    assert_eq!(book.last_seen(owner(), peer(67), 1), Some(67));
}
