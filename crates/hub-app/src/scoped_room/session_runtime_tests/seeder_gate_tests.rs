//! Multi-account Seeder (design `multiacct-seeder.md` section 2.2): a serving-only app authors
//! no signed record of its own. Every test counts the own account's operations in the Space and
//! channel scopes before and after, so an authoring path the gate misses shows as a new row.

use super::*;
use crate::scoped_room::{ScopedRoomError, sweep::ScopedSweeps};

/// How many operations `account` authored in `room_id`'s Space scope and `channel_id`'s scope.
fn own_operations(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: hub_core::ids::RoomChannelId,
) -> usize {
    [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
    ]
    .into_iter()
    .map(|scope| {
        authoring::fetch_scope_operations(account.app.store(), scope)
            .expect("read the scope")
            .iter()
            .filter(|operation| {
                operation.unsigned.id_body.author_account_id == account.account_id()
            })
            .count()
    })
    .sum()
}

/// A Space with a channel, the owner's writer lane and one message.
fn space_with_a_message(
    owner: &TestAccount,
    base_ms: u64,
) -> (RoomId, hub_core::ids::RoomChannelId) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Seeder", base_ms)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .expect("create channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .expect("open the writer lane");
    rooms
        .send_text(&owner.device, room_id, channel_id, "hello", base_ms + 30)
        .expect("send a message");
    (room_id, channel_id)
}

/// The commit chokepoint and the governance signer refuse every local authoring with the typed
/// error; the background passes (owed join seals, waiting leaves, checkpoints, account-log
/// maintenance) do nothing; no own operation is added.
#[tokio::test(start_paused = true)]
async fn a_serving_only_app_authors_nothing() {
    let base = test_now_ms();
    let owner = TestAccount::create("seeder-gate-1").await;
    let (room_id, channel_id) = space_with_a_message(&owner, base);
    let before = own_operations(&owner, room_id, channel_id);

    owner.app.set_serving_only();
    assert!(owner.app.serving_only());
    let rooms = owner.app.scoped_rooms();

    assert!(matches!(
        rooms.send_text(&owner.device, room_id, channel_id, "no", base + 100),
        Err(ScopedRoomError::ServingOnly)
    ));
    assert!(matches!(
        rooms.create_channel(&owner.device, room_id, "random", base + 110),
        Err(ScopedRoomError::ServingOnly)
    ));
    assert!(matches!(
        rooms.create_space(&owner.device, "Another", base + 120),
        Err(ScopedRoomError::ServingOnly)
    ));
    // A checkpoint pass writes nothing, whether or not one is due.
    assert!(
        rooms
            .author_checkpoints(&owner.device, room_id, base + 130)
            .map_or(true, |written| written.is_empty())
    );
    rooms.pay_owed_join_seals(&owner.device, base + 140);
    // A waiting leave stays waiting for the next full open.
    owner
        .app
        .store()
        .put_pending_leave(room_id)
        .expect("record a waiting leave");
    rooms.complete_pending_leaves(&owner.device, base + 150, None);
    assert!(
        owner
            .app
            .store()
            .pending_leaves()
            .expect("read the waiting leaves")
            .contains(&room_id),
        "a serving-only app never signs a waiting leave"
    );
    // The account log: no declaration, checkpoint or rotation.
    assert!(matches!(
        owner
            .app
            .account_checkpoints()
            .maintain(&owner.device, base + 160),
        Err(crate::AccountCheckpointError::ServingOnly)
    ));
    assert!(matches!(
        owner
            .app
            .account_checkpoints()
            .declare_device(&owner.device, base + 170),
        Err(crate::AccountCheckpointError::ServingOnly)
    ));

    assert_eq!(
        own_operations(&owner, room_id, channel_id),
        before,
        "a serving-only app adds no operation of its own"
    );
}

/// The sweep, whose every step authors (loss records, rotations including an owed one after a
/// kick, seals, checkpoints, attestations, past fixes), runs nowhere on a serving-only app: its
/// room watcher only records owed rotations (`sweep_tests`), and authors nothing here.
#[tokio::test(start_paused = true)]
async fn a_serving_only_app_starts_no_sweep() {
    let base = test_now_ms();
    let owner = TestAccount::create("seeder-gate-2").await;
    let (room_id, channel_id) = space_with_a_message(&owner, base);
    owner.app.set_serving_only();
    let cancel = tokio_util::sync::CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    let before = own_operations(&owner, room_id, channel_id);
    sweeps.watch(&owner.app, &owner.device, [room_id]);
    tokio::time::advance(Duration::from_secs(600)).await;
    settle().await;
    assert_eq!(
        own_operations(&owner, room_id, channel_id),
        before,
        "the serving-only watcher authors nothing"
    );
    cancel.cancel();
    sweeps.shutdown().await;
}

/// A serving-only issuer answers an invitee's ticket join with the typed `BUSY` and pays no key
/// seal: the redemption fails and the issuer's own operations stay as they were.
#[tokio::test(start_paused = true)]
async fn a_serving_only_issuer_refuses_an_invitee_join() {
    let base = test_now_ms();
    let owner = TestAccount::create("seeder-gate-3").await;
    let invitee = TestAccount::create("seeder-gate-3-invitee").await;
    let (room_id, channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee.account_id(), base);
    let before = own_operations(&owner, room_id, channel_id);
    owner.app.set_serving_only();

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let redeemed = tokio::time::timeout(
        Duration::from_secs(60),
        invitee_runtime.redeem_invite(ticket),
    )
    .await
    .expect("the redemption ends");
    assert!(
        redeemed.is_err(),
        "a serving-only issuer must not complete a join, got {redeemed:?}"
    );
    settle().await;
    assert_eq!(
        own_operations(&owner, room_id, channel_id),
        before,
        "the issuer authors no acceptance or key seal"
    );

    let _ = invitee_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}
