//! 0.0.1 test #210 and #183: a member that holds an account's authority from before the
//! account added a device and removed one judges what that account signed since by the
//! account's current authority, adopted only as an extension of the one it holds, and catches
//! up from any member instead of refusing the history.

use super::super::join_catch_up::Recovered;
use super::*;

/// Every way `device`'s catch-ups ended refused for an operation that did not verify.
fn unverified_refusals(device: &Device) -> usize {
    device
        .app
        .scoped_room_runtime
        .catch_up_ended
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, recovered, _)| {
            matches!(
                recovered,
                Recovered::Refused("unverified_operation" | "unverified_authority")
            )
        })
        .count()
}

fn holds_space_operation(device: &Device, room_id: RoomId, id: RoomOperationId) -> bool {
    authoring::fetch_scope_operations(device.app.store(), authoring::space_scope(room_id))
        .is_ok_and(|operations| {
            operations
                .iter()
                .any(|operation| operation.unsigned.operation_id == id)
        })
}

/// #210: B is offline while C joins and A restores its account on a new device, removes the
/// old one and hands the Space to C from the new device. B, holding A's authority from before
/// all of it, catches up from C alone: it learns the transfer, with no operation refused.
#[tokio::test(start_paused = true)]
async fn an_offline_member_catches_up_after_the_owner_changed_devices_and_handed_over() {
    let seed = fresh_seed();
    let old = Device::import("t210-owner-old", &seed).await;
    let julia = Device::create("t210-julia").await;
    let mac = Device::create("t210-mac").await;
    let base = test_now_ms() - 120_000;
    let (room_id, channel_id, _tickets) = room_with_members(&old, &[&julia], base);
    send(&old, room_id, channel_id, "before julia left", base + 200);
    import_room(&old, &julia, room_id, channel_id);

    // Julia is offline from here on. C joins through A's old device.
    register(&old, &mac, room_id);
    register(&mac, &old, room_id);
    register(&mac, &julia, room_id);
    let _ = admit(&old, &mac, room_id, base + 300);

    // A restores on a new device, removes the old one and hands the Space to C from it.
    let restored = Device::import("t210-owner-new", &seed).await;
    merge_governance(&restored, &old);
    register(&restored, &julia, room_id);
    register(&restored, &mac, room_id);
    import_room(&old, &restored, room_id, channel_id);
    revoke(&restored, &old);
    let offer = restored
        .app
        .scoped_rooms()
        .offer_ownership(
            &restored.device,
            restored.root().root(),
            room_id,
            mac.account_id(),
            test_now_ms(),
        )
        .expect("the restored device offers the Space");

    let network = MemoryNetwork::new();
    let restored_runtime = spawn_runtime(&restored, &network);
    let mac_runtime = spawn_runtime(&mac, &network);
    wait_for(|| {
        space_state(&mac, room_id)
            .ownership_offers()
            .iter()
            .any(|open| open.operation_id == offer)
    })
    .await;
    let transfer = mac
        .app
        .scoped_rooms()
        .accept_ownership(
            &mac.device,
            mac.root().root(),
            room_id,
            offer,
            test_now_ms(),
        )
        .expect("C accepts the Space");
    wait_for(|| space_state(&mac, room_id).owner_account_id() == Some(mac.account_id())).await;
    let _ = restored_runtime.shutdown().await;

    // Julia comes back; only C is online.
    assert_eq!(
        space_state(&julia, room_id).owner_account_id(),
        Some(old.account_id())
    );
    let julia_runtime = spawn_runtime(&julia, &network);
    wait_for(|| space_state(&julia, room_id).owner_account_id() == Some(mac.account_id())).await;
    assert!(holds_space_operation(&julia, room_id, transfer));
    assert!(space_state(&julia, room_id).is_member(mac.account_id()));
    assert!(shows_text(&julia, room_id, channel_id, "before julia left"));
    assert_eq!(unverified_refusals(&julia), 0);

    let _ = julia_runtime.shutdown().await;
    let _ = mac_runtime.shutdown().await;
}

/// #183: A's restored device holds nothing of a Space its old device joined, and holds the
/// owner C's authority from before C added a device. It removes A's old device, then takes the
/// Space from C's new device: the old device's records verify as its past, C's new device's
/// records by C's current authority, and nothing is refused.
#[tokio::test(start_paused = true)]
async fn a_restored_device_takes_a_space_from_an_owner_that_changed_devices() {
    let seed = fresh_seed();
    let owner_seed = fresh_seed();
    let old = Device::import("t183-member-old", &seed).await;
    let restored = Device::import("t183-member-new", &seed).await;
    let owner = Device::import("t183-owner-first", &owner_seed).await;
    pair(&old, &restored);
    let base = test_now_ms() - 120_000;
    let (room_id, channel_id, _tickets) = room_with_members(&owner, &[&old], base);
    send(
        &owner,
        room_id,
        channel_id,
        "from the first device",
        base + 200,
    );
    import_room(&owner, &old, room_id, channel_id);
    record_directory(&old);
    sync_account_core(&old, &restored);
    // What the restored device knows of C: its authority from before its second device.
    register(&restored, &owner, room_id);
    assert!(holds_nothing(&restored, room_id));

    // C adds a device, which authors Space governance; C's first device goes offline.
    let second = Device::import("t183-owner-second", &owner_seed).await;
    pair(&owner, &second);
    register(&second, &old, room_id);
    import_room(&owner, &second, room_id, channel_id);
    let invite = second
        .app
        .scoped_rooms()
        .invite(
            &second.device,
            room_id,
            AccountId::from_bytes([0x5c; 32]),
            test_now_ms(),
        )
        .expect("the owner's new device invites")
        .invite_operation
        .unsigned
        .operation_id;

    // A removes its old device; C learns A's current authority.
    revoke(&restored, &old);
    register(&second, &restored, room_id);

    let network = MemoryNetwork::new();
    let restored_runtime = spawn_runtime(&restored, &network);
    let second_runtime = spawn_runtime(&second, &network);
    wait_for(|| holds_space_operation(&restored, room_id, invite)).await;
    wait_for(|| shows_text(&restored, room_id, channel_id, "from the first device")).await;
    assert!(space_state(&restored, room_id).is_member(restored.account_id()));
    assert_eq!(unverified_refusals(&restored), 0);

    let _ = second_runtime.shutdown().await;
    let _ = restored_runtime.shutdown().await;
}

fn holds_nothing(device: &Device, room_id: RoomId) -> bool {
    governance::state(&device.app, room_id)
        .ok()
        .is_none_or(|state| state.genesis_operation_id().is_none())
}
