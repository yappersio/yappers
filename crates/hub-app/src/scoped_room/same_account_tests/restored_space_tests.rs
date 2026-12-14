//! 0.0.1 test #63/#66: a device restored from the account's seed, whose account directory lists
//! a Space it holds nothing of while its old device is gone, takes the Space's history from a
//! member the directory entry hints at, and only a history holding the listed membership. Any
//! other peer is answered as for a Space this device never held.

use super::super::join_catch_up::Recovered;
use super::*;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    message::MessageType,
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedHeadsList, RoomScopedObjectBatch,
        RoomScopedOpsList,
    },
    wire::WireVersion,
};
use tokio::io::AsyncWriteExt;

/// An account whose old device joined `owner`'s Space through the owner's invite, recorded it
/// in the account's directory -- hinting at the owner, its inviter -- and went offline for
/// good; `restored`, a device of the same seed, holds that directory and nothing of the Space.
/// Returns the owner, the restored device, the Space and its channel.
async fn restored_listing(tag: &str) -> (Device, Device, RoomId, RoomChannelId) {
    let seed = fresh_seed();
    let old = Device::import(&format!("{tag}-old"), &seed).await;
    let restored = Device::import(&format!("{tag}-new"), &seed).await;
    let owner = Device::create(&format!("{tag}-owner")).await;
    pair(&old, &restored);
    let base = test_now_ms();
    let (room_id, channel_id, _tickets) = room_with_members(&owner, &[&old], base);
    send(&owner, room_id, channel_id, "from the owner", base + 100);
    record_directory(&old);
    sync_account_core(&old, &restored);
    assert!(
        bootstrap(&restored, room_id).contains(&owner.account_id()),
        "the owner is hinted"
    );
    assert!(holds_nothing(&restored, room_id));
    (owner, restored, room_id, channel_id)
}

/// The accounts `device`'s directory hints at for `room_id`.
fn bootstrap(device: &Device, room_id: RoomId) -> Vec<AccountId> {
    device
        .app
        .scoped_rooms()
        .space_directory()
        .expect("read the directory")
        .entries()
        .iter()
        .filter(|entry| entry.room_id == room_id)
        .flat_map(|entry| {
            entry
                .bootstrap
                .as_slice()
                .iter()
                .map(|(account, _)| *account)
        })
        .collect()
}

/// The membership `device`'s directory lists for `room_id`.
fn listed_membership(device: &Device, room_id: RoomId) -> RoomOperationId {
    device
        .app
        .scoped_rooms()
        .space_directory()
        .expect("read the directory")
        .entries()
        .iter()
        .find(|entry| entry.room_id == room_id)
        .expect("the Space is listed")
        .membership_operation_id
}

fn holds_nothing(device: &Device, room_id: RoomId) -> bool {
    governance::state(&device.app, room_id)
        .ok()
        .is_none_or(|state| state.genesis_operation_id().is_none())
}

