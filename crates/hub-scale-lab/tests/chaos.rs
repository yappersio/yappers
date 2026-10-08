//! Small authored chaos cases. These are not scale measurements.
//! Word restore/mailbox custody use the explicit hybrid adapter in chaos_recovery.rs.
use hub_app::lab_support::LabSessionRuntime;
use hub_core::{
    ids::RoomOperationId, room_scope::derive_room_scope_id,
    room_scoped_operation::derive_room_scoped_operation_id,
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_net::{MemoryNetwork, ScopedDialer, ScopedListener};
use hub_scale_lab::{
    LabClock,
    device::LabDevice,
    space::{self, SpaceFixture, SpaceSpec},
};
use std::{sync::Arc, time::Duration};

fn fixture(label: &str) -> SpaceFixture {
    SpaceFixture::build(
        label,
        SpaceSpec {
            members: 2,
            channels: 1,
            messages_per_channel: 0,
        },
    )
    .unwrap()
}
fn start(network: &MemoryNetwork, device: &LabDevice) -> LabSessionRuntime {
    let app = device.app().unwrap();
    let identity = app.store().local_identity().unwrap().unwrap();
    LabSessionRuntime::spawn(
        Arc::clone(app),
        identity,
        Arc::clone(device.signing()),
        network.dialer(identity.iroh_endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(identity.iroh_endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
            as Arc<dyn ScopedListener>,
    )
}
fn held(device: &LabDevice, room: hub_core::ids::RoomId, operation: RoomOperationId) -> bool {
    let app = device.app().unwrap();
    app.store()
        .room_scoped_known_scopes(room)
        .unwrap()
        .iter()
        .any(|scope| {
            app.store()
                .room_scoped_durable_operation(derive_room_scope_id(scope).unwrap(), operation)
                .unwrap()
                .is_some()
        })
}
async fn connected(runtime: &LabSessionRuntime, room: hub_core::ids::RoomId) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while runtime.connected_peers(room).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the real scoped runtime must establish its session");
}
async fn converged(fixture: &SpaceFixture, operations: &[RoomOperationId]) {
    let room = fixture.space().unwrap().room_id;
    tokio::time::timeout(Duration::from_secs(60), async {
        while operations
            .iter()
            .any(|op| !held(&fixture.owner, room, *op) || !held(&fixture.reader, room, *op))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("accepted messages/operations must converge without a stuck repair");
}
fn send(device: &LabDevice, fixture: &SpaceFixture, text: &str, at: u64) -> RoomOperationId {
    let room = fixture.space().unwrap();
    device
        .app()
        .unwrap()
        .scoped_rooms()
        .send_text(device.signing(), room.room_id, room.channels[0], text, at)
        .unwrap()
        .operation_id
}

#[tokio::test(start_paused = true)]
async fn partition_heal_preserves_both_sides_messages() {
    let fixture = fixture("chaos-partition");
    let room = fixture.space().unwrap().room_id;
    let network = MemoryNetwork::new().with_link_delay(Duration::from_millis(20));
    let owner = start(&network, &fixture.owner);
    let reader = start(&network, &fixture.reader);
    connected(&owner, room).await;
    let a = fixture
        .owner
        .app()
        .unwrap()
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .iroh_endpoint_id();
    let b = fixture
        .reader
        .app()
        .unwrap()
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .iroh_endpoint_id();
    network.partition(a, b);
    let left = send(
        &fixture.owner,
        &fixture,
        "partition-left",
        fixture.clock.now(),
    );
    let right = send(
        &fixture.reader,
        &fixture,
        "partition-right",
        fixture.clock.now(),
    );
    assert!(!held(&fixture.reader, room, left));
    assert!(!held(&fixture.owner, room, right));
    network.heal(a, b);
    converged(&fixture, &[left, right]).await;
    assert!(owner.shutdown().await);
    assert!(reader.shutdown().await);
}

#[tokio::test(start_paused = true)]
async fn five_minute_clock_skew_preserves_causal_messages() {
    let fixture = fixture("chaos-clock");
    let network = MemoryNetwork::new();
    let owner = start(&network, &fixture.owner);
    let reader = start(&network, &fixture.reader);
    connected(&owner, fixture.space().unwrap().room_id).await;
    let base = fixture.clock.now();
    let fast = LabClock::new(base + 300_000);
    let slow = LabClock::new(base - 300_000);
    let a = send(&fixture.owner, &fixture, "clock-plus-five", fast.now());
    let b = send(&fixture.reader, &fixture, "clock-minus-five", slow.now());
    converged(&fixture, &[a, b]).await;
    let normal = send(
        &fixture.reader,
        &fixture,
        "clock-corrected",
        fixture.clock.now(),
    );
    converged(&fixture, &[a, b, normal]).await;
    assert!(owner.shutdown().await);
    assert!(reader.shutdown().await);
}

#[tokio::test(start_paused = true)]
async fn days_offline_scoped_sync_catches_up_after_store_reopen() {
    // Scoped-sync coverage only: this does not claim the absent mailbox adapter.
    let mut fixture = fixture("chaos-offline");
    let network = MemoryNetwork::new();
    let owner = start(&network, &fixture.owner);
    let reader = start(&network, &fixture.reader);
    connected(&owner, fixture.space().unwrap().room_id).await;
    assert!(reader.shutdown().await);
    fixture.reader.close().unwrap();
    let mut messages = Vec::new();
    for index in 0..3 {
        messages.push(send(
            &fixture.owner,
            &fixture,
            &format!("offline-{index}"),
            fixture.clock.now(),
        ));
    }
    tokio::time::advance(Duration::from_secs(3 * 24 * 60 * 60)).await;
    fixture.reader.reopen().unwrap();
    fixture.reader.unlock().unwrap();
    fixture.reader.register(&fixture.authorities()).unwrap();
    let reader = start(&network, &fixture.reader);
    converged(&fixture, &messages).await;
    assert!(owner.shutdown().await);
    assert!(reader.shutdown().await);
}

#[tokio::test(start_paused = true)]
async fn concurrent_admin_actions_converge_after_partition() {
    let fixture = fixture("chaos-admin");
    let room = fixture.space().unwrap().room_id;
    fixture
        .owner
        .app()
        .unwrap()
        .scoped_rooms()
        .appoint_admin(
            fixture.owner.signing(),
            room,
            fixture.reader.account_id(),
            fixture.clock.now(),
        )
        .unwrap();
    space::import(
        fixture.reader.app().unwrap(),
        room,
        space::missing(
            fixture.owner.app().unwrap(),
            fixture.reader.app().unwrap(),
            room,
        )
        .unwrap(),
    )
    .unwrap();
    let network = MemoryNetwork::new();
    let owner = start(&network, &fixture.owner);
    let reader = start(&network, &fixture.reader);
    connected(&owner, room).await;
    let a = fixture
        .owner
        .app()
        .unwrap()
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .iroh_endpoint_id();
    let b = fixture
        .reader
        .app()
        .unwrap()
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .iroh_endpoint_id();
    network.partition(a, b);
    let x = fixture
        .owner
        .app()
        .unwrap()
        .scoped_rooms()
        .rename_space(
            fixture.owner.signing(),
            room,
            "owner-choice",
            fixture.clock.now(),
        )
        .unwrap();
    let y = fixture
        .reader
        .app()
        .unwrap()
        .scoped_rooms()
        .rename_space(
            fixture.reader.signing(),
            room,
            "admin-choice",
            fixture.clock.now(),
        )
        .unwrap();
    network.heal(a, b);
    converged(&fixture, &[x, y]).await;
    let name = |device: &LabDevice| {
        device
            .app()
            .unwrap()
            .scoped_rooms()
            .list_spaces()
            .unwrap()
            .into_iter()
            .find(|space| space.room_id == room)
            .unwrap()
            .name
    };
    assert_eq!(name(&fixture.owner), name(&fixture.reader));
    assert!(owner.shutdown().await);
    assert!(reader.shutdown().await);
}

#[test]
fn malformed_fork_and_replay_use_real_admission_and_keep_both_valid_branches() {
    let fixture = fixture("chaos-malicious");
    let room = fixture.space().unwrap().room_id;
    fixture
        .owner
        .app()
        .unwrap()
        .scoped_rooms()
        .rename_space(fixture.owner.signing(), room, "forked", fixture.clock.now())
        .unwrap();
    let carried = space::missing(
        fixture.owner.app().unwrap(),
        fixture.reader.app().unwrap(),
        room,
    )
    .unwrap();
    let original = carried.last().unwrap().0.clone();
    let mut unsigned = original.unsigned.clone();
    unsigned.id_body.created_at_ms += 1;
    unsigned.operation_id = derive_room_scoped_operation_id(&unsigned.id_body).unwrap();
    let fork = fixture
        .owner
        .signing()
        .sign_room_scoped_operation(unsigned)
        .unwrap();
    let mut malformed = fork.clone();
    malformed.unsigned.id_body.created_at_ms += 1;
    malformed.unsigned.operation_id =
        derive_room_scoped_operation_id(&malformed.unsigned.id_body).unwrap();
    let report = fixture
        .reader
        .app()
        .unwrap()
        .scoped_rooms()
        .import_operations(room, vec![malformed.clone()], vec![])
        .unwrap();
    assert!(!report.rejected.is_empty());
    assert!(!held(
        &fixture.reader,
        room,
        malformed.unsigned.operation_id
    ));
    space::import(fixture.reader.app().unwrap(), room, carried).unwrap();
    for device in [&fixture.owner, &fixture.reader] {
        space::import(device.app().unwrap(), room, vec![(fork.clone(), None)]).unwrap();
        space::import(
            device.app().unwrap(),
            room,
            vec![(original.clone(), None), (fork.clone(), None)],
        )
        .unwrap();
        assert!(held(device, room, original.unsigned.operation_id));
        assert!(held(device, room, fork.unsigned.operation_id));
        assert!(!held(device, room, malformed.unsigned.operation_id));
    }
    assert!(
        space::missing(
            fixture.owner.app().unwrap(),
            fixture.reader.app().unwrap(),
            room
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        space::missing(
            fixture.reader.app().unwrap(),
            fixture.owner.app().unwrap(),
            room
        )
        .unwrap()
        .is_empty()
    );
}
