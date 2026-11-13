//! 0.0.1 tests #185 and #186: leaving a Space from a device that holds
//! nothing of it, and joining it again after a leave or a kick.

use super::*;
use crate::scoped_room::{ScopedLeaveOutcome, space_directory};

/// A member account whose device `holder` joined `owner`'s Space and
/// recorded it in the account's directory, and whose new device `fresh`
/// knows the Space only from that directory, as a device restored from a
/// backup does. The holder stays offline in every test below.
struct Restored {
    owner: Device,
    holder: Device,
    fresh: Device,
    room: RoomId,
    channel: RoomChannelId,
}

async fn restored(name: &str) -> Restored {
    let seed = fresh_seed();
    let owner = Device::create(&format!("{name}-owner")).await;
    let holder = Device::import(&format!("{name}-holder"), &seed).await;
    let fresh = Device::import(&format!("{name}-fresh"), &seed).await;
    pair(&holder, &fresh);
    let base = test_now_ms() - 60_000;
    let (room, channel, _) = room_with_members(&owner, &[&holder], base);
    send(&owner, room, channel, "before the leave", base + 1_000);
    record_directory(&holder);
    sync_account_core(&holder, &fresh);
    assert!(
        governance::state(&fresh.app, room)
            .unwrap()
            .genesis_operation_id()
            .is_none(),
        "the new device holds nothing of the Space"
    );
    Restored {
        owner,
        holder,
        fresh,
        room,
        channel,
    }
}

fn syncing(device: &Device, room: RoomId) -> bool {
    device
        .app
        .scoped_rooms()
        .syncing_spaces()
        .unwrap()
        .iter()
        .any(|space| space.room_id == room)
}

fn waits_to_leave(device: &Device, room: RoomId) -> bool {
    device.app.store().pending_leaves().unwrap().contains(&room)
}

/// Owner-issued invite of `account` with the owner's device as its hint.
fn invite(owner: &Device, room: RoomId, account: AccountId) -> ScopedInviteTicket {
    let mut ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room, account, test_now_ms())
        .unwrap();
    ticket.issuer_endpoint_hint = Some(loopback_endpoint_hint(owner.endpoint_id()));
    ticket
}

/// Whether `device` shows `room` as an ordinary Space, under the membership
/// the owner holds for its account, with nothing hiding it.
fn rejoined(device: &Device, owner: &Device, room: RoomId) -> bool {
    let Ok(state) = governance::state(&device.app, room) else {
        return false;
    };
    let incarnation = state.membership(device.account_id());
    incarnation.is_some()
        && incarnation == space_state(owner, room).membership(device.account_id())
        && lists_space(device, room)
        && !syncing(device, room)
        && !device
            .app
            .scoped_rooms()
            .space_directory()
            .is_ok_and(|directory| {
                space_directory::space_hidden(&directory, &state, device.account_id())
            })
}

/// #185: a leave on a device that holds nothing of the Space waits, shown
/// nowhere, until the device fetches the Space; then it is signed and
/// reaches the members over the same session. #186: a new invite then brings
/// the Space back, synced and not hidden.
#[tokio::test(start_paused = true)]
async fn a_leave_from_a_device_holding_nothing_reaches_the_members_and_a_new_invite_restores_it() {
    let Restored {
        owner,
        holder: _holder,
        fresh,
        room,
        channel,
    } = restored("t185-leave").await;
    let account = fresh.account_id();
    assert!(syncing(&fresh, room));

    let outcome = fresh
        .app
        .scoped_rooms()
        .leave_syncing_space(&fresh.device, room, test_now_ms())
        .unwrap();
    assert_eq!(outcome, ScopedLeaveOutcome::Pending);
    assert!(!syncing(&fresh, room) && !lists_space(&fresh, room));
    assert!(space_state(&owner, room).is_member(account));

    // The wait survives a restart.
    let fresh = fresh.restart().await;
    assert!(waits_to_leave(&fresh, room));
    assert!(!syncing(&fresh, room) && !lists_space(&fresh, room));

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let fresh_runtime = spawn_runtime(&fresh, &network);
    wait_for(|| !space_state(&owner, room).is_member(account)).await;
    assert!(!waits_to_leave(&fresh, room));
    assert!(!lists_space(&fresh, room) && !syncing(&fresh, room));

    // A Space left stays out of sight while nothing invites the account again.
    send(&owner, room, channel, "after the leave", test_now_ms());
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(!lists_space(&fresh, room) && !syncing(&fresh, room));

    assert_eq!(
        fresh_runtime
            .redeem_invite(invite(&owner, room, account))
            .await
            .unwrap(),
        room
    );
    wait_for(|| rejoined(&fresh, &owner, room)).await;
    wait_for(|| shows_text(&fresh, room, channel, "after the leave")).await;

    let _ = fresh_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// #185/#186 owner follow-up: a leave that waits, then a kick by the owner,
/// then a new invite: the device enters the Space, synced and not hidden.
#[tokio::test(start_paused = true)]
async fn a_waiting_leave_then_a_kick_then_a_new_invite_restores_the_space() {
    let Restored {
        owner,
        holder: _holder,
        fresh,
        room,
        channel,
    } = restored("t185-kick").await;
    let account = fresh.account_id();
    assert_eq!(
        fresh
            .app
            .scoped_rooms()
            .leave_syncing_space(&fresh.device, room, test_now_ms())
            .unwrap(),
        ScopedLeaveOutcome::Pending
    );
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room, account, test_now_ms())
        .unwrap();
    send(&owner, room, channel, "after the kick", test_now_ms());

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let fresh_runtime = spawn_runtime(&fresh, &network);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(!lists_space(&fresh, room) && !syncing(&fresh, room));

    assert_eq!(
        fresh_runtime
            .redeem_invite(invite(&owner, room, account))
            .await
            .unwrap(),
        room
    );
    wait_for(|| rejoined(&fresh, &owner, room)).await;
    wait_for(|| shows_text(&fresh, room, channel, "after the kick")).await;
    assert!(!waits_to_leave(&fresh, room));

    let _ = fresh_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// #186: the account left on its device holding the Space while the owner
/// is not reachable, so the Space still counts the account a member. The
/// account's new device, which holds nothing of it, fetches nothing of it,
/// however the owner's device goes on; an invite accepted there brings it
/// back, though the owner answers that the account is a member already.
#[tokio::test(start_paused = true)]
async fn a_space_left_elsewhere_stays_hidden_until_a_new_invite_is_accepted() {
    let Restored {
        owner,
        holder,
        fresh,
        room,
        channel,
    } = restored("t186-hidden").await;
    let account = fresh.account_id();
    holder
        .app
        .scoped_rooms()
        .leave_space(&holder.device, room, test_now_ms())
        .unwrap();
    sync_account_core(&holder, &fresh);
    assert!(!syncing(&fresh, room) && !lists_space(&fresh, room));
    assert!(
        space_state(&owner, room).is_member(account),
        "the leave has not reached the owner"
    );

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let fresh_runtime = spawn_runtime(&fresh, &network);
    send(&owner, room, channel, "while hidden", test_now_ms());
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(!lists_space(&fresh, room) && !syncing(&fresh, room));
    assert!(
        !shows_text(&fresh, room, channel, "while hidden"),
        "a hidden Space is never fetched"
    );

    assert_eq!(
        fresh_runtime
            .redeem_invite(invite(&owner, room, account))
            .await
            .unwrap(),
        room
    );
    wait_for(|| rejoined(&fresh, &owner, room)).await;
    wait_for(|| shows_text(&fresh, room, channel, "while hidden")).await;

    let _ = fresh_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}