/// How each catch-up `device` ran with `peer` ended.
fn catch_ups_with(device: &Device, peer: AccountId) -> Vec<Recovered> {
    device
        .app
        .scoped_room_runtime
        .catch_up_ended
        .lock()
        .unwrap()
        .iter()
        .filter(|(account, _, _)| *account == peer)
        .map(|(_, recovered, _)| *recovered)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_restored_device_takes_a_listed_space_from_the_member_its_directory_hints_at() {
    crate::scoped_room::test_support::bounded_session(take_hinted_space()).await;
}

async fn take_hinted_space() {
    let (owner, restored, room_id, channel_id) = restored_listing("t63-hinted").await;
    let network = MemoryNetwork::new();
    let restored_runtime = spawn_runtime(&restored, &network);
    let owner_runtime = spawn_runtime(&owner, &network);
    wait_for(|| shows_text(&restored, room_id, channel_id, "from the owner")).await;
    assert!(lists_space(&restored, room_id));
    let _ = owner_runtime.shutdown().await;
    let _ = restored_runtime.shutdown().await;
}

/// A member the directory does not hint at -- a removed one with a stale copy, say -- brings
/// a Space the restored device only lists nothing: it is refused as for an unknown Space.
#[tokio::test(start_paused = true)]
async fn a_restored_device_takes_nothing_of_a_listed_space_from_an_unhinted_member() {
    crate::scoped_room::test_support::bounded_session(refuse_unhinted_member()).await;
}

async fn refuse_unhinted_member() {
    let seed = fresh_seed();
    let old = Device::import("t63-unhinted-old", &seed).await;
    let restored = Device::import("t63-unhinted-new", &seed).await;
    let member = Device::create("t63-unhinted-member").await;
    pair(&old, &restored);
    let base = test_now_ms();
    let rooms = old.app.scoped_rooms();
    let room_id = rooms
        .create_space(&old.device, "Space", base)
        .expect("create space")
        .room_id;
    // Recorded before the member joins: the directory hints at nobody.
    record_directory(&old);
    register(&old, &member, room_id);
    register(&member, &old, room_id);
    admit(&old, &member, room_id, base + 20);
    sync_account_core(&old, &restored);
    assert!(!bootstrap(&restored, room_id).contains(&member.account_id()));

    // The old device stays offline: nothing listens at its endpoint.
    let network = MemoryNetwork::new();
    let restored_runtime = spawn_runtime(&restored, &network);
    let member_runtime = spawn_runtime(&member, &network);
    wait_for(|| !catch_ups_with(&restored, member.account_id()).is_empty()).await;
    tokio::time::sleep(Duration::from_secs(120)).await;
    let ends = catch_ups_with(&restored, member.account_id());
    assert!(
        ends.iter()
            .all(|recovered| matches!(recovered, Recovered::Refused(_))),
        "{ends:?}"
    );
    assert!(holds_nothing(&restored, room_id));
    let _ = member_runtime.shutdown().await;
    let _ = restored_runtime.shutdown().await;
}

/// Even the hinted member's history is admitted only with the listed membership in it: one
/// that never brings it, though the device asks for it by id, admits nothing.
#[tokio::test(start_paused = true)]
async fn a_restored_device_admits_no_history_that_lacks_its_listed_membership() {
    crate::scoped_room::test_support::bounded_session(refuse_incomplete_history()).await;
}

async fn refuse_incomplete_history() {
    let (owner, restored, room_id, _channel_id) = restored_listing("t63-lacking").await;
    let membership = listed_membership(&restored, room_id);
    let genesis =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read the owner's Space scope")
            .into_iter()
            .filter(|op| op.unsigned.id_body.author_account_id == owner.account_id())
            .min_by_key(|op| op.unsigned.id_body.author_seq)
            .expect("the owner's first operation");
    assert_ne!(genesis.unsigned.operation_id, membership);

    // Only the restored device runs: the owner speaks for itself below.
    let network = MemoryNetwork::new();
    let restored_runtime = spawn_runtime(&restored, &network);
    let link = network
        .dialer(owner.endpoint_id())
        .dial(
            hub_net::endpoint_addr_from_id(restored.endpoint_id()).expect("an endpoint"),
            ROOM_SCOPED_SESSION_ALPN,
        )
        .await
        .expect("dial the restored device");
    let session = scoped_session_initiate(
        &owner.app,
        Arc::clone(&link),
        room_id,
        &owner.device,
        test_now_ms(),
    )
    .await
    .expect("the handshake");
    let (mut send, mut recv) = sync::establish_sync_stream(&link, &session)
        .await
        .expect("the sync stream");
    let scope = authoring::space_scope(room_id);
    write(
        &mut send,
        RoomScopedFrameKind::Heads {
            scope,
            heads: RoomScopedHeadsList::new(vec![genesis.unsigned.operation_id]).unwrap(),
            page: 0,
        },
    )
    .await;
    let (mut pushing, mut asked) = (Some(genesis), BTreeSet::new());
    for _ in 0..32 {
        let raw = hub_net::read_frame_generic(
            &mut recv,
            &[MessageType::RoomScoped],
            Duration::from_secs(60),
        )
        .await
        .expect("a frame");
        match decode_canonical_body::<RoomScopedFrame>(raw.body())
            .expect("a scoped frame")
            .kind
        {
            RoomScopedFrameKind::Close { .. } => break,
            RoomScopedFrameKind::WantOps { operation_ids } => {
                asked.extend(operation_ids.as_slice().iter().copied());
                if let Some(op) = pushing.take() {
                    write(
                        &mut send,
                        RoomScopedFrameKind::OpsPush {
                            ops: RoomScopedOpsList::new(vec![op]).unwrap(),
                            objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
                            ext: Default::default(),
                        },
                    )
                    .await;
                }
            }
            _ => {}
        }
    }
    let _ = send.shutdown().await;
    assert!(asked.contains(&membership), "the membership is asked for");
    assert_eq!(
        catch_ups_with(&restored, owner.account_id()).last(),
        Some(&Recovered::Refused("listed_membership_missing"))
    );
    assert!(holds_nothing(&restored, room_id));
    let _ = restored_runtime.shutdown().await;
}

/// 0.0.1 #113, ADR 0062: the account's old device created a Space and wrote in its channel;
/// the restored device removed it from the account, then took the Space from a member. A
/// removal never judges the old device's past again, so the channel it founded and its message
/// arrive whole, here and on the member.
#[tokio::test(start_paused = true)]
async fn a_restored_device_that_removed_the_creator_device_still_takes_its_space() {
    crate::scoped_room::test_support::bounded_session(restore_after_creator_removal()).await;
}

async fn restore_after_creator_removal() {
    let seed = fresh_seed();
    let old = Device::import("t63-creator-old", &seed).await;
    let restored = Device::import("t63-creator-new", &seed).await;
    let member = Device::create("t63-creator-member").await;
    pair(&old, &restored);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _tickets) = room_with_members(&old, &[&member], base);
    send(&old, room_id, channel_id, "from the creator", base + 100);
    import_room(&old, &member, room_id, channel_id);
    record_directory(&old);
    sync_account_core(&old, &restored);
    revoke(&restored, &old);
    assert!(holds_nothing(&restored, room_id));

    // The old device is gone for good: nothing listens at its endpoint.
    let network = MemoryNetwork::new();
    let restored_runtime = spawn_runtime(&restored, &network);
    let member_runtime = spawn_runtime(&member, &network);
    wait_for(|| shows_text(&restored, room_id, channel_id, "from the creator")).await;
    // ADR 0062 R3: caught up, the restored device fixes the old device's past, which reaches
    // the member, and the old device's message keeps showing on both.
    let (account, device, generation) = (
        restored.account_id(),
        old.device_id(),
        old.device.generation(),
    );
    wait_for(|| {
        [&restored, &member].iter().all(|holder| {
            governance::state(&holder.app, room_id)
                .is_ok_and(|state| state.device_fixed(account, device, generation))
        })
    })
    .await;
    for holder in [&restored, &member] {
        assert!(shows_text(holder, room_id, channel_id, "from the creator"));
    }
    let _ = member_runtime.shutdown().await;
    let _ = restored_runtime.shutdown().await;
}

