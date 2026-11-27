#[cfg(windows)]
use std::time::SystemTime;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::friend::FriendDisplayName;
use hub_core::{bounded::BoundedString, domain::ProfileDisplayName};
#[cfg(windows)]
use hub_core::{codec::encode_canonical_body, pairing_code::decode_pairing_qr, wire::ContactState};
use hub_crypto::{EntropyError, EntropySource};
use hub_net::{EndpointConfig, EndpointMode, FriendControlBody, FriendRequestClient};
#[cfg(windows)]
use hub_store::{DeviceRouteSelector, RelationshipDocumentDescriptor};
use iroh::SecretKey;

use super::*;
#[cfg(windows)]
use crate::{
    AccountSyncRoute, AccountSyncRuntime, AccountSyncRuntimeConfig, AccountSyncRuntimeSnapshot,
    AccountSyncTrigger, PairingApproverServer, PendingDevicePairing,
};
use crate::{
    InitialVaultProtector, ProfileAvatarUpdate, ProfileUpdate, StateInvalidationScope,
    account_protocol_server::{clear_protocol_bind_hook, set_protocol_bind_hook},
    account_view_publication::set_rebuilt_view_pre_publish_hook,
    friend_test_hooks::fail_next_live_publication,
    friend_test_hooks::fail_next_store_recovery_page,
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
        crate::friend_test_support::install_windows(&app);
        Self {
            app,
            _directory: directory,
        }
    }
}

#[cfg(windows)]
fn paired_test_account() -> Result<TestAccount, &'static str> {
    let directory = tempfile::tempdir().map_err(|_| "account_tempdir")?;
    let app = Arc::new(HubApp::open(Some(directory.path())).map_err(|_| "account_open")?);
    app.create_account(InitialVaultProtector::WindowsUser)
        .map_err(|_| "account_create")?;
    crate::friend_test_support::install_windows(&app);
    Ok(TestAccount {
        app,
        _directory: directory,
    })
}

#[cfg(windows)]
async fn paired_mailbox(marker: u8) -> Result<hub_net::IrohEndpoint, &'static str> {
    let endpoint = EndpointConfig::new(
        SecretKey::from_bytes(&[marker; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .map_err(|_| "mailbox_bind")?;
    Ok(endpoint)
}

async fn mailbox(marker: u8) -> hub_net::IrohEndpoint {
    EndpointConfig::new(
        SecretKey::from_bytes(&[marker; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap()
}

pub(super) fn authored_request(
    sender: &HubApp,
    sender_server: &AccountProtocolServer,
    receiver: &HubApp,
    marker: u8,
) -> crate::AuthoredFriendRequest {
    crate::friend_test_support::know_peer(sender, receiver);
    crate::friend_test_support::know_peer(receiver, sender);
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let sender_account = sender_server.identity().account_id();
    let sender_proof = sender.current_manifest_proof(sender_account).unwrap();
    let sender_card = sender.prepared_local_hub_card(now_ms).unwrap().unwrap();
    crate::friend_test_support::publish_own_discovery(
        sender.store(),
        &sender_server.signing_device(),
        sender_card.card(),
        now_ms,
    );
    let receiver_card = receiver.prepared_local_hub_card(now_ms).unwrap().unwrap();
    sender
        .friend_authoring()
        .request(
            sender_server.signing_device(),
            sender_proof,
            sender_card.card(),
            receiver_card.card(),
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            now_ms,
            &mut PatternEntropy(marker),
        )
        .unwrap()
}

pub(super) async fn send_request(
    sender: &HubApp,
    receiver: &HubApp,
    source: &AccountProtocolServer,
    target: &AccountProtocolServer,
    authored: &crate::AuthoredFriendRequest,
) {
    FriendRequestClient::new()
        .send_request(source.endpoint(), target.endpoint_addr(), &authored.request)
        .await
        .unwrap();
    let plain = authored.request.request.decode().unwrap();
    crate::friend_test_support::admit_request(
        receiver,
        target.signing_device().as_ref(),
        &authored.request,
        sender
            .current_manifest_authority(plain.sender)
            .unwrap()
            .operations(),
        plain.created_at + 1,
    )
    .unwrap();
}
fn authored_decision(
    sender: &HubApp,
    source: &AccountProtocolServer,
    receiver: &HubApp,
    target: &AccountProtocolServer,
    marker: u8,
) -> crate::AcceptedFriendRequest {
    let requested = authored_request(receiver, target, sender, marker);
    let plain = requested.request.request.decode().unwrap();
    crate::friend_test_support::admit_request(
        sender,
        source.signing_device().as_ref(),
        &requested.request,
        receiver
            .current_manifest_authority(plain.sender)
            .unwrap()
            .operations(),
        plain.created_at + 1,
    )
    .unwrap();
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let card = sender.prepared_local_hub_card(now_ms).unwrap().unwrap();
    sender
        .friend_authoring()
        .accept(
            source.signing_device(),
            sender
                .current_manifest_authority(source.identity().account_id())
                .unwrap(),
            card.card(),
            target.identity().account_id(),
            requested.request_id,
            now_ms,
            &mut PatternEntropy(marker.wrapping_add(1)),
        )
        .unwrap()
}
fn accept_request(
    app: &HubApp,
    source: &AccountProtocolServer,
    target: &AccountProtocolServer,
    request_id: hub_core::ids::FriendRequestId,
) -> crate::AcceptedFriendRequest {
    let now = hub_core::time::unix_now_ms_saturating();
    app.friend_authoring()
        .accept(
            source.signing_device(),
            app.current_manifest_authority(source.identity().account_id())
                .unwrap(),
            app.prepared_local_hub_card(now).unwrap().unwrap().card(),
            target.identity().account_id(),
            request_id,
            now,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap()
}

pub(super) async fn send_decision(
    source: &AccountProtocolServer,
    destination: hub_net::IrohEndpointAddr,
    authored: &crate::AcceptedFriendRequest,
) -> hub_net::FriendReceipt {
    FriendRequestClient::new()
        .send(
            source.endpoint(),
            destination,
            &FriendControlBody::decision(authored.decision.clone()),
            &authored.authority_plan,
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

#[cfg(windows)]
fn checkpoint_has_accepted_contact(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: hub_core::ids::AccountId,
) -> bool {
    checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| {
            contact.peer_account == peer_account && contact.state == ContactState::ACCEPTED
        })
}

#[cfg(windows)]
async fn wait_account_sync_snapshot(
    snapshots: &mut tokio::sync::watch::Receiver<Option<AccountSyncRuntimeSnapshot>>,
    trigger: AccountSyncTrigger,
) -> Result<AccountSyncRuntimeSnapshot, &'static str> {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(snapshot) = *snapshots.borrow()
                && snapshot.trigger == trigger
            {
                break Ok(snapshot);
            }
            snapshots.changed().await.map_err(|_| "startup_closed")?;
        }
    })
    .await
    .map_err(|_| "startup_timeout")?
}

#[cfg(windows)]
async fn wait_next_prompted_pass(
    runtime: &AccountSyncRuntime,
    route: AccountSyncRoute,
    snapshots: &mut tokio::sync::watch::Receiver<Option<AccountSyncRuntimeSnapshot>>,
) -> Result<AccountSyncRuntimeSnapshot, &'static str> {
    // Convergence can leave a real checkpoint/adoption progress pass queued.
    // Require an actual unchanged completion; progress does not count and does
    // not restart the original deadline or inherit the quiet-route backoff.
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            runtime
                .upsert_route(route.clone())
                .await
                .map_err(|_| "prompted_pass_start")?;
            let snapshot = loop {
                snapshots
                    .changed()
                    .await
                    .map_err(|_| "prompted_pass_closed")?;
                if let Some(snapshot) = *snapshots.borrow()
                    && matches!(
                        snapshot.trigger,
                        AccountSyncTrigger::RouteUpsert | AccountSyncTrigger::RecoveryCoalesced
                    )
                {
                    break snapshot;
                }
            };
            if snapshot.report.failed != 0
                || snapshot.report.routes_considered != 1
                || snapshot.report.succeeded + snapshot.report.deferred != 1
            {
                eprintln!("paired contact prompted sync failed invariants: {snapshot:?}");
                return Err("prompted_pass_failed");
            }
            if snapshot.report.changed_routes == 0 {
                return Ok(snapshot);
            }
        }
    })
    .await
    .map_err(|_| {
        eprintln!(
            "paired contact nudge deadline; latest={:?}",
            *snapshots.borrow()
        );
        "prompted_pass_timeout"
    })?
}

#[cfg(windows)]
struct PairedContactSetup {
    a1: TestAccount,
    b: TestAccount,
    a2_directory: tempfile::TempDir,
    a2: Arc<HubApp>,
    a1_account: hub_core::ids::AccountId,
    b_account: hub_core::ids::AccountId,
    pairing_markers: Vec<Vec<u8>>,
}

#[cfg(windows)]
struct PairedContactRuntime {
    setup: Box<PairedContactSetup>,
    runtime: AccountSyncRuntime,
    a2_endpoint: hub_net::IrohEndpoint,
    a2_account: hub_core::ids::AccountId,
    a1_server: AccountProtocolServer,
    b_server: AccountProtocolServer,
    mailbox_endpoint: hub_net::IrohEndpoint,
    snapshots: tokio::sync::watch::Receiver<Option<AccountSyncRuntimeSnapshot>>,
}

#[cfg(windows)]
struct CleanedPairedContactSetup {
    _a1_directory: tempfile::TempDir,
    _a2_directory: tempfile::TempDir,
    _b_directory: tempfile::TempDir,
    _b_account: hub_core::ids::AccountId,
}

#[cfg(windows)]
fn drop_and_scan_paired_contact_setup(
    setup: PairedContactSetup,
) -> Result<CleanedPairedContactSetup, &'static str> {
    let PairedContactSetup {
        a1,
        b,
        a2_directory,
        a2,
        b_account,
        pairing_markers,
        ..
    } = setup;
    let TestAccount {
        app: a1_app,
        _directory: a1_directory,
    } = a1;
    let TestAccount {
        app: b_app,
        _directory: b_directory,
    } = b;
    let roots = [
        a1_directory.path().to_path_buf(),
        a2_directory.path().to_path_buf(),
        b_directory.path().to_path_buf(),
    ];
    drop(a2);
    drop(a1_app);
    drop(b_app);
    scan_owned_roots_for_markers(&roots, &pairing_markers)?;
    Ok(CleanedPairedContactSetup {
        _a1_directory: a1_directory,
        _a2_directory: a2_directory,
        _b_directory: b_directory,
        _b_account: b_account,
    })
}

