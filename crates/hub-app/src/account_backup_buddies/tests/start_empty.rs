//! #179 "Start empty": a restored device enters as soon as its authority is installed from the
//! verified history, and no backup of its empty account ever replaces the richer copy a trusted
//! friend holds.
use super::{PASSWORD, account, bounded, now_ms, preferences, root};
use crate::service_test_support::CurrentService;
use crate::{AccountRestoreOutcome, AccountRestorePhase, HubApp, InitialVaultProtector};
use hub_core::{account_backup_buddy::BackupTrustUnsigned, ids::AccountId, wire::WireVersion};
use hub_crypto::{OsEntropy, VaultPassword};
use hub_net::EndpointMode;
use std::{sync::Arc, time::Duration};

/// A restore that waited for friends would take at least this long after the mailbox answered
/// (`words::FRIEND_HISTORY_GRACE`); "Start empty" does not wait for it.
const FRIEND_HISTORY_GRACE: Duration = Duration::from_secs(20);

struct StartedEmpty {
    owner: Arc<HubApp>,
    _owner_dir: tempfile::TempDir,
    restored: Arc<HubApp>,
    _restored_dir: tempfile::TempDir,
    account: AccountId,
}

/// The old device publishes its account to the mailbox and goes offline; a new device restores
/// from its recovery words with "Start empty" chosen, and reaches Ready without waiting for
/// friends' histories or backup copies.
async fn start_empty_restore(service: &CurrentService) -> StartedEmpty {
    let (owner, owner_dir) = account();
    let account = owner
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let words = root(&owner).backup_words();
    let node = owner
        .unlock_local_device_password(&VaultPassword::new(PASSWORD), now_ms())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.bootstrap(&owner, &node, &root(&owner)).await;
    owner.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;

    let restored_dir = tempfile::tempdir().unwrap();
    let restored = Arc::new(HubApp::open(Some(restored_dir.path())).unwrap());
    service.configure(&restored);
    let AccountRestoreOutcome::Pending(_) = restored
        .import_account(
            &words,
            InitialVaultProtector::Password(&VaultPassword::new(PASSWORD)),
        )
        .unwrap()
    else {
        panic!("a words restore starts pending");
    };
    restored.start_account_restore_empty();
    let started = tokio::time::Instant::now();
    let runtime = crate::AccountRestoreRuntime::start_with_password(
        Arc::clone(&restored),
        EndpointMode::LocalOnly,
        VaultPassword::new(PASSWORD),
        now_ms(),
    )
    .await
    .unwrap();
    let mut progress = runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(90), async {
        while progress.borrow().phase != AccountRestorePhase::Ready {
            progress.changed().await.unwrap();
        }
    })
    .await
    .unwrap_or_else(|_| panic!("restore stuck: {:?}", runtime.status()));
    assert!(
        started.elapsed() < FRIEND_HISTORY_GRACE,
        "start empty waited for friends: {:?}",
        started.elapsed()
    );
    bounded(runtime.shutdown()).await.unwrap();
    let identity = restored.activate_local_account().unwrap().unwrap();
    assert_eq!(identity.account_id(), account);
    // The search does not hold the person, but keeps looking and holds the backups back.
    assert!(matches!(
        restored.restore_backup_search_status(),
        Some(crate::RestoreBackupSearchStatus::Searching {
            foreground: false,
            ..
        })
    ));
    assert!(restored.backups_held_back_for_restore());
    StartedEmpty {
        owner,
        _owner_dir: owner_dir,
        restored,
        _restored_dir: restored_dir,
        account,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_empty_never_replaces_a_trusted_friends_richer_copy() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let (owner, restored, owner_account) = (&fixture.owner, &fixture.restored, fixture.account);

    // A trusted friend holds the old device's backup.
    let (friend, _friend_dir) = account();
    let friend_account = friend
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    for (signer, grantor, grantee) in [
        (root(owner), owner_account, friend_account),
        (root(&friend), friend_account, owner_account),
    ] {
        let statement = signer
            .root()
            .sign_backup_trust(BackupTrustUnsigned {
                version: WireVersion::new(),
                grantor,
                grantee,
                sequence: 1,
                granted: true,
                ext: Default::default(),
            })
            .unwrap();
        friend
            .store()
            .backup_buddies()
            .record_trust(friend_account, &statement)
            .unwrap();
    }
    let full = owner
        .export_account_state(Some(&root(owner)), preferences(), &mut OsEntropy)
        .unwrap();
    friend
        .store()
        .backup_buddies()
        .hold(friend_account, owner_account, full.bytes(), now_ms())
        .unwrap();

    // The empty device hands nothing out while its restore search looks for that copy (the
    // refusal comes before the file is looked at). Its backup production does not seal then.
    assert!(matches!(
        restored.keep_own_backup_for_buddies(full.bytes(), now_ms()),
        Err(super::BackupBuddyError::RestoreSearchOpen)
    ));
    let empty = restored
        .export_account_state(Some(&root(restored)), preferences(), &mut OsEntropy)
        .unwrap();
    // Even handed over, its copy is no fresh start and does not build on the friend's: the
    // friend keeps the richer one.
    let verified =
        hub_crypto::account_backup::verify_account_backup(empty.bytes(), owner_account).unwrap();
    assert!(verified.envelope().unsigned.ext.fresh_start.is_none());
    assert!(
        friend
            .store()
            .backup_buddies()
            .hold(friend_account, owner_account, empty.bytes(), now_ms())
            .is_err()
    );
    assert_eq!(
        friend
            .store()
            .backup_buddies()
            .held_file(owner_account)
            .unwrap()
            .unwrap()
            .1,
        full.bytes()
    );
    service.shutdown().await;
}