/// ADR 0062 N1: a restored device that removed the founder device and caught up on the Space
/// before it held the channel's authority scope -- its opening with the member not complete --
/// writes no fix until it does: its fix then names the founder's channel records, and the
/// channel the founder created stays on the member.
#[tokio::test(start_paused = true)]
async fn a_restored_device_fixes_only_once_it_holds_every_channels_authority_scope() {
    let seed = fresh_seed();
    let old = Device::import("n1-founder-old", &seed).await;
    let restored = Device::import("n1-founder-new", &seed).await;
    let member = Device::create("n1-founder-member").await;
    pair(&old, &restored);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _tickets) = room_with_members(&old, &[&member], base);
    send(&old, room_id, channel_id, "from the founder", base + 100);
    import_room(&old, &member, room_id, channel_id);
    sync_account_core(&old, &restored);
    revoke(&restored, &old);
    register(&restored, &member, room_id);
    register(&member, &restored, room_id);
    let space = authoring::space_scope(room_id);
    import_scope(&member, &restored, room_id, space);
    let topic = derive_room_scope_id(&space).expect("the Space topic");
    restored
        .app
        .scoped_room_runtime
        .note_digest_exchange(room_id, topic, true);
    let rooms = restored.app.scoped_rooms();
    assert_eq!(
        rooms
            .complete_device_past_fixes(&restored.device, room_id, test_now_ms())
            .expect("wait for the channel"),
        0,
        "no fix before the channel's authority scope is held"
    );
    // The opening with the member completes once its channel's scopes are pulled too.
    import_room(&member, &restored, room_id, channel_id);
    restored.app.scoped_room_runtime.note_room_opened(room_id);
    assert_eq!(
        rooms
            .complete_device_past_fixes(&restored.device, room_id, test_now_ms())
            .expect("fix the founder's past"),
        1
    );
    import_scope(&restored, &member, room_id, space);
    let (account, device, generation) = (
        restored.account_id(),
        old.device_id(),
        old.device.generation(),
    );
    assert!(space_state(&member, room_id).device_fixed(account, device, generation));
    assert!(
        space_state(&member, room_id)
            .channels()
            .any(|(channel, _)| channel == channel_id)
    );
    assert!(shows_text(&member, room_id, channel_id, "from the founder"));
}