#[cfg(windows)]
fn finish_failed_setup(
    setup: PairedContactSetup,
    failure: &'static str,
    cleanup_failed: bool,
) -> &'static str {
    if drop_and_scan_paired_contact_setup(setup).is_err() {
        "cleanup_scan"
    } else if cleanup_failed {
        "cleanup_failed"
    } else {
        failure
    }
}

#[cfg(windows)]
async fn cleanup_partial_runtime(
    a2_endpoint: Option<hub_net::IrohEndpoint>,
    a1_server: Option<AccountProtocolServer>,
    b_server: Option<AccountProtocolServer>,
    mailbox_endpoint: Option<hub_net::IrohEndpoint>,
) -> bool {
    let timeout = Duration::from_secs(10);
    let mut failed = false;
    if let Some(endpoint) = a2_endpoint {
        failed |= tokio::time::timeout(timeout, endpoint.close())
            .await
            .is_err();
    }
    if let Some(server) = a1_server {
        failed |= !matches!(
            tokio::time::timeout(timeout, server.shutdown()).await,
            Ok(Ok(()))
        );
    }
    if let Some(server) = b_server {
        failed |= !matches!(
            tokio::time::timeout(timeout, server.shutdown()).await,
            Ok(Ok(()))
        );
    }
    if let Some(endpoint) = mailbox_endpoint {
        failed |= tokio::time::timeout(timeout, endpoint.close())
            .await
            .is_err();
    }
    failed
}

#[cfg(windows)]
fn prepare_paired_contact_shutdown(
    runtime: Box<PairedContactRuntime>,
) -> (
    Box<PairedContactShutdownResources>,
    hub_core::ids::AccountId,
) {
    let PairedContactRuntime {
        setup,
        runtime,
        a2_endpoint,
        a2_account,
        a1_server,
        b_server,
        mailbox_endpoint,
        ..
    } = *runtime;
    (
        Box::new(PairedContactShutdownResources {
            setup: Some(setup),
            runtime: Some(runtime),
            a2_endpoint: Some(a2_endpoint),
            a1_server: Some(a1_server),
            b_server: Some(b_server),
            mailbox_endpoint: Some(mailbox_endpoint),
            cleanup_failed: false,
        }),
        a2_account,
    )
}

#[cfg(windows)]
async fn cleanup_failed_runtime(
    runtime: Box<PairedContactRuntime>,
    failure: &'static str,
) -> &'static str {
    let (shutdown, _) = prepare_paired_contact_shutdown(runtime);
    let mut shutdown = Box::pin(drive_paired_contact_shutdown(shutdown)).await;
    let Some(setup) = shutdown.setup.take() else {
        return "cleanup_setup_missing";
    };
    if drop_and_scan_paired_contact_setup(*setup).is_err() {
        return "cleanup_scan";
    }
    if shutdown.cleanup_failed {
        "cleanup_failed"
    } else {
        failure
    }
}

#[cfg(windows)]
struct PairedContactAccepted {
    runtime: Box<PairedContactRuntime>,
    relationship: RelationshipDocumentDescriptor,
    frozen_relationship: hub_store::RelationshipDocumentSnapshot,
    b_card: hub_core::hub_card::HubCard,
    observed_now_ms: u64,
}

#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct PairedContactDurableState {
    relationship: hub_store::RelationshipDocumentSnapshot,
    checkpoint: hub_core::account_view::AccountViewCheckpoint,
    hub_cards: Vec<Vec<u8>>,
    selected_route: hub_core::manifest::DeviceRouteEnvelope,
}

#[cfg(windows)]
fn paired_contact_durable_state(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    peer_account: hub_core::ids::AccountId,
    relationship: &RelationshipDocumentDescriptor,
    expected_card: &hub_core::hub_card::HubCard,
    observed_now_ms: u64,
) -> Option<PairedContactDurableState> {
    let relationship = app
        .store()
        .documents()
        .get_relationship(relationship)
        .ok()??;
    let checkpoint = app
        .store()
        .account_views()
        .materialize_current_checkpoint(local_account)
        .ok()??
        .as_ref()
        .clone();
    if !checkpoint_has_accepted_contact(&checkpoint, peer_account) {
        return None;
    }
    let hub_card = app.store().hub_cards().current(peer_account).ok()??;
    if !hub_card.cards().iter().any(|card| card == expected_card) {
        return None;
    }
    let mut hub_cards = hub_card
        .cards()
        .iter()
        .map(encode_canonical_body)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    hub_cards.sort_unstable();
    let selector = DeviceRouteSelector {
        account_id: peer_account,
        device_id: expected_card.unsigned.signer_device_id,
        device_generation: expected_card.unsigned.signer_device_generation,
    };
    let proof = app
        .store()
        .prepare_accepted_contact_route_authority(
            local_account,
            peer_account,
            expected_card,
            selector,
            observed_now_ms,
        )
        .ok()?;
    let selected_route = app
        .store()
        .revalidate_accepted_contact_route_authority(&proof, observed_now_ms)
        .ok()?;
    if expected_card.unsigned.route.as_ref() != Some(&selected_route) {
        return None;
    }
    Some(PairedContactDurableState {
        relationship,
        checkpoint,
        hub_cards,
        selected_route,
    })
}

#[cfg(windows)]
struct PairedContactPairPrepared {
    setup: Box<PairedContactSetup>,
    pending: Box<PendingDevicePairing>,
    qr: Box<hub_core::pairing::PairingQrPayload>,
    a1_device: hub_core::ids::DeviceId,
}

#[cfg(windows)]
struct PairedContactPairApproved {
    setup: Box<PairedContactSetup>,
    joiner_task:
        tokio::task::JoinHandle<Result<crate::DevicePairingReport, crate::DevicePairingError>>,
    pairing_server: Box<PairingApproverServer>,
    a1_device: hub_core::ids::DeviceId,
}

#[cfg(windows)]
enum PairingJoinTaskResult<T> {
    Completed(Result<T, tokio::task::JoinError>),
    TimedOut { cleanup_failed: bool },
}

#[cfg(windows)]
async fn wait_pairing_join_task<T>(
    joiner_task: &mut tokio::task::JoinHandle<T>,
    completion_timeout: Duration,
    cleanup_timeout: Duration,
) -> PairingJoinTaskResult<T> {
    match tokio::time::timeout(completion_timeout, &mut *joiner_task).await {
        Ok(result) => PairingJoinTaskResult::Completed(result),
        Err(_) => {
            joiner_task.abort();
            let cleanup_failed = tokio::time::timeout(cleanup_timeout, &mut *joiner_task)
                .await
                .is_err();
            PairingJoinTaskResult::TimedOut { cleanup_failed }
        }
    }
}

#[cfg(windows)]
struct PairedContactPairShutdown {
    setup: Box<PairedContactSetup>,
    pairing_server: Box<PairingApproverServer>,
    join_result: Result<(), &'static str>,
    cleanup_failed: bool,
}

#[cfg(windows)]
async fn paired_contact_pair_pending_phase(
    app: Arc<HubApp>,
) -> Result<Box<PendingDevicePairing>, &'static str> {
    match tokio::time::timeout(
        Duration::from_secs(30),
        Box::pin(PendingDevicePairing::start(
            app,
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )),
    )
    .await
    {
        Ok(Ok(pending)) => Ok(Box::new(pending)),
        _ => Err("pairing_start"),
    }
}

#[cfg(windows)]
async fn paired_contact_pair_prepare_phase() -> Result<Box<PairedContactPairPrepared>, &'static str>
{
    let a1 = paired_test_account()?;
    let b = paired_test_account()?;
    let a2_directory = tempfile::tempdir().map_err(|_| "a2_tempdir")?;
    let a2 = Arc::new(HubApp::open(Some(a2_directory.path())).map_err(|_| "a2_open")?);
    let a1_identity = a1
        .app
        .store()
        .local_identity()
        .map_err(|_| "a1_identity")?
        .ok_or("a1_identity_missing")?;
    let b_account = b
        .app
        .store()
        .local_identity()
        .map_err(|_| "b_identity")?
        .ok_or("b_identity_missing")?
        .account_id();
    let a1_account = a1_identity.account_id();
    let a1_device = a1_identity.device_id();
    let mut setup = Box::new(PairedContactSetup {
        a1,
        b,
        a2_directory,
        a2,
        a1_account,
        b_account,
        pairing_markers: Vec::new(),
    });
    let pending = match Box::pin(paired_contact_pair_pending_phase(Arc::clone(&setup.a2))).await {
        Ok(pending) => pending,
        Err(code) => return Err(finish_failed_setup(*setup, code, false)),
    };
    let qr = match decode_pairing_qr(pending.pairing_code().expect("forward pairing code")) {
        Ok(qr) => qr,
        _ => {
            drop(pending);
            return Err(finish_failed_setup(*setup, "pairing_decode", false));
        }
    };
    setup
        .pairing_markers
        .push(qr.session_secret.as_bytes().to_vec());
    Ok(Box::new(PairedContactPairPrepared {
        setup,
        pending,
        qr: Box::new(qr),
        a1_device,
    }))
}

