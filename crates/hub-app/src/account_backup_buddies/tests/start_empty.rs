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

fn friend_with_copy(
    owner: &Arc<HubApp>,
    owner_account: AccountId,
    existing: bool,
) -> FriendWithCopy {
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
    for _ in 0..if existing { 3 } else { 0 } {
        full = owner
            .export_account_state(Some(&root(owner)), preferences(), &mut OsEntropy)
            .unwrap()
            .bytes()
            .to_vec();
    }
    if existing {
        friend
            .store()
            .backup_buddies()
            .hold(account, owner_account, &full, now_ms())
            .unwrap();
    }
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
            assert_eq!(
                result.unwrap_or_else(|e| panic!("offer {index}: {e}")),
                hub_store::HoldOutcome::Installed
            );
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fxar_unreadable_nine_leaves_eight_on_the_second_ask() {
    ask_for_two_versions(false, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fxar_conflicting_nine_does_not_hide_eight() {
    ask_for_two_versions(true, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fxar_only_an_isolated_answer_reports_no_copy() {
    ask_for_two_versions(true, false).await;
}

async fn ask_for_two_versions(conflict: bool, include_eight: bool) {
    use crate::{RestoreBackupAction, RestoreBackupAskOutcome, RestoreBackupSearchStatus};
    use hub_core::{
        account_backup::AccountBackupVersion, account_state_export::ACCOUNT_STATE_EXPORT_SCHEMA,
        ids::DeviceId,
    };
    let (owner, _dir) = account();
    let local = root(&owner).root().account_id();
    let signer = root(&owner);
    let body = signer.open_account_backup(&seal(&owner)).unwrap();
    let make = |counter, bytes: &[u8]| {
        signer
            .seal_account_backup(
                AccountBackupVersion {
                    counter,
                    author_device_id: DeviceId::from_bytes([91; 32]),
                },
                ACCOUNT_STATE_EXPORT_SCHEMA,
                bytes,
                &mut OsEntropy,
            )
            .unwrap()
    };
    let nine = make(
        9,
        if conflict {
            &body
        } else {
            b"unreadable signed state"
        },
    );
    let eight = make(8, &body);
    let nine_key = hub_store::RestoreCopyKey::verify(local, &nine).unwrap();
    let eight_key = hub_store::RestoreCopyKey::verify(local, &eight).unwrap();
    let holder = friend_with_copy(&owner, local, false);
    holder.offer_all(local, std::slice::from_ref(&nine));
    if include_eight {
        holder.offer_all(local, std::slice::from_ref(&eight));
    }
    let server = bounded(super::BuddyServer::start(holder.friend.clone())).await;
    let (app, _target_dir) = super::fresh_sibling(&owner);
    let target = bounded(super::BuddyServer::start(app.clone())).await;
    assert!(app.open_restore_backup_search(now_ms()));
    app.replace_app_password_open_root(Some(root(&app)));
    let ask = || {
        app.retry_from_holder_for_test(
            target.node.endpoint(),
            holder.account,
            server.node.endpoint().addr(),
        )
    };
    if conflict {
        let known = make(9, &body);
        let verified = hub_crypto::account_backup::verify_account_backup(&known, local).unwrap();
        app.store()
            .own_account_backup_versions()
            .observe_signed_floor(local, &verified)
            .unwrap();
    } else {
        assert_eq!(bounded(ask()).await, RestoreBackupAskOutcome::Unreachable);
        assert!(
            app.account_restore
                .search
                .is_unusable(&nine_key.ciphertext_hash)
        );
        assert!(app.pending_account_backup_adoption().unwrap().is_none());
        assert_eq!(
            app.store()
                .found_restore_copy(nine_key.ciphertext_hash)
                .unwrap(),
            Some(nine.clone())
        );
    }
    let answer = bounded(ask()).await;
    if conflict {
        assert!(
            app.store()
                .has_isolated_restore_copy(nine_key.ciphertext_hash, &nine)
                .unwrap()
        );
    }
    if include_eight {
        assert_eq!(answer, RestoreBackupAskOutcome::NeedsConfirm);
        assert!(
            matches!(app.restore_backup_search_status(), Some(RestoreBackupSearchStatus::ConfirmInstall {
            version: 8, preview: Some(_), holder_account: Some(id), newer_known: Some(9), ..
        }) if id == holder.account),
            "{:?}",
            app.restore_backup_search_status()
        );
        let Some(RestoreBackupAction::Review { key, token }) = app.restore_backup_action() else {
            panic!("missing review")
        };
        assert_eq!(key, eight_key);
        assert!(
            app.install_reviewed_restore_backup(&root(&app), token)
                .unwrap()
        );
        assert_eq!(app.installed_restore_backup().unwrap().key, eight_key);
    } else {
        assert_eq!(answer, RestoreBackupAskOutcome::NoCopy);
        assert!(app.pending_account_backup_adoption().unwrap().is_none());
    }
    bounded(target.shutdown()).await;
    bounded(server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fxa_after_skip_a_direct_ask_reviews_bobs_eight_instead_of_alices_five() {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let (owner, app, local) = (&fixture.owner, &fixture.restored, fixture.account);
    let alice = friend_with_copy(owner, local, false);
    let bob = friend_with_copy(owner, local, false);
    let a = bounded(super::BuddyServer::start(alice.friend.clone())).await;
    let b = bounded(super::BuddyServer::start(bob.friend.clone())).await;
    let target = app
        .unlock_local_device_password(&VaultPassword::new(PASSWORD), now_ms())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    crate::friend_test_support::know_peer(app, &alice.friend);
    crate::friend_test_support::know_peer(app, &bob.friend);
    let mut copies = (0..8).map(|_| seal(owner));
    let five = copies.nth(4).unwrap();
    let eight = copies.nth(2).unwrap();
    let five_key = hub_store::RestoreCopyKey::verify(local, &five).unwrap();
    let eight_key = hub_store::RestoreCopyKey::verify(local, &eight).unwrap();
    assert_eq!(
        (five_key.version.counter, eight_key.version.counter),
        (5, 8)
    );
    alice.offer_all(local, &[five]);
    bob.offer_all(local, &[eight]);
    assert!(app.skip_restore_backup_search());
    app.replace_app_password_open_root(Some(root(app)));
    let mut previous = None;
    for (holder, expected) in [(alice.account, five_key), (bob.account, eight_key)] {
        assert_eq!(
            bounded(app.ask_friend_for_restore_backup(target.endpoint(), holder, None)).await,
            crate::RestoreBackupAskOutcome::NeedsConfirm
        );
        let Some(crate::RestoreBackupSearchStatus::ConfirmInstall {
            holder_account,
            version,
            review_token: Some(token),
            preview: Some(_),
            ..
        }) = app.restore_backup_search_status()
        else {
            panic!(
                "missing direct preview: {:?}",
                app.restore_backup_search_status()
            );
        };
        assert_eq!(holder_account, Some(holder));
        assert_eq!(version, expected.version.counter);
        assert_eq!(
            app.restore_backup_action(),
            Some(crate::RestoreBackupAction::Review {
                key: expected,
                token
            })
        );
        if let Some(old) = previous {
            assert!(!app.restore_backup_review_current(old));
            assert!(
                app.store()
                    .found_restore_copy(five_key.ciphertext_hash)
                    .unwrap()
                    .is_some()
            );
        }
        previous = Some(token);
    }
    assert!(
        app.install_reviewed_restore_backup(&root(app), previous.unwrap())
            .unwrap()
    );
    assert_eq!(app.installed_restore_backup().unwrap().key, eight_key);
    target.shutdown().await;
    bounded(b.shutdown()).await;
    bounded(a.shutdown()).await;
    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fxa_request_retries_the_secondary_space_when_its_manifest_arrives() {
    retry_secondary_space(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fxa_a_complete_slot_does_not_mask_an_incomplete_second_answer() {
    retry_secondary_space(true).await;
}

async fn retry_secondary_space(include_primary: bool) {
    let (owner, _dir) = account();
    let source = bounded(super::BuddyServer::start(owner.clone())).await;
    let local = source.account();
    let room = owner
        .scoped_rooms()
        .create_space(source.node.signing_device(), "Waiting", now_ms())
        .unwrap()
        .room_id;
    assert_eq!(
        owner
            .scoped_rooms()
            .reconcile_space_directory_for_test(source.node.signing_device(), now_ms()),
        1
    );
    let secondary = seal(&owner);
    let key = hub_store::RestoreCopyKey::verify(local, &secondary).unwrap();
    let friend = friend_with_copy(&owner, local, false);
    friend.offer_all(local, std::slice::from_ref(&secondary));
    let holder = bounded(super::BuddyServer::start(friend.friend.clone())).await;

    // The new device initially knows the intermediate and current manifests only.
    let (middle, _middle_dir) = super::fresh_sibling(&owner);
    let (app, _app_dir) = super::fresh_sibling(&middle);
    let target = bounded(super::BuddyServer::start(app.clone())).await;
    let _ = seal(&middle);
    let primary = seal(&middle);
    if include_primary {
        friend.offer_all(local, std::slice::from_ref(&primary));
    }
    assert!(app.open_restore_backup_search(now_ms()));
    app.offer_retrieved_backup_for_restore(&primary).unwrap();
    app.offer_retrieved_backup_for_restore(&secondary).unwrap();
    assert!(app.apply_search_candidate_for_test(&root(&app)).unwrap());
    let installed = app.installed_restore_backup().unwrap();
    assert!(app.finish_installed_restore_backup(installed.key).unwrap());
    let branch = || {
        app.store()
            .account_backup_adoptions()
            .restore_branch(key)
            .unwrap()
            .unwrap()
    };
    let listed = || {
        crate::scoped_room::local_space_directory(&app)
            .unwrap()
            .entries()
            .iter()
            .any(|entry| entry.room_id == room)
    };
    assert!(!listed());
    assert_eq!(branch(), hub_store::RestoreBranchState::Incomplete);
    assert_eq!(
        app.store()
            .found_restore_copy(key.ciphertext_hash)
            .unwrap()
            .as_ref(),
        Some(&secondary)
    );
    app.replace_app_password_open_root(Some(root(&app)));
    let request = || {
        app.retry_from_holder_for_test(
            target.node.endpoint(),
            friend.account,
            holder.node.endpoint().addr(),
        )
    };
    assert_eq!(
        bounded(request()).await,
        crate::RestoreBackupAskOutcome::Incomplete
    );
    assert_eq!(branch(), hub_store::RestoreBranchState::Incomplete);
    assert!(
        matches!(app.restore_backup_search_status(), Some(crate::RestoreBackupSearchStatus::Installed { records_left, .. }) if records_left > 0)
    );
    assert_eq!(
        app.store()
            .found_restore_copy(key.ciphertext_hash)
            .unwrap()
            .as_ref(),
        Some(&secondary)
    );
    super::restore::install_derived_manifest_history(&app, local);
    let result = bounded(request()).await;
    assert_eq!(result, crate::RestoreBackupAskOutcome::Installed);
    assert!(
        listed(),
        "the successful fresh request must admit the Space"
    );
    assert_eq!(branch(), hub_store::RestoreBranchState::Complete);
    assert!(
        app.store()
            .found_restore_copy(key.ciphertext_hash)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        app.store()
            .account_backup_adoptions()
            .installed_restore(local)
            .unwrap(),
        Some(installed)
    );
    assert!(
        app.installed_restore_backup().is_none(),
        "no second settings delivery"
    );
    bounded(target.shutdown()).await;
    bounded(holder.shutdown()).await;
    bounded(source.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_partial_baseline_never_displaces_a_rich_copy() {
    repeated_restored_backups(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fxa_start_empty_keeps_updating_a_new_holder_after_expiry() {
    repeated_restored_backups(false).await;
}

async fn repeated_restored_backups(existing: bool) {
    let service = CurrentService::new(None).await;
    let fixture = bounded(start_empty_restore(&service)).await;
    let owner_account = fixture.account;
    let holder = friend_with_copy(&fixture.owner, owner_account, existing);
    let restored = &fixture.restored;

    let first = seal(restored);
    restored
        .keep_own_backup_for_buddies(&first, now_ms())
        .unwrap();
    let verified =
        hub_crypto::account_backup::verify_account_backup(&first, owner_account).unwrap();
    assert!(verified.envelope().unsigned.ext.fresh_start.is_none());
    assert!(verified.envelope().unsigned.ext.based_on.is_none());
    let mut window = restored
        .store()
        .restore_backup_search_window()
        .unwrap()
        .unwrap();
    window.until_ms = now_ms() - 1;
    restored
        .store()
        .write_restore_backup_search_window(window)
        .unwrap();
    // A newer observed version must not become this device's predecessor.
    if existing {
        restored
            .offer_retrieved_backup_for_restore(&holder.full)
            .unwrap();
    }
    drop(fixture.restored);
    let reopened = HubApp::open(Some(fixture._restored_dir.path())).unwrap();
    let restored = &reopened;
    let mut copies = vec![first];
    for theme in ["light", "dark", "light", "dark", "light"] {
        let mut settings = preferences();
        settings.theme = hub_core::bounded::BoundedString::new(theme.to_owned()).unwrap();
        copies.push(
            restored
                .export_account_state(Some(&root(restored)), settings, &mut OsEntropy)
                .unwrap()
                .bytes()
                .to_vec(),
        );
    }
    let (chained, other) = holder.offer_all(owner_account, &copies);
    for pair in copies.windows(2) {
        let previous = hub_store::RestoreCopyKey::verify(owner_account, &pair[0]).unwrap();
        let next =
            hub_crypto::account_backup::verify_account_backup(&pair[1], owner_account).unwrap();
        assert_eq!(
            next.envelope().unsigned.ext.based_on,
            Some(previous.version)
        );
        assert!(next.envelope().unsigned.ext.fresh_start.is_none());
    }
    let latest = copies.last().map(Vec::as_slice);
    if existing {
        assert_eq!(chained.as_deref(), Some(holder.full.as_slice()));
        assert_eq!(other.as_deref(), latest);
    } else {
        assert_eq!(chained.as_deref(), latest);
        assert!(other.is_none());
    }
    assert_eq!(
        restored
            .store()
            .own_account_backup_versions()
            .state(owner_account)
            .unwrap()
            .adopted_floor,
        None
    );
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