/// ADR 0062: the account's second device removes the device that founded the Space and its
/// channel, and a device paired afterwards, which the removed one never knew, takes the Space
/// and the channel's whole history from a member.
#[tokio::test(start_paused = true)]
async fn a_device_paired_after_the_founder_device_was_removed_takes_the_whole_channel() {
    crate::scoped_room::test_support::bounded_session(pair_after_founder_removal()).await;
}

async fn pair_after_founder_removal() {
    let seed = fresh_seed();
    let founder = Device::import("devloss-paired-founder", &seed).await;
    let second = Device::import("devloss-paired-second", &seed).await;
    let member = Device::create("devloss-paired-member").await;
    pair(&founder, &second);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _tickets) = room_with_members(&founder, &[&member], base);
    send(
        &founder,
        room_id,
        channel_id,
        "from the founder",
        base + 100,
    );
    send(&member, room_id, channel_id, "from the member", base + 200);
    import_room(&member, &founder, room_id, channel_id);
    import_room(&founder, &member, room_id, channel_id);
    import_room(&founder, &second, room_id, channel_id);
    assert!(shows_text(&second, room_id, channel_id, "from the founder"));
    record_directory(&founder);
    sync_account_core(&founder, &second);
    revoke(&second, &founder);

    // The founder is gone for good; the second device and the member stay online.
    let fresh = Device::import("devloss-paired-fresh", &seed).await;
    pair(&second, &fresh);
    sync_account_core(&founder, &fresh);
    assert!(holds_nothing(&fresh, room_id));
    let network = MemoryNetwork::new();
    let fresh_runtime = spawn_runtime(&fresh, &network);
    let second_runtime = spawn_runtime(&second, &network);
    let member_runtime = spawn_runtime(&member, &network);
    wait_for(|| {
        shows_text(&fresh, room_id, channel_id, "from the founder")
            && shows_text(&fresh, room_id, channel_id, "from the member")
    })
    .await;
    assert!(shows_text(&member, room_id, channel_id, "from the founder"));
    let _ = member_runtime.shutdown().await;
    let _ = second_runtime.shutdown().await;
    let _ = fresh_runtime.shutdown().await;
}

/// GOV-03: a removal may name any instant, here one a day before every record of the device
/// it removes. The device paired afterwards still takes the Space, the channel the removed
/// device founded and what the others built on it: no governance record is refused by its date
/// (ADR 0062 R1 amended), so it agrees with the member that admitted it long ago on the Space.
/// Messages keep the date rule: the founder's own, dated after the removal's instant, is not
/// taken.
#[tokio::test(start_paused = true)]
async fn a_removal_dated_before_the_devices_records_leaves_a_fresh_device_the_whole_space() {
    crate::scoped_room::test_support::bounded_session(restore_after_backdated_removal()).await;
}

