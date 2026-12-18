use super::*;
use crate::InitialVaultProtector;
use hub_core::{
    account_state_export::ExportPreferences,
    bounded::{BoundedString, BoundedVec},
    ids::IrohEndpointId,
};
use hub_crypto::{OsEntropy, VaultPassword, VaultRecordKind};
use hub_store::{BackupBuddyStoreError, VaultKey};
use std::{sync::Arc, time::Duration};

const PASSWORD: &str = "backup-buddy-test";

#[test]
fn off_003_waits_for_an_admitted_commit_and_refuses_late_work() {
    let (app, _dir) = account();
    let (entered, started) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let (written, finished) = std::sync::mpsc::channel();
    let timeout = Duration::from_secs(5);
    let token = app.friend_backup_transfer().unwrap();
    std::thread::scope(|scope| {
        let worker = app.clone();
        scope.spawn(move || {
            worker
                .with_friend_backup_exchange(|| {
                    entered.send(()).unwrap();
                    resume.recv_timeout(timeout).unwrap();
                })
                .unwrap()
        });
        started.recv_timeout(timeout).unwrap();
        let writer = app.clone();
        scope.spawn(move || {
            writer
                .set_friend_backup_policy(false, || {
                    written.send(()).unwrap();
                    Ok(())
                })
                .unwrap()
        });
        let deadline = std::time::Instant::now() + timeout;
        while !token.is_cancelled() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(token.is_cancelled());
        assert!(app.with_friend_backup_exchange(|| ()).is_none());
        assert!(finished.try_recv().is_err());
        release.send(()).unwrap();
        finished.recv_timeout(timeout).unwrap();
    });
    assert!(!app.friend_backup_exchange_enabled());
}

#[test]
fn off_003_policy_reads_and_cancellation_stay_live_during_io() {
    let (app, _dir) = account();
    let token = app.friend_backup_transfer().unwrap();
    app.with_friend_backup_exchange(|| {
        assert!(app.friend_backup_policy.try_lock().is_ok());
    })
    .unwrap();
    app.set_friend_backup_policy(false, || {
        assert!(app.friend_backup_policy.try_lock().is_ok());
        assert!(!app.friend_backup_exchange_enabled());
        assert!(token.is_cancelled());
        Ok(())
    })
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn off_003_withdrawal_loses_its_deadline_after_a_successful_exchange() {
    let (owner, _dir) = account();
    let (friend, _friend_dir) = account();
    let local = bounded(BuddyServer::start(owner.clone())).await;
    let remote = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &local, &friend, &remote).await;
    let signer = root(&owner);
    owner
        .set_backup_buddy(Some(&signer), remote.account(), true)
        .unwrap();
    owner.set_friend_backup_policy(false, || Ok(())).unwrap();
    owner
        .set_backup_buddy(Some(&signer), remote.account(), false)
        .unwrap();
    let mut schedule = std::collections::BTreeMap::new();
    for _ in 0..2 {
        assert!(
            bounded(runtime::meet_due_for_test(
                &owner,
                local.node.endpoint(),
                local.account(),
                &mut schedule
            ))
            .await
        );
        assert!(runtime::next_due(&schedule).is_none());
    }
    let trust = friend
        .store()
        .backup_buddies()
        .trust(remote.account(), local.account())
        .unwrap();
    assert!(!trust.peer.unwrap().unsigned.granted);
    bounded(remote.shutdown()).await;
    bounded(local.shutdown()).await;
}

#[test]
fn off_003_uncertain_persistence_cancels_transfers_and_preserves_withdrawals() {
    let (app, directory) = account();
    let transfer = app.friend_backup_transfer().unwrap();
    let path = directory.path().join("test-policy");
    let result = app.set_friend_backup_policy(false, || {
        std::fs::write(&path, b"off")?;
        Err(std::io::Error::other("directory sync failed"))
    });
    assert!(result.is_err());
    assert!(!app.friend_backup_exchange_enabled());
    assert!(transfer.is_cancelled());
    let peer = AccountId::from_bytes([42; 32]);
    let root = root(&app);
    let owner = root.root().account_id();
    app.set_backup_buddy(Some(&root), peer, false).unwrap();
    let status = app.backup_buddies_status().unwrap();
    let withdrawal = app.backup_meeting(owner, &status.buddies[0]).unwrap();
    let grant = root
        .root()
        .sign_backup_trust(BackupTrustUnsigned {
            version: WireVersion::new(),
            grantor: owner,
            grantee: peer,
            sequence: now_ms() + 1000,
            granted: true,
            ext: Default::default(),
        })
        .unwrap();
    app.record_backup_trust(owner, &grant).unwrap();
    assert!(withdrawal.is_cancelled());
    assert!(app.backup_meeting(owner, &status.buddies[0]).is_none());
    let updated = app.backup_buddies_status().unwrap();
    assert!(app.backup_meeting(owner, &updated.buddies[0]).is_none());
    assert!(
        app.with_friend_backup_exchange(|| panic!("late commit"))
            .is_none()
    );
}