#[cfg(windows)]
async fn paired_contact_pair_approve_phase(
    prepared: Box<PairedContactPairPrepared>,
) -> Result<Box<PairedContactPairApproved>, &'static str> {
    let PairedContactPairPrepared {
        setup,
        pending,
        qr,
        a1_device,
    } = *prepared;
    let joiner_task = tokio::spawn(Box::pin((*pending).complete_with_match_for_test()));
    let gate = crate::pairing_comparison::testing::RecordingGate::new(vec![
        crate::PairingComparisonDecision::Match,
    ]);
    let pairing_server = match tokio::time::timeout(
        Duration::from_secs(30),
        PairingApproverServer::approve(
            Arc::clone(&setup.a1.app),
            qr.as_ref(),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
            &gate,
        ),
    )
    .await
    {
        Ok(Ok(server)) => server,
        _ => {
            joiner_task.abort();
            let cleanup_failed = tokio::time::timeout(Duration::from_secs(10), joiner_task)
                .await
                .is_err();
            return Err(finish_failed_setup(
                *setup,
                "pairing_approve",
                cleanup_failed,
            ));
        }
    };
    Ok(Box::new(PairedContactPairApproved {
        setup,
        joiner_task,
        pairing_server: Box::new(pairing_server),
        a1_device,
    }))
}

#[cfg(windows)]
async fn paired_contact_pair_join_phase(
    approved: Box<PairedContactPairApproved>,
) -> Box<PairedContactPairShutdown> {
    let PairedContactPairApproved {
        setup,
        mut joiner_task,
        pairing_server,
        a1_device,
    } = *approved;
    let (join_result, cleanup_failed) = match Box::pin(wait_pairing_join_task(
        &mut joiner_task,
        Duration::from_secs(30),
        Duration::from_secs(10),
    ))
    .await
    {
        PairingJoinTaskResult::Completed(Ok(Ok(joined)))
            if joined.identity.account_id() == setup.a1_account
                && joined.identity.device_id() != a1_device =>
        {
            (Ok(()), false)
        }
        PairingJoinTaskResult::Completed(Ok(Ok(_))) => (Err("pairing_identity"), false),
        PairingJoinTaskResult::Completed(_) => (Err("pairing_join"), false),
        PairingJoinTaskResult::TimedOut { cleanup_failed } => (Err("pairing_join"), cleanup_failed),
    };
    Box::new(PairedContactPairShutdown {
        setup,
        pairing_server,
        join_result,
        cleanup_failed,
    })
}

#[cfg(windows)]
async fn paired_contact_pair_shutdown_phase(
    shutdown: Box<PairedContactPairShutdown>,
) -> Result<Box<PairedContactSetup>, &'static str> {
    let PairedContactPairShutdown {
        setup,
        pairing_server,
        join_result,
        cleanup_failed,
    } = *shutdown;
    let shutdown =
        tokio::time::timeout(Duration::from_secs(10), (*pairing_server).shutdown()).await;
    if !matches!(shutdown, Ok(Ok(()))) {
        return Err(finish_failed_setup(*setup, "pairing_shutdown", true));
    }
    match join_result {
        Ok(()) => Ok(setup),
        Err(code) => Err(finish_failed_setup(*setup, code, cleanup_failed)),
    }
}

#[cfg(windows)]
async fn paired_contact_pair_phase() -> Result<Box<PairedContactSetup>, &'static str> {
    let prepared = Box::pin(paired_contact_pair_prepare_phase()).await?;
    let approved = Box::pin(paired_contact_pair_approve_phase(prepared)).await?;
    let shutdown = Box::pin(paired_contact_pair_join_phase(approved)).await;
    Box::pin(paired_contact_pair_shutdown_phase(shutdown)).await
}

#[cfg(windows)]
async fn paired_contact_runtime_phase(
    setup: Box<PairedContactSetup>,
) -> Result<Box<PairedContactRuntime>, &'static str> {
    let mailbox_endpoint =
        match tokio::time::timeout(Duration::from_secs(30), paired_mailbox(190)).await {
            Ok(Ok(mailbox)) => mailbox,
            Ok(Err(code)) => return Err(finish_failed_setup(*setup, code, false)),
            Err(_) => return Err(finish_failed_setup(*setup, "mailbox_timeout", false)),
        };
    let a1_server = match tokio::time::timeout(
        Duration::from_secs(30),
        AccountProtocolServer::start(Arc::clone(&setup.a1.app), EndpointMode::LocalOnly),
    )
    .await
    {
        Ok(Ok(server)) => server,
        _ => {
            let cleanup_failed =
                cleanup_partial_runtime(None, None, None, Some(mailbox_endpoint)).await;
            return Err(finish_failed_setup(
                *setup,
                "a1_server_start",
                cleanup_failed,
            ));
        }
    };
    let b_server = match tokio::time::timeout(
        Duration::from_secs(30),
        AccountProtocolServer::start(Arc::clone(&setup.b.app), EndpointMode::LocalOnly),
    )
    .await
    {
        Ok(Ok(server)) => server,
        _ => {
            let cleanup_failed =
                cleanup_partial_runtime(None, Some(a1_server), None, Some(mailbox_endpoint)).await;
            return Err(finish_failed_setup(
                *setup,
                "b_server_start",
                cleanup_failed,
            ));
        }
    };
    let unlocked = match tokio::time::timeout(
        Duration::from_secs(30),
        setup.a2.unlock_local_device_platform_user(),
    )
    .await
    {
        Ok(Ok(unlocked)) => unlocked,
        _ => {
            let cleanup_failed = cleanup_partial_runtime(
                None,
                Some(a1_server),
                Some(b_server),
                Some(mailbox_endpoint),
            )
            .await;
            return Err(finish_failed_setup(*setup, "a2_unlock", cleanup_failed));
        }
    };
    let a2_node = match tokio::time::timeout(
        Duration::from_secs(30),
        unlocked.bind(EndpointMode::LocalOnly),
    )
    .await
    {
        Ok(Ok(node)) => node,
        _ => {
            let cleanup_failed = cleanup_partial_runtime(
                None,
                Some(a1_server),
                Some(b_server),
                Some(mailbox_endpoint),
            )
            .await;
            return Err(finish_failed_setup(*setup, "a2_bind", cleanup_failed));
        }
    };
    let (a2_identity, a2_device, a2_endpoint) = a2_node.into_runtime_parts();
    let a2_close = a2_endpoint.clone();
    let config =
        match AccountSyncRuntimeConfig::new(Duration::from_secs(5), Duration::from_secs(10)) {
            Ok(config) => config,
            Err(_) => {
                let cleanup_failed = cleanup_partial_runtime(
                    Some(a2_close),
                    Some(a1_server),
                    Some(b_server),
                    Some(mailbox_endpoint),
                )
                .await;
                return Err(finish_failed_setup(
                    *setup,
                    "runtime_config",
                    cleanup_failed,
                ));
            }
        };
    let runtime = match AccountSyncRuntime::spawn(
        Arc::clone(&setup.a2),
        a2_endpoint,
        a2_identity,
        a2_device,
        vec![AccountSyncRoute::new(
            a2_identity.account_id(),
            a1_server.identity().device_id(),
            a1_server.identity().device_generation(),
            a1_server.endpoint_addr(),
        )],
        config,
    ) {
        Ok(runtime) => runtime,
        Err(_) => {
            let cleanup_failed = cleanup_partial_runtime(
                Some(a2_close),
                Some(a1_server),
                Some(b_server),
                Some(mailbox_endpoint),
            )
            .await;
            return Err(finish_failed_setup(*setup, "runtime_spawn", cleanup_failed));
        }
    };
    let mut snapshots = runtime.subscribe();
    let startup = match wait_account_sync_snapshot(&mut snapshots, AccountSyncTrigger::Startup)
        .await
    {
        Ok(snapshot) => snapshot,
        Err(code) => {
            let shutdown_failed = tokio::time::timeout(Duration::from_secs(10), runtime.shutdown())
                .await
                .is_err();
            let partial_failed = cleanup_partial_runtime(
                Some(a2_close),
                Some(a1_server),
                Some(b_server),
                Some(mailbox_endpoint),
            )
            .await;
            return Err(finish_failed_setup(
                *setup,
                code,
                shutdown_failed || partial_failed,
            ));
        }
    };
    if startup.report.routes_considered != 1
        || startup.report.failed != 0
        || startup.report.succeeded + startup.report.deferred != 1
    {
        let runtime_failed = !matches!(
            tokio::time::timeout(Duration::from_secs(10), runtime.shutdown()).await,
            Ok(Ok(()))
        );
        let partial_failed = cleanup_partial_runtime(
            Some(a2_close),
            Some(a1_server),
            Some(b_server),
            Some(mailbox_endpoint),
        )
        .await;
        return Err(finish_failed_setup(
            *setup,
            "startup_invariant",
            runtime_failed || partial_failed,
        ));
    }
    Ok(Box::new(PairedContactRuntime {
        setup,
        runtime,
        a2_endpoint: a2_close,
        a2_account: a2_identity.account_id(),
        a1_server,
        b_server,
        mailbox_endpoint,
        snapshots,
    }))
}