async fn restore_after_backdated_removal() {
    let seed = fresh_seed();
    let founder = Device::import("gov03-founder", &seed).await;
    let second = Device::import("gov03-second", &seed).await;
    let member = Device::create("gov03-member").await;
    pair(&founder, &second);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _tickets) = room_with_members(&founder, &[&member], base);
    send(
        &founder,
        room_id,
        channel_id,
        "from the founder",
        base + 100,
    );
    send(&member, room_id, channel_id, "from the member", base + 200);
    import_room(&member, &founder, room_id, channel_id);
    import_room(&founder, &member, room_id, channel_id);
    import_room(&founder, &second, room_id, channel_id);
    record_directory(&founder);
    sync_account_core(&founder, &second);
    second
        .app
        .message_clock()
        .set_for_test(-(23 * 60 * 60 * 1_000), test_now_ms());
    revoke(&second, &founder);
    second.app.message_clock().clear_for_test();

    let fresh = Device::import("gov03-fresh", &seed).await;
    pair(&second, &fresh);
    sync_account_core(&founder, &fresh);
    assert!(holds_nothing(&fresh, room_id));
    let network = MemoryNetwork::new();
    let fresh_runtime = spawn_runtime(&fresh, &network);
    let second_runtime = spawn_runtime(&second, &network);
    let member_runtime = spawn_runtime(&member, &network);
    wait_for(|| shows_text(&fresh, room_id, channel_id, "from the member")).await;
    // Messages keep R1: the founder's, dated after the removal's instant, is refused here.
    assert!(!shows_text(&fresh, room_id, channel_id, "from the founder"));
    let _ = member_runtime.shutdown().await;
    let _ = second_runtime.shutdown().await;
    let _ = fresh_runtime.shutdown().await;
}

/// A device paired to an account, with no removal anywhere, takes the channel of a Space of
/// three accounts whole: the owner's and both members' messages, from the online holders.
#[tokio::test(start_paused = true)]
async fn a_paired_device_takes_the_whole_channel_of_a_multi_member_space() {
    crate::scoped_room::test_support::bounded_session(pair_multi_member_space()).await;
}

async fn pair_multi_member_space() {
    let seed = fresh_seed();
    let owner = Device::import("pair-multi-owner", &seed).await;
    let first = Device::create("pair-multi-first").await;
    let second = Device::create("pair-multi-second").await;
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _tickets) = room_with_members(&owner, &[&first, &second], base);
    let texts = [
        (&owner, channel_id, "owner here"),
        (&first, channel_id, "first here"),
        (&second, channel_id, "second here"),
    ];
    for (index, (device, channel, text)) in texts.iter().enumerate() {
        send(
            device,
            room_id,
            *channel,
            text,
            base + 1_000 + index as u64 * 100,
        );
    }
    for (from, to) in [
        (&first, &owner),
        (&second, &owner),
        (&owner, &first),
        (&owner, &second),
    ] {
        import_room(from, to, room_id, channel_id);
    }
    record_directory(&owner);

    let fresh = Device::import("pair-multi-fresh", &seed).await;
    pair(&owner, &fresh);
    sync_account_core(&owner, &fresh);
    assert!(holds_nothing(&fresh, room_id));
    let network = MemoryNetwork::new();
    let runtimes = [
        spawn_runtime(&fresh, &network),
        spawn_runtime(&owner, &network),
        spawn_runtime(&first, &network),
        spawn_runtime(&second, &network),
    ];
    wait_for(|| {
        texts
            .iter()
            .all(|(_, channel, text)| shows_text(&fresh, room_id, *channel, text))
    })
    .await;
    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// A Space the account created is recorded in its directory hinting at nobody; once a member
/// joined, the next upkeep restates the record with that member, so the account's other
/// devices have someone to fetch the Space from.
#[tokio::test(start_paused = true)]
async fn an_account_created_spaces_record_hints_at_a_member_once_one_joined() {
    let owner = Device::create("t63-hints-owner").await;
    let member = Device::create("t63-hints-member").await;
    let base = test_now_ms();
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base)
        .expect("create space")
        .room_id;
    record_directory(&owner);
    assert!(
        bootstrap(&owner, room_id).is_empty(),
        "nobody to hint at yet"
    );
    register(&owner, &member, room_id);
    register(&member, &owner, room_id);
    admit(&owner, &member, room_id, base + 20);
    record_directory(&owner);
    assert_eq!(bootstrap(&owner, room_id), vec![member.account_id()]);
    // Restated once: a record that hints at someone is kept as it is.
    assert_eq!(record_directory(&owner), 0);
}