#[test]
fn off_003_import_off_blocks_later_grant() {
    let (app, _directory) = account();
    let (friend, _friend_directory) = account();
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    let friend_root = root(&friend);
    let peer = friend_root.root().account_id();
    let sign = |granted| {
        friend_root
            .root()
            .sign_backup_trust(BackupTrustUnsigned {
                version: WireVersion::new(),
                grantor: peer,
                grantee: local,
                sequence: if granted { 1 } else { 2 },
                granted,
                ext: Default::default(),
            })
            .unwrap()
    };
    let grant = sign(true);
    let withdraw = sign(false);
    let exported = app
        .export_account_state(Some(&root(&app)), preferences(), &mut OsEntropy)
        .unwrap();
    let transfer = app.friend_backup_transfer().unwrap();
    app.set_friend_backup_policy(false, || Ok(())).unwrap();
    assert!(transfer.is_cancelled());
    assert!(
        app.keep_own_backup_for_buddies(exported.bytes(), now_ms())
            .is_err()
    );
    assert!(
        app.store()
            .backup_buddies()
            .held_file(local)
            .unwrap()
            .is_none()
    );
    assert!(app.with_friend_backup_exchange(|| ()).is_none());
    assert!(matches!(
        app.record_backup_trust_at(local, &grant, now_ms()),
        Err(BackupBuddyStoreError::NotTrusted)
    ));
    // A device catalog can still retain the signed grant as evidence.
    app.record_backup_trust(local, &grant).unwrap();
    assert!(!app.friend_backup_exchange_enabled());
    app.record_backup_trust_at(local, &withdraw, now_ms())
        .unwrap();
    let standing = app.store().backup_buddies().trust(local, peer).unwrap();
    assert_eq!(standing.peer, Some(withdraw));
    assert!(app.friend_backup_transfer().is_none());
}

fn preferences() -> ExportPreferences {
    ExportPreferences {
        language: BoundedString::new("en".to_owned()).unwrap(),
        theme: BoundedString::new("dark".to_owned()).unwrap(),
        requests_with_code: None,
        requests_from_spaces: None,
        protect_trusted_friends: None,
        nicknames: BoundedVec::new(Vec::new()).unwrap(),
        spaces: BoundedVec::new(Vec::new()).unwrap(),
        desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

pub(super) fn account() -> (Arc<HubApp>, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::Password(&VaultPassword::new(
        PASSWORD,
    )))
    .unwrap();
    (app, directory)
}

pub(super) fn root(app: &HubApp) -> RootVaultSession {
    let account = app.store().local_identity().unwrap().unwrap().account_id();
    app.store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account, VaultRecordKind::Root),
            &VaultPassword::new(PASSWORD),
            1000,
        )
        .unwrap()
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap()
}

pub(super) async fn bounded<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(60), future)
        .await
        .expect("backup buddy fixture deadline")
}

#[test]
fn trust_needs_the_unlocked_root_and_an_accepted_friend_but_revoking_never_does() {
    let (app, _directory) = account();
    let stranger = AccountId::from_bytes([7; 32]);
    assert!(matches!(
        app.set_backup_buddy(None, stranger, true),
        Err(BackupBuddyError::WaitingForUnlock)
    ));
    let root = root(&app);
    assert!(matches!(
        app.set_backup_buddy(Some(&root), stranger, true),
        Err(BackupBuddyError::NotAFriend)
    ));
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    assert!(matches!(
        app.set_backup_buddy(Some(&root), local, true),
        Err(BackupBuddyError::NotAFriend)
    ));
    app.set_backup_buddy(Some(&root), stranger, false).unwrap();
    let status = app.backup_buddies_status().unwrap();
    assert_eq!(status.buddies.len(), 1);
    assert!(!status.buddies[0].trusted && !status.buddies[0].trusts_back);
    // RS-8: the first statement takes the wall clock as its sequence, so a statement made
    // after a restore outranks any this account made before it.
    let standing = app.store().backup_buddies().trust(local, stranger).unwrap();
    let first = standing.own.unwrap().unsigned.sequence;
    assert!(first >= now_ms() - 60_000);
    app.set_backup_buddy(Some(&root), stranger, false).unwrap();
    let standing = app.store().backup_buddies().trust(local, stranger).unwrap();
    assert!(standing.own.unwrap().unsigned.sequence > first);
}

