//! #179 "Start empty": a restored device enters as soon as its authority is installed from the
//! verified history, and no backup of its empty account ever displaces the richer copy a
//! trusted friend holds: it takes the friend's second slot (A5).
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
    // The search does not hold the person, but keeps looking.
    assert!(matches!(
        restored.restore_backup_search_status(),
        Some(crate::RestoreBackupSearchStatus::Searching {
            foreground: false,
            ..
        })
    ));
    StartedEmpty {
        owner,
        _owner_dir: owner_dir,
        restored,
        _restored_dir: restored_dir,
        account,
    }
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
    /// Offers each of `copies` as the restored device would, then returns the files the friend
    /// holds: the chained copy and the other one.
    fn offer_all(
        &self,
        owner_account: AccountId,
        copies: &[Vec<u8>],
    ) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        for (index, copy) in copies.iter().enumerate() {
            let result = self.friend.store().backup_buddies().hold(
                self.account,
                owner_account,
                copy,
                now_ms(),
            );
            if index == 0 {
                assert_eq!(result.unwrap(), hub_store::HoldOutcome::Installed);
            } else {
                assert!(matches!(
                    result,
                    Err(hub_store::BackupBuddyStoreError::Conflict)
                ));
            }
        }
        let held = self
            .friend
            .store()
            .backup_buddies()
            .held_files(owner_account)
            .unwrap();
        (
            held.chained.map(|(_, file)| file),
            held.other.map(|(_, file)| file),
        )
    }
}

fn seal(app: &HubApp) -> Vec<u8> {
    app.export_account_state(Some(&root(app)), preferences(), &mut OsEntropy)
        .unwrap()
        .bytes()
        .to_vec()
}

/// A5: a restored, still empty device hands out its backups at once, and however far its own
/// chain runs, none of its copies displaces the richer copy a trusted friend holds: each builds
/// on nothing. The first takes the second slot. None can prove it continues that copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_partial_baseline_never_displaces_a_rich_copy() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let (owner, restored, owner_account) = (&fixture.owner, &fixture.restored, fixture.account);
    let holder = friend_with_copy(owner, owner_account);

    let first = seal(restored);
    restored
        .keep_own_backup_for_buddies(&first, now_ms())
        .unwrap();
    let verified =
        hub_crypto::account_backup::verify_account_backup(&first, owner_account).unwrap();
    assert!(verified.envelope().unsigned.ext.fresh_start.is_none());
    assert!(verified.envelope().unsigned.ext.based_on.is_none());
    let mut empty = vec![first];
    for _ in 0..5 {
        empty.push(seal(restored));
    }
    let (chained, other) = holder.offer_all(owner_account, &empty);
    assert_eq!(
        chained.as_deref(),
        Some(holder.full.as_slice()),
        "the empty restored account's backup displaced the friend's richer copy"
    );
    assert_eq!(other.as_deref(), empty.first().map(Vec::as_slice));
    service.shutdown().await;
}

/// The person's own backup file, saved on a restored device that adopted nothing, imports on
/// that device through the plain file import.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_persons_own_file_from_a_restored_device_imports() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let (restored, owner_account) = (&fixture.restored, fixture.account);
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
    let file = seal(restored);
    let adopted = restored
        .adopt_account_backup(Some(&root(restored)), &file)
        .unwrap();
    assert_eq!(adopted.owner, owner_account);
    service.shutdown().await;
}