/// The account's old device created a Space before its member joined, then restated its
/// record with that member; a device restored from the seed, the old device gone for good,
/// dials that member and takes the Space.
#[tokio::test(start_paused = true)]
async fn a_restored_device_takes_an_account_created_space_from_its_restated_hint() {
    crate::scoped_room::test_support::bounded_session(restore_from_restated_hint()).await;
}

async fn restore_from_restated_hint() {
    let seed = fresh_seed();
    let old = Device::import("t63-restated-old", &seed).await;
    let restored = Device::import("t63-restated-new", &seed).await;
    let member = Device::create("t63-restated-member").await;
    pair(&old, &restored);
    let base = test_now_ms();
    let rooms = old.app.scoped_rooms();
    let room_id = rooms
        .create_space(&old.device, "Space", base)
        .expect("create space")
        .room_id;
    record_directory(&old);
    register(&old, &member, room_id);
    register(&member, &old, room_id);
    admit(&old, &member, room_id, base + 20);
    record_directory(&old);
    sync_account_core(&old, &restored);
    assert!(bootstrap(&restored, room_id).contains(&member.account_id()));
    assert!(holds_nothing(&restored, room_id));

    // The old device stays offline: nothing listens at its endpoint.
    let network = MemoryNetwork::new();
    let restored_runtime = spawn_runtime(&restored, &network);
    let member_runtime = spawn_runtime(&member, &network);
    wait_for(|| {
        governance::state(&restored.app, room_id)
            .is_ok_and(|state| state.is_member(member.account_id()))
    })
    .await;
    assert!(lists_space(&restored, room_id));
    let _ = member_runtime.shutdown().await;
    let _ = restored_runtime.shutdown().await;
}

/// The account's old device created a Space, recorded it hinting at nobody, and went for good
/// before any upkeep could restate the record once a member joined. A device restored from the
/// seed (a double wipe: no sibling left to ask) still takes the Space: with no member to dial
/// it dials the account's friends, and the friend who is a member brings the Space.
#[tokio::test(start_paused = true)]
async fn a_restored_device_takes_an_unhinted_account_created_space_from_a_friend() {
    crate::scoped_room::test_support::bounded_session(restore_from_friend()).await;
}

async fn restore_from_friend() {
    let seed = fresh_seed();
    let old = Device::import("t63-friend-old", &seed).await;
    let restored = Device::import("t63-friend-new", &seed).await;
    let (member_seed, stranger_seed) = (fresh_seed(), fresh_seed());
    let member = Device::import("t63-friend-member", &member_seed).await;
    let stranger = Device::import("t63-friend-stranger", &stranger_seed).await;
    pair(&old, &restored);
    let base = test_now_ms();
    let rooms = old.app.scoped_rooms();
    let room_id = rooms
        .create_space(&old.device, "Space", base)
        .expect("create space")
        .room_id;
    record_directory(&old);
    register(&old, &member, room_id);
    register(&member, &old, room_id);
    admit(&old, &member, room_id, base + 20);
    sync_account_core(&old, &restored);
    assert!(bootstrap(&restored, room_id).is_empty(), "nobody is hinted");
    assert!(holds_nothing(&restored, room_id));
    // The backup brought the friends back: a member, and a friend outside the Space.
    for (device, words) in [
        (&restored, &seed),
        (&member, &member_seed),
        (&stranger, &stranger_seed),
    ] {
        let operations = device
            .app
            .current_manifest_authority(device.account_id())
            .unwrap()
            .operations()
            .to_vec();
        crate::friend_test_support::install_local(
            &device.app,
            &AccountMnemonic::import(words).unwrap(),
            &device.device,
            &operations,
        );
    }
    befriend(&restored, &stranger);
    befriend(&restored, &member);
    let friends =
        crate::account_restore::friends::accepted_contacts(&restored.app, restored.account_id())
            .unwrap_or_default();
    assert!(
        friends.contains(&member.account_id()) && friends.contains(&stranger.account_id()),
        "{friends:?}"
    );

    // The old device stays offline: nothing listens at its endpoint.
    let network = MemoryNetwork::new();
    let restored_runtime = spawn_runtime(&restored, &network);
    let stranger_runtime = spawn_runtime(&stranger, &network);
    // The member only answers: in a large Space nobody dials a member's new device, so the
    // restored device's own dial is what must find the member.
    let member_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member.app),
        member.identity,
        Arc::clone(&member.device),
        MemoryNetwork::new().dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    wait_for(|| {
        governance::state(&restored.app, room_id)
            .is_ok_and(|state| state.is_member(member.account_id()))
    })
    .await;
    assert!(lists_space(&restored, room_id));
    assert!(
        holds_nothing(&stranger, room_id),
        "a friend outside the Space learns nothing of it"
    );
    let _ = member_runtime.shutdown().await;
    let _ = stranger_runtime.shutdown().await;
    let _ = restored_runtime.shutdown().await;
}

