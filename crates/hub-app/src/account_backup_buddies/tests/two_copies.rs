//! A5: a buddy keeps two copies of a friend's backup -- the newest that chains to what it held
//! and the newest that does not -- and a restore fetches both and merges them, so neither
//! copy's friends or Spaces are lost to the other.
use super::*;
use std::collections::BTreeSet;

fn listed_spaces(app: &HubApp) -> BTreeSet<hub_core::ids::RoomId> {
    crate::scoped_room::local_space_directory(app)
        .unwrap()
        .entries()
        .iter()
        .map(|entry| entry.room_id)
        .collect()
}

fn create_space(app: &Arc<HubApp>, server: &BuddyServer, name: &str) -> hub_core::ids::RoomId {
    let rooms = app.scoped_rooms();
    let room_id = rooms
        .create_space(server.node.signing_device(), name, now_ms())
        .unwrap()
        .room_id;
    rooms.reconcile_space_directory_for_test(server.node.signing_device(), now_ms());
    room_id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_fetches_both_copies_and_merges_them() {
    let (owner, _owner_dir) = account();
    let (buddy, _buddy_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let buddy_server = bounded(BuddyServer::start(buddy.clone())).await;
    befriend(&owner, &owner_server, &buddy, &buddy_server).await;
    let (owner_account, buddy_account) = (owner_server.account(), buddy_server.account());
    let (owner_root, buddy_root) = (root(&owner), root(&buddy));
    owner
        .set_backup_buddy(Some(&owner_root), buddy_account, true)
        .unwrap();
    buddy
        .set_backup_buddy(Some(&buddy_root), owner_account, true)
        .unwrap();

    // The rich copy: the account's friend and a Space, from the device that made them.
    let rich_space = create_space(&owner, &owner_server, "Rich");
    let rich = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    // A diverged device that never adopted the rich copy seals one that builds on nothing: a
    // Space only it knows.
    let (diverged, _diverged_dir) = fresh_sibling(&owner);
    let diverged_server = bounded(BuddyServer::start(diverged.clone())).await;
    let diverged_space = create_space(&diverged, &diverged_server, "Diverged");
    let partial = diverged
        .export_account_state(Some(&root(&diverged)), preferences(), &mut OsEntropy)
        .unwrap();
    let ext = hub_crypto::account_backup::verify_account_backup(partial.bytes(), owner_account)
        .unwrap()
        .envelope()
        .unsigned
        .ext
        .clone();
    assert!(ext.based_on.is_none() && ext.fresh_start.is_none());

    let holder = buddy.store().backup_buddies();
    // The owner's statement reaches the buddy, as a meeting would carry it.
    let owner_statement = owner
        .store()
        .backup_buddies()
        .trust(owner_account, buddy_account)
        .unwrap()
        .own
        .unwrap();
    holder
        .record_trust(buddy_account, &owner_statement)
        .unwrap();
    for copy in [rich.bytes(), partial.bytes()] {
        holder
            .hold(buddy_account, owner_account, copy, now_ms())
            .unwrap();
    }
    let held = holder.held_files(owner_account).unwrap();
    assert_eq!(held.chained.unwrap().1, rich.bytes());
    assert_eq!(held.other.unwrap().1, partial.bytes());

    // A device restored from the words asks the buddy: both copies come back, one is journaled
    // and the other is merged after the install.
    let (target, _target_dir) = fresh_sibling(&owner);
    let target_server = bounded(BuddyServer::start(target.clone())).await;
    // A words restore installs every earlier manifest, so the rich copy's records signed under
    // the account's first manifest verify here too.
    super::restore::install_derived_manifest_history(&target, owner_account);
    let target_root = root(&target);
    assert_eq!(
        bounded(retrieve_backup_for_restore(
            &target,
            target_server.node.endpoint(),
            buddy_server.node.endpoint().addr(),
            target_root.root(),
            target_server.node.identity().iroh_endpoint_id(),
        ))
        .await,
        crate::account_backup_buddies::RetrieveOutcome::Kept
    );
    // 0.0.3 review H7: the second copy waits in the store, not in this process alone, so a
    // kill before the merge loses nothing.
    assert!(
        !target.store().found_restore_copies().unwrap().is_empty(),
        "the found copies are kept durably"
    );
    target.open_restore_backup_search(now_ms());
    assert!(
        target
            .apply_search_candidate_for_test(&target_root)
            .unwrap()
    );
    assert_eq!(
        target.has_found_restore_copies_for_test(),
        0,
        "every found copy was merged"
    );
    let listed = listed_spaces(&target);
    assert!(
        listed.contains(&rich_space),
        "the rich copy's Space was not restored"
    );
    assert!(
        listed.contains(&diverged_space),
        "the second copy's Space was not merged"
    );
    assert!(
        target
            .current_checkpoint(owner_account)
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == buddy_account
                && contact.state == hub_core::wire::ContactState::ACCEPTED),
        "the rich copy's friend restored"
    );
    for app_root in [owner_root, buddy_root, target_root] {
        app_root.lock();
    }
    bounded(target_server.shutdown()).await;
    bounded(diverged_server.shutdown()).await;
    bounded(buddy_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// A5: lineage only orders copies. A copy that builds on the chained one replaces it; a copy
/// that does not takes the second slot when it is newer than the one there; a fresh start takes
/// the chained slot and moves the copy it displaces to the second slot.
#[test]
fn copies_that_do_not_chain_take_the_second_slot() {
    use hub_core::account_backup::{AccountBackupExt, AccountBackupVersion};
    let (owner, _owner_dir) = account();
    let (buddy, _buddy_dir) = account();
    let owner_account = owner
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let buddy_account = buddy
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let (owner_root, buddy_root) = (root(&owner), root(&buddy));
    for (signer, grantor, grantee) in [
        (&owner_root, owner_account, buddy_account),
        (&buddy_root, buddy_account, owner_account),
    ] {
        let statement = signer
            .root()
            .sign_backup_trust(hub_core::account_backup_buddy::BackupTrustUnsigned {
                version: WireVersion::new(),
                grantor,
                grantee,
                sequence: 1,
                granted: true,
                ext: Default::default(),
            })
            .unwrap();
        buddy
            .store()
            .backup_buddies()
            .record_trust(buddy_account, &statement)
            .unwrap();
    }
    let version = |counter, device: u8| AccountBackupVersion {
        counter,
        author_device_id: hub_core::ids::DeviceId::from_bytes([device; 32]),
    };
    let seal = |backup_version, ext| {
        owner_root
            .seal_account_backup_with(backup_version, 1, b"state", ext, &mut OsEntropy)
            .unwrap()
    };
    let holder = buddy.store().backup_buddies();
    let hold = |file: &[u8]| holder.hold(buddy_account, owner_account, file, now_ms());
    let slots = || {
        let held = holder.held_files(owner_account).unwrap();
        (
            held.chained.map(|(meta, _)| meta.backup_version),
            held.other.map(|(meta, _)| meta.backup_version),
        )
    };
    let rich = version(5, 1);
    hold(&seal(
        rich,
        AccountBackupExt {
            based_on: Some(version(4, 1)),
            ..Default::default()
        },
    ))
    .unwrap();
    // A restored device's partial baselines build on nothing: the second slot, the newest
    // winning, even one counted above the rich copy.
    hold(&seal(version(1, 2), AccountBackupExt::default())).unwrap();
    assert_eq!(slots(), (Some(rich), Some(version(1, 2))));
    hold(&seal(version(9, 2), AccountBackupExt::default())).unwrap();
    assert_eq!(slots(), (Some(rich), Some(version(9, 2))));
    assert!(matches!(
        hold(&seal(version(2, 2), AccountBackupExt::default())),
        Err(hub_store::BackupBuddyStoreError::Rollback)
    ));
    assert_eq!(slots(), (Some(rich), Some(version(9, 2))));
    // A copy that builds on the chained one replaces it.
    let next = version(6, 1);
    hold(&seal(
        next,
        AccountBackupExt {
            based_on: Some(rich),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(slots(), (Some(next), Some(version(9, 2))));
    // A fresh start takes the chained slot; the copy it displaces is older than the second
    // copy, so the newer one stays there.
    let fresh = version(100, 3);
    hold(&seal(
        fresh,
        AccountBackupExt {
            fresh_start: Some(()),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(slots(), (Some(fresh), Some(version(9, 2))));
    // A later fresh start moves the displaced, newer chained copy to the second slot.
    let fresher = version(200, 4);
    hold(&seal(
        fresher,
        AccountBackupExt {
            fresh_start: Some(()),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(slots(), (Some(fresher), Some(fresh)));
    // 0.0.3 review B2: a higher copy from another device's branch (its base is that device's
    // own earlier copy) is no descendant of the chained copy, however high its counter: it
    // takes the second slot and the chained copy, possibly the only one with its edits, stays.
    let other_branch = version(300, 6);
    hold(&seal(
        other_branch,
        AccountBackupExt {
            based_on: Some(version(299, 6)),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(slots(), (Some(fresher), Some(other_branch)));
    // The chained copy's own device building on a later copy of its own (one this holder
    // missed) still replaces it.
    let later_own = version(205, 4);
    hold(&seal(
        later_own,
        AccountBackupExt {
            based_on: Some(version(203, 4)),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(slots(), (Some(later_own), Some(other_branch)));
    // A replayed fresh start older than the chained copy never displaces it.
    assert!(matches!(
        hold(&seal(
            version(150, 7),
            AccountBackupExt {
                fresh_start: Some(()),
                ..Default::default()
            },
        )),
        Err(hub_store::BackupBuddyStoreError::Rollback)
    ));
    assert_eq!(slots(), (Some(later_own), Some(other_branch)));
    owner_root.lock();
    buddy_root.lock();
}
