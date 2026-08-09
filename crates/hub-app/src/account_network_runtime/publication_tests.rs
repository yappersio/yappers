use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::friend::FriendDisplayName;
use hub_core::{bounded::BoundedString, domain::ProfileDisplayName};
use hub_crypto::{EntropyError, EntropySource};
use hub_net::{EndpointConfig, EndpointMode, FriendControlBody, FriendRequestClient};
use iroh::SecretKey;

use super::*;
use crate::{
    InitialVaultProtector, ProfileTextUpdate, StateInvalidationScope,
    account_protocol_server::{clear_protocol_bind_hook, set_protocol_bind_hook},
    account_view_publication::set_rebuilt_view_pre_publish_hook,
    friend_ingress::fail_next_live_publication,
    relationship_publication_runtime::fail_next_store_recovery_page,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct TestAccount {
    app: Arc<HubApp>,
    _directory: tempfile::TempDir,
}

impl TestAccount {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        Self {
            app,
            _directory: directory,
        }
    }
}

async fn mailbox(marker: u8) -> (hub_net::IrohEndpoint, DefaultMailboxRoute) {
    let endpoint = EndpointConfig::new(
        SecretKey::from_bytes(&[marker; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route = DefaultMailboxRoute::from_endpoint_addr(endpoint.addr()).unwrap();
    (endpoint, route)
}

fn authored_request(
    sender: &HubApp,
    sender_server: &AccountProtocolServer,
    receiver: &HubApp,
    marker: u8,
) -> crate::AuthoredFriendRequest {
    let sender_account = sender_server.identity().account_id();
    let sender_proof = sender.current_manifest_proof(sender_account).unwrap();
    let sender_card = sender.prepared_local_hub_card(10_000).unwrap().unwrap();
    let receiver_card = receiver.prepared_local_hub_card(10_000).unwrap().unwrap();
    sender
        .friend_authoring()
        .request(
            sender_server.signing_device(),
            sender_proof,
            sender_card.card(),
            receiver_card.card(),
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000 + u64::from(marker),
            &mut PatternEntropy(marker),
        )
        .unwrap()
}

async fn send_request(
    sender_server: &AccountProtocolServer,
    destination: hub_net::IrohEndpointAddr,
    authored: &crate::AuthoredFriendRequest,
) -> hub_net::FriendReceipt {
    FriendRequestClient::new()
        .send_with_authority_pages(
            sender_server.endpoint(),
            destination,
            &FriendControlBody::Request(authored.request.clone()),
            &authored.authority_pages,
        )
        .await
        .unwrap()
}

async fn wait_snapshot(
    snapshots: &mut tokio::sync::watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>>,
    predicate: impl Fn(&RelationshipPublicationRuntimeSnapshot) -> bool,
) -> RelationshipPublicationRuntimeSnapshot {
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(snapshot) = snapshots.borrow().clone()
                && predicate(&snapshot)
            {
                return snapshot;
            }
            snapshots.changed().await.unwrap();
        }
    })
    .await;
    match result {
        Ok(snapshot) => snapshot,
        Err(_) => panic!(
            "snapshot wait timed out at {:?}",
            snapshots.borrow().clone()
        ),
    }
}