/// This device's signed hub card, naming its account's current manifest.
fn card(device: &Device) -> hub_core::hub_card::HubCard {
    let authority = device
        .app
        .current_manifest_authority(device.account_id())
        .unwrap();
    let mut operations = authority.operations().to_vec();
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    device
        .device
        .sign_hub_card(hub_core::hub_card::HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: device.account_id(),
            rotation_epoch: 1,
            signer_device_id: device.device_id(),
            signer_device_generation: device.device.generation(),
            signer_public_key: device.device.signing_key().public_key(),
            iroh_endpoint_id: device.endpoint_id(),
            route: None,
            manifest_id: authority.manifest().manifest_id,
            manifest_generation: authority.manifest().id_body.generation,
            inline_manifest_proof: Some(
                hub_core::manifest::ManifestProofBytes::new(
                    encode_canonical_body(&hub_core::manifest::ManifestGovernanceProof {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        manifest: hub_core::codec::CanonicalBytes::from_value(
                            &(authority.manifest().clone()),
                        )
                        .unwrap(),
                        governance_operations: hub_core::manifest::GovernanceProofOperations::new(
                            operations,
                        )
                        .unwrap(),
                        checkpoint: None,
                    })
                    .unwrap(),
                )
                .unwrap(),
            ),
        })
        .unwrap()
}

/// `requester` asks `accepter`'s account for friendship and `accepter` accepts: both see each
/// other as accepted contacts.
fn befriend(requester: &Device, accepter: &Device) {
    let authority = |device: &Device| {
        device
            .app
            .current_manifest_authority(device.account_id())
            .unwrap()
    };
    crate::friend_test_support::know_peer(&requester.app, &accepter.app);
    let requested = requester
        .app
        .friend_authoring()
        .request(
            Arc::clone(&requester.device),
            authority(requester),
            &card(requester),
            &card(accepter),
            hub_core::friend::FriendDisplayName::new("Peer".to_owned()).unwrap(),
            test_now_ms(),
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    crate::friend_test_support::install_peer_card(
        &accepter.app,
        &card(requester),
        authority(requester).operations(),
    );
    crate::friend_test_support::admit_request(
        &accepter.app,
        &accepter.device,
        &requested.request,
        authority(requester).operations(),
        test_now_ms(),
    )
    .unwrap();
    let accepted = accepter
        .app
        .friend_authoring()
        .accept(
            Arc::clone(&accepter.device),
            authority(accepter),
            &card(accepter),
            requester.account_id(),
            requested.request_id,
            test_now_ms(),
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let decision = &accepted.decision.authority;
    let mut pages =
        hub_core::sender_authority::ArtifactAuthorityPageSequence::new(decision).unwrap();
    accepted
        .authority_plan
        .for_each_page(|page| pages.accept_page(page).unwrap())
        .unwrap();
    pages.accept_eof().unwrap();
    crate::FriendRequestIngress::new_with_authority(
        Arc::clone(&requester.app),
        Arc::clone(&requester.device),
        authority(requester),
    )
    .unwrap()
    .receive_with_finalized_authority(
        hub_net::AuthenticatedTransportPeer::from_endpoint_id(accepter.endpoint_id()),
        hub_net::FriendControlBody::decision(accepted.decision.clone()),
        &pages.finalize().unwrap(),
    )
    .unwrap();
}

async fn write(send: &mut hub_net::ScopedSendStream, kind: RoomScopedFrameKind) {
    let body = encode_canonical_body(&RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    })
    .unwrap();
    hub_net::write_frame_generic(
        send,
        MessageType::RoomScoped,
        &body,
        Duration::from_secs(10),
    )
    .await
    .expect("write a frame");
}
