use super::tests::{avatar, changed_avatar};
use super::*;

#[test]
fn latest_friend_hash_sweep_prunes_restart_and_intermediate_revisions() {
    let directory = tempfile::tempdir().unwrap();
    let local = AccountId::from_bytes([81; 32]);
    let friend = AccountId::from_bytes([82; 32]);
    let (first, middle, latest);
    {
        let app = HubApp::open(Some(directory.path())).unwrap();
        first = store_photo(&app, friend, &avatar()).unwrap();
        middle = store_photo(&app, friend, &changed_avatar()).unwrap();
        let mut third = avatar().as_slice().to_vec();
        third[41] ^= 2;
        latest = store_photo(&app, friend, &ProfileSmallAvatar::new(third).unwrap()).unwrap();
    }
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(custody::prune_friend_directory(
        &app,
        local,
        friend,
        Some(&latest)
    ));
    assert!(!photo_path(&app, friend, &first).exists());
    assert!(!photo_path(&app, friend, &middle).exists());
    assert_eq!(
        read_photo(&app, friend, &latest)
            .unwrap()
            .unwrap()
            .as_slice()[41],
        avatar().as_slice()[41] ^ 2
    );
}

#[test]
fn former_friend_cache_folders_are_pruned_but_marked_own_namespaces_survive() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([83; 32]);
    let former = AccountId::from_bytes([84; 32]);
    let old_own = AccountId::from_bytes([85; 32]);
    let friend_photo = store_photo(&app, former, &avatar()).unwrap();
    let own_photo = store_photo(&app, old_own, &avatar()).unwrap();
    custody::mark_owned(&app, old_own).unwrap();
    assert!(custody::prune_former_friend_directories(
        &app,
        local,
        &Default::default()
    ));
    assert!(!photo_path(&app, former, &friend_photo).exists());
    assert!(photo_path(&app, old_own, &own_photo).exists());
}

#[test]
fn failed_cleanup_of_a_superseded_entry_does_not_block_new_photo_custody() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([86; 32]);
    let friend = AccountId::from_bytes([87; 32]);
    let first = store_photo(&app, friend, &avatar()).unwrap();
    // Inject a platform-independent cache unlink failure; fetching the new hash is independent.
    std::fs::create_dir_all(custody::owner_directory(&app, friend).join("unexpected")).unwrap();
    let next = ProfileAvatarBlobRef::of(changed_avatar().as_slice()).unwrap();
    custody::CACHE_DELETE_FAILURE
        .with(|blocked| *blocked.borrow_mut() = Some(photo_path(&app, friend, &first)));
    assert!(!custody::prune_friend_directory(
        &app,
        local,
        friend,
        Some(&next)
    ));
    store_photo(&app, friend, &changed_avatar()).unwrap();
    assert!(photo_path(&app, friend, &first).exists());
    assert!(read_photo(&app, friend, &next).unwrap().is_some());
    assert!(
        custody::owner_directory(&app, friend)
            .join("unexpected")
            .exists()
    );
    custody::CACHE_DELETE_FAILURE.with(|blocked| *blocked.borrow_mut() = None);
}

#[test]
fn serial_same_hash_writers_create_only_one_staging_twin() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let owner = AccountId::from_bytes([88; 32]);
    let photo = avatar();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let app = Arc::clone(&app);
            let photo = photo.clone();
            scope.spawn(move || store_photo(&app, owner, &photo).unwrap());
        }
    });
    let twins = std::fs::read_dir(custody::owner_directory(&app, owner))
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().contains(".staging-"))
        .count();
    assert_eq!(twins, 1);
}
