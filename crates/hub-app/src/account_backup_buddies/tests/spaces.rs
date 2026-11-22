//! Rank 35: a device restored from the recovery words alone, with no backup and no sibling,
//! gets its Spaces back from its mailbox recovery record (path 1) or from friends (path 2).
use super::*;
use crate::account_restore::{
    relink::relink_holder,
    spaces::{SpacesSource, merge, own_directory},
};
use hub_core::{
    codec::CanonicalBytes, ids::RoomId, mailbox::records::RecoveryMetadataExtensions,
    space_recovery::SpaceRecoveryDirectory,
};
use hub_crypto::DeviceKeyBundle;

fn syncing(app: &Arc<HubApp>) -> Vec<RoomId> {
    app.scoped_rooms()
        .syncing_spaces()
        .unwrap()
        .into_iter()
        .map(|space| space.room_id)
        .collect()
}

fn listed(app: &Arc<HubApp>) -> Vec<RoomId> {
    app.scoped_rooms()
        .list_spaces()
        .unwrap()
        .into_iter()
        .map(|space| space.room_id)
        .collect()
}

/// `member` joins `owner`'s Space `room_id`: both hold each other's authority, `member`
/// imports the Space, accepts, and `owner` admits the acceptance. Both directories list it.
fn join(
    owner: &Arc<HubApp>,
    owner_device: &DeviceKeyBundle,
    member: &Arc<HubApp>,
    member_device: &DeviceKeyBundle,
    room_id: RoomId,
) {
    for (a, b) in [(owner, member), (member, owner)] {
        a.scoped_rooms()
            .register_account_authority(b.scoped_rooms().local_account_authority(room_id).unwrap());
    }
    let member_id = member
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let ticket = owner
        .scoped_rooms()
        .invite(owner_device, room_id, member_id, now_ms())
        .unwrap();
    let operations =
        crate::scoped_room::test_support::space_scope_operations_for_tests(owner.store(), room_id)
            .unwrap();
    member
        .scoped_rooms()
        .import_operations(room_id, operations, Vec::new())
        .unwrap();
    let request = member
        .scoped_rooms()
        .request_join(member_device, &ticket, now_ms())
        .unwrap();
    let accepted = member
        .scoped_rooms()
        .accept_join(member_device, &ticket, request, now_ms())
        .unwrap();
    owner
        .scoped_rooms()
        .import_operations(room_id, vec![accepted], Vec::new())
        .unwrap();
    owner
        .scoped_rooms()
        .reconcile_space_directory_for_test(owner_device, now_ms());
    member
        .scoped_rooms()
        .reconcile_space_directory_for_test(member_device, now_ms());
}

