use super::*;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use hub_app::{
    ManifestRefreshConnection, ManifestRefreshIngress, ManifestRefreshRoute,
    SameAccountManifestRefreshError,
};
use hub_core::{
    governance::GovernanceEnvelope,
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectRouteAddress, RelayUrls,
    },
    manifest_refresh::{
        ManifestRefreshPage, ManifestRefreshPageEnvelopes, ManifestRefreshPageUnsigned,
        ManifestRefreshRequest, ManifestRefreshRequestUnsigned, derive_manifest_refresh_closure_id,
        derive_manifest_refresh_route_hash,
    },
    wire::{Ed25519Signature, ManifestRefreshRequestNonce, WireVersion},
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubRouterBuilder, IrohSecretKey, ManifestRefreshClient,
    ManifestRefreshHandler,
};
use hub_store::DeviceRouteSelector;
use iroh::protocol::AcceptError;

#[derive(Debug)]
struct AcceptAndClose;

impl HubProtocolHandler for AcceptAndClose {
    async fn accept(&self, _connection: HubConnection) -> Result<(), AcceptError> {
        Ok(())
    }
}

fn endpoint_id(secret: &IrohSecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

impl Fixture {
    fn responder_route(
        &self,
        route_generation: u64,
        direct_addresses: Vec<DirectRouteAddress>,
    ) -> DeviceRouteEnvelope {
        self.responder_route_at(route_generation, 1, 600_001, direct_addresses)
    }

    fn responder_route_at(
        &self,
        route_generation: u64,
        issued_at_ms: u64,
        expires_at_ms: u64,
        direct_addresses: Vec<DirectRouteAddress>,
    ) -> DeviceRouteEnvelope {
        let hint_mode = if direct_addresses.is_empty() {
            DeviceRouteHintMode::ENDPOINT_ONLY
        } else {
            DeviceRouteHintMode::DIRECT_ONLY
        };
        self.first
            .sign_device_route(DeviceRouteUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id(),
                device_id: self.first.device_id(),
                device_generation: self.first.generation(),
                route_generation,
                issued_at_ms,
                expires_at_ms,
                hint_mode,
                direct_addresses: DeviceRouteDirectAddresses::new(direct_addresses).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap()
    }

    fn signed_refresh(
        &self,
        governance: Vec<GovernanceEnvelope>,
    ) -> (
        hub_core::manifest::DeviceManifest,
        ManifestRefreshRequest,
        Vec<ManifestRefreshPage>,
    ) {
        self.signed_refresh_at(governance, self.second_endpoint, self.first_endpoint, None)
    }

    fn signed_refresh_at(
        &self,
        governance: Vec<GovernanceEnvelope>,
        initiator_endpoint_id: IrohEndpointId,
        responder_endpoint_id: IrohEndpointId,
        route_binding: Option<DeviceRouteEnvelope>,
    ) -> (
        hub_core::manifest::DeviceManifest,
        ManifestRefreshRequest,
        Vec<ManifestRefreshPage>,
    ) {
        self.signed_refresh_at_for_requester_manifest(
            governance,
            self.bundle.manifest.decode().unwrap().manifest_id,
            initiator_endpoint_id,
            responder_endpoint_id,
            route_binding,
            [94; 32],
        )
    }

    fn signed_refresh_for_requester_manifest(
        &self,
        governance: Vec<GovernanceEnvelope>,
        requester_manifest_id: ManifestId,
        route_binding: Option<DeviceRouteEnvelope>,
    ) -> (
        hub_core::manifest::DeviceManifest,
        ManifestRefreshRequest,
        Vec<ManifestRefreshPage>,
    ) {
        self.signed_refresh_at_for_requester_manifest(
            governance,
            requester_manifest_id,
            self.second_endpoint,
            self.first_endpoint,
            route_binding,
            [126; 32],
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn signed_refresh_at_for_requester_manifest(
        &self,
        governance: Vec<GovernanceEnvelope>,
        requester_manifest_id: ManifestId,
        initiator_endpoint_id: IrohEndpointId,
        responder_endpoint_id: IrohEndpointId,
        route_binding: Option<DeviceRouteEnvelope>,
        request_nonce: [u8; 32],
    ) -> (
        hub_core::manifest::DeviceManifest,
        ManifestRefreshRequest,
        Vec<ManifestRefreshPage>,
    ) {
        let (target, mut refresh) = self.refresh(governance);
        if let Some(binding) = route_binding {
            let mut route = refresh.route_card.unsigned.clone();
            route.route = Some(binding);
            refresh.route_card = self.first.sign_hub_card(route).unwrap();
            refresh.closure.route_hash =
                derive_manifest_refresh_route_hash(&refresh.route_card).unwrap();
        }
        let request = self
            .second
            .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                requester_account: self.account_id(),
                requester_device_id: self.second.device_id(),
                requester_device_generation: self.second.generation(),
                requester_manifest_id,
                initiator_endpoint_id,
                responder_account: self.account_id(),
                responder_device_id: self.first.device_id(),
                responder_device_generation: self.first.generation(),
                responder_endpoint_id,
                request_nonce: ManifestRefreshRequestNonce::from_bytes(request_nonce),
                limit: 512,
            })
            .unwrap();
        let page = self
            .first
            .sign_manifest_refresh_page(ManifestRefreshPageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                requester_account: self.account_id(),
                responder_account: self.account_id(),
                target_manifest_id: target.manifest_id,
                target_governance_heads: target.id_body.governance_heads.clone(),
                responder_device_id: self.first.device_id(),
                responder_device_generation: self.first.generation(),
                initiator_endpoint_id,
                responder_endpoint_id,
                closure_id: derive_manifest_refresh_closure_id(&refresh.closure).unwrap(),
                page_index: 0,
                envelopes: ManifestRefreshPageEnvelopes::new(refresh.envelopes.into_inner())
                    .unwrap(),
                next_cursor: None,
                complete: true,
                route_card: Some(refresh.route_card),
            })
            .unwrap();
        (target, request, vec![page])
    }
}

#[tokio::test]
async fn same_account_refresh_serves_exact_committed_current_route() {
    let first_secret = IrohSecretKey::from_bytes(&[114; 32]);
    let second_secret = IrohSecretKey::from_bytes(&[115; 32]);
    let first_endpoint = endpoint_id(&first_secret);
    let second_endpoint = endpoint_id(&second_secret);
    let fixture = Fixture::new_at_with_mnemonic(
        first_endpoint,
        second_endpoint,
        IrohEndpointSecret::from_bytes([115; 32]),
        CURRENT_ROUTE_MNEMONIC,
    );
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();
    app.rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    let current_authority = app
        .current_manifest_authority(fixture.account_id())
        .unwrap();
    let authority = current_authority.governance().authority_snapshot().unwrap();
    let now_ms = current_time_ms();
    let initial_route = fixture.responder_route_at(1, now_ms, now_ms + 600_000, Vec::new());
    app.store()
        .device_routes()
        .admit(&authority, &initial_route, now_ms)
        .unwrap();

    let responder_device = Arc::new(
        DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).expect("deterministic first device"),
    );
    assert_eq!(responder_device.device_id(), fixture.first.device_id());
    let ingress = ManifestRefreshIngress::new(
        Arc::clone(&app),
        responder_device,
        ManifestRefreshRoute::new(1),
    );

    let current_address = DirectRouteAddress::Ipv4 {
        octets: [127, 0, 0, 1],
        port: 41_115,
    };
    let current_route =
        fixture.responder_route_at(2, now_ms, now_ms + 600_000, vec![current_address]);
    app.store()
        .device_routes()
        .admit(&authority, &current_route, now_ms)
        .unwrap();

    let server = EndpointConfig::new(first_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(second_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let (_, request, _) = fixture.signed_refresh(fixture.governance.clone());
    let response = ManifestRefreshClient::new()
        .fetch(&client, router.endpoint().addr(), &request)
        .await
        .unwrap();
    assert_eq!(
        response
            .pages()
            .last()
            .unwrap()
            .unsigned
            .route_card
            .as_ref()
            .unwrap()
            .unsigned
            .route,
        Some(current_route)
    );

    let short_now_ms = current_time_ms();
    let expiring_route = fixture.responder_route_at(
        3,
        short_now_ms,
        short_now_ms + 2,
        vec![DirectRouteAddress::Ipv4 {
            octets: [127, 0, 0, 1],
            port: 41_116,
        }],
    );
    app.store()
        .device_routes()
        .admit(&authority, &expiring_route, short_now_ms)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(
        ManifestRefreshClient::new()
            .fetch(&client, router.endpoint().addr(), &request)
            .await
            .is_err()
    );

    let conflicting_route = fixture.responder_route_at(
        3,
        short_now_ms,
        short_now_ms + 2,
        vec![DirectRouteAddress::Ipv4 {
            octets: [127, 0, 0, 1],
            port: 41_117,
        }],
    );
    app.store()
        .device_routes()
        .admit(&authority, &conflicting_route, current_time_ms())
        .unwrap();
    assert!(
        ManifestRefreshClient::new()
            .fetch(&client, router.endpoint().addr(), &request)
            .await
            .is_err()
    );

    client.close().await;
    router.shutdown().await.unwrap();
}

fn current_time_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

#[tokio::test]
async fn same_account_manifest_refresh_replay_is_silent_and_idempotent() {
    let first_secret = IrohSecretKey::from_bytes(&[110; 32]);
    let second_secret = IrohSecretKey::from_bytes(&[111; 32]);
    let first_endpoint = endpoint_id(&first_secret);
    let second_endpoint = endpoint_id(&second_secret);
    let server = EndpointConfig::new(first_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::FriendRequest, AcceptAndClose)
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(second_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let decoy = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[112; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let decoy_router = HubRouterBuilder::new(decoy)
        .accept_handler(HubProtocol::FriendRequest, AcceptAndClose)
        .unwrap()
        .spawn()
        .unwrap();
    let decoy_connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, decoy_router.endpoint().addr())
        .await
        .unwrap();
    let transport = ManifestRefreshConnection::new(
        second_endpoint,
        AuthenticatedTransportPeer::from_connection(&connection),
    );

    let fixture = Fixture::new_at(
        first_endpoint,
        second_endpoint,
        IrohEndpointSecret::from_bytes([111; 32]),
    );
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();
    app.rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    let initial_current_authority = app
        .current_manifest_authority(fixture.account_id())
        .unwrap();
    let initial_authority = initial_current_authority
        .governance()
        .authority_snapshot()
        .unwrap();
    let old_route = fixture.responder_route(1, Vec::new());
    app.store()
        .device_routes()
        .admit(&initial_authority, &old_route, 1)
        .unwrap();
    let old_context = app
        .authorize_sync_peer(
            fixture.account_id(),
            fixture.first.device_id(),
            fixture.first.generation(),
            first_endpoint,
        )
        .unwrap();
    let third = DeviceKeyBundle::generate(1, &mut PatternEntropy(62)).unwrap();
    let authorization = fixture
        .root
        .authorize_device(
            &third,
            THIRD_ENDPOINT,
            fixture
                .bundle
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .clone(),
            fixture.next_governance_height(),
        )
        .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(authorization);
    let refreshed_address = DirectRouteAddress::Ipv4 {
        octets: [127, 0, 0, 1],
        port: 41_119,
    };
    let refreshed_route = fixture.responder_route(2, vec![refreshed_address]);
    let (target, request, mut pages) = fixture.signed_refresh_at(
        governance.clone(),
        second_endpoint,
        first_endpoint,
        Some(refreshed_route.clone()),
    );

    assert_ne!(
        target.manifest_id,
        fixture.bundle.manifest.decode().unwrap().manifest_id
    );
    assert!(
        target
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == third.device_id()
                && entry.device_generation == third.generation()
                && entry.signing_public_key == third.signing_key().public_key()
                && entry.encryption_public_key == third.encryption_key().public_key()
                && entry.iroh_endpoint_id == THIRD_ENDPOINT)
    );
    let (_, absent_route_request, absent_route_pages) = fixture.signed_refresh(governance.clone());
    assert!(matches!(
        app.adopt_same_account_manifest_refresh(
            transport,
            &absent_route_request,
            &absent_route_pages,
            1,
        ),
        Err(SameAccountManifestRefreshError::RouteCardAuthorityMismatch)
    ));
    let wrong_endpoint = ManifestRefreshConnection::new(
        IrohEndpointId::from_bytes([99; 32]),
        AuthenticatedTransportPeer::from_connection(&connection),
    );
    assert!(matches!(
        app.adopt_same_account_manifest_refresh(wrong_endpoint, &request, &pages, 1),
        Err(SameAccountManifestRefreshError::EndpointMismatch)
    ));
    let wrong_remote = ManifestRefreshConnection::new(
        second_endpoint,
        AuthenticatedTransportPeer::from_connection(&decoy_connection),
    );
    assert!(matches!(
        app.adopt_same_account_manifest_refresh(wrong_remote, &request, &pages, 1),
        Err(SameAccountManifestRefreshError::EndpointMismatch)
    ));
    let mut wrong_manifest_unsigned = request.unsigned.clone();
    wrong_manifest_unsigned.requester_manifest_id = ManifestId::from_bytes([96; 32]);
    let wrong_manifest_request = fixture
        .second
        .sign_manifest_refresh_request(wrong_manifest_unsigned)
        .unwrap();
    assert!(matches!(
        app.adopt_same_account_manifest_refresh(transport, &wrong_manifest_request, &pages, 1),
        Err(SameAccountManifestRefreshError::Authority(
            SyncAuthorityStateError::Authorization(AuthorizedPeerError::CurrentManifestChanged)
        ))
    ));
    let mut bad_request = request.clone();
    bad_request.requester_signature = Ed25519Signature::from_bytes([98; 64]);
    assert!(matches!(
        app.adopt_same_account_manifest_refresh(transport, &bad_request, &pages, 1),
        Err(SameAccountManifestRefreshError::Crypto(_))
    ));
    let responder_signature = pages[0].responder_signature;
    pages[0].responder_signature = Ed25519Signature::from_bytes([97; 64]);
    assert!(matches!(
        app.adopt_same_account_manifest_refresh(transport, &request, &pages, 1),
        Err(SameAccountManifestRefreshError::Crypto(_))
    ));
    pages[0].responder_signature = responder_signature;
    assert!(
        app.store()
            .manifests()
            .get(fixture.account_id(), target.manifest_id)
            .unwrap()
            .is_none()
    );
    app.revalidate_sync_peer(&old_context).unwrap();
    let mut account_changes = app.subscribe_state_invalidations();

    let report = app
        .adopt_same_account_manifest_refresh(transport, &request, &pages, 1)
        .unwrap();
    let change = account_changes.try_recv().unwrap();
    assert_eq!(change.account_id, fixture.account_id());
    assert!(
        change
            .scopes
            .as_ref()
            .contains(&hub_app::StateInvalidationScope::AccountProjection)
    );
    assert_eq!(report.durable.manifest_id, target.manifest_id);
    assert_eq!(report.live.manifest_id, target.manifest_id);
    assert_eq!(
        report.durable.device_route.selector,
        Some(DeviceRouteSelector {
            account_id: fixture.account_id(),
            device_id: fixture.first.device_id(),
            device_generation: fixture.first.generation(),
        })
    );
    let current_manifest_authority = app
        .current_manifest_authority(fixture.account_id())
        .unwrap();
    let current_authority = current_manifest_authority
        .governance()
        .authority_snapshot()
        .unwrap();
    let selected = app
        .store()
        .device_routes()
        .selected_for_dial(
            &current_authority,
            DeviceRouteSelector {
                account_id: fixture.account_id(),
                device_id: fixture.first.device_id(),
                device_generation: fixture.first.generation(),
            },
            1,
        )
        .unwrap();
    assert_eq!(selected.endpoint_id(), first_endpoint);
    assert_eq!(selected.route(), &refreshed_route);
    assert_eq!(
        selected.route().unsigned.direct_addresses.as_slice(),
        &[refreshed_address]
    );
    let checkpoint_before_replay = app
        .store()
        .account_views()
        .materialize_current_checkpoint(fixture.account_id())
        .unwrap();
    let (_, replay_request, replay_pages) = fixture.signed_refresh_for_requester_manifest(
        governance,
        target.manifest_id,
        Some(refreshed_route),
    );
    let replay = app
        .adopt_same_account_manifest_refresh(transport, &replay_request, &replay_pages, 1)
        .unwrap();
    assert!(!replay.durable.changed);
    assert_eq!(replay.live, report.live);
    assert_eq!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(fixture.account_id())
            .unwrap(),
        checkpoint_before_replay
    );
    assert!(account_changes.try_recv().is_err());
    assert!(matches!(
        app.revalidate_sync_peer(&old_context),
        Err(SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::CurrentManifestChanged
        ))
    ));
    app.authorize_sync_peer(
        fixture.account_id(),
        third.device_id(),
        third.generation(),
        THIRD_ENDPOINT,
    )
    .unwrap();

    let revoked_directory = tempfile::tempdir().unwrap();
    let revoked_app = HubApp::open(Some(revoked_directory.path())).unwrap();
    fixture.install_and_record(&revoked_app, &evidence);
    revoked_app
        .complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();
    revoked_app
        .rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    let revoke = fixture
        .root
        .revoke_device(
            fixture.second.device_id(),
            fixture.second.generation(),
            0,
            None,
            fixture
                .bundle
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .clone(),
            fixture.next_governance_height(),
        )
        .unwrap();
    let mut revoked_governance = fixture.governance.clone();
    revoked_governance.push(revoke);
    let (revoked_target, revoked_request, revoked_pages) =
        fixture.signed_refresh(revoked_governance);
    assert_ne!(
        revoked_target.manifest_id,
        fixture.bundle.manifest.decode().unwrap().manifest_id
    );
    assert!(
        revoked_target
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .all(|entry| entry.device_id != fixture.second.device_id())
    );
    assert!(matches!(
        revoked_app.adopt_same_account_manifest_refresh(
            transport,
            &revoked_request,
            &revoked_pages,
            1,
        ),
        Err(SameAccountManifestRefreshError::RequesterRevoked)
    ));
    assert!(
        revoked_app
            .store()
            .manifests()
            .get(fixture.account_id(), revoked_target.manifest_id)
            .unwrap()
            .is_none()
    );

    connection.close(0u8.into(), b"test complete");
    decoy_connection.close(0u8.into(), b"test complete");
    client.close().await;
    router.shutdown().await.unwrap();
    decoy_router.shutdown().await.unwrap();
}