#[cfg(windows)]
async fn paired_contact_accept_phase(
    runtime: Box<PairedContactRuntime>,
) -> Result<Box<PairedContactAccepted>, (Box<PairedContactRuntime>, &'static str)> {
    let result = async {
        let observed_now_ms = u64::try_from(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(|_| "accept_clock")?
                .as_millis(),
        )
        .map_err(|_| "accept_clock_range")?;
        let b_card = runtime
            .setup
            .b
            .app
            .prepared_local_hub_card(observed_now_ms)
            .map_err(|_| "accept_card")?
            .ok_or("accept_card_missing")?
            .card()
            .clone();
        if b_card.unsigned.route.is_none() {
            return Err("accept_route_missing");
        }
        let requested = authored_request(
            &runtime.setup.a1.app,
            &runtime.a1_server,
            &runtime.setup.b.app,
            117,
        );
        tokio::time::timeout(
            Duration::from_secs(30),
            send_request(
                &runtime.setup.a1.app,
                &runtime.setup.b.app,
                &runtime.a1_server,
                &runtime.b_server,
                &requested,
            ),
        )
        .await
        .map_err(|_| "accept_request_timeout")?;
        let accepted = accept_request(
            &runtime.setup.b.app,
            &runtime.b_server,
            &runtime.a1_server,
            requested.request_id,
        );
        let receipt = tokio::time::timeout(
            Duration::from_secs(30),
            send_decision(
                &runtime.b_server,
                runtime.a1_server.endpoint_addr(),
                &accepted,
            ),
        )
        .await
        .map_err(|_| "accept_response_timeout")?;
        runtime
            .setup
            .b
            .app
            .deliveries()
            .apply_receipt_exchange(&receipt, observed_now_ms + 1)
            .map_err(|_| "accept_receipt")?;
        for (app, local, peer) in [
            (
                &runtime.setup.a1.app,
                runtime.setup.a1_account,
                runtime.setup.b_account,
            ),
            (
                &runtime.setup.b.app,
                runtime.setup.b_account,
                runtime.setup.a1_account,
            ),
        ] {
            let checkpoint = app
                .store()
                .account_views()
                .materialize_current_checkpoint(local)
                .map_err(|_| "accept_checkpoint")?
                .ok_or("accept_checkpoint_missing")?;
            if !checkpoint_has_accepted_contact(&checkpoint, peer) {
                return Err("accept_checkpoint_state");
            }
        }
        let relationship = runtime
            .setup
            .a1
            .app
            .store()
            .documents()
            .catalog_entries(runtime.setup.a1_account)
            .map_err(|_| "accept_catalog")?
            .into_iter()
            .find_map(|entry| {
                entry
                    .descriptor
                    .relationship
                    .filter(|body| body.peer_account == runtime.setup.b_account)
            })
            .ok_or("accept_relationship_missing")?;
        let relationship = RelationshipDocumentDescriptor::new(relationship)
            .map_err(|_| "accept_relationship_descriptor")?;
        let mut frozen_relationship = runtime
            .setup
            .a1
            .app
            .store()
            .documents()
            .get_relationship(&relationship)
            .map_err(|_| "accept_relationship")?
            .ok_or("accept_relationship_missing")?;
        frozen_relationship.heads.sort_unstable();
        if frozen_relationship.heads.is_empty() {
            return Err("accept_relationship_heads");
        }
        Ok((relationship, frozen_relationship, b_card, observed_now_ms))
    }
    .await;
    match result {
        Ok((relationship, frozen_relationship, b_card, observed_now_ms)) => {
            Ok(Box::new(PairedContactAccepted {
                runtime,
                relationship,
                frozen_relationship,
                b_card,
                observed_now_ms,
            }))
        }
        Err(code) => Err((runtime, code)),
    }
}

#[cfg(windows)]
async fn paired_contact_convergence_phase(
    phase: Box<PairedContactAccepted>,
) -> (
    Box<PairedContactAccepted>,
    Result<PairedContactDurableState, &'static str>,
) {
    let mut phase = phase;
    let stable = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let Some(mut state) = paired_contact_durable_state(
                &phase.runtime.setup.a2,
                phase.runtime.a2_account,
                phase.runtime.setup.b_account,
                &phase.relationship,
                &phase.b_card,
                phase.observed_now_ms,
            ) {
                state.relationship.heads.sort_unstable();
                if state.relationship.heads == phase.frozen_relationship.heads {
                    break Some(state);
                }
            }
            if phase.runtime.snapshots.changed().await.is_err() {
                break None;
            }
        }
    })
    .await;
    let Ok(Some(stable)) = stable else {
        return (phase, Err("convergence_timeout"));
    };
    let frozen_a1 = phase
        .runtime
        .setup
        .a1
        .app
        .store()
        .documents()
        .get_relationship(&phase.relationship)
        .map_err(|_| "a1_relationship")
        .and_then(|value| value.ok_or("a1_relationship_missing"));
    let Ok(mut frozen_a1) = frozen_a1 else {
        return (phase, Err("a1_relationship"));
    };
    frozen_a1.heads.sort_unstable();
    if frozen_a1 != phase.frozen_relationship {
        return (phase, Err("a1_changed"));
    }
    drop(phase.runtime.snapshots.borrow_and_update());
    for _ in 0..2 {
        // Quiet routes now back off instead of polling every five seconds.
        // A real same-route reconciliation explicitly requests each no-op pass;
        // the pass must preserve the exact accepted relationship/card state.
        let route = AccountSyncRoute::new(
            phase.runtime.a2_account,
            phase.runtime.a1_server.identity().device_id(),
            phase.runtime.a1_server.identity().device_generation(),
            phase.runtime.a1_server.endpoint_addr(),
        );
        let interval = match wait_next_prompted_pass(
            &phase.runtime.runtime,
            route,
            &mut phase.runtime.snapshots,
        )
        .await
        {
            Ok(snapshot) => snapshot,
            Err(reason) => return (phase, Err(reason)),
        };
        if interval.report.failed != 0
            || interval.report.routes_considered != 1
            || interval.report.succeeded + interval.report.deferred != 1
            || interval.report.changed_routes != 0
        {
            eprintln!("paired contact prompted sync failed invariants: {interval:?}");
            return (phase, Err("interval_failed"));
        }
        let Some(mut current) = paired_contact_durable_state(
            &phase.runtime.setup.a2,
            phase.runtime.a2_account,
            phase.runtime.setup.b_account,
            &phase.relationship,
            &phase.b_card,
            phase.observed_now_ms,
        ) else {
            return (phase, Err("interval_state_missing"));
        };
        current.relationship.heads.sort_unstable();
        if current != stable {
            return (phase, Err("interval_state_changed"));
        }
        let current_a1 = phase
            .runtime
            .setup
            .a1
            .app
            .store()
            .documents()
            .get_relationship(&phase.relationship)
            .map_err(|_| "interval_a1_relationship")
            .and_then(|value| value.ok_or("interval_a1_relationship_missing"));
        let Ok(mut current_a1) = current_a1 else {
            return (phase, Err("interval_a1_relationship"));
        };
        current_a1.heads.sort_unstable();
        if current_a1 != phase.frozen_relationship {
            return (phase, Err("interval_a1_changed"));
        }
    }
    (phase, Ok(stable))
}

#[cfg(windows)]
struct PairedContactShutdownResources {
    setup: Option<Box<PairedContactSetup>>,
    runtime: Option<AccountSyncRuntime>,
    a2_endpoint: Option<hub_net::IrohEndpoint>,
    a1_server: Option<AccountProtocolServer>,
    b_server: Option<AccountProtocolServer>,
    mailbox_endpoint: Option<hub_net::IrohEndpoint>,
    cleanup_failed: bool,
}

#[cfg(windows)]
struct PairedContactCleanupState {
    shutdown: Option<Box<PairedContactShutdownResources>>,
    stable: Result<PairedContactDurableState, &'static str>,
    relationship: RelationshipDocumentDescriptor,
    b_card: hub_core::hub_card::HubCard,
    observed_now_ms: u64,
    a2_account: hub_core::ids::AccountId,
}

#[cfg(windows)]
fn prepare_paired_contact_cleanup(
    phase: Box<PairedContactAccepted>,
    stable: Result<PairedContactDurableState, &'static str>,
) -> Box<PairedContactCleanupState> {
    let PairedContactAccepted {
        runtime,
        relationship,
        b_card,
        observed_now_ms,
        ..
    } = *phase;
    let (shutdown, a2_account) = prepare_paired_contact_shutdown(runtime);
    Box::new(PairedContactCleanupState {
        shutdown: Some(shutdown),
        stable,
        relationship,
        b_card,
        observed_now_ms,
        a2_account,
    })
}

#[cfg(windows)]
async fn shutdown_paired_contact_runtime(
    mut state: Box<PairedContactShutdownResources>,
) -> Box<PairedContactShutdownResources> {
    let Some(runtime) = state.runtime.take() else {
        state.cleanup_failed = true;
        return state;
    };
    state.cleanup_failed |= !matches!(
        tokio::time::timeout(Duration::from_secs(10), runtime.shutdown()).await,
        Ok(Ok(()))
    );
    state
}

#[cfg(windows)]
async fn shutdown_paired_contact_a2_endpoint(
    mut state: Box<PairedContactShutdownResources>,
) -> Box<PairedContactShutdownResources> {
    let Some(endpoint) = state.a2_endpoint.take() else {
        state.cleanup_failed = true;
        return state;
    };
    state.cleanup_failed |= tokio::time::timeout(Duration::from_secs(10), endpoint.close())
        .await
        .is_err();
    state
}

#[cfg(windows)]
async fn shutdown_paired_contact_a1_server(
    mut state: Box<PairedContactShutdownResources>,
) -> Box<PairedContactShutdownResources> {
    let Some(server) = state.a1_server.take() else {
        state.cleanup_failed = true;
        return state;
    };
    state.cleanup_failed |= !matches!(
        tokio::time::timeout(Duration::from_secs(10), server.shutdown()).await,
        Ok(Ok(()))
    );
    state
}

#[cfg(windows)]
async fn shutdown_paired_contact_b_server(
    mut state: Box<PairedContactShutdownResources>,
) -> Box<PairedContactShutdownResources> {
    let Some(server) = state.b_server.take() else {
        state.cleanup_failed = true;
        return state;
    };
    state.cleanup_failed |= !matches!(
        tokio::time::timeout(Duration::from_secs(10), server.shutdown()).await,
        Ok(Ok(()))
    );
    state
}

#[cfg(windows)]
async fn shutdown_paired_contact_mailbox(
    mut state: Box<PairedContactShutdownResources>,
) -> Box<PairedContactShutdownResources> {
    let Some(endpoint) = state.mailbox_endpoint.take() else {
        state.cleanup_failed = true;
        return state;
    };
    state.cleanup_failed |= tokio::time::timeout(Duration::from_secs(10), endpoint.close())
        .await
        .is_err();
    state
}

#[cfg(windows)]
async fn drive_paired_contact_shutdown(
    state: Box<PairedContactShutdownResources>,
) -> Box<PairedContactShutdownResources> {
    let state = Box::pin(shutdown_paired_contact_runtime(state)).await;
    let state = Box::pin(shutdown_paired_contact_a2_endpoint(state)).await;
    let state = Box::pin(shutdown_paired_contact_a1_server(state)).await;
    let state = Box::pin(shutdown_paired_contact_b_server(state)).await;
    Box::pin(shutdown_paired_contact_mailbox(state)).await
}