#[tokio::test]
async fn forced_live_failure_persists_receipt_marker_and_governance_before_reopen() {
    let receiver_directory = tempfile::tempdir().unwrap();
    let receiver_app = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    receiver_app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let sender = TestAccount::new();
    let (mailbox, route) = mailbox(181).await;
    let receiver_server = AccountProtocolServer::start_with_mailbox_route(
        Arc::clone(&receiver_app),
        EndpointMode::LocalOnly,
        &route,
    )
    .await
    .unwrap();
    let sender_server = AccountProtocolServer::start_with_mailbox_route(
        Arc::clone(&sender.app),
        EndpointMode::LocalOnly,
        &route,
    )
    .await
    .unwrap();
    let authored = authored_request(&sender.app, &sender_server, &receiver_app, 21);
    let packet_id = authored.request.packet.packet_id;
    let receiver_account = receiver_server.identity().account_id();
    fail_next_live_publication(packet_id);

    let receipt = send_request(&sender_server, receiver_server.endpoint_addr(), &authored).await;
    assert_eq!(receipt.body.receipt.unsigned.packet_id, packet_id);
    assert!(
        receiver_app
            .store()
            .relationships()
            .load_staged_publication(receiver_account, packet_id)
            .unwrap()
            .is_some()
    );
    let peer_governance = receiver_app
        .store()
        .peer_governance()
        .snapshot(receiver_account, sender_server.identity().account_id())
        .unwrap()
        .unwrap();
    assert!(!peer_governance.frontier.refresh_required);
    assert!(!peer_governance.operations.is_empty());
    assert!(
        receiver_app
            .pending_relationship_publication_error(receiver_account)
            .is_some()
    );

    sender_server.shutdown().await.unwrap();
    receiver_server.shutdown().await.unwrap();
    drop(receiver_app);

    let reopened = HubApp::open(Some(receiver_directory.path())).unwrap();
    let mut invalidations = reopened.subscribe_state_invalidations();
    assert_eq!(
        reopened
            .activate_local_account()
            .unwrap()
            .unwrap()
            .account_id(),
        receiver_account
    );
    assert!(
        reopened
            .store()
            .relationships()
            .load_staged_publication(receiver_account, packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .store()
            .account_views()
            .load_current_checkpoint(receiver_account)
            .unwrap()
            .is_some()
    );
    let invalidation = invalidations.try_recv().unwrap();
    assert_eq!(invalidation.account_id, receiver_account);
    assert_eq!(
        invalidation.scopes.as_ref(),
        &[
            StateInvalidationScope::AccountProjection,
            StateInvalidationScope::NetworkRoutes,
        ]
    );
    mailbox.close().await;
}

#[tokio::test]
async fn friend_failure_returns_receipt_and_wake_recovers_marker() {
    let receiver = TestAccount::new();
    let sender = TestAccount::new();
    let (mailbox, route) = mailbox(182).await;
    let receiver_runtime =
        AccountNetworkRuntime::start(Arc::clone(&receiver.app), EndpointMode::LocalOnly, &route)
            .await
            .unwrap();
    let sender_server = AccountProtocolServer::start_with_mailbox_route(
        Arc::clone(&sender.app),
        EndpointMode::LocalOnly,
        &route,
    )
    .await
    .unwrap();
    let authored = authored_request(&sender.app, &sender_server, &receiver.app, 22);
    let packet_id = authored.request.packet.packet_id;
    let receiver_account = receiver_runtime.identity().account_id();
    let mut snapshots = receiver_runtime.subscribe_relationship_publication();
    let mut invalidations = receiver.app.subscribe_state_invalidations();
    fail_next_live_publication(packet_id);

    let receipt = send_request(&sender_server, receiver_runtime.endpoint_addr(), &authored).await;
    assert_eq!(receipt.body.receipt.unsigned.packet_id, packet_id);
    let snapshot = wait_snapshot(&mut snapshots, |snapshot| {
        snapshot.trigger == crate::RelationshipPublicationRuntimeTrigger::Wake
            && snapshot.report.completed == 1
    })
    .await;
    assert!(snapshot.degraded);
    assert!(snapshot.last_error.is_some());
    assert!(snapshot.running);
    assert_eq!(
        receiver_runtime.endpoint_addr().id,
        receiver_runtime.endpoint().id()
    );
    assert!(
        receiver
            .app
            .store()
            .relationships()
            .load_staged_publication(receiver_account, packet_id)
            .unwrap()
            .is_none()
    );
    let relationship_invalidation = std::iter::from_fn(|| invalidations.try_recv().ok())
        .find(|event| {
            event.scopes.as_ref()
                == &[
                    StateInvalidationScope::AccountProjection,
                    StateInvalidationScope::NetworkRoutes,
                ]
        })
        .unwrap();
    assert_eq!(relationship_invalidation.account_id, receiver_account);

    sender_server.shutdown().await.unwrap();
    receiver_runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn active_network_owner_without_marker_allows_account_activation() {
    let account = TestAccount::new();
    let (mailbox, route) = mailbox(183).await;
    let runtime =
        AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly, &route)
            .await
            .unwrap();

    assert_eq!(
        account
            .app
            .activate_local_account()
            .unwrap()
            .unwrap()
            .account_id(),
        runtime.identity().account_id()
    );

    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn startup_retries_changed_account_view_candidate_after_profile_write() {
    let account = TestAccount::new();
    let account_id = account
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let device = account.app.unlock_local_device_windows().unwrap();
    let bind_count = Arc::new(AtomicUsize::new(0));
    let bind_count_for_hook = Arc::clone(&bind_count);
    set_protocol_bind_hook(
        account_id,
        Box::new(move |_| {
            set_rebuilt_view_pre_publish_hook(
                account_id,
                Box::new(move |app| {
                    let write = app
                        .profile_authoring()
                        .set_text(
                            device.signing_device(),
                            ProfileTextUpdate {
                                display_name: ProfileDisplayName::new("Startup race".to_owned())
                                    .unwrap(),
                                about: Some(BoundedString::new("fresh state".to_owned()).unwrap()),
                                status: None,
                            },
                            1,
                        )
                        .unwrap();
                    assert_eq!(write.write, crate::ProfileWrite::Inserted);
                    device.lock();
                }),
            );
            bind_count_for_hook.fetch_add(1, Ordering::SeqCst);
            true
        }),
    );
    let (mailbox, route) = mailbox(188).await;

    let runtime =
        AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly, &route)
            .await
            .unwrap();
    assert_eq!(bind_count.load(Ordering::SeqCst), 1);
    let checkpoint = account
        .app
        .store()
        .account_views()
        .load_current_checkpoint(account_id)
        .unwrap()
        .unwrap();
    let profile = checkpoint.snapshot.id_body.profile.unwrap();
    assert_eq!(profile.display_name.as_str(), "Startup race");
    assert_eq!(profile.about.unwrap().as_str(), "fresh state");

    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn normal_start_binds_only_after_publication_recovery_is_ready() {
    let account = TestAccount::new();
    let local_account = account
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let bind_count = Arc::new(AtomicUsize::new(0));
    let bind_count_for_hook = Arc::clone(&bind_count);
    set_protocol_bind_hook(
        local_account,
        Box::new(move |app| {
            assert!(app.relationship_publication_owner_active(local_account));
            assert!(app.relationship_publication_wake_registered(local_account));
            bind_count_for_hook.fetch_add(1, Ordering::SeqCst);
            true
        }),
    );
    let (mailbox, route) = mailbox(185).await;

    let runtime =
        AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly, &route)
            .await
            .unwrap();

    assert_eq!(bind_count.load(Ordering::SeqCst), 1);
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn fatal_publication_startup_exposes_no_protocol_and_releases_owner() {
    let account = TestAccount::new();
    let local_account = account
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let bind_count = Arc::new(AtomicUsize::new(0));
    let bind_count_for_hook = Arc::clone(&bind_count);
    set_protocol_bind_hook(
        local_account,
        Box::new(move |_| {
            bind_count_for_hook.fetch_add(1, Ordering::SeqCst);
            true
        }),
    );
    fail_next_store_recovery_page(local_account);
    let (mailbox, route) = mailbox(186).await;

    let error = match AccountNetworkRuntime::start(
        Arc::clone(&account.app),
        EndpointMode::LocalOnly,
        &route,
    )
    .await
    {
        Ok(runtime) => {
            runtime.shutdown().await.unwrap();
            panic!("fatal publication startup opened protocols");
        }
        Err(error) => error,
    };
    clear_protocol_bind_hook(local_account);
    assert!(matches!(
        error,
        AccountNetworkRuntimeError::RelationshipPublicationStartupFatal { fatal_count: 1, .. }
    ));
    assert_eq!(bind_count.load(Ordering::SeqCst), 0);
    assert!(
        !account
            .app
            .relationship_publication_owner_active(local_account)
    );
    let mut replacement = RelationshipPublicationRuntime::spawn(
        Arc::clone(&account.app),
        local_account,
        RelationshipPublicationRuntimeConfig::default(),
    )
    .unwrap();
    replacement.wait_startup().await.unwrap();
    replacement.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn protocol_bind_failure_joins_and_releases_publication_owner() {
    let account = TestAccount::new();
    let local_account = account
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    set_protocol_bind_hook(local_account, Box::new(|_| false));
    let (mailbox, route) = mailbox(187).await;

    let error = match AccountNetworkRuntime::start(
        Arc::clone(&account.app),
        EndpointMode::LocalOnly,
        &route,
    )
    .await
    {
        Ok(runtime) => {
            runtime.shutdown().await.unwrap();
            panic!("forced protocol bind failure started runtime");
        }
        Err(error) => error,
    };

    assert!(matches!(error, AccountNetworkRuntimeError::Protocol(_)));
    assert!(
        !account
            .app
            .relationship_publication_owner_active(local_account)
    );
    let mut replacement = RelationshipPublicationRuntime::spawn(
        Arc::clone(&account.app),
        local_account,
        RelationshipPublicationRuntimeConfig::default(),
    )
    .unwrap();
    replacement.wait_startup().await.unwrap();
    replacement.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn owner_cleanup_covers_duplicate_failed_start_and_shutdown() {
    let account = TestAccount::new();
    let (mailbox, route) = mailbox(184).await;
    let first =
        AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly, &route)
            .await
            .unwrap();
    let local_account = first.identity().account_id();
    let duplicate_bind_count = Arc::new(AtomicUsize::new(0));
    let duplicate_bind_count_for_hook = Arc::clone(&duplicate_bind_count);
    set_protocol_bind_hook(
        local_account,
        Box::new(move |_| {
            duplicate_bind_count_for_hook.fetch_add(1, Ordering::SeqCst);
            true
        }),
    );
    let duplicate = match AccountNetworkRuntime::start(
        Arc::clone(&account.app),
        EndpointMode::LocalOnly,
        &route,
    )
    .await
    {
        Ok(runtime) => {
            runtime.shutdown().await.unwrap();
            panic!("duplicate recovery owner was accepted");
        }
        Err(error) => error,
    };
    clear_protocol_bind_hook(local_account);
    assert!(matches!(
        duplicate,
        AccountNetworkRuntimeError::RelationshipPublication(
            crate::RelationshipPublicationRuntimeError::DuplicateOwner
        )
    ));
    assert_eq!(duplicate_bind_count.load(Ordering::SeqCst), 0);
    assert!(first.relationship_publication_snapshot().unwrap().running);

    let mut stopped = first.subscribe_relationship_publication();
    first.shutdown().await.unwrap();
    let stopped_snapshot = wait_snapshot(&mut stopped, |snapshot| !snapshot.running).await;
    assert!(!stopped_snapshot.running);

    let mut invalid = AccountNetworkRuntimeConfig::default();
    invalid.delivery_retry.interval = Duration::ZERO;
    let failed = AccountNetworkRuntime::start_with_config(
        Arc::clone(&account.app),
        EndpointMode::LocalOnly,
        &route,
        invalid,
    )
    .await;
    assert!(matches!(
        failed,
        Err(AccountNetworkRuntimeError::DeliveryRetry(
            DeliveryRetryRuntimeError::InvalidConfig
        ))
    ));

    let replacement =
        AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly, &route)
            .await
            .unwrap();
    assert!(
        replacement
            .relationship_publication_snapshot()
            .is_none_or(|snapshot| snapshot.running)
    );
    replacement.shutdown().await.unwrap();
    mailbox.close().await;
}
