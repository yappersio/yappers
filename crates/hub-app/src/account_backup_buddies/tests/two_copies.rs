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
        crate::account_backup_buddies::RetrieveOutcome::Copies {
            keys: vec![
                hub_store::RestoreCopyKey::verify(owner_account, rich.bytes()).unwrap(),
                hub_store::RestoreCopyKey::verify(owner_account, partial.bytes()).unwrap()
            ],
            journaled: true,
        }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hold_003_three_branches_never_overwrite_unrelated() {
    use hub_core::account_backup::AccountBackupVersion;
    let (owner, _owner_dir) = account();
    let (buddy, _buddy_dir) = account();
    let source = bounded(BuddyServer::start(owner.clone())).await;
    let target = bounded(BuddyServer::start(buddy.clone())).await;
    befriend(&owner, &source, &buddy, &target).await;
    let (local, peer) = (source.account(), target.account());
    let signer = root(&owner);
    owner.set_backup_buddy(Some(&signer), peer, true).unwrap();
    buddy
        .set_backup_buddy(Some(&root(&buddy)), local, true)
        .unwrap();
    let holder = buddy.store().backup_buddies();
    let original = owner.store().backup_buddies();
    holder
        .record_trust(peer, &original.trust(local, peer).unwrap().own.unwrap())
        .unwrap();
    let seal = |counter, device| {
        signer
            .seal_account_backup(
                AccountBackupVersion {
                    counter,
                    author_device_id: hub_core::ids::DeviceId::from_bytes([device; 32]),
                },
                1,
                &[device],
                &mut OsEntropy,
            )
            .unwrap()
    };
    let (a, b, c) = (seal(5, 1), seal(8, 2), seal(9, 3));
    owner.keep_own_backup_for_buddies(&c, now_ms()).unwrap();
    for pair in [[&a, &b], [&b, &a]] {
        for file in pair {
            holder.hold(peer, local, file, now_ms()).unwrap();
        }
        assert_eq!(
            bounded(protocol::meet(
                &owner,
                source.node.endpoint(),
                peer,
                now_ms()
            ))
            .await
            .unwrap(),
            protocol::MeetOutcome::Refused
        );
        assert!(original.holder_checks().unwrap().is_empty());
        assert_eq!(original.held_file(local).unwrap().unwrap().1, c);
        let copies = bounded(protocol::fetch_held_copies(
            source.node.endpoint(),
            target.node.endpoint().addr(),
            signer.root(),
            source.node.identity().iroh_endpoint_id(),
        ))
        .await
        .unwrap();
        assert_eq!(copies.len(), 2);
        for ((_, file), expected) in copies.iter().zip(pair) {
            assert_eq!(file, expected);
        }
        assert!(holder.drop_held(local).unwrap());
    }
    bounded(target.shutdown()).await;
    bounded(source.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hold_003_two_exports_between_meets_keep_verifying_the_latest_copy() {
    let (owner, _owner_dir) = account();
    let (buddy, _buddy_dir) = account();
    let source = bounded(BuddyServer::start(owner.clone())).await;
    let target = bounded(BuddyServer::start(buddy.clone())).await;
    befriend(&owner, &source, &buddy, &target).await;
    let (local, peer) = (source.account(), target.account());
    let signer = root(&owner);
    owner.set_backup_buddy(Some(&signer), peer, true).unwrap();
    buddy
        .set_backup_buddy(Some(&root(&buddy)), local, true)
        .unwrap();

    // The buddy sees only exports 1, 3 and 5. Each offer names the immediately
    // preceding export, even when the buddy never received it.
    let mut latest = Vec::new();
    for count in [1, 2, 2] {
        for _ in 0..count {
            let backup = owner
                .export_account_state(Some(&signer), preferences(), &mut OsEntropy)
                .unwrap();
            owner
                .keep_own_backup_for_buddies(backup.bytes(), now_ms())
                .unwrap();
            latest = backup.bytes().to_vec();
        }
        assert_eq!(
            bounded(protocol::meet(
                &owner,
                source.node.endpoint(),
                peer,
                now_ms()
            ))
            .await
            .unwrap(),
            protocol::MeetOutcome::Verified
        );
    }
    let held = buddy.store().backup_buddies().held_files(local).unwrap();
    assert_eq!(held.chained.unwrap().1, latest);
    assert!(held.other.is_none());
    bounded(target.shutdown()).await;
    bounded(source.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hold_003_sibling_recovery_survives_off_and_reports_failed_durable_keep() {
    let (source, _dir) = account();
    let (target, _target_dir) = fresh_sibling(&source);
    let from = bounded(BuddyServer::start(source.clone())).await;
    let to = bounded(BuddyServer::start(target.clone())).await;
    let signer = root(&target);
    let backup = source
        .export_account_state(Some(&root(&source)), preferences(), &mut OsEntropy)
        .unwrap();
    source
        .keep_own_backup_for_buddies(backup.bytes(), now_ms())
        .unwrap();
    source.set_friend_backup_policy(false, || Ok(())).unwrap();
    let copies = bounded(protocol::fetch_held_copies(
        to.node.endpoint(),
        from.node.endpoint().addr(),
        signer.root(),
        to.node.identity().iroh_endpoint_id(),
    ))
    .await
    .unwrap();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].1, backup.bytes());
    target
        .store()
        .keep_found_restore_copy(copies[0].0.ciphertext_hash, b"damaged")
        .unwrap();
    assert_eq!(
        bounded(retrieve_backup_for_restore(
            &target,
            to.node.endpoint(),
            from.node.endpoint().addr(),
            signer.root(),
            to.node.identity().iroh_endpoint_id()
        ))
        .await,
        RetrieveOutcome::Failed
    );
    assert_eq!(
        target.store().found_restore_copies().unwrap()[0].1,
        b"damaged"
    );
    bounded(to.shutdown()).await;
    bounded(from.shutdown()).await;
}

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
    let other = version(8, 2);
    hold(&seal(other, AccountBackupExt::default())).unwrap();
    assert_eq!(slots(), (Some(rich), Some(other)));

    // A signed reference to an exact held base advances just that slot, in either order.
    let continuation = |next, base| {
        seal(
            next,
            AccountBackupExt {
                based_on: Some(base),
                ..Default::default()
            },
        )
    };
    let b9 = version(9, 2);
    hold(&continuation(b9, other)).unwrap();
    assert_eq!(slots(), (Some(rich), Some(b9)));
    let a6 = version(6, 1);
    hold(&continuation(a6, rich)).unwrap();
    assert_eq!(slots(), (Some(a6), Some(b9)));

    // A later counter alone, another device's base, a stale reference and
    // a fresh start cannot discard either independent head.
    for file in [
        seal(version(10, 2), AccountBackupExt::default()),
        continuation(version(11, 1), version(10, 3)),
        continuation(version(12, 2), other),
        continuation(version(5, 3), a6),
        seal(
            version(100, 3),
            AccountBackupExt {
                fresh_start: Some(()),
                ..Default::default()
            },
        ),
        seal(
            version(101, 3),
            AccountBackupExt {
                fresh_start: Some(()),
                based_on: Some(a6),
                ..Default::default()
            },
        ),
    ] {
        assert!(hold(&file).is_err());
        assert_eq!(slots(), (Some(a6), Some(b9)));
    }
    // We missed this device's intermediate exports. Its signed base still
    // identifies which branch advances.
    let later_own = version(11, 1);
    hold(&continuation(later_own, version(10, 1))).unwrap();
    assert_eq!(slots(), (Some(later_own), Some(b9)));
    owner_root.lock();
    buddy_root.lock();
}