#[cfg(windows)]
fn finish_paired_contact_cleanup_reopen(
    mut state: Box<PairedContactCleanupState>,
) -> Result<(), &'static str> {
    let mut shutdown = state.shutdown.take().ok_or("cleanup_state_missing")?;
    let setup = shutdown.setup.take().ok_or("cleanup_setup_missing")?;
    let cleaned = drop_and_scan_paired_contact_setup(*setup);
    if shutdown.cleanup_failed {
        return Err("cleanup_failed");
    }
    let cleaned = cleaned?;
    let a2_path = cleaned._a2_directory.path().to_path_buf();
    let b_account = cleaned._b_account;
    let stable = state.stable?;
    let reopened = HubApp::open(Some(&a2_path)).map_err(|_| "reopen_failed")?;
    let mut reopened_state = paired_contact_durable_state(
        &reopened,
        state.a2_account,
        b_account,
        &state.relationship,
        &state.b_card,
        state.observed_now_ms,
    )
    .ok_or("reopen_state_missing")?;
    reopened_state.relationship.heads.sort_unstable();
    if reopened_state != stable {
        return Err("reopen_state_changed");
    }
    drop(reopened);
    drop(cleaned);
    Ok(())
}

#[cfg(windows)]
async fn paired_contact_cleanup_reopen_phase(
    phase: Box<PairedContactAccepted>,
    stable: Result<PairedContactDurableState, &'static str>,
) -> Result<(), &'static str> {
    let mut state = prepare_paired_contact_cleanup(phase, stable);
    let Some(shutdown) = state.shutdown.take() else {
        return Err("cleanup_state_missing");
    };
    let shutdown = Box::pin(drive_paired_contact_shutdown(shutdown)).await;
    state.shutdown = Some(shutdown);
    finish_paired_contact_cleanup_reopen(state)
}