/// HUNT-recovery-1: a restored, still empty device ends its own hold-back with one export of
/// its own (a file export runs while the search is open), because sealing records the
/// device's own copy as `adopted_floor`. Its later backups then name its own empty chain as
/// `based_on`, and once that chain's counter passes the friend's copy, `may_replace` (an
/// ordering, not an ancestry check) lets the empty account replace the friend's richer copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "HUNT-recovery-1: an empty restored device's own export chain overtakes and replaces a friend's richer backup copy"]
async fn hunt_recovery_1_empty_restored_chain_never_replaces_the_richer_copy() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let (owner, restored, owner_account) = (&fixture.owner, &fixture.restored, fixture.account);
    let (friend, _friend_dir) = account();
    let friend_account = friend
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    for (signer, grantor, grantee) in [
        (root(owner), owner_account, friend_account),
        (root(&friend), friend_account, owner_account),
    ] {
        let statement = signer
            .root()
            .sign_backup_trust(BackupTrustUnsigned {
                version: WireVersion::new(),
                grantor,
                grantee,
                sequence: 1,
                granted: true,
                ext: Default::default(),
            })
            .unwrap();
        friend
            .store()
            .backup_buddies()
            .record_trust(friend_account, &statement)
            .unwrap();
    }
    // The old device has backed up a few times: its newest copy has counter 3.
    let mut full = None;
    for _ in 0..3 {
        full = Some(
            owner
                .export_account_state(Some(&root(owner)), preferences(), &mut OsEntropy)
                .unwrap(),
        );
    }
    let full = full.unwrap();
    friend
        .store()
        .backup_buddies()
        .hold(friend_account, owner_account, full.bytes(), now_ms())
        .unwrap();

    assert!(restored.backups_held_back_for_restore());
    // One export of the empty account (the person saves a backup file).
    let mut empty = vec![
        restored
            .export_account_state(Some(&root(restored)), preferences(), &mut OsEntropy)
            .unwrap(),
    ];
    let held_back_after_one_export = restored.backups_held_back_for_restore();
    eprintln!("held back after one own export: {held_back_after_one_export}");
    // Later scheduled backups (or the same after the 7-day window): each is offered.
    for _ in 0..5 {
        empty.push(
            restored
                .export_account_state(Some(&root(restored)), preferences(), &mut OsEntropy)
                .unwrap(),
        );
    }
    for copy in &empty {
        let _ = friend.store().backup_buddies().hold(
            friend_account,
            owner_account,
            copy.bytes(),
            now_ms(),
        );
    }
    assert_eq!(
        friend
            .store()
            .backup_buddies()
            .held_file(owner_account)
            .unwrap()
            .unwrap()
            .1,
        full.bytes(),
        "the empty restored account's backup replaced the friend's richer copy"
    );
    assert!(
        held_back_after_one_export,
        "one own export ended the hold-back of a still empty restored device"
    );
    service.shutdown().await;
}

/// HUNT-recovery-3: the hold-back of a still empty restored device rests only on the side file
/// `restore-backup-search.bin` (written outside the store, its write failure only logged). A
/// lost or unreadable file reads as a closed search, so the empty account's backups go out
/// at once and, through HUNT-recovery-1, end up replacing the friends' richer copies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "HUNT-recovery-3: an unreadable restore-backup-search.bin ends the empty restored device's backup hold-back"]
async fn hunt_recovery_3_unreadable_search_file_keeps_backups_held_back() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let restored = &fixture.restored;
    assert!(restored.backups_held_back_for_restore());
    let search = restored
        .store()
        .data_dir()
        .join("restore-backup-search.bin");
    std::fs::write(&search, b"torn").unwrap();
    assert!(
        restored.backups_held_back_for_restore(),
        "an unreadable search file let the empty restored account hand out backups"
    );
    service.shutdown().await;
}
