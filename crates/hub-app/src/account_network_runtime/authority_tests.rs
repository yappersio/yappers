use std::{sync::Arc, time::Duration};

use hub_core::{
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{AccountId, IrohEndpointId},
    peer_governance_exchange::{PeerGovernancePageUnsigned, PeerGovernanceRequestUnsigned},
    wire::{ContentType, PeerGovernanceRequestNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, verify_hub_card};
use hub_net::{EndpointConfig, EndpointMode};
use hub_store::OutboxState;
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::SecretKey;

use super::*;
use crate::{
    InitialVaultProtector,
    friend_request_outbound::{
        FriendDeliveryPath, send_friend_accept_on_endpoint, send_friend_request_on_endpoint,
    },
    rebuild::load_governance,
};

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

fn append_governance(app: &HubApp, account: AccountId, operation: RootGovernanceEnvelope) {
    let loaded = load_governance(app.store(), account).unwrap();
    let mut operations = loaded.operations;
    operations.push(operation.clone());
    let manifest = validate_complete_governance(account, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    app.store()
        .append_governance_with_manifest(
            &operation,
            &loaded.frontier,
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
    app.rebuild_current_account_authority(account).unwrap();
    app.rebuild_account_view(account).unwrap();
}

fn next_governance(app: &HubApp, account: AccountId) -> (GovernanceRefs, u64) {
    let loaded = load_governance(app.store(), account).unwrap();
    let height = loaded
        .operations
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    (GovernanceRefs::new(loaded.frontier).unwrap(), height)
}

fn interrupt_peer_refresh(
    observer: &TestAccount,
    observer_account: AccountId,
    peer_account: AccountId,
    observer_device: &DeviceKeyBundle,
    current: &crate::CurrentManifestAuthority,
    governance: &crate::rebuild::LoadedGovernance,
) {
    let local = observer
        .app
        .current_manifest_authority(observer_account)
        .unwrap();
    let identity = observer.app.store().local_identity().unwrap().unwrap();
    let request = observer_device
        .sign_peer_governance_request(PeerGovernanceRequestUnsigned {
            version: WireVersion::new(),
            local_account: observer_account,
            peer_account,
            target_manifest_id: current.manifest().manifest_id,
            target_governance_op_ids: hub_core::bounded::BoundedVec::new(
                current
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            requester_device_id: observer_device.device_id(),
            requester_device_generation: observer_device.generation(),
            requester_manifest_id: local.manifest().manifest_id,
            initiator_endpoint_id: identity.iroh_endpoint_id(),
            responder_endpoint_id: IrohEndpointId::from_bytes([214; 32]),
            request_nonce: PeerGovernanceRequestNonce::from_bytes([215; 32]),
            limit: 512,
        })
        .unwrap();
    observer
        .app
        .store()
        .peer_governance_refresh()
        .begin(request.clone())
        .unwrap();
    let envelope = governance
        .operations
        .iter()
        .find(|operation| {
            operation.unsigned.id_body.action_kind == hub_core::wire::GovernanceActionKind::REVOKE
        })
        .unwrap()
        .clone();
    let page = observer_device
        .sign_peer_governance_page(PeerGovernancePageUnsigned {
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            local_account: observer_account,
            peer_account,
            target_manifest_id: current.manifest().manifest_id,
            responder_device_id: observer_device.device_id(),
            responder_device_generation: observer_device.generation(),
            responder_manifest_id: local.manifest().manifest_id,
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: hub_core::ids::PeerGovernanceClosureId::from_bytes([216; 32]),
            page_index: 0,
            next_cursor: Some(envelope.unsigned.governance_op_id),
            envelopes: hub_core::bounded::BoundedVec::new(vec![envelope]).unwrap(),
            complete: false,
        })
        .unwrap();
    let staged = observer
        .app
        .store()
        .peer_governance_refresh()
        .stage_page(&page)
        .unwrap();
    assert_eq!(staged.staged_record_count, 1);
    assert!(
        observer
            .app
            .store()
            .peer_governance()
            .snapshot(observer_account, peer_account)
            .unwrap()
            .unwrap()
            .frontier
            .refresh_required
    );
}

#[tokio::test]
async fn offline_contact_device_changes_refresh_authority_and_resume_delivery() {
    recover_offline_contact_authority(false, false).await;
}

#[tokio::test]
async fn interrupted_peer_refresh_recovers_authority_and_older_queued_delivery() {
    recover_offline_contact_authority(true, false).await;
}

#[tokio::test]
async fn running_network_rearms_contact_after_interrupted_peer_refresh() {
    recover_offline_contact_authority(false, true).await;
}

async fn recover_offline_contact_authority(interrupted_refresh: bool, late_refresh: bool) {
    let observer = TestAccount::new();
    let peer = TestAccount::new();
    let peer_account = peer
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let root = peer.app.unlock_local_root_windows().unwrap();
    let revoked = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let mailbox_id = peer
        .app
        .current_manifest_authority(peer_account)
        .unwrap()
        .manifest()
        .id_body
        .mailbox_inbox_id;
    let (parents, height) = next_governance(&peer.app, peer_account);
    append_governance(
        &peer.app,
        peer_account,
        root.root()
            .authorize_device(
                &revoked,
                IrohEndpointId::from_bytes([210; 32]),
                mailbox_id,
                parents,
                height,
            )
            .unwrap(),
    );
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[211; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
    let observer_server = AccountProtocolServer::start_with_mailbox_route(
        Arc::clone(&observer.app),
        EndpointMode::LocalOnly,
        &mailbox_route,
    )
    .await
    .unwrap();
    let peer_server = AccountProtocolServer::start_with_mailbox_route(
        Arc::clone(&peer.app),
        EndpointMode::LocalOnly,
        &mailbox_route,
    )
    .await
    .unwrap();
    let observer_account = observer_server.identity().account_id();
    let observer_device = observer_server.signing_device();
    let observed_now_ms = now_ms().unwrap();
    let peer_card = peer
        .app
        .prepared_local_hub_card(observed_now_ms)
        .unwrap()
        .unwrap();
    let request = send_friend_request_on_endpoint(
        &observer.app,
        observer_server.endpoint(),
        &observer_device,
        peer_card.card(),
        hub_core::friend::FriendDisplayName::new("Observer".to_owned()).unwrap(),
        observed_now_ms,
    )
    .await
    .unwrap();
    assert_eq!(request.path, FriendDeliveryPath::DirectReceipt);
    let accepted = send_friend_accept_on_endpoint(
        &peer.app,
        peer_server.identity(),
        peer_server.endpoint(),
        &peer_server.signing_device(),
        request.request_id,
        observed_now_ms + 1,
    )
    .await
    .unwrap();
    assert_eq!(accepted.path, FriendDeliveryPath::DirectReceipt);
    observer.app.rebuild_account_view(observer_account).unwrap();
    let old_peer_governance = observer
        .app
        .store()
        .peer_governance()
        .snapshot(observer_account, peer_account)
        .unwrap()
        .unwrap();
    let delivery = observer
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&observer_device),
            observer
                .app
                .current_manifest_proof(observer_account)
                .unwrap(),
            peer_account,
            ContentType::new(hub_store::MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            b"delivery resumes after peer governance catches up",
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    observer_server.shutdown().await.unwrap();
    peer_server.shutdown().await.unwrap();

    let (parents, height) = next_governance(&peer.app, peer_account);
    append_governance(
        &peer.app,
        peer_account,
        root.root()
            .revoke_device(
                revoked.device_id(),
                revoked.generation(),
                0,
                None,
                parents,
                height,
            )
            .unwrap(),
    );
    let paired = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let (parents, height) = next_governance(&peer.app, peer_account);
    append_governance(
        &peer.app,
        peer_account,
        root.root()
            .authorize_device(
                &paired,
                IrohEndpointId::from_bytes([212; 32]),
                mailbox_id,
                parents,
                height,
            )
            .unwrap(),
    );
    root.lock();
    let peer_server = AccountProtocolServer::start_with_mailbox_route(
        Arc::clone(&peer.app),
        EndpointMode::LocalOnly,
        &mailbox_route,
    )
    .await
    .unwrap();
    let newer = peer
        .app
        .prepared_local_hub_card(now_ms().unwrap())
        .unwrap()
        .unwrap();
    let governance = load_governance(peer.app.store(), peer_account).unwrap();
    let current = peer.app.current_manifest_authority(peer_account).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(current.manifest(), &governance.operations)
        .unwrap();
    let verified = verify_hub_card(newer.card(), current.manifest()).unwrap();
    // Reproduce stores written by the old card-only importer while the observer was offline.
    observer
        .app
        .store()
        .hub_cards()
        .put(
            &catalog
                .validated_manifest(current.manifest().manifest_id)
                .unwrap(),
            &verified,
        )
        .unwrap();
    assert_eq!(
        observer
            .app
            .store()
            .peer_governance()
            .snapshot(observer_account, peer_account)
            .unwrap()
            .unwrap(),
        old_peer_governance
    );
    assert!(matches!(
        observer.app.store().peer_destinations().prepare_current(
            observer_account,
            peer_account,
            None
        ),
        Err(hub_store::PeerDestinationStoreError::AuthorityMismatch)
    ));
    if interrupted_refresh {
        interrupt_peer_refresh(
            &observer,
            observer_account,
            peer_account,
            &observer_device,
            &current,
            &governance,
        );
    }
    let mut config = AccountNetworkRuntimeConfig::default();
    config.manifest_refresh.interval = Duration::from_millis(200);
    let mut runtime = AccountNetworkRuntime::start_with_config(
        Arc::clone(&observer.app),
        EndpointMode::LocalOnly,
        &mailbox_route,
        config,
    )
    .await
    .unwrap();
    assert_eq!(runtime.route_report().delivery_routes, 0);
    assert_eq!(runtime.route_report().unresolved_delivery_peers, 1);
    assert_eq!(runtime.route_report().manifest_refresh_routes, 1);
    let mut refresh = runtime.manifest_refresh.subscribe();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if refresh
                .borrow()
                .is_some_and(|snapshot| snapshot.report.succeeded == 1)
            {
                break;
            }
            refresh.changed().await.unwrap();
        }
    })
    .await
    .expect("skipped contact refreshes without a delivery route");
    let recovered = observer
        .app
        .store()
        .peer_destinations()
        .prepare_current(observer_account, peer_account, None)
        .unwrap();
    assert_eq!(recovered.manifest(), current.manifest());
    assert!(
        !recovered
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == revoked.device_id())
    );
    assert!(
        recovered
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == paired.device_id())
    );
    if late_refresh {
        interrupt_peer_refresh(
            &observer,
            observer_account,
            peer_account,
            &observer_device,
            &current,
            &governance,
        );
        assert!(
            observer
                .app
                .store()
                .account_views()
                .load_current_checkpoint(observer_account)
                .unwrap()
                .is_none()
        );
        observer
            .app
            .manifest_refresh()
            .refresh_accepted_contact(
                runtime.endpoint(),
                peer_server.endpoint_addr(),
                observer_account,
                &observer_device,
                peer_account,
                peer_server.identity().device_id(),
                peer_server.identity().device_generation(),
                &mut OsEntropy,
            )
            .await
            .unwrap();
        assert!(
            observer
                .app
                .store()
                .peer_governance_refresh()
                .marker(observer_account, peer_account)
                .unwrap()
                .is_none()
        );
        interrupt_peer_refresh(
            &observer,
            observer_account,
            peer_account,
            &observer_device,
            &current,
            &governance,
        );
        refresh.borrow_and_update();
        let rearmed = runtime.reconcile_routes().await.unwrap();
        assert_eq!(rearmed.routes.delivery_routes, 0);
        assert_eq!(rearmed.routes.manifest_refresh_routes, 1);
        assert_eq!(rearmed.manifest_routes_applied, 1);
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                refresh.changed().await.unwrap();
                if refresh
                    .borrow()
                    .is_some_and(|snapshot| snapshot.report.succeeded == 1)
                {
                    break;
                }
            }
        })
        .await
        .expect("running network repairs a newly interrupted contact refresh");
    }
    let reconciled = runtime.reconcile_routes().await.unwrap();
    assert_eq!(reconciled.routes.delivery_routes, 1);
    assert_eq!(reconciled.routes.unresolved_delivery_peers, 0);
    assert_eq!(reconciled.routes.manifest_refresh_routes, 0);
    runtime
        .retry_delivery(
            peer_account,
            delivery.envelope.delivery_id,
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let settled = observer
        .app
        .store()
        .outbox()
        .status(delivery.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(settled.state, OutboxState::Delivered);
    let receipt = observer
        .app
        .store()
        .outbox()
        .archived_received_receipt_identity(delivery.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert!(receipt.delivery_revision > delivery.envelope.delivery_revision);
    let received = peer
        .app
        .store()
        .inbox()
        .lookup_packet(receipt.packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(received.delivery_id, delivery.envelope.delivery_id);
    assert_eq!(received.delivery_revision, receipt.delivery_revision);
    assert_eq!(
        received.recipient_manifest_id,
        current.manifest().manifest_id
    );
    assert!(
        observer
            .app
            .store()
            .peer_governance_refresh()
            .marker(observer_account, peer_account)
            .unwrap()
            .is_none()
    );
    runtime.shutdown().await.unwrap();
    peer_server.shutdown().await.unwrap();
    mailbox.close().await;
    let data_dir = observer._directory.path().to_path_buf();
    drop(observer.app);
    let reopened = HubApp::open(Some(&data_dir)).unwrap();
    assert_eq!(
        reopened
            .store()
            .peer_destinations()
            .prepare_current(observer_account, peer_account, None)
            .unwrap()
            .manifest(),
        current.manifest()
    );
}
