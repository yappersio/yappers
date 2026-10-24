//! Review G3: an old member must learn a newcomer after an offline governance backlog.
//! Uses the existing scale-lab seam and real scoped sessions over MemoryNetwork.
#![cfg(feature = "scale-lab")]

use std::{sync::Arc, time::Duration};

use hub_app::{HubApp, InitialVaultProtector, lab_support::LabSessionRuntime};
use hub_core::{
    ids::{AccountId, RoomId},
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeKind, derive_room_scope_generation_id,
        derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_control::RoomScopedJoinPolicy,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::MemoryNetwork;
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

fn register(target: &Account, source: &Account, room: RoomId) {
    target.app.scoped_rooms().register_account_authority(
        source
            .app
            .scoped_rooms()
            .local_account_authority(room)
            .unwrap(),
    );
}

fn governance(account: &Account, room: RoomId) -> Vec<SignedRoomScopedOperation> {
    let scope = account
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
    account
        .app
        .store()
        .room_scoped_admission_operations(scope_id, generation, 4096)
        .unwrap()
}

fn join(owner: &Account, member: &Account, room: RoomId, now: u64) {
    register(owner, member, room);
    register(member, owner, room);
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room, member.identity.account_id(), now)
        .unwrap();
    let imported = member
        .app
        .scoped_rooms()
        .import_operations(room, governance(owner, room), vec![])
        .unwrap();
    assert!(
        imported.rejected.is_empty(),
        "fixture governance must import"
    );
    let request = member
        .app
        .scoped_rooms()
        .request_join(&member.device, &ticket, now + 1)
        .unwrap();
    let accepted = member
        .app
        .scoped_rooms()
        .accept_join(&member.device, &ticket, request, now + 2)
        .unwrap();
    let id = accepted.unsigned.operation_id;
    let imported = owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![accepted], vec![])
        .unwrap();
    assert!(imported.admitted.contains(&id));
}

fn start(account: &Account, network: &MemoryNetwork, room: RoomId) -> LabSessionRuntime {
    account
        .app
        .scoped_rooms()
        .set_on_screen(Some(room), None)
        .unwrap();
    LabSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        network.dialer(account.identity.iroh_endpoint_id()),
        network.listen(
            account.identity.iroh_endpoint_id(),
            ROOM_SCOPED_SESSION_ALPN,
        ),
    )
}

async fn scenario(backlog: usize, earlier_newcomer: bool, policy: RoomScopedJoinPolicy) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    let owner = Account::new("review-newcomer-owner");
    let returning = Account::new("review-newcomer-returning");
    let newcomer = Account::new("review-newcomer-new");
    let now = hub_core::time::unix_now_ms().unwrap();
    let room = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Offline backlog", now)
        .unwrap()
        .room_id;
    owner
        .app
        .scoped_rooms()
        .set_join_policy(&owner.device, room, policy, now + 1)
        .unwrap();
    join(&owner, &returning, room, now + 2);
    let held_before = governance(&returning, room).len();

    // X is offline while the owner invites other accounts. These are ordinary signed
    // Space-governance operations; no new authority is needed to verify their author.
    for n in 0..backlog {
        let mut id = [0xa5; 32];
        id[..8].copy_from_slice(&(n as u64).to_le_bytes());
        owner
            .app
            .scoped_rooms()
            .invite(
                &owner.device,
                room,
                AccountId::from_bytes(id),
                now + 10 + n as u64,
            )
            .unwrap();
    }
    // An earlier newcomer joined while X was away and is now offline too. Its
    // acceptance is a causal ancestor of the owner's subsequent invitation to N.
    let earlier = earlier_newcomer.then(|| Account::new("review-newcomer-earlier"));
    if let Some(earlier) = earlier.as_ref() {
        register(earlier, &returning, room);
        join(&owner, earlier, room, now + 600);
        register(&newcomer, earlier, room);
    }
    // N knows X's real authority from the prior membership, as ordinary join history
    // brings it. X is deliberately not taught N or any of the offline backlog.
    register(&newcomer, &returning, room);
    join(&owner, &newcomer, room, now + 1000);
    assert_eq!(governance(&returning, room).len(), held_before);
    assert!(governance(&newcomer, room).len() >= held_before + backlog + 2);

    // Only X and N are online. The owner, other accounts and sibling devices cannot
    // supply missing history or hide failure of the newcomer catch-up path.
    let network = MemoryNetwork::new();
    let old_runtime = start(&returning, &network, room);
    let new_runtime = start(&newcomer, &network, room);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    let connected = loop {
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
        if old_runtime
            .connected_peers(room)
            .await
            .contains(&newcomer.identity.account_id())
            && new_runtime
                .connected_peers(room)
                .await
                .contains(&returning.identity.account_id())
        {
            break true;
        }
        if tokio::time::Instant::now() >= deadline {
            break false;
        }
        tokio::time::advance(Duration::from_millis(100)).await;
    };
    let held_after = governance(&returning, room).len();
    assert!(old_runtime.shutdown().await);
    assert!(new_runtime.shutdown().await);
    assert!(
        connected,
        "a newcomer must catch the returning member up after {backlog} offline operations \
         (earlier newcomer: {earlier_newcomer}, policy: {policy:?}); \
         returning held {held_before} before and {held_after} after"
    );
    assert!(
        held_after > held_before,
        "the admission must actually reach X"
    );
}

#[tokio::test(start_paused = true)]
async fn short_offline_governance_backlog_catches_up_positive_control() {
    scenario(5, false, RoomScopedJoinPolicy::OPEN).await;
}

#[tokio::test(start_paused = true)]
async fn long_offline_governance_backlog_catches_up_from_newcomer_alone() {
    scenario(300, false, RoomScopedJoinPolicy::OPEN).await;
}

#[tokio::test(start_paused = true)]
async fn latest_newcomer_supplies_an_offline_intermediate_members_authority() {
    scenario(0, true, RoomScopedJoinPolicy::OPEN).await;
}

#[tokio::test(start_paused = true)]
async fn invite_only_space_learns_an_invited_newcomer_after_returning() {
    scenario(0, false, RoomScopedJoinPolicy::INVITE_ONLY).await;
}
