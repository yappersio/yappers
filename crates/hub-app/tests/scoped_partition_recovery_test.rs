//! Regression (C3-05): a healed partition must not need an unrelated view change.
//! Uses the shipped scheduler through its existing scale-lab seam and MemoryNetwork.
#![cfg(feature = "scale-lab")]

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_app::{HubApp, InitialVaultProtector, lab_support::LabSessionRuntime};
use hub_core::{
    ids::RoomId,
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeKind, derive_room_scope_generation_id,
        derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    IrohEndpointAddr, MemoryNetwork, ScopedDialer, ScopedLink, ScopedLinkError, ScopedLinkFuture,
};
use hub_store::LocalIdentity;

struct Account {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

impl Account {
    fn new(password: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new(password);
        let identity = app
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap()
            .account()
            .identity();
        let device = app
            .unlock_local_device_password(&password, 1)
            .unwrap()
            .into_shared_signing_device();
        Self {
            _directory: directory,
            app,
            identity,
            device,
        }
    }
}

fn join(owner: &Account, member: &Account, now: u64) -> RoomId {
    let room = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Partition", now)
        .unwrap()
        .room_id;
    for (target, source) in [(owner, member), (member, owner)] {
        target.app.scoped_rooms().register_account_authority(
            source
                .app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
    }
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room, member.identity.account_id(), now + 1)
        .unwrap();
    let scope = owner
        .app
        .store()
        .room_scoped_known_scopes(room)
        .unwrap()
        .into_iter()
        .find(|scope| scope.kind == RoomScopeKind::SPACE_GOVERNANCE)
        .unwrap();
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let (frontier, _) = build_room_scope_frontier(scope_id, &[]).unwrap();
    let generation = derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
        version: WireVersion::new(),
        scope_id,
        frontier_commitment: derive_room_scope_frontier_commitment(&frontier).unwrap(),
    })
    .unwrap();
    let operations = owner
        .app
        .store()
        .room_scoped_admission_operations(scope_id, generation, 1024)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room, operations, vec![])
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(&member.device, &ticket, now + 2)
        .unwrap();
    let accepted = member
        .app
        .scoped_rooms()
        .accept_join(&member.device, &ticket, request, now + 3)
        .unwrap();
    let id = accepted.unsigned.operation_id;
    let imported = owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![accepted], vec![])
        .unwrap();
    assert!(imported.admitted.contains(&id));
    room
}

struct CountedDialer {
    inner: Arc<dyn ScopedDialer>,
    attempts: Arc<AtomicUsize>,
}

impl ScopedDialer for CountedDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        self.inner.dial(remote, alpn)
    }
}

fn start(account: &Account, network: &MemoryNetwork) -> (LabSessionRuntime, Arc<AtomicUsize>) {
    let attempts = Arc::new(AtomicUsize::new(0));
    let dialer = Arc::new(CountedDialer {
        inner: network.dialer(account.identity.iroh_endpoint_id()),
        attempts: Arc::clone(&attempts),
    });
    let runtime = LabSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        dialer,
        network.listen(
            account.identity.iroh_endpoint_id(),
            ROOM_SCOPED_SESSION_ALPN,
        ),
    );
    (runtime, attempts)
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

async fn connected(runtime: &LabSessionRuntime, room: RoomId) -> bool {
    for _ in 0..30 {
        settle().await;
        if !runtime.connected_peers(room).await.is_empty() {
            return true;
        }
        tokio::time::advance(Duration::from_secs(1)).await;
    }
    false
}

#[tokio::test(start_paused = true)]
async fn a_long_partition_heals_when_the_user_posts_without_changing_views() {
    let owner = Account::new("review-partition-owner");
    let member = Account::new("review-partition-member");
    let now = hub_core::time::unix_now_ms().unwrap();
    let room = join(&owner, &member, now);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room, "general", now + 4)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .set_on_screen(Some(room), Some(channel))
        .unwrap();
    member
        .app
        .scoped_rooms()
        .set_on_screen(Some(room), None)
        .unwrap();
    let network = MemoryNetwork::new();
    let (left, left_attempts) = start(&owner, &network);
    let (right, right_attempts) = start(&member, &network);
    assert!(
        connected(&left, room).await,
        "fixture must establish a normal session"
    );
    assert!(connected(&right, room).await);
    network.partition(
        owner.identity.iroh_endpoint_id(),
        member.identity.iroh_endpoint_id(),
    );
    // Advance the real scheduler beyond every capped dial deadline, without wall-clock waits.
    for _ in 0..16 {
        tokio::time::advance(Duration::from_secs(70)).await;
        settle().await;
    }
    assert!(left_attempts.load(Ordering::SeqCst) >= 8);
    assert!(right_attempts.load(Ordering::SeqCst) >= 8);
    assert!(left.connected_peers(room).await.is_empty());
    let before = (
        left_attempts.load(Ordering::SeqCst),
        right_attempts.load(Ordering::SeqCst),
    );
    tokio::time::advance(Duration::from_secs(300)).await;
    settle().await;
    assert_eq!(
        before,
        (
            left_attempts.load(Ordering::SeqCst),
            right_attempts.load(Ordering::SeqCst)
        ),
        "both endpoints reached the parked state"
    );
    network.heal(
        owner.identity.iroh_endpoint_id(),
        member.identity.iroh_endpoint_id(),
    );
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room, channel, "The network is back", now + 5)
        .unwrap();
    let recovered = connected(&left, room).await;
    // Positive control: the same live endpoints reconnect once an explicit Viewing wake rearms them.
    owner
        .app
        .scoped_rooms()
        .set_on_screen(Some(room), Some(channel))
        .unwrap();
    assert!(
        connected(&left, room).await,
        "view wake must recover the otherwise identical fixture"
    );
    assert!(left.shutdown().await);
    assert!(right.shutdown().await);
    assert!(
        recovered,
        "healed transport plus a new authored message leaves both runtimes parked until an unrelated view wake"
    );
}
