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
            generation: authoring::genesis_scope_proof(scope)
                .expect("the genesis proof")
                .generation,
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

/// The account's old device created a Space and wrote in its channel; the restored device
/// removed it from the account, then took the Space from a member. The loss of the creator
/// device it states waits until it caught up on the channel too, so the creator's message
/// stays, here and on the member.
#[tokio::test(start_paused = true)]
#[ignore = "open (0.0.1 #113): a loss of the device that founded a channel holds the channel back; its record there cannot be signed"]
async fn a_restored_device_that_removed_the_creator_device_still_takes_its_space() {
    let seed = fresh_seed();
    let old = Device::import("t63-creator-old", &seed).await;
    let restored = Device::import("t63-creator-new", &seed).await;
    let member = Device::create("t63-creator-member").await;
    pair(&old, &restored);
    let base = test_now_ms();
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
    let (account, device, generation) = (
        restored.account_id(),
        old.device_id(),
        old.device.generation(),
    );
    wait_for(|| {
        governance::state(&restored.app, room_id)
            .is_ok_and(|state| state.device_lost(account, device, generation))
    })
    .await;
    // On failure, what each side shows instead -- held content (`ContentPending`), a key it
    // lost (`KeyPending`) or no message -- and whether its channel holds the loss's record.
    let seen = |holder: &Device| {
        let contents: Vec<_> = holder
            .app
            .scoped_rooms()
            .messages(
                &holder.device,
                room_id,
                channel_id,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50,
                },
            )
            .map(|page| page.messages.into_iter().map(|view| view.content).collect())
            .unwrap_or_default();
        let state = space_state(holder, room_id);
        let recorded: Vec<bool> = state
            .device_losses()
            .filter(|(_, loss)| loss.device_id == device)
            .map(|(loss_id, _)| {
                state
                    .revocation_record(loss_id, channel_id, account)
                    .is_some()
            })
            .collect();
        format!("contents {contents:?}, loss recorded in the channel {recorded:?}")
    };
    // The loss's cutoff record follows the loss; the message comes back with it.
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while tokio::time::Instant::now() < until
        && ![&restored, &member]
            .iter()
            .all(|holder| shows_text(holder, room_id, channel_id, "from the creator"))
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    for holder in [&restored, &member] {
        assert!(
            shows_text(holder, room_id, channel_id, "from the creator"),
            "{}",
            seen(holder)
        );
    }
    let _ = member_runtime.shutdown().await;
    let _ = restored_runtime.shutdown().await;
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