#[test]
fn the_backup_handed_out_only_moves_forward() {
    let (app, _directory) = account();
    let root = root(&app);
    let first = app
        .export_account_state(Some(&root), preferences(), &mut OsEntropy)
        .unwrap();
    let second = app
        .export_account_state(Some(&root), preferences(), &mut OsEntropy)
        .unwrap();
    assert_eq!(
        app.keep_own_backup_for_buddies(second.bytes(), 10).unwrap(),
        HoldOutcome::Installed
    );
    assert!(matches!(
        app.keep_own_backup_for_buddies(first.bytes(), 11),
        Err(BackupBuddyError::Buddies(BackupBuddyStoreError::Rollback))
    ));
    let own = app.backup_buddies_status().unwrap().own_backup.unwrap();
    assert_eq!(own.file_len as usize, second.bytes().len());
    assert_eq!(own.received_at_ms, 10);
}

pub(super) struct BuddyServer {
    pub(super) node: crate::LocalDeviceNode,
    router: hub_net::HubRouter,
}

impl BuddyServer {
    pub(super) async fn start(app: Arc<HubApp>) -> Self {
        Self::start_with_device_sync(app, |app, device| {
            crate::sync::DeviceSyncHandler::new(
                app,
                device,
                crate::sync::DeviceSyncRuntimeConfig::production(),
            )
        })
        .await
    }

    pub(super) async fn start_with_device_sync<H>(
        app: Arc<HubApp>,
        build_device_sync: impl FnOnce(Arc<HubApp>, Arc<hub_crypto::DeviceKeyBundle>) -> H,
    ) -> Self
    where
        H: hub_net::HubProtocolHandler,
    {
        let node = app
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), now_ms())
            .unwrap()
            .bind(hub_net::EndpointMode::LocalOnly)
            .await
            .unwrap();
        let root = root(&app);
        let mnemonic = hub_crypto::AccountMnemonic::import(&root.backup_words()).unwrap();
        let authority = app
            .current_manifest_authority(node.identity().account_id())
            .unwrap();
        crate::friend_test_support::install_local(
            &app,
            &mnemonic,
            node.signing_device(),
            authority.operations(),
        );
        node.prepare_local_hub_card(&app, now_ms()).unwrap();
        let identity = node.identity();
        let device = node.shared_signing_device();
        let authority = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let catalog = crate::DeviceCatalogIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            authority.manifest().clone(),
        )
        .unwrap();
        let governance = crate::PeerGovernanceIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            authority.manifest().clone(),
        )
        .unwrap();
        let request = crate::FriendRequestIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&device),
            authority.clone(),
        )
        .unwrap();
        let packet =
            crate::FriendPacketIngress::new_with_authority(Arc::clone(&app), device, authority)
                .unwrap();
        let device_sync = build_device_sync(Arc::clone(&app), node.shared_signing_device());
        let router = hub_net::HubRouterBuilder::new(node.endpoint().clone())
            .accept_handler(hub_net::HubProtocol::DeviceSync, device_sync)
            .unwrap()
            .accept_handler(
                hub_net::HubProtocol::AccountBackup,
                BackupBuddyHandler::new(
                    Arc::clone(&app),
                    identity.account_id(),
                    identity.iroh_endpoint_id(),
                    node.shared_signing_device(),
                ),
            )
            .unwrap()
            .accept_handler(
                hub_net::HubProtocol::FriendRequest,
                hub_net::FriendRequestHandler::new(request),
            )
            .unwrap()
            .accept_handler(
                hub_net::HubProtocol::FriendPacket,
                hub_net::FriendPacketHandler::new(packet),
            )
            .unwrap()
            .accept_handler(
                hub_net::HubProtocol::DeviceCatalog,
                hub_net::DeviceCatalogHandler::new(catalog),
            )
            .unwrap()
            .accept_handler(
                hub_net::HubProtocol::PeerGovernance,
                hub_net::PeerGovernanceHandler::new(governance),
            )
            .unwrap()
            .spawn()
            .unwrap();
        Self { node, router }
    }

    pub(super) fn account(&self) -> AccountId {
        self.node.identity().account_id()
    }

    pub(super) async fn shutdown(self) {
        self.router.shutdown().await.unwrap();
        self.node.shutdown().await;
    }
}