#[cfg(windows)]
fn scan_owned_roots_for_markers(
    roots: &[std::path::PathBuf],
    markers: &[Vec<u8>],
) -> Result<(), &'static str> {
    use std::io::Read as _;

    const MAX_FILES: usize = 4_096;
    const MAX_BYTES: u64 = 64 * 1024 * 1024;
    let mut pending = roots.to_vec();
    let mut files = 0_usize;
    let mut bytes = 0_u64;
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).map_err(|_| "scan_read_dir")? {
            let entry = entry.map_err(|_| "scan_entry")?;
            let file_type = entry.file_type().map_err(|_| "scan_file_type")?;
            if file_type.is_dir() {
                pending.push(entry.path());
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            files = files.checked_add(1).ok_or("scan_file_count")?;
            if files > MAX_FILES {
                return Err("scan_file_limit");
            }
            let metadata = entry.metadata().map_err(|_| "scan_metadata")?;
            let remaining = MAX_BYTES.checked_sub(bytes).ok_or("scan_byte_count")?;
            if metadata.len() > remaining {
                return Err("scan_byte_limit");
            }
            let mut contents = Vec::new();
            std::fs::File::open(entry.path())
                .map_err(|_| "scan_open")?
                .take(remaining + 1)
                .read_to_end(&mut contents)
                .map_err(|_| "scan_read")?;
            bytes = bytes
                .checked_add(u64::try_from(contents.len()).map_err(|_| "scan_byte_count")?)
                .ok_or("scan_byte_count")?;
            if bytes > MAX_BYTES {
                return Err("scan_byte_limit");
            }
            if markers.iter().any(|marker| {
                !marker.is_empty()
                    && contents
                        .windows(marker.len())
                        .any(|window| window == marker.as_slice())
            }) {
                return Err("scan_marker_retained");
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn pairing_join_timeout_aborts_and_reaps_task() {
    let mut joiner_task = tokio::spawn(std::future::pending::<()>());
    let result = Box::pin(wait_pairing_join_task(
        &mut joiner_task,
        Duration::ZERO,
        Duration::from_secs(1),
    ))
    .await;
    assert!(matches!(
        result,
        PairingJoinTaskResult::TimedOut {
            cleanup_failed: false
        }
    ));
    assert!(joiner_task.is_finished());
}

#[cfg(windows)]
#[tokio::test]
async fn paired_device_background_syncs_new_accepted_contact() {
    let setup = match Box::pin(paired_contact_pair_phase()).await {
        Ok(setup) => setup,
        Err(code) => {
            assert_eq!(Err(code), Ok(()));
            return;
        }
    };
    let runtime = match Box::pin(paired_contact_runtime_phase(setup)).await {
        Ok(runtime) => runtime,
        Err(code) => {
            assert_eq!(Err(code), Ok(()));
            return;
        }
    };
    let accepted = match Box::pin(paired_contact_accept_phase(runtime)).await {
        Ok(accepted) => accepted,
        Err((runtime, code)) => {
            let code = Box::pin(cleanup_failed_runtime(runtime, code)).await;
            assert_eq!(Err(code), Ok(()));
            return;
        }
    };
    let (accepted, stable) = Box::pin(paired_contact_convergence_phase(accepted)).await;
    let result = Box::pin(paired_contact_cleanup_reopen_phase(accepted, stable)).await;
    assert_eq!(result, Ok(()));
}

#[tokio::test]
async fn forced_live_failure_persists_receipt_marker_and_governance_before_reopen() {
    let receiver_directory = tempfile::tempdir().unwrap();
    let receiver_app = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    receiver_app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    crate::friend_test_support::install_windows(&receiver_app);
    let sender = TestAccount::new();
    let mailbox = mailbox(181).await;
    let receiver_server =
        AccountProtocolServer::start(Arc::clone(&receiver_app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let sender_server =
        AccountProtocolServer::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let authored = authored_decision(
        &sender.app,
        &sender_server,
        &receiver_app,
        &receiver_server,
        21,
    );
    let packet_id = authored.decision.packet.packet_id;
    let receiver_account = receiver_server.identity().account_id();
    fail_next_live_publication(packet_id);

    let receipt = send_decision(&sender_server, receiver_server.endpoint_addr(), &authored).await;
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
            .materialize_current_checkpoint(receiver_account)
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
    let mailbox = mailbox(182).await;
    let receiver_runtime =
        AccountNetworkRuntime::start(Arc::clone(&receiver.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let sender_server =
        AccountProtocolServer::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let authored = authored_decision(
        &sender.app,
        &sender_server,
        &receiver.app,
        &receiver_runtime.server,
        22,
    );
    let packet_id = authored.decision.packet.packet_id;
    let receiver_account = receiver_runtime.identity().account_id();
    let mut snapshots = receiver_runtime.subscribe_relationship_publication();
    let mut invalidations = receiver.app.subscribe_state_invalidations();
    fail_next_live_publication(packet_id);

    let receipt = send_decision(&sender_server, receiver_runtime.endpoint_addr(), &authored).await;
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
                == [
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
    let mailbox = mailbox(183).await;
    let runtime = AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly)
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
                        .set(
                            device.signing_device(),
                            ProfileUpdate {
                                display_name: ProfileDisplayName::new("Startup race".to_owned())
                                    .unwrap(),
                                about: Some(BoundedString::new("fresh state".to_owned()).unwrap()),
                                status: None,
                                avatar: ProfileAvatarUpdate::Keep,
                                banner: crate::ProfileBannerUpdate::Keep,
                                automated: None,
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
    let mailbox = mailbox(188).await;

    let runtime = AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    assert_eq!(bind_count.load(Ordering::SeqCst), 1);
    let checkpoint = account
        .app
        .store()
        .account_views()
        .materialize_current_checkpoint(account_id)
        .unwrap()
        .unwrap();
    let profile = checkpoint.snapshot.id_body.profile.clone().unwrap();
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
    let mailbox = mailbox(185).await;

    let runtime = AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly)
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
    let mailbox = mailbox(186).await;

    let error =
        match AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly).await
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
    let mailbox = mailbox(187).await;

    let error =
        match AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly).await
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
    let mailbox = mailbox(184).await;
    let first = AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly)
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
    let duplicate =
        match AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly).await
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
        AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly)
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

/// Plan slice N1: the local-only transport has no relays, so a custom choice
/// runs no fallback monitor there, and the runtime reports its relays off
/// while it runs and once it stopped.
#[tokio::test]
async fn a_relay_less_runtime_ignores_a_custom_relay_choice_and_reports_off() {
    let account = TestAccount::new();
    let mailbox = mailbox(189).await;
    let relay_status = hub_net::RelayStatusPublisher::default();
    relay_status.publish(
        &hub_net::RelayChoice::Default,
        hub_net::RelayRouteStatus::Default,
    );
    let custom = hub_net::CustomRelays::parse(&["https://relay.example.org"]).unwrap();
    let runtime = AccountNetworkRuntime::start_with_config(
        Arc::clone(&account.app),
        EndpointMode::LocalOnly,
        AccountNetworkRuntimeConfig {
            relays: hub_net::RelayChoice::Custom(custom.clone()),
            relay_status: Some(relay_status.clone()),
            ..AccountNetworkRuntimeConfig::default()
        },
    )
    .await
    .unwrap();
    assert!(runtime.relay_fallback.is_none());
    assert_eq!(
        relay_status.current().status,
        hub_net::RelayRouteStatus::Off
    );
    assert_eq!(runtime.endpoint().addr().relay_urls().count(), 0);

    relay_status.publish(
        &hub_net::RelayChoice::Default,
        hub_net::RelayRouteStatus::Default,
    );
    runtime.shutdown().await.unwrap();
    assert_eq!(
        relay_status.current().status,
        hub_net::RelayRouteStatus::Off
    );
    // The status carries the choice of the runtime that published it.
    assert_eq!(
        relay_status.current().choice,
        hub_net::RelayChoice::Custom(custom)
    );
    mailbox.close().await;
}

/// R-NET-4: an optional subsystem that does not start leaves the runtime
/// started and reports it -- here mailbox polling, with a configuration it
/// refuses -- and the rest of the network runs on.
#[tokio::test]
async fn live_dm_typing_real_peer_coalesces_expires_and_never_writes_any_database() {
    use hub_core::{
        friend::FriendPacketBody,
        wire::{ContentType, WireVersion},
    };
    use hub_net::{FriendPacketClient, FriendTypingSendOutcome};
    let sender = TestAccount::new();
    let receiver = TestAccount::new();
    let mailbox = mailbox(219).await;
    let source = AccountProtocolServer::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let target = AccountProtocolServer::start(Arc::clone(&receiver.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let requested = authored_request(&sender.app, &source, &receiver.app, 39);
    let request_id = requested.request_id;
    send_request(&sender.app, &receiver.app, &source, &target, &requested).await;
    let accepted = accept_request(&receiver.app, &target, &source, request_id);
    let receipt = send_decision(&target, source.endpoint_addr(), &accepted).await;
    receiver
        .app
        .deliveries()
        .apply_receipt_exchange(&receipt, hub_core::time::unix_now_ms_saturating())
        .unwrap();
    let peer = target.identity().account_id();
    let local = source.identity().account_id();
    sender.app.rebuild_account_view(local).unwrap();
    receiver.app.rebuild_account_view(peer).unwrap();
    // No normal packet connection exists yet. Typing neither dials nor writes.
    let before_sender = sender.app.store().persisted_rows_fingerprint().unwrap();
    let before_receiver = receiver.app.store().persisted_rows_fingerprint().unwrap();
    assert_eq!(
        source.send_dm_typing(peer, true).await.unwrap(),
        crate::DmTypingSendOutcome::NoLiveConnection
    );
    assert!(sender.app.friend_packet_connections.is_empty());
    assert_eq!(
        sender.app.store().persisted_rows_fingerprint().unwrap(),
        before_sender
    );
    assert_eq!(
        receiver.app.store().persisted_rows_fingerprint().unwrap(),
        before_receiver
    );

    // A real authenticated/receipted DM warms precisely the normal shared pool.
    let device = source.signing_device();
    let delivery = sender
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&device),
            sender.app.current_manifest_authority(local).unwrap(),
            peer,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "real warm DM",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            3000,
            &mut PatternEntropy(231),
        )
        .unwrap();
    let authority = sender
        .app
        .prepare_packet_authority(&delivery.envelope, &device)
        .unwrap();
    let client = FriendPacketClient::new()
        .with_connection_pool(sender.app.friend_packet_connections.clone());
    let receipt = client
        .send(
            source.endpoint(),
            target.endpoint_addr(),
            &FriendPacketBody {
                ext: Default::default(),
                version: WireVersion::new(),
                authority: authority.carrier,
                packet: delivery.envelope.clone(),
            },
            &authority.page_plan,
        )
        .await
        .unwrap();
    assert_eq!(
        receipt.body.receipt.unsigned.packet_id,
        delivery.envelope.packet_id
    );
    assert_eq!(sender.app.friend_packet_connections.len(), 1);
    let before_sender = sender.app.store().persisted_rows_fingerprint().unwrap();
    let before_receiver = receiver.app.store().persisted_rows_fingerprint().unwrap();
    let mut notices = receiver.app.subscribe_dm_typing(peer).unwrap();
    assert_eq!(
        source.send_dm_typing(peer, true).await.unwrap(),
        crate::DmTypingSendOutcome::Written
    );
    let on = tokio::time::timeout(Duration::from_secs(10), notices.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(on.account_id, peer);
    assert_eq!(on.peer_account_id, local);
    assert!(on.active);
    assert!(receiver.app.dm_typing_active(peer, local));
    assert_eq!(
        source.send_dm_typing(peer, true).await.unwrap(),
        crate::DmTypingSendOutcome::Coalesced
    );
    assert!(matches!(
        notices.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let off = tokio::time::timeout(Duration::from_secs(10), notices.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !off.active,
        "the real inbound state expires without another message"
    );
    assert_eq!(off.generation, on.generation);
    assert!(!receiver.app.dm_typing_active(peer, local));
    assert_eq!(
        sender.app.store().persisted_rows_fingerprint().unwrap(),
        before_sender
    );
    assert_eq!(
        receiver.app.store().persisted_rows_fingerprint().unwrap(),
        before_receiver
    );
    assert_eq!(
        sender.app.friend_packet_connections.len(),
        1,
        "typing reused one established connection"
    );

    // Bypass the honest App coalescer to model an accepted malicious sender.
    // The receiver's connection/shared-device gates independently bound work,
    // events, and renewed deadlines, while the real transport remains usable.
    let make_notice = |active| hub_core::dm_typing::DmTypingUnsigned {
        version: WireVersion::new(),
        from_account: local,
        to_account: peer,
        from_device: device.device_id(),
        device_generation: device.generation(),
        sequence: 0,
        active,
        ext: Default::default(),
    };
    assert_eq!(
        client
            .send_typing_on_live_connection(
                source.endpoint(),
                target.endpoint().id(),
                &device,
                make_notice(true)
            )
            .await
            .unwrap(),
        FriendTypingSendOutcome::Written
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(10), notices.recv())
            .await
            .unwrap()
            .unwrap()
            .active
    );
    assert_eq!(
        client
            .send_typing_on_live_connection(
                source.endpoint(),
                target.endpoint().id(),
                &device,
                make_notice(false)
            )
            .await
            .unwrap(),
        FriendTypingSendOutcome::Written
    );
    assert!(
        !tokio::time::timeout(Duration::from_secs(10), notices.recv())
            .await
            .unwrap()
            .unwrap()
            .active
    );
    let observed = receiver.app.dm_typing_received_slots_for_test();
    let mut attempts = 0;
    let until = tokio::time::Instant::now() + Duration::from_millis(250);
    while attempts < 16 && tokio::time::Instant::now() < until {
        client
            .send_typing_on_live_connection(
                source.endpoint(),
                target.endpoint().id(),
                &device,
                make_notice(attempts % 2 == 0),
            )
            .await
            .unwrap();
        attempts += 1;
    }
    assert!(attempts > 0);
    assert!(!receiver.app.dm_typing_active(peer, local));
    assert_eq!(
        receiver.app.dm_typing_received_slots_for_test(),
        observed,
        "flooded seqs renew neither slots nor expiry"
    );
    assert!(matches!(
        notices.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert_eq!(
        sender.app.store().persisted_rows_fingerprint().unwrap(),
        before_sender
    );
    assert_eq!(
        receiver.app.store().persisted_rows_fingerprint().unwrap(),
        before_receiver
    );

    // Current accepted-contact authority is required again on every notice.
    receiver
        .app
        .friend_private_decisions()
        .remove_friend(&target.signing_device(), local, 9000)
        .unwrap();
    let before_receiver = receiver.app.store().persisted_rows_fingerprint().unwrap();
    let unsigned = hub_core::dm_typing::DmTypingUnsigned {
        version: WireVersion::new(),
        from_account: local,
        to_account: peer,
        from_device: device.device_id(),
        device_generation: device.generation(),
        sequence: 0,
        active: true,
        ext: Default::default(),
    };
    assert_eq!(
        client
            .send_typing_on_live_connection(
                source.endpoint(),
                target.endpoint().id(),
                &device,
                unsigned
            )
            .await
            .unwrap(),
        FriendTypingSendOutcome::Written
    );
    assert!(
        !receiver.app.dm_typing_active(peer, local),
        "a removed contact cannot revive typing"
    );
    assert_eq!(
        receiver.app.store().persisted_rows_fingerprint().unwrap(),
        before_receiver
    );
    source.shutdown().await.unwrap();
    target.shutdown().await.unwrap();
    mailbox.close().await;
}

/// Note 33, S7: a DM instance's realtime frame reaches the friend's joined view
/// over the live connection and nowhere else, nothing is written to either
/// store, a frame with no live connection is gone, and a frame over the
/// sender's bucket is dropped before it leaves.
#[tokio::test]
async fn live_dm_app_realtime_round_trip_drops_offline_and_over_budget_and_writes_nothing() {
    use hub_core::{
        friend::FriendPacketBody,
        wire::{ContentType, WireVersion},
    };
    use hub_net::FriendPacketClient;
    let sender = TestAccount::new();
    let receiver = TestAccount::new();
    let mailbox = mailbox(232).await;
    let source = AccountProtocolServer::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let target = AccountProtocolServer::start(Arc::clone(&receiver.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let requested = authored_request(&sender.app, &source, &receiver.app, 41);
    let request_id = requested.request_id;
    send_request(&sender.app, &receiver.app, &source, &target, &requested).await;
    let accepted = accept_request(&receiver.app, &target, &source, request_id);
    let receipt = send_decision(&target, source.endpoint_addr(), &accepted).await;
    receiver
        .app
        .deliveries()
        .apply_receipt_exchange(&receipt, hub_core::time::unix_now_ms_saturating())
        .unwrap();
    let peer = target.identity().account_id();
    let local = source.identity().account_id();
    sender.app.rebuild_account_view(local).unwrap();
    receiver.app.rebuild_account_view(peer).unwrap();

    // The same DM instance on both sides, each naming the other as its peer.
    let instance = hub_core::webxdc::dm_instance_id(local, peer, &[4; 32]);
    let row = |account, other| hub_store::WebxdcInstance {
        account,
        instance,
        created_by: local,
        place: hub_store::WebxdcPlace::Dm {
            peer: other,
            message_delivery_id: hub_core::ids::DeliveryId::from_bytes([3; 16]),
        },
        salt: [4; 32],
        manifest_name: "Board".to_owned(),
        icon_hash: None,
        bundle_hash: [7; 32],
        bundle: hub_store::WebxdcBundleRef {
            content_id: hub_core::ids::ContentId::from_bytes([5; 32]),
            ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([6; 32]),
            ciphertext_bytes: 2,
            plaintext_bytes: 1,
            file_name: "board.xdc".to_owned(),
            media_type: "application/x-webxdc".to_owned(),
        },
        next_sequence: 1,
        next_serial: 1,
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms: 1,
        mode: Default::default(),
    };
    for (app, server, account, other) in [
        (&sender.app, &source, local, peer),
        (&receiver.app, &target, peer, local),
    ] {
        let key = hub_crypto::WebxdcStorageKey::for_device(&server.signing_device());
        app.store()
            .webxdc_state()
            .insert_instance(&key, &row(account, other))
            .unwrap();
    }
    let mut channel = receiver.app.join_webxdc_realtime(peer, instance).unwrap();
    let typing = source.dm_typing_sender();
    // Not joined on the sending device: nothing is sent.
    assert!(matches!(
        typing.send_app_realtime(instance, b"early".to_vec()).await,
        Err(crate::WebxdcRealtimeError::NotJoined)
    ));
    let _own = sender.app.join_webxdc_realtime(local, instance).unwrap();
    // No live connection yet: the frame is gone, never dialed or queued.
    assert_eq!(
        typing
            .send_app_realtime(instance, b"offline".to_vec())
            .await
            .unwrap(),
        crate::WebxdcRealtimeSendOutcome::NoLiveConnection
    );
    assert!(sender.app.friend_packet_connections.is_empty());

    // A real receipted DM warms the shared connection pool.
    let device = source.signing_device();
    let delivery = sender
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&device),
            sender.app.current_manifest_authority(local).unwrap(),
            peer,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "warm",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            3000,
            &mut PatternEntropy(233),
        )
        .unwrap();
    let authority = sender
        .app
        .prepare_packet_authority(&delivery.envelope, &device)
        .unwrap();
    FriendPacketClient::new()
        .with_connection_pool(sender.app.friend_packet_connections.clone())
        .send(
            source.endpoint(),
            target.endpoint_addr(),
            &FriendPacketBody {
                ext: Default::default(),
                version: WireVersion::new(),
                authority: authority.carrier,
                packet: delivery.envelope.clone(),
            },
            &authority.page_plan,
        )
        .await
        .unwrap();
    let before_sender = sender.app.store().persisted_rows_fingerprint().unwrap();
    let before_receiver = receiver.app.store().persisted_rows_fingerprint().unwrap();
    assert!(
        channel.frames.try_recv().is_err(),
        "the offline frame never arrives"
    );

    assert_eq!(
        typing
            .send_app_realtime(instance, b"move e4".to_vec())
            .await
            .unwrap(),
        crate::WebxdcRealtimeSendOutcome::Written
    );
    let frame = tokio::time::timeout(Duration::from_secs(10), channel.frames.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(frame, b"move e4");

    // The sender's own bucket: the burst passes, the next large frame is
    // dropped before it leaves the device.
    assert_eq!(
        typing
            .send_app_realtime(instance, vec![7; 120_000])
            .await
            .unwrap(),
        crate::WebxdcRealtimeSendOutcome::Written
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), channel.frames.recv())
            .await
            .unwrap()
            .unwrap()
            .len(),
        120_000
    );
    assert!(matches!(
        typing.send_app_realtime(instance, vec![8; 60_000]).await,
        Err(crate::WebxdcRealtimeError::OverBudget)
    ));
    assert!(matches!(
        typing.send_app_realtime(instance, vec![9; 128_001]).await,
        Err(crate::WebxdcRealtimeError::TooLarge)
    ));

    // A view that left gets nothing more, and the frame is not kept for it.
    receiver.app.leave_webxdc_realtime(peer, instance);
    assert!(channel.frames.recv().await.is_none());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        typing
            .send_app_realtime(instance, b"after leave".to_vec())
            .await
            .unwrap(),
        crate::WebxdcRealtimeSendOutcome::Written
    );
    let mut rejoined = receiver.app.join_webxdc_realtime(peer, instance).unwrap();
    assert!(rejoined.frames.try_recv().is_err(), "nothing is replayed");

    // Nothing realtime touched either store.
    assert_eq!(
        sender.app.store().persisted_rows_fingerprint().unwrap(),
        before_sender
    );
    assert_eq!(
        receiver.app.store().persisted_rows_fingerprint().unwrap(),
        before_receiver
    );
    source.shutdown().await.unwrap();
    target.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn live_dm_typing_lock_epoch_clears_and_closes_subscription_without_another_endpoint() {
    let account = TestAccount::new();
    let mailbox = mailbox(220).await;
    let server = AccountProtocolServer::start(Arc::clone(&account.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let identity = server.identity();
    let endpoint = server.endpoint().id();
    let mut events = account
        .app
        .subscribe_dm_typing(identity.account_id())
        .unwrap();
    server.cancel_dm_typing();
    assert!(matches!(
        events.recv().await,
        Err(tokio::sync::broadcast::error::RecvError::Closed)
    ));
    assert!(matches!(
        account.app.subscribe_dm_typing(identity.account_id()),
        Err(crate::DmTypingError::Closed)
    ));
    assert!(matches!(
        server
            .send_dm_typing(hub_core::ids::AccountId::from_bytes([99; 32]), true)
            .await,
        Err(crate::DmTypingError::Closed)
    ));
    assert_eq!(server.endpoint().id(), endpoint);
    server.shutdown().await.unwrap();
    mailbox.close().await;
}

/// A stopped network lets go of the friend-packet connections it pooled, which hold its
/// endpoint's socket for as long as they are held (up to the pool's 15 s quiet period): a restart
/// right after the stop binds the loopback port the device's route pins.
#[tokio::test]
async fn a_restart_right_after_a_stop_rebinds_the_pinned_port_its_pooled_connections_held() {
    use hub_core::{
        friend::FriendPacketBody,
        wire::{ContentType, WireVersion},
    };
    use hub_net::FriendPacketClient;
    let loopback_port = |endpoint: &hub_net::IrohEndpoint| {
        endpoint
            .addr()
            .ip_addrs()
            .find(|address| address.ip().is_loopback())
            .map(|address| address.port())
            .expect("a local-only endpoint has a loopback address")
    };
    let sender = TestAccount::new();
    let receiver = TestAccount::new();
    let mailbox = mailbox(221).await;
    let runtime = AccountNetworkRuntime::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let target = AccountProtocolServer::start(Arc::clone(&receiver.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let source = &runtime.server;
    let requested = authored_request(&sender.app, source, &receiver.app, 41);
    send_request(&sender.app, &receiver.app, source, &target, &requested).await;
    let accepted = accept_request(&receiver.app, &target, source, requested.request_id);
    let receipt = send_decision(&target, source.endpoint_addr(), &accepted).await;
    receiver
        .app
        .deliveries()
        .apply_receipt_exchange(&receipt, hub_core::time::unix_now_ms_saturating())
        .unwrap();
    let local = source.identity().account_id();
    let peer = target.identity().account_id();
    sender.app.rebuild_account_view(local).unwrap();
    receiver.app.rebuild_account_view(peer).unwrap();

    // A delivered DM pools its connection, as every delivery attempt does.
    let device = source.signing_device();
    let delivery = sender
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&device),
            sender.app.current_manifest_authority(local).unwrap(),
            peer,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "pooled DM",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            3000,
            &mut PatternEntropy(241),
        )
        .unwrap();
    let authority = sender
        .app
        .prepare_packet_authority(&delivery.envelope, &device)
        .unwrap();
    FriendPacketClient::new()
        .with_connection_pool(sender.app.friend_packet_connections.clone())
        .send(
            source.endpoint(),
            target.endpoint_addr(),
            &FriendPacketBody {
                ext: Default::default(),
                version: WireVersion::new(),
                authority: authority.carrier,
                packet: delivery.envelope.clone(),
            },
            &authority.page_plan,
        )
        .await
        .unwrap();
    assert!(!sender.app.friend_packet_connections.is_empty());
    let port = loopback_port(runtime.endpoint());

    runtime.shutdown().await.unwrap();
    let restarted = AccountNetworkRuntime::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
        .await
        .unwrap_or_else(|error| panic!("restart on pinned port {port}: {error:?}"));
    assert_eq!(loopback_port(restarted.endpoint()), port);

    restarted.shutdown().await.unwrap();
    target.shutdown().await.unwrap();
    mailbox.close().await;
}

/// LOW-5 (TH-32): a friend request's work runs within the receiver's friend-request work
/// permits. While other answers hold them all, the request is read and then waits, none of it
/// stored; once one is free it is received and answered.
#[tokio::test]
async fn a_friend_request_waits_for_the_receivers_work_permits() {
    let receiver = TestAccount::new();
    let sender = TestAccount::new();
    let mailbox = mailbox(183).await;
    let receiver_server =
        AccountProtocolServer::start(Arc::clone(&receiver.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let sender_server =
        AccountProtocolServer::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let authored = authored_request(&sender.app, &sender_server, &receiver.app, 23);
    let receiver_account = receiver_server.identity().account_id();
    let sender_account = sender_server.identity().account_id();
    let held = receiver
        .app
        .responder_work
        .hold_all_for_test(crate::responder_work::ResponderProtocol::FriendRequest);
    {
        let send = send_request(
            &sender.app,
            &receiver.app,
            &sender_server,
            &receiver_server,
            &authored,
        );
        tokio::pin!(send);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), &mut send)
                .await
                .is_err(),
            "the request waits for a work permit"
        );
        assert!(
            receiver
                .app
                .store()
                .relationships()
                .requested_node(receiver_account, sender_account, authored.node)
                .unwrap()
                .is_none()
        );
        assert!(
            receiver
                .app
                .store()
                .mailbox()
                .live_request_event(receiver_account, authored.node)
                .unwrap()
                .is_none(),
            "work admission precedes even the local raw stage"
        );
        drop(held);
        tokio::time::timeout(Duration::from_secs(10), send)
            .await
            .expect("the request is received once a permit is free")
    };
    assert!(
        receiver
            .app
            .store()
            .relationships()
            .requested_node(receiver_account, sender_account, authored.node)
            .unwrap()
            .is_some()
    );
    assert!(
        receiver
            .app
            .store()
            .peer_governance()
            .snapshot(receiver_account, sender_account)
            .unwrap()
            .is_some()
    );

    sender_server.shutdown().await.unwrap();
    receiver_server.shutdown().await.unwrap();
    mailbox.close().await;
}

/// LOW-5 (TH-32): a device catalog request and a peer governance refresh do their work within
/// the responder's permits of their protocol. While other answers hold them all, each is read
/// and then waits; once one is free it is answered.
#[tokio::test]
async fn catalog_and_governance_requests_wait_for_the_responders_work_permits() {
    use crate::responder_work::ResponderProtocol;
    let responder = TestAccount::new();
    let requester = TestAccount::new();
    let mailbox = mailbox(185).await;
    let responder_server =
        AccountProtocolServer::start(Arc::clone(&responder.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let requester_server =
        AccountProtocolServer::start(Arc::clone(&requester.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let responder_identity = responder_server.identity();
    let responder_authority = responder
        .app
        .current_manifest_authority(responder_identity.account_id())
        .unwrap();
    let requester_authority = requester
        .app
        .current_manifest_authority(requester_server.identity().account_id())
        .unwrap();
    let device = requester_server.signing_device();

    let held = responder
        .app
        .responder_work
        .hold_all_for_test(ResponderProtocol::DeviceCatalog);
    {
        // A request the requester's device signs for its own account, as a sibling's would be;
        // the responder answers it only once a permit is free, and then refuses a stranger.
        let request = device
            .sign_catalog_request(hub_core::device_catalog::CatalogRequestUnsigned {
                ext: Default::default(),
                version: hub_core::wire::WireVersion::new(),
                account_id: requester_server.identity().account_id(),
                requester_device_id: device.device_id(),
                requester_device_generation: device.generation(),
                requester_manifest_id: requester_authority.manifest().manifest_id,
                initiator_endpoint_id: requester_server.identity().iroh_endpoint_id(),
                responder_endpoint_id: responder_identity.iroh_endpoint_id(),
                request_nonce: hub_core::wire::CatalogRequestNonce::from_bytes([51; 32]),
                limit: 256,
            })
            .unwrap();
        let authority = requester_authority
            .for_catalog_request(&device, request.request_id)
            .unwrap();
        let client = hub_net::DeviceCatalogClient::new();
        let fetch = client.fetch(
            requester_server.endpoint(),
            responder_server.endpoint_addr(),
            &request,
            &authority.carrier,
            &authority.pages,
        );
        tokio::pin!(fetch);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), &mut fetch)
                .await
                .is_err(),
            "the catalog request waits for a work permit"
        );
        drop(held);
        tokio::time::timeout(Duration::from_secs(10), fetch)
            .await
            .expect("the catalog request is answered once a permit is free")
            .expect_err("a stranger is no sibling");
    }

    let held = responder
        .app
        .responder_work
        .hold_all_for_test(ResponderProtocol::PeerGovernance);
    {
        let request = device
            .sign_peer_governance_request(
                hub_core::peer_governance_exchange::PeerGovernanceRequestUnsigned {
                    ext: Default::default(),
                    version: hub_core::wire::WireVersion::new(),
                    local_account: requester_server.identity().account_id(),
                    peer_account: responder_identity.account_id(),
                    target_manifest_id: responder_authority.manifest().manifest_id,
                    target_governance_op_ids: hub_core::bounded::BoundedVec::new(
                        responder_authority
                            .manifest()
                            .id_body
                            .governance_heads
                            .as_slice()
                            .to_vec(),
                    )
                    .unwrap(),
                    requester_device_id: device.device_id(),
                    requester_device_generation: device.generation(),
                    requester_manifest_id: requester_authority.manifest().manifest_id,
                    initiator_endpoint_id: requester_server.identity().iroh_endpoint_id(),
                    responder_endpoint_id: responder_identity.iroh_endpoint_id(),
                    request_nonce: hub_core::wire::PeerGovernanceRequestNonce::from_bytes([61; 32]),
                    limit: 512,
                },
            )
            .unwrap();
        let authority = requester_authority
            .for_peer_governance_request(&device, request.request_id)
            .unwrap();
        let client = hub_net::PeerGovernanceClient::new();
        let fetch = client.fetch(
            requester_server.endpoint(),
            responder_server.endpoint_addr(),
            &request,
            &authority.carrier,
            &authority.pages,
        );
        tokio::pin!(fetch);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), &mut fetch)
                .await
                .is_err(),
            "the governance request waits for a work permit"
        );
        drop(held);
        tokio::time::timeout(Duration::from_secs(10), fetch)
            .await
            .expect("the governance request is answered once a permit is free")
            .expect_err("a stranger is no sibling");
    }

    requester_server.shutdown().await.unwrap();
    responder_server.shutdown().await.unwrap();
    mailbox.close().await;
}

/// LOW-5 (TH-32): a friend packet's work runs within the receiver's friend-packet work permits.
/// While other answers hold them all, a friend's DM is read and then waits; once one is free it
/// is received and answered.
#[tokio::test]
async fn a_friend_packet_waits_for_the_receivers_work_permits() {
    use hub_core::{
        friend::FriendPacketBody,
        wire::{ContentType, WireVersion},
    };
    let sender = TestAccount::new();
    let receiver = TestAccount::new();
    let mailbox = mailbox(187).await;
    let source = AccountProtocolServer::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let target = AccountProtocolServer::start(Arc::clone(&receiver.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let requested = authored_request(&sender.app, &source, &receiver.app, 43);
    send_request(&sender.app, &receiver.app, &source, &target, &requested).await;
    let accepted = accept_request(&receiver.app, &target, &source, requested.request_id);
    let receipt = send_decision(&target, source.endpoint_addr(), &accepted).await;
    receiver
        .app
        .deliveries()
        .apply_receipt_exchange(&receipt, hub_core::time::unix_now_ms_saturating())
        .unwrap();
    let local = source.identity().account_id();
    let peer = target.identity().account_id();
    sender.app.rebuild_account_view(local).unwrap();
    receiver.app.rebuild_account_view(peer).unwrap();
    let device = source.signing_device();
    let delivery = sender
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&device),
            sender.app.current_manifest_authority(local).unwrap(),
            peer,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "a DM that waits",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            3000,
            &mut PatternEntropy(243),
        )
        .unwrap();
    let authority = sender
        .app
        .prepare_packet_authority(&delivery.envelope, &device)
        .unwrap();
    let body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority.carrier,
        packet: delivery.envelope.clone(),
    };

    let held = receiver
        .app
        .responder_work
        .hold_all_for_test(crate::responder_work::ResponderProtocol::FriendPacket);
    {
        let client = hub_net::FriendPacketClient::new();
        let send = client.send(
            source.endpoint(),
            target.endpoint_addr(),
            &body,
            &authority.page_plan,
        );
        tokio::pin!(send);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), &mut send)
                .await
                .is_err(),
            "the DM waits for a work permit"
        );
        drop(held);
        let receipt = tokio::time::timeout(Duration::from_secs(10), send)
            .await
            .expect("the DM is received once a permit is free")
            .unwrap();
        assert_eq!(
            receipt.body.receipt.unsigned.packet_id,
            delivery.envelope.packet_id
        );
    }

    source.shutdown().await.unwrap();
    target.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn accepting_without_latest_authority_is_retryable_and_preserves_the_pending_node() {
    let sender = TestAccount::new();
    let receiver = TestAccount::new();
    let mailbox = mailbox(231).await;
    let source = AccountProtocolServer::start(Arc::clone(&sender.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let target = AccountProtocolServer::start(Arc::clone(&receiver.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let requested = authored_request(&sender.app, &source, &receiver.app, 39);
    send_request(&sender.app, &receiver.app, &source, &target, &requested).await;
    let local = target.identity().account_id();
    let peer = source.identity().account_id();
    // Model the sibling's missing card without removing its signed relationship evidence.
    let store = receiver.app.store();
    store.hub_cards().remove_account(peer).unwrap();
    let checkpoint = receiver.app.rebuild_account_view(local).unwrap();
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    assert!(contacts.iter().any(|contact| contact.peer_account == peer
        && contact.state == hub_core::wire::ContactState::PENDING));
    let requested_node =
        hub_core::relationship_publication::derive_relationship_mailbox_request_id(
            &requested.request.request.decode().unwrap(),
        )
        .unwrap();
    for _ in 0..2 {
        let result = crate::friend_request_outbound::send_friend_accept_on_endpoint(
            &receiver.app,
            target.identity(),
            target.endpoint(),
            target.signing_device(),
            requested.request_id,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await;
        assert!(matches!(
            result,
            Err(crate::FriendControlOutboundError::Discovery(_))
        ));
        assert!(
            store
                .relationships()
                .requested_node(local, peer, requested_node)
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .outbox()
                .pending_due_for_route(u64::MAX, local, peer, 16)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .account_views()
                .materialize_current_checkpoint(local)
                .unwrap(),
            Some(std::sync::Arc::new(checkpoint.clone()))
        );
    }
    source.shutdown().await.unwrap();
    target.shutdown().await.unwrap();
    mailbox.close().await;
}

/// Without a restore service, a route publication that cannot prepare still fails the start.
#[tokio::test]
async fn route_publication_failure_without_a_restore_service_fails_the_start() {
    let account = TestAccount::new();
    let account_id = account
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    crate::route_publication_runtime::test_hooks::fail_next(account_id);

    let started =
        AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly).await;

    assert!(
        started.is_err(),
        "a failed route publication still fails a start with no restore service"
    );
}

/// A local handoff leaves the restore service retrying the mailbox part. Its route publication
/// failing must not end the start: `finish_restore_service` retries it once the service is ready.
#[cfg(windows)]
#[tokio::test]
async fn a_pending_restore_keeps_the_network_started_when_route_publication_cannot_prepare() {
    use tokio::time::{Duration, timeout};
    timeout(Duration::from_secs(180), async {
        let fixture = crate::account_restore_tests::joined_friend_restore_fixture().await;
        let identity = fixture.restored.store().local_identity().unwrap().unwrap();
        let restore_runtime = fixture.runtime;
        let handoff = restore_runtime.shutdown_into_local_handoff().await.unwrap();
        fixture
            .restored
            .consume_account_restore_local_handoff(handoff)
            .unwrap();
        crate::route_publication_runtime::test_hooks::fail_next(identity.account_id());

        let network =
            AccountNetworkRuntime::start(Arc::clone(&fixture.restored), EndpointMode::LocalOnly)
                .await
                .expect("a restore service keeps the start alive when route publication fails");

        assert!(network.restore_service.is_some());
        assert!(network.route_publication.is_none());
        let publication = network
            .degraded_subsystems()
            .into_iter()
            .find(|degraded| degraded.child == AccountNetworkChildRuntime::RoutePublication)
            .expect("the failed route publication is reported");
        assert!(
            publication.retrying,
            "finish_restore_service retries the publication"
        );
        network.shutdown().await.unwrap();
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
    })
    .await
    .expect("the restore handoff network start finishes");
}
