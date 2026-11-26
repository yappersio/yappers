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

/// A trusted friend of `owner_account` holding the old device's newest backup, sealed after a
/// few earlier ones (counter 3).
struct FriendWithCopy {
    friend: Arc<HubApp>,
    _dir: tempfile::TempDir,
    account: AccountId,
    full: Vec<u8>,
}

fn friend_with_copy(owner: &Arc<HubApp>, owner_account: AccountId) -> FriendWithCopy {
    let (friend, dir) = account();
    let account = friend
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    for (signer, grantor, grantee) in [
        (root(owner), owner_account, account),
        (root(&friend), account, owner_account),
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
            .record_trust(account, &statement)
            .unwrap();
    }
    let mut full = Vec::new();
    for _ in 0..3 {
        full = owner
            .export_account_state(Some(&root(owner)), preferences(), &mut OsEntropy)
            .unwrap()
            .bytes()
            .to_vec();
    }
    friend
        .store()
        .backup_buddies()
        .hold(account, owner_account, &full, now_ms())
        .unwrap();
    FriendWithCopy {
        friend,
        _dir: dir,
        account,
        full,
    }
}

impl FriendWithCopy {
    /// Offers each of `copies` as the restored device would, then returns what the friend holds.
    fn offer_all(&self, owner_account: AccountId, copies: &[Vec<u8>]) -> Vec<u8> {
        for copy in copies {
            let _ = self.friend.store().backup_buddies().hold(
                self.account,
                owner_account,
                copy,
                now_ms(),
            );
        }
        self.friend
            .store()
            .backup_buddies()
            .held_file(owner_account)
            .unwrap()
            .unwrap()
            .1
    }
}

fn seal(app: &HubApp) -> Vec<u8> {
    app.export_account_state(Some(&root(app)), preferences(), &mut OsEntropy)
        .unwrap()
        .bytes()
        .to_vec()
}

/// HUNT-recovery-1: a restored, still empty device's own seals (a backup file saved while the
/// search is open, or scheduled backups after it) make no lineage: one own export does not end
/// the hold-back, and however far its counter runs, none of its copies replaces the richer copy
/// a trusted friend holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hunt_recovery_1_empty_restored_chain_never_replaces_the_richer_copy() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let (owner, restored, owner_account) = (&fixture.owner, &fixture.restored, fixture.account);
    let holder = friend_with_copy(owner, owner_account);

    assert!(restored.backups_held_back_for_restore());
    let mut empty = vec![seal(restored)];
    assert!(
        restored.backups_held_back_for_restore(),
        "one own export ended the hold-back of a still empty restored device"
    );
    for _ in 0..5 {
        empty.push(seal(restored));
    }
    assert!(
        holder.offer_all(owner_account, &empty) == holder.full,
        "the empty restored account's backup replaced the friend's richer copy"
    );
    assert!(restored.backup_buddies_status().unwrap().old_backups_kept);
    service.shutdown().await;
}

/// A restore whose 7-day search closes without adopting anything and without "Skip backup"
/// still keeps its backups held back: its empty account must never seal a partial copy that a
/// buddy without an older copy would accept and a later restore would pick by version alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_expired_search_without_an_adoption_still_holds_backups_back() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let (owner, restored, owner_account) = (&fixture.owner, &fixture.restored, fixture.account);
    let holder = friend_with_copy(owner, owner_account);

    let mut window = restored
        .store()
        .restore_backup_search_window()
        .unwrap()
        .expect("the restore opened a search window");
    window.until_ms = now_ms().saturating_sub(1);
    restored
        .store()
        .write_restore_backup_search_window(window)
        .unwrap();
    assert!(
        restored.backups_held_back_for_restore(),
        "a closed search without an adoption let the empty restored account seal backups"
    );
    // Even a manual seal stays a no-lineage partial; the rich copy a buddy holds stays.
    let mut empty = Vec::new();
    for _ in 0..5 {
        empty.push(seal(restored));
    }
    let verified =
        hub_crypto::account_backup::verify_account_backup(&empty[4], owner_account).unwrap();
    assert!(
        verified
            .envelope()
            .unsigned
            .ext
            .restored_without_lineage
            .is_some(),
        "a no-lineage restored seal was not marked as a partial baseline"
    );
    assert_eq!(
        holder.offer_all(owner_account, &empty),
        holder.full,
        "the partial backup replaced the friend's richer copy"
    );
    // Even with no older copy held, a buddy refuses the marked partial baseline.
    assert!(
        holder
            .friend
            .store()
            .backup_buddies()
            .drop_held(owner_account)
            .unwrap()
    );
    assert!(matches!(
        holder.friend.store().backup_buddies().hold(
            holder.account,
            owner_account,
            &empty[4],
            now_ms()
        ),
        Err(hub_store::BackupBuddyStoreError::NotDescendant)
    ));
    // C3: the person's own explicit import of that file still restores it, as a merge that
    // only adds and leaves no adoption waiting.
    let adopted = restored
        .adopt_account_backup(Some(&root(restored)), &empty[4])
        .unwrap();
    assert_eq!(adopted.owner, owner_account);
    assert!(
        restored
            .pending_account_backup_adoption()
            .unwrap()
            .is_none(),
        "a merged partial file must not wait as an adoption"
    );
    service.shutdown().await;
}

/// HUNT-recovery-1 exit: "Start empty" can still back itself up. Only the person's explicit
/// choice to replace the earlier backup makes its copies a fresh start that a friend takes; it
/// also ends the search and the hold-back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_empty_replaces_the_old_copy_only_when_the_person_chooses() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let (owner, restored, owner_account) = (&fixture.owner, &fixture.restored, fixture.account);
    let holder = friend_with_copy(owner, owner_account);

    assert!(restored.replace_old_backups_with_fresh_start());
    assert!(!restored.backups_held_back_for_restore());
    assert!(!restored.backup_buddies_status().unwrap().old_backups_kept);
    assert!(matches!(
        restored.restore_backup_search_status(),
        Some(crate::RestoreBackupSearchStatus::Ended { installed: false })
    ));
    let first = seal(restored);
    let verified =
        hub_crypto::account_backup::verify_account_backup(&first, owner_account).unwrap();
    assert!(verified.envelope().unsigned.ext.fresh_start.is_some());
    // The fresh start is the lineage now: the next copy builds on it.
    let second = seal(restored);
    assert_eq!(
        holder.offer_all(owner_account, &[first, second.clone()]),
        second
    );
    // The account's origin device has no earlier backup to replace.
    assert!(!owner.replace_old_backups_with_fresh_start());
    service.shutdown().await;
}

/// HUNT-recovery-3: the hold-back of a still empty restored device does not rest on a readable
/// search window: a torn window row keeps the backups held back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hunt_recovery_3_unreadable_search_file_keeps_backups_held_back() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let restored = &fixture.restored;
    assert!(restored.backups_held_back_for_restore());
    restored
        .store()
        .write_raw_restore_backup_search_window(b"torn")
        .unwrap();
    assert!(
        restored.backups_held_back_for_restore(),
        "an unreadable search window let the empty restored account hand out backups"
    );
    service.shutdown().await;
}
