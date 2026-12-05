//! Tests for ADR 0055 plan slice P3's accepted-authority cache
//! ([`super::authority_cache`]): an unchanged authority is the cached one,
//! built once; a change to the local account's governance, to a peer's
//! stored governance or to its trusted manifests is seen on the next
//! resolve; persisting a peer's authority drops its entries; and the cache
//! stays within its bound. In process, with no session: a peer's stored
//! inputs are written straight into the store where a test needs a change
//! only the stamps can see.

use std::sync::Arc;

use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, RoomId},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultPassword, VaultRecordKind};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::{LocalIdentity, ManifestPutOutcome, RoomAccountAuthorityStamp, VaultKey};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::authority_cache::{
    AuthorityCache, CACHE_MARGIN, MAX_CACHED_ACCOUNTS, MIN_CACHED_ACCOUNTS,
};

/// One locally created account, closed over its own `HubApp`, with the
/// password its vaults open with.
struct TestAccount {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    password: String,
    _dir: tempfile::TempDir,
}

impl TestAccount {
    fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        Self {
            app,
            identity,
            unlocked,
            password: password.to_string(),
            _dir: dir,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// Authorizes a fresh device for `account` with its root key, straight into
/// its store's governance: the account's governance frontier moves, and its
/// governance reduces to a new current manifest.
fn authorize_new_device(account: &TestAccount) {
    let store = account.app.store();
    let account_id = account.account_id();
    let root = store
        .vault()
        .unlock_root_password(
            VaultKey::new(account_id, VaultRecordKind::Root),
            &VaultPassword::new(&account.password),
            1,
        )
        .expect("unlock the root key");
    let governance = store
        .governance()
        .load_page(account_id, None, 512)
        .expect("load the account's governance");
    let parents = governance.frontier.clone();
    let highest_parent = governance
        .operations
        .iter()
        .filter(|operation| parents.contains(&operation.unsigned.governance_op_id))
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .expect("the account has governance");
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let authorization = root
        .root()
        .authorize_device(
            &device,
            IrohEndpointId::from_bytes([0x5a; 32]),
            GovernanceRefs::new(parents.clone()).unwrap(),
            highest_parent + 1,
        )
        .expect("authorize the device");
    store
        .governance()
        .append(&authorization, &parents)
        .expect("append the authorization");
}

/// The local account's authority is the cached one while its governance is
/// unchanged, built nothing more, and is built afresh once a governance
/// operation lands.
#[test]
fn local_authority_is_cached_until_its_governance_changes() {
    let owner = TestAccount::create("p3-authority-1");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let cache = owner.app.scoped_room_runtime.authority_cache();

    let first = rooms.local_account_authority(room_id).unwrap();
    let builds = cache.builds();
    let second = rooms.local_account_authority(room_id).unwrap();
    assert!(
        Arc::ptr_eq(&first, &second),
        "an unchanged authority is the cached one"
    );
    assert_eq!(cache.builds(), builds, "a hit builds nothing");

    authorize_new_device(&owner);
    let grown = rooms.local_account_authority(room_id).unwrap();
    assert_eq!(cache.builds(), builds + 1, "a governance change rebuilds");
    assert_ne!(
        grown.current_manifest().manifest_id,
        first.current_manifest().manifest_id
    );

    let again = rooms.local_account_authority(room_id).unwrap();
    assert!(Arc::ptr_eq(&grown, &again));
    assert_eq!(cache.builds(), builds + 1);
}

/// A peer's stored authority is the cached one while its stored inputs are
/// unchanged; new governance evidence, which also trusts the manifest it
/// reduces to, rebuilds it on the next resolve, and trusting that manifest
/// again changes no stamp -- written straight into the store, not through
/// `persist_peer_account_authority`, so only the stamps can tell.
#[test]
fn peer_authority_is_cached_until_its_stored_inputs_change() {
    let owner = TestAccount::create("p3-authority-2");
    let member = TestAccount::create("p3-authority-3");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let member_rooms = member.app.scoped_rooms();
    let owner_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    member_rooms
        .persist_peer_account_authority(&owner_authority)
        .unwrap();
    let cache = member.app.scoped_room_runtime.authority_cache();

    let builds = cache.builds();
    let first = member_rooms
        .resolve_authority(room_id, owner.account_id())
        .unwrap();
    assert_eq!(cache.builds(), builds + 1, "the first resolve builds");
    let second = member_rooms
        .resolve_authority(room_id, owner.account_id())
        .unwrap();
    assert!(
        Arc::ptr_eq(&first, &second),
        "an unchanged authority is the cached one"
    );
    assert_eq!(cache.builds(), builds + 1, "a hit builds nothing");

    authorize_new_device(&owner);
    let grown = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let store = member.app.store();
    store
        .peer_governance()
        .merge_verified_closure(
            member.account_id(),
            owner.account_id(),
            grown.governance_envelopes(),
        )
        .unwrap();
    let merged = member_rooms
        .resolve_authority(room_id, owner.account_id())
        .unwrap();
    assert_eq!(cache.builds(), builds + 2, "new evidence rebuilds");
    assert_eq!(
        merged.current_manifest().manifest_id,
        grown.current_manifest().manifest_id
    );

    // Merging the peer's governance already trusted the manifest it reduces
    // to, in the same write as its frontier: trusting it again stores
    // nothing, the stamp stands, and so does the cached authority.
    let validated = grown
        .manifests()
        .validated_manifest(grown.current_manifest().manifest_id)
        .expect("the grown authority validated its current manifest");
    assert_eq!(
        store.manifests().put_trusted(&validated).unwrap(),
        ManifestPutOutcome::AlreadyPresent
    );
    let again = member_rooms
        .resolve_authority(room_id, owner.account_id())
        .unwrap();
    assert!(Arc::ptr_eq(&merged, &again));
    assert_eq!(
        cache.builds(),
        builds + 2,
        "an unchanged stamp builds nothing"
    );
}

/// Persisting a peer's authority drops its cached authority in every room,
/// even when nothing it stores changes, and the next resolve builds anew.
#[test]
fn persisting_a_peer_authority_drops_its_cached_entries() {
    let owner = TestAccount::create("p3-authority-4");
    let member = TestAccount::create("p3-authority-5");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let other_room_id = RoomId::from_bytes([0x3c; 32]);
    let member_rooms = member.app.scoped_rooms();
    let owner_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    member_rooms
        .persist_peer_account_authority(&owner_authority)
        .unwrap();
    // NW-16: the local authority is kept for a Space this device holds.
    let member_room = member_rooms
        .create_space(member.device(), "Own Space", 1_000)
        .unwrap()
        .room_id;
    member_rooms.local_account_authority(member_room).unwrap();
    let cache = member.app.scoped_room_runtime.authority_cache();
    for room in [room_id, other_room_id] {
        member_rooms
            .resolve_authority(room, owner.account_id())
            .unwrap();
        assert!(cache.holds(room, owner.account_id()));
    }

    member_rooms
        .persist_peer_account_authority(&owner_authority)
        .unwrap();
    for room in [room_id, other_room_id] {
        assert!(
            !cache.holds(room, owner.account_id()),
            "persisting drops every room's entry"
        );
    }
    assert!(
        cache.holds(member_room, member.account_id()),
        "another account's entry stays"
    );

    let builds = cache.builds();
    member_rooms
        .resolve_authority(room_id, owner.account_id())
        .unwrap();
    assert_eq!(cache.builds(), builds + 1);
}

/// Each account's own authority for `room_id`, and the stamp it was built
/// under.
fn authority_of(
    account: &TestAccount,
    room_id: RoomId,
) -> (Arc<AcceptedRoomAccountAuthority>, RoomAccountAuthorityStamp) {
    let authority = account
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let stamp = account
        .app
        .store()
        .local_account_authority_stamp(account.account_id())
        .unwrap();
    (authority, stamp)
}

/// Resolves `account_id`'s authority for `room_id` through `cache`,
/// building a copy of `authority`.
fn resolve_through(
    cache: &AuthorityCache,
    room_id: RoomId,
    authority: &AcceptedRoomAccountAuthority,
    stamp: &RoomAccountAuthorityStamp,
) {
    let account_id = authority.account_id();
    cache
        .resolve(room_id, account_id, stamp.clone(), true, || {
            Ok(Some(AcceptedRoomAccountAuthority::new(
                room_id,
                account_id,
                authority.commitment().clone(),
                authority.governance_envelopes().to_vec(),
                authority.historical_manifests().to_vec(),
            )?))
        })
        .unwrap()
        .expect("an authority is built");
}

/// S8: several held Spaces size the cache to the largest one plus a margin,
/// never below its floor and never above its ceiling.
#[test]
fn authority_cache_is_sized_to_the_largest_held_space_and_capped() {
    let cache = AuthorityCache::default();
    let first = RoomId::from_bytes([0x51; 32]);
    let second = RoomId::from_bytes([0x52; 32]);
    cache.note_members(first, 100);
    assert_eq!(cache.capacity(), MIN_CACHED_ACCOUNTS);
    cache.note_members(second, 4_000);
    assert_eq!(cache.capacity(), 4_000 + CACHE_MARGIN);
    cache.note_members(first, usize::MAX);
    assert_eq!(cache.capacity(), MAX_CACHED_ACCOUNTS);
}

/// P2.1 (A-3): the cache is keyed by account: one account's authorities of
/// several rooms take one place, and past its bound it evicts the least
/// recently used account, a hit counting as a use.
#[test]
fn authority_cache_evicts_the_least_recently_used_account_past_its_bound() {
    let accounts = [
        TestAccount::create("p3-authority-6a"),
        TestAccount::create("p3-authority-6b"),
        TestAccount::create("p3-authority-6c"),
    ];
    let rooms = [RoomId::from_bytes([1; 32]), RoomId::from_bytes([2; 32])];
    let built: Vec<_> = accounts
        .iter()
        .map(|account| authority_of(account, rooms[0]))
        .collect();
    let cache = AuthorityCache::with_capacity(2);

    for room_id in rooms {
        resolve_through(&cache, room_id, &built[0].0, &built[0].1);
    }
    resolve_through(&cache, rooms[0], &built[1].0, &built[1].1);
    resolve_through(&cache, rooms[0], &built[0].0, &built[0].1);
    assert_eq!(cache.builds(), 3, "a resolve of a cached room is a hit");

    resolve_through(&cache, rooms[0], &built[2].0, &built[2].1);
    assert_eq!(cache.builds(), 4);
    let ids: Vec<AccountId> = accounts.iter().map(TestAccount::account_id).collect();
    assert!(cache.holds(rooms[0], ids[0]) && cache.holds(rooms[1], ids[0]));
    assert!(
        !cache.holds(rooms[0], ids[1]),
        "the least recently used account is evicted"
    );
    assert!(cache.holds(rooms[0], ids[2]));
}