pub(super) async fn befriend(
    owner: &HubApp,
    owner_server: &BuddyServer,
    friend: &HubApp,
    friend_server: &BuddyServer,
) {
    crate::friend_test_support::know_peer(owner, friend);
    crate::friend_test_support::know_peer(friend, owner);
    let card = friend
        .prepared_local_hub_card(now_ms())
        .unwrap()
        .unwrap()
        .card()
        .clone();
    let now = now_ms();
    let request = owner
        .friend_authoring()
        .request(
            owner_server.node.shared_signing_device(),
            owner
                .current_manifest_authority(owner_server.account())
                .unwrap(),
            owner.prepared_local_hub_card(now).unwrap().unwrap().card(),
            &card,
            hub_core::friend::FriendDisplayName::new("Backup owner".to_owned()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    bounded(hub_net::FriendRequestClient::new().send_request(
        owner_server.node.endpoint(),
        friend_server.node.endpoint().addr(),
        &request.request,
    ))
    .await
    .unwrap();
    crate::friend_test_support::admit_request(
        friend,
        friend_server.node.signing_device(),
        &request.request,
        owner
            .current_manifest_authority(owner_server.account())
            .unwrap()
            .operations(),
        now + 1,
    )
    .unwrap();
    let accepted = friend
        .friend_authoring()
        .accept(
            friend_server.node.shared_signing_device(),
            friend
                .current_manifest_authority(friend_server.account())
                .unwrap(),
            &card,
            owner_server.account(),
            request.request_id,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let receipt = bounded(hub_net::FriendRequestClient::new().send(
        friend_server.node.endpoint(),
        owner_server.node.endpoint().addr(),
        &hub_net::FriendControlBody::decision(accepted.decision),
        &accepted.authority_plan,
    ))
    .await
    .unwrap();
    friend
        .deliveries()
        .apply_receipt_exchange(&receipt, now_ms())
        .unwrap();
}

/// HUNT-sync-backup-6: the holder reports the sequence it holds, the owner re-signs above it
/// once under its open root, and the revocation lands even though the owner's clock is behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_clock_revocation_is_renewed_above_the_holders_sequence() {
    use hub_core::account_backup_buddy::BackupTrustUnsigned;

    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let friend_account = friend_server.account();
    let owner_root = root(&owner);
    let friend_root = root(&friend);
    owner
        .set_backup_buddy(Some(&owner_root), friend_account, true)
        .unwrap();
    friend
        .set_backup_buddy(Some(&friend_root), local, true)
        .unwrap();

    // The holder already has an owner grant from a clock that ran slightly ahead.
    let high = now_ms() + 60 * 1_000;
    let future_grant = owner_root
        .root()
        .sign_backup_trust(BackupTrustUnsigned {
            version: hub_core::wire::WireVersion::new(),
            grantor: local,
            grantee: friend_account,
            sequence: high,
            granted: true,
            ext: Default::default(),
        })
        .unwrap();
    friend
        .store()
        .backup_buddies()
        .record_trust_at(friend_account, &future_grant, now_ms())
        .unwrap();

    // The owner's clock is now behind that grant, so its plain revocation is stale.
    owner
        .set_backup_buddy(Some(&owner_root), friend_account, false)
        .unwrap();
    owner.replace_app_password_open_root(Some(root(&owner)));
    bounded(protocol::meet(
        &owner,
        owner_server.node.endpoint(),
        friend_account,
        now_ms(),
    ))
    .await
    .unwrap();

    let standing = friend
        .store()
        .backup_buddies()
        .trust(friend_account, local)
        .unwrap();
    let held = standing
        .peer
        .expect("the holder keeps the owner's statement");
    assert!(!held.unsigned.granted, "the renewal carried the revocation");
    assert!(
        held.unsigned.sequence > high,
        "the owner re-signed above the sequence the holder reported"
    );
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// HIGH: a grant from a clock an hour ahead is refused when it arrives, so the owner's later
/// revocation is recorded at once and the pair never freezes. The grant is signed at one time
/// and offered at another, so this exercises two clocks end to end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_far_future_grant_never_freezes_a_revocation() {
    use hub_core::account_backup_buddy::BackupTrustUnsigned;

    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let friend_account = friend_server.account();
    let owner_root = root(&owner);
    let friend_root = root(&friend);
    owner
        .set_backup_buddy(Some(&owner_root), friend_account, true)
        .unwrap();
    friend
        .set_backup_buddy(Some(&friend_root), local, true)
        .unwrap();
    // Exchange the standing grants once, so the holder has the owner's statement to compare.
    owner.replace_app_password_open_root(Some(root(&owner)));
    bounded(protocol::meet(
        &owner,
        owner_server.node.endpoint(),
        friend_account,
        now_ms(),
    ))
    .await
    .unwrap();
    let held_before = friend
        .store()
        .backup_buddies()
        .trust(friend_account, local)
        .unwrap()
        .peer
        .unwrap()
        .unsigned
        .sequence;

    // The owner's clock an hour ahead signs a grant the holder receives now.
    let future_grant = owner_root
        .root()
        .sign_backup_trust(BackupTrustUnsigned {
            version: hub_core::wire::WireVersion::new(),
            grantor: local,
            grantee: friend_account,
            sequence: now_ms() + 60 * 60 * 1_000,
            granted: true,
            ext: Default::default(),
        })
        .unwrap();
    assert_eq!(
        friend
            .store()
            .backup_buddies()
            .record_trust_at(friend_account, &future_grant, now_ms())
            .unwrap(),
        hub_store::BackupTrustRecordOutcome::Stale {
            held_sequence: held_before
        },
        "a far-future grant is refused, not stored"
    );

    // The owner revokes; the holder records it without any renewal.
    owner
        .set_backup_buddy(Some(&owner_root), friend_account, false)
        .unwrap();
    owner.replace_app_password_open_root(Some(root(&owner)));
    bounded(protocol::meet(
        &owner,
        owner_server.node.endpoint(),
        friend_account,
        now_ms(),
    ))
    .await
    .unwrap();

    let standing = friend
        .store()
        .backup_buddies()
        .trust(friend_account, local)
        .unwrap();
    let held = standing
        .peer
        .expect("the holder keeps the owner's statement");
    assert!(!held.unsigned.granted, "the revocation landed");
    assert!(
        held.unsigned.sequence > held_before,
        "the revocation is above the earlier grant"
    );
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// LOW-3: a remote trust reply may trigger at most one automatic root renewal per peer in ten
/// minutes.
#[test]
fn remote_trust_renewals_are_limited_to_one_per_peer_per_ten_minutes() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let local = hub_core::ids::AccountId::from_bytes([1; 32]);
    let peer = hub_core::ids::AccountId::from_bytes([2; 32]);
    let other = hub_core::ids::AccountId::from_bytes([3; 32]);
    let now = 1_700_000_000_000;
    assert!(app.admit_backup_trust_renewal(local, peer, now));
    assert!(!app.admit_backup_trust_renewal(local, peer, now + 1));
    assert!(app.admit_backup_trust_renewal(local, other, now + 1));
    assert!(app.admit_backup_trust_renewal(local, peer, now + 10 * 60 * 1_000));
}

/// HIGH-2: a stale grant is never renewed automatically. It yields to the holder's standing
/// statement; only a revocation may use the remote sequence.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_grant_is_not_renewed_above_the_holder_sequence() {
    use hub_core::account_backup_buddy::BackupTrustUnsigned;

    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let friend_account = friend_server.account();
    let owner_root = root(&owner);
    owner
        .set_backup_buddy(Some(&owner_root), friend_account, true)
        .unwrap();
    let before = owner
        .store()
        .backup_buddies()
        .trust(local, friend_account)
        .unwrap()
        .own
        .unwrap()
        .unsigned
        .sequence;

    // The holder has a later grant from a clock a minute ahead.
    let high = now_ms() + 60 * 1_000;
    let future_grant = owner_root
        .root()
        .sign_backup_trust(BackupTrustUnsigned {
            version: hub_core::wire::WireVersion::new(),
            grantor: local,
            grantee: friend_account,
            sequence: high,
            granted: true,
            ext: Default::default(),
        })
        .unwrap();
    friend
        .store()
        .backup_buddies()
        .record_trust_at(friend_account, &future_grant, now_ms())
        .unwrap();
    owner.replace_app_password_open_root(Some(root(&owner)));
    bounded(protocol::meet(
        &owner,
        owner_server.node.endpoint(),
        friend_account,
        now_ms(),
    ))
    .await
    .unwrap();

    assert_eq!(
        owner
            .store()
            .backup_buddies()
            .trust(local, friend_account)
            .unwrap()
            .own
            .unwrap()
            .unsigned
            .sequence,
        before,
        "a stale grant is not re-signed"
    );
    assert!(
        friend
            .store()
            .backup_buddies()
            .trust(friend_account, local)
            .unwrap()
            .peer
            .is_some_and(|statement| statement.unsigned.sequence >= high),
        "the holder's standing grant is unchanged"
    );
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// HIGH and MEDIUM-1: `set_backup_buddy` returns the record outcome, refuses a far-future
/// grant, and its own sequence never exceeds `now + ALLOWED_CLOCK_SKEW_MS`. A repeated capped
/// statement reaches the caller as `AlreadyKnown`.
/// 0.0.3 review B5: a refusal whose six-hour deadline passed with no new own backup kept the
/// soonest deadline in the past, so every worker loop rescanned storage at once. The skipped
/// row's deadline now moves on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_overdue_refusal_without_a_new_backup_does_not_spin() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let friend_account = friend_server.account();
    let owner_root = root(&owner);
    owner
        .set_backup_buddy(Some(&owner_root), friend_account, true)
        .unwrap();
    let export = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    owner_root.lock();
    owner
        .keep_own_backup_for_buddies(export.bytes(), now_ms())
        .unwrap();
    let own = owner
        .backup_buddies_status()
        .unwrap()
        .own_backup
        .unwrap()
        .backup_version;
    let overdue = tokio::time::Instant::now() - std::time::Duration::from_secs(1);
    let mut schedule = std::collections::BTreeMap::from([(
        friend_account,
        super::runtime::Due::refused_for_test(overdue, own),
    )]);
    assert!(
        super::runtime::meet_due_for_test(
            &owner,
            owner_server.node.endpoint(),
            local,
            &mut schedule
        )
        .await
    );
    let due = schedule[&friend_account];
    assert_eq!(due.refused_for_check(), Some(own), "the refusal stands");
    assert!(
        due.at_for_test() > tokio::time::Instant::now(),
        "the next pass is not due at once"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_backup_buddy_reports_the_outcome_and_caps_its_sequence() {
    use hub_core::account_backup_buddy::BackupTrustUnsigned;

    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let friend_account = friend_server.account();
    let owner_root = root(&owner);
    let now = now_ms();
    let first = owner
        .set_backup_buddy(Some(&owner_root), friend_account, true)
        .unwrap();
    assert_eq!(first, hub_store::BackupTrustRecordOutcome::Recorded);
    let own = owner
        .store()
        .backup_buddies()
        .trust(local, friend_account)
        .unwrap()
        .own
        .unwrap();
    assert!(own.unsigned.sequence <= now + hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    let future_grant = owner_root
        .root()
        .sign_backup_trust(BackupTrustUnsigned {
            version: hub_core::wire::WireVersion::new(),
            grantor: local,
            grantee: friend_account,
            sequence: u64::MAX,
            granted: true,
            ext: Default::default(),
        })
        .unwrap();
    assert_eq!(
        owner
            .record_backup_trust_at(local, &future_grant, now)
            .unwrap(),
        hub_store::BackupTrustRecordOutcome::Stale {
            held_sequence: own.unsigned.sequence
        },
        "a far-future grant is refused, not stored"
    );
    assert!(
        owner
            .store()
            .backup_buddies()
            .trust(local, friend_account)
            .unwrap()
            .own_granted(),
        "the refused grant did not replace the standing grant"
    );
    // A remote floor at u64::MAX drives the statement to the capped sequence.
    owner.note_backup_trust_floor(local, friend_account, u64::MAX);
    assert_eq!(
        owner
            .set_backup_buddy(Some(&owner_root), friend_account, true)
            .unwrap(),
        hub_store::BackupTrustRecordOutcome::Recorded
    );
    let own = owner
        .store()
        .backup_buddies()
        .trust(local, friend_account)
        .unwrap()
        .own
        .unwrap();
    assert!(own.unsigned.sequence <= now_ms() + hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    assert_eq!(
        owner.record_backup_trust_at(local, &own, now_ms()).unwrap(),
        hub_store::BackupTrustRecordOutcome::AlreadyKnown,
        "the store's AlreadyKnown outcome reaches the app caller"
    );
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mutual_buddies_hold_challenge_and_return_a_backup_and_revocation_drops_it() {
    let (owner, _owner_directory) = account();
    let (friend, _friend_directory) = account();
    let mailbox = bounded(
        hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0x5b; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind(),
    )
    .await
    .unwrap();
    let owner_server = bounded(BuddyServer::start(Arc::clone(&owner))).await;
    let friend_server = bounded(BuddyServer::start(Arc::clone(&friend))).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let (owner_account, friend_account) = (owner_server.account(), friend_server.account());
    let owner_root = root(&owner);
    let friend_root = root(&friend);
    owner
        .set_backup_buddy(Some(&owner_root), friend_account, true)
        .unwrap();
    let backup = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    owner
        .keep_own_backup_for_buddies(backup.bytes(), now_ms())
        .unwrap();
    // The friend has not trusted back: statements are exchanged, nothing is held.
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
    assert!(
        friend
            .store()
            .backup_buddies()
            .trust(friend_account, owner_account)
            .unwrap()
            .peer
            .is_some()
    );
    assert_eq!(
        friend.store().backup_buddies().held(owner_account).unwrap(),
        None
    );
    friend
        .set_backup_buddy(Some(&friend_root), owner_account, true)
        .unwrap();
    // Mutual now: the copy is missing, so it is handed over and challenged once installed.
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
    let held = friend
        .store()
        .backup_buddies()
        .held_file(owner_account)
        .unwrap()
        .unwrap();
    assert_eq!(held.1, backup.bytes());
    let status = owner.backup_buddies_status().unwrap();
    let buddy = status
        .buddies
        .iter()
        .find(|buddy| buddy.account == friend_account)
        .unwrap();
    assert!(buddy.trusted && buddy.trusts_back);
    assert_eq!(
        buddy.verified.unwrap().backup_version,
        status.own_backup.unwrap().backup_version
    );
    // An unchanged copy is only challenged again, never resent.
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
    // The owner's root fetches the held copy for its own endpoint. The copy was sealed by this
    // very device, so it is no recovery for it (#64): nothing goes to the adoption journal. A
    // restored device (another device id) installs it (`tests/restore.rs`).
    let owner_addr = owner_server.node.endpoint().addr();
    let friend_addr = friend_server.node.endpoint().addr();
    assert_eq!(
        bounded(retrieve_backup_for_restore(
            &owner,
            owner_server.node.endpoint(),
            friend_addr.clone(),
            owner_root.root(),
            IrohEndpointId::from_bytes(*owner_addr.id.as_bytes()),
        ))
        .await,
        crate::account_backup_buddies::RetrieveOutcome::OwnCopy
    );
    assert!(owner.pending_account_backup_adoption().unwrap().is_none());
    // A request signed for another claimant endpoint is refused.
    assert_eq!(
        bounded(retrieve_backup_for_restore(
            &owner,
            owner_server.node.endpoint(),
            friend_addr,
            owner_root.root(),
            IrohEndpointId::from_bytes([9; 32]),
        ))
        .await,
        crate::account_backup_buddies::RetrieveOutcome::Failed
    );
    // The friend revokes: its copy goes, and the owner's next meeting only exchanges.
    friend
        .set_backup_buddy(Some(&friend_root), owner_account, false)
        .unwrap();
    assert_eq!(
        friend.store().backup_buddies().held(owner_account).unwrap(),
        None
    );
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
    assert!(
        !owner
            .store()
            .backup_buddies()
            .trust(owner_account, friend_account)
            .unwrap()
            .mutual()
    );
    owner_root.lock();
    friend_root.lock();
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
    bounded(mailbox.close()).await;
}

/// TH-34: a stranger's OFFER of a 2 MiB file is refused once its small request is read: the
/// holder checks trust from the authenticated endpoint and the request before it reads a byte
/// of the file, nor waits for one. The stranger sends the request alone and keeps the stream
/// open; the refusal comes at once, and nothing is held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_strangers_offer_is_refused_before_its_file_is_read() {
    use hub_core::{
        account_backup::MAX_ACCOUNT_BACKUP_BYTES,
        account_backup_buddy::{BackupBuddyRequest, BackupTrustUnsigned, SignedBackupTrust},
        wire::{BackupBuddyRequestKind, Ed25519Signature},
    };
    let (holder, _holder_directory) = account();
    let mailbox = bounded(
        hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0x34; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind(),
    )
    .await
    .unwrap();
    let server = bounded(BuddyServer::start(Arc::clone(&holder))).await;
    let stranger_account = AccountId::from_bytes([0x35; 32]);
    let stranger = bounded(
        hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0x36; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind(),
    )
    .await
    .unwrap();
    let connection = bounded(
        hub_net::HubDialer::new(hub_net::HubProtocol::AccountBackup)
            .connect(&stranger, server.node.endpoint().addr()),
    )
    .await
    .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let request = BackupBuddyRequest {
        version: hub_core::wire::WireVersion::new(),
        kind: BackupBuddyRequestKind::OFFER,
        trust: Some(SignedBackupTrust {
            version: hub_core::wire::WireVersion::new(),
            unsigned: BackupTrustUnsigned {
                version: hub_core::wire::WireVersion::new(),
                grantor: stranger_account,
                grantee: server.account(),
                sequence: 1,
                granted: true,
                ext: OpaqueExtensions::default(),
            },
            root_signature: Ed25519Signature::from_bytes([1; 64]),
        }),
        nonce: [2; 32],
        file_len: MAX_ACCOUNT_BACKUP_BYTES as u32,
        retrieve: None,
        ext: OpaqueExtensions::default(),
    };
    hub_net::write_wire_body(stream.send_mut(), &request, Duration::from_secs(5))
        .await
        .unwrap();
    let mut response = [0; 1];
    let refused = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::io::AsyncReadExt::read(stream.recv_mut(), &mut response),
    )
    .await
    .expect("the offer is refused without waiting for its file");
    // A refusal may close with EOF or reset, but must never send response data.
    assert!(
        !matches!(refused, Ok(count) if count > 0),
        "a refusal, not an answer: {refused:?}"
    );
    assert_eq!(
        holder
            .store()
            .backup_buddies()
            .held(stranger_account)
            .unwrap(),
        None
    );
    connection.close(0u8.into(), b"done");
    bounded(stranger.close()).await;
    bounded(server.shutdown()).await;
    bounded(mailbox.close()).await;
}

/// LOW-5 (TH-32): a request's standing is judged within the protocol's work permits. While
/// other answers hold them all, a stranger's offer is read and then waits, nothing refused or
/// held yet; once one is free the offer is judged and refused as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offer_waits_for_the_holders_work_permits() {
    use hub_core::{
        account_backup::MAX_ACCOUNT_BACKUP_BYTES,
        account_backup_buddy::{BackupBuddyRequest, BackupTrustUnsigned, SignedBackupTrust},
        wire::{BackupBuddyRequestKind, Ed25519Signature},
    };
    let (holder, _holder_directory) = account();
    let mailbox = bounded(
        hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0x37; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind(),
    )
    .await
    .unwrap();
    let server = bounded(BuddyServer::start(Arc::clone(&holder))).await;
    let stranger_account = AccountId::from_bytes([0x38; 32]);
    let stranger = bounded(
        hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0x39; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind(),
    )
    .await
    .unwrap();
    let held = holder
        .responder_work
        .hold_all_for_test(crate::responder_work::ResponderProtocol::AccountBackup);
    let connection = bounded(
        hub_net::HubDialer::new(hub_net::HubProtocol::AccountBackup)
            .connect(&stranger, server.node.endpoint().addr()),
    )
    .await
    .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let request = BackupBuddyRequest {
        version: hub_core::wire::WireVersion::new(),
        kind: BackupBuddyRequestKind::OFFER,
        trust: Some(SignedBackupTrust {
            version: hub_core::wire::WireVersion::new(),
            unsigned: BackupTrustUnsigned {
                version: hub_core::wire::WireVersion::new(),
                grantor: stranger_account,
                grantee: server.account(),
                sequence: 1,
                granted: true,
                ext: OpaqueExtensions::default(),
            },
            root_signature: Ed25519Signature::from_bytes([1; 64]),
        }),
        nonce: [2; 32],
        file_len: MAX_ACCOUNT_BACKUP_BYTES as u32,
        retrieve: None,
        ext: OpaqueExtensions::default(),
    };
    hub_net::write_wire_body(stream.send_mut(), &request, Duration::from_secs(5))
        .await
        .unwrap();
    let answer = stream.recv_mut().read_to_end(1);
    tokio::pin!(answer);
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut answer)
            .await
            .is_err(),
        "the offer waits for a work permit"
    );
    drop(held);
    let refused = tokio::time::timeout(Duration::from_secs(3), answer)
        .await
        .expect("the offer is judged once a permit is free");
    assert!(refused.is_err(), "a refusal, not an answer: {refused:?}");
    assert_eq!(
        holder
            .store()
            .backup_buddies()
            .held(stranger_account)
            .unwrap(),
        None
    );
    connection.close(0u8.into(), b"done");
    bounded(stranger.close()).await;
    bounded(server.shutdown()).await;
    bounded(mailbox.close()).await;
}

mod blocks;
mod large;
mod merge;
mod refriend;
mod relink;
mod removal_cutoffs;
mod restore;
mod spaces;
mod start_empty;
mod two_copies;

/// Recovery/pairing installs signed own-account authority before any account-data restore.
pub(super) fn fresh_sibling(owner: &HubApp) -> (Arc<HubApp>, tempfile::TempDir) {
    sibling_with_authority(owner, true)
}

fn sibling_with_authority(owner: &HubApp, sync_back: bool) -> (Arc<HubApp>, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let sibling = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    sibling
        .create_seeded_account_fixture(
            &root(owner).backup_words(),
            InitialVaultProtector::Password(&VaultPassword::new(PASSWORD)),
        )
        .unwrap();
    let local = owner
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let original = owner.current_manifest_authority(local).unwrap();
    let mut governance = original.operations().to_vec();
    governance.extend_from_slice(
        sibling
            .current_manifest_authority(local)
            .unwrap()
            .operations(),
    );
    let complete = hub_viewbase::validate_complete_governance(local, &governance).unwrap();
    let current = complete.authority_snapshot().unwrap();
    let mut manifests = hub_viewbase::ManifestCatalog::new();
    manifests
        .validate_and_insert(current.manifest(), &governance)
        .unwrap();
    manifests
        .validate_and_insert(original.manifest(), original.operations())
        .unwrap();
    for app in sync_back
        .then_some(owner)
        .into_iter()
        .chain([sibling.as_ref()])
    {
        app.store()
            .merge_governance_with_manifest(
                &governance,
                &manifests
                    .validated_manifest(current.manifest().manifest_id)
                    .unwrap(),
            )
            .unwrap();
        app.store()
            .manifests()
            .put_trusted(
                &manifests
                    .validated_manifest(original.manifest().manifest_id)
                    .unwrap(),
            )
            .unwrap();
        app.rebuild_current_account_authority(local).unwrap();
        app.rebuild_account_view(local).unwrap();
    }
    (sibling, directory)
}