/// Path 1: the directory the recovery record carries brings a words-only restore its Spaces
/// back as syncing; once their history arrives they are joined; merging again (or from another
/// source) adds nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_words_only_restore_gets_its_spaces_back_from_the_recovery_record() {
    let (owner, _owner_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let device = owner_server.node.signing_device();
    let first = owner
        .scoped_rooms()
        .create_space(device, "Own", now_ms())
        .unwrap();
    let second = owner
        .scoped_rooms()
        .create_space(device, "Group", now_ms())
        .unwrap();
    owner
        .scoped_rooms()
        .reconcile_space_directory_for_test(device, now_ms());
    // What the record carries: the directory, through the metadata's extension region.
    let directory = own_directory(&owner).unwrap();
    assert_eq!(directory.entries.len(), 2);
    let carried = RecoveryMetadataExtensions {
        spaces: Some(CanonicalBytes::from_value(&directory).unwrap()),
        ..Default::default()
    }
    .spaces
    .unwrap()
    .decode()
    .unwrap();

    let (restored, _restored_dir) = fresh_sibling(&owner);
    let restored_server = bounded(BuddyServer::start(restored.clone())).await;
    let restored_device = restored_server.node.shared_signing_device();
    assert!(syncing(&restored).is_empty(), "nothing before the merge");
    let merged = merge(
        &restored,
        &restored_device,
        &carried,
        SpacesSource::MailboxRecord,
        None,
    )
    .unwrap();
    assert_eq!(merged, 2);
    let mut back = syncing(&restored);
    back.sort();
    let mut expected = vec![first.room_id, second.room_id];
    expected.sort();
    assert_eq!(back, expected, "both Spaces come back as syncing");
    // Idempotent, and deduplicated against another source.
    assert_eq!(
        merge(
            &restored,
            &restored_device,
            &carried,
            SpacesSource::Dht,
            None
        )
        .unwrap(),
        0
    );

    // The history arrives (as the session runtime fetches it from a hinted member).
    for room in [first.room_id, second.room_id] {
        let operations =
            crate::scoped_room::test_support::space_scope_operations_for_tests(owner.store(), room)
                .unwrap();
        restored
            .scoped_rooms()
            .import_operations(room, operations, Vec::new())
            .unwrap();
    }
    assert!(syncing(&restored).is_empty());
    let joined = listed(&restored);
    assert!(joined.contains(&first.room_id) && joined.contains(&second.room_id));
    bounded(restored_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// Path 2, with no mailbox at all: a friend answering the restored device's SPACES ask hands
/// over the Spaces both accounts are members of, never one only the friend is in, and the
/// friend becomes a hint of each. The ask needs only the friend's device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friend_gives_back_only_the_spaces_it_shares_with_the_restored_account() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let (owner_device, friend_device) = (
        owner_server.node.signing_device(),
        friend_server.node.signing_device(),
    );
    let shared = owner
        .scoped_rooms()
        .create_space(owner_device, "Shared", now_ms())
        .unwrap();
    join(&owner, owner_device, &friend, friend_device, shared.room_id);
    let friends_own = friend
        .scoped_rooms()
        .create_space(friend_device, "Friend only", now_ms())
        .unwrap();
    friend
        .scoped_rooms()
        .reconcile_space_directory_for_test(friend_device, now_ms());
    let owners_own = owner
        .scoped_rooms()
        .create_space(owner_device, "Owner only", now_ms())
        .unwrap();
    owner
        .scoped_rooms()
        .reconcile_space_directory_for_test(owner_device, now_ms());

    // The friend's side never names a Space the asker is not in.
    let answer = crate::account_restore::spaces::shared_directory(&friend, local).unwrap();
    let named: Vec<RoomId> = answer
        .entries
        .as_slice()
        .iter()
        .map(|entry| entry.room_id)
        .collect();
    assert_eq!(named, vec![shared.room_id]);
    assert_eq!(
        answer.entries.as_slice()[0].hints.as_slice()[0].account_id,
        friend_server.account(),
        "the friend hints at itself first"
    );
    let stranger = hub_core::ids::AccountId::from_bytes([77; 32]);
    assert!(
        crate::account_restore::spaces::shared_directory(&friend, stranger)
            .unwrap()
            .entries
            .is_empty()
    );

    let (restored, _restored_dir) = fresh_sibling(&owner);
    let restored_server = bounded(BuddyServer::start(restored.clone())).await;
    crate::friend_test_support::know_peer(&restored, &friend);
    crate::friend_test_support::know_peer(&friend, &restored);
    let friend_addr = friend_server.node.endpoint().addr();
    // A stranger's root gets nothing from the friend.
    let (stranger_app, _stranger_dir) = account();
    let stranger_server = bounded(BuddyServer::start(stranger_app.clone())).await;
    assert!(
        bounded(crate::account_backup_buddies::fetch_shared_spaces(
            stranger_server.node.endpoint(),
            friend_addr.clone(),
            root(&stranger_app).root(),
            stranger_server.node.identity().iroh_endpoint_id(),
        ))
        .await
        .unwrap()
        .is_none()
    );

    let outcome = relink_holder(
        &restored,
        restored_server.node.endpoint(),
        restored_server.node.identity(),
        &restored_server.node.shared_signing_device(),
        root(&restored).root(),
        friend_addr.clone(),
        friend_server.account(),
    )
    .await;
    assert_eq!(
        outcome,
        crate::account_restore::relink::RelinkOutcome::Requested
    );
    assert_eq!(syncing(&restored), vec![shared.room_id]);
    assert!(!syncing(&restored).contains(&friends_own.room_id));
    assert!(!syncing(&restored).contains(&owners_own.room_id));
    // The friend's own address is kept for the Space's hint dial.
    let friend_endpoint = friend_server.node.identity().iroh_endpoint_id();
    assert_eq!(
        restored.account_restore.spaces.address(friend_endpoint),
        Some(friend_addr)
    );
    let directory = restored.scoped_rooms().space_directory().unwrap();
    assert!(directory.entries().iter().any(|entry| {
        entry.room_id == shared.room_id
            && entry
                .bootstrap
                .as_slice()
                .iter()
                .any(|(account, _)| *account == friend_server.account())
    }));
    bounded(stranger_server.shutdown()).await;
    bounded(restored_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// Path 3 alone: with no mailbox and no friend, the DHT copy a device of the account kept
/// brings a words-only restore its Spaces back as syncing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_words_only_restore_gets_its_spaces_back_from_the_dht_alone() {
    use crate::account_restore::space_dht::{self, tests::FakeDht};
    let (owner, _owner_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let device = owner_server.node.signing_device();
    let space = owner
        .scoped_rooms()
        .create_space(device, "Kept", now_ms())
        .unwrap();
    owner
        .scoped_rooms()
        .reconcile_space_directory_for_test(device, now_ms());
    let words = root(&owner).backup_words();
    let keys = || {
        hub_crypto::AccountMnemonic::import(&words)
            .unwrap()
            .derive_restore_rendezvous()
            .unwrap()
            .space_directory_dht_keys()
    };
    let dht = FakeDht::at(now_ms());
    let (plaintext, _) = space_dht::plaintext(&own_directory(&owner).unwrap(), |_| 0).unwrap();
    space_dht::publish(&dht, &keys(), &plaintext, now_ms(), &mut OsEntropy)
        .await
        .unwrap();

    let (restored, _restored_dir) = fresh_sibling(&owner);
    let restored_server = bounded(BuddyServer::start(restored.clone())).await;
    space_dht::restore(
        &restored,
        &dht,
        &keys(),
        restored_server.node.shared_signing_device(),
    )
    .await;
    assert_eq!(syncing(&restored), vec![space.room_id]);
    bounded(restored_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// The recovery record's directory decodes back exactly through the canonical body.
#[test]
fn an_empty_directory_still_encodes() {
    let empty = SpaceRecoveryDirectory::from_entries(Vec::new()).unwrap();
    assert!(
        CanonicalBytes::<
            SpaceRecoveryDirectory,
            { hub_core::space_recovery::SPACE_RECOVERY_DIRECTORY_BYTES },
        >::from_value(&empty)
        .is_ok()
    );
}
