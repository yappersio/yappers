//! Decision 2026-11-22: a holder keeps a full 16 MiB backup for every friend it trusts, with no
//! total across them, and refuses only on a full disk, telling the owner so.
use super::*;
use hub_core::account_backup::{AccountBackupVersion, MAX_ACCOUNT_BACKUP_BYTES};

/// A backup of `owner` sealed by its root, close to the backup file limit.
fn largest_backup(app: &HubApp, root: &RootVaultSession, counter: u64) -> Vec<u8> {
    let device = app.store().local_identity().unwrap().unwrap().device_id();
    let plaintext = vec![0x5a_u8; MAX_ACCOUNT_BACKUP_BYTES - 64 * 1024];
    let file = root
        .seal_account_backup(
            AccountBackupVersion {
                counter,
                author_device_id: device,
            },
            hub_core::account_state_export::ACCOUNT_STATE_EXPORT_SCHEMA,
            &plaintext,
            &mut OsEntropy,
        )
        .unwrap();
    assert!(file.len() > MAX_ACCOUNT_BACKUP_BYTES - 128 * 1024);
    assert!(file.len() <= MAX_ACCOUNT_BACKUP_BYTES);
    file
}

async fn trusted_pair(
    owner: &Arc<HubApp>,
    owner_server: &BuddyServer,
    friend: &Arc<HubApp>,
    friend_server: &BuddyServer,
) {
    befriend(owner, owner_server, friend, friend_server).await;
    let (owner_root, friend_root) = (root(owner), root(friend));
    owner
        .set_backup_buddy(Some(&owner_root), friend_server.account(), true)
        .unwrap();
    friend
        .set_backup_buddy(Some(&friend_root), owner_server.account(), true)
        .unwrap();
    owner_root.lock();
    friend_root.lock();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_size_backup_is_held_and_served_and_a_full_disk_refuses_it_cleanly() {
    let (owner, _owner_directory) = account();
    let (friend, _friend_directory) = account();
    let owner_server = bounded(BuddyServer::start(Arc::clone(&owner))).await;
    let friend_server = bounded(BuddyServer::start(Arc::clone(&friend))).await;
    trusted_pair(&owner, &owner_server, &friend, &friend_server).await;
    let (owner_account, friend_account) = (owner_server.account(), friend_server.account());
    let owner_root = root(&owner);
    // The statements cross once, before the owner has a copy to offer.
    assert_eq!(
        bounded(protocol::meet(
            &owner,
            owner_server.node.endpoint(),
            friend_account,
            now_ms()
        ))
        .await
        .unwrap(),
        protocol::MeetOutcome::Exchanged
    );

    // A full disk at the holder: the copy is refused with its own reason, nothing is held, and
    // the owner offers again later instead of marking the version refused.
    let first = largest_backup(&owner, &owner_root, 1_000);
    owner.keep_own_backup_for_buddies(&first, now_ms()).unwrap();
    let reopens = friend.store().database_reopens();
    friend.store().set_disk_full_for_test(true);
    assert_eq!(
        bounded(protocol::meet(
            &owner,
            owner_server.node.endpoint(),
            friend_account,
            now_ms()
        ))
        .await
        .unwrap(),
        protocol::MeetOutcome::HolderFull
    );
    friend.store().set_disk_full_for_test(false);
    // SW-16: the store opens its database again once the disk has room.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while friend.store().database_reopens() == reopens {
        assert!(
            std::time::Instant::now() < deadline,
            "the database never opened again"
        );
        let _ = friend.store().database_generation();
        let _ = friend.store().backup_buddies().held_copies();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        friend.store().backup_buddies().held(owner_account).unwrap(),
        None
    );

    // With room again the full-size copy is held, proven and served whole.
    assert_eq!(
        bounded(protocol::meet(
            &owner,
            owner_server.node.endpoint(),
            friend_account,
            now_ms()
        ))
        .await
        .unwrap(),
        protocol::MeetOutcome::Verified
    );
    let (_, held) = friend
        .store()
        .backup_buddies()
        .held_file(owner_account)
        .unwrap()
        .unwrap();
    assert_eq!(held, first);
    let fetched = bounded(protocol::fetch_held_copies(
        owner_server.node.endpoint(),
        friend_server.node.endpoint().addr(),
        owner_root.root(),
        owner_server.node.identity().iroh_endpoint_id(),
    ))
    .await
    .unwrap();
    assert_eq!(fetched.len(), 1);
    assert_eq!(fetched[0].1, first);
    owner_root.lock();
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// No total across friends: every trusted owner gets its own full-size copy at one holder.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_trusted_owner_gets_its_own_full_size_copy() {
    let (holder, _holder_directory) = account();
    let holder_server = bounded(BuddyServer::start(Arc::clone(&holder))).await;
    let holder_account = holder_server.account();
    let mut owners = Vec::new();
    for counter in 0..3_u64 {
        let (owner, directory) = account();
        let server = bounded(BuddyServer::start(Arc::clone(&owner))).await;
        trusted_pair(&owner, &server, &holder, &holder_server).await;
        let owner_root = root(&owner);
        let file = largest_backup(&owner, &owner_root, 2_000 + counter);
        owner_root.lock();
        owner.keep_own_backup_for_buddies(&file, now_ms()).unwrap();
        assert_eq!(
            bounded(protocol::meet(
                &owner,
                server.node.endpoint(),
                holder_account,
                now_ms()
            ))
            .await
            .unwrap(),
            protocol::MeetOutcome::Verified
        );
        owners.push((owner, directory, server, file));
    }
    let held = holder.store().backup_buddies().held_copies().unwrap();
    assert_eq!(
        held.iter()
            .filter(|copy| copy.owner != holder_account)
            .count(),
        3
    );
    for (_, _, server, file) in &owners {
        let (_, copy) = holder
            .store()
            .backup_buddies()
            .held_file(server.account())
            .unwrap()
            .unwrap();
        assert_eq!(&copy, file);
    }
    for (_, _, server, _) in owners {
        bounded(server.shutdown()).await;
    }
    bounded(holder_server.shutdown()).await;
}
