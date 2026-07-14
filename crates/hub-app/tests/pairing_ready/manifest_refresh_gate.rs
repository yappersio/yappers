use super::*;
use hub_app::{ManifestRefreshConnection, SameAccountManifestRefreshError};
use hub_core::{
    governance::RootGovernanceEnvelope,
    manifest_refresh::{
        ManifestRefreshPage, ManifestRefreshPageEnvelopes, ManifestRefreshPageUnsigned,
        ManifestRefreshRequest, ManifestRefreshRequestUnsigned, derive_manifest_refresh_closure_id,
    },
    wire::{Ed25519Signature, ManifestRefreshRequestNonce, WireVersion},
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubRouterBuilder, IrohSecretKey,
};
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
    fn signed_refresh(
        &self,
        governance: Vec<RootGovernanceEnvelope>,
    ) -> (
        hub_core::manifest::DeviceManifest,
        ManifestRefreshRequest,
        Vec<ManifestRefreshPage>,
    ) {
        let (target, refresh) = self.refresh(governance);
        let request = self
            .second
            .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
                version: WireVersion::new(),
                requester_account: self.account_id(),
                requester_device_id: self.second.device_id(),
                requester_device_generation: self.second.generation(),
                requester_manifest_id: self.bundle.manifest.manifest_id,
                initiator_endpoint_id: self.second_endpoint,
                responder_account: self.account_id(),
                responder_device_id: self.first.device_id(),
                responder_device_generation: self.first.generation(),
                responder_endpoint_id: self.first_endpoint,
                request_nonce: ManifestRefreshRequestNonce::from_bytes([94; 32]),
                limit: 512,
            })
            .unwrap();
        let page = self
            .first
            .sign_manifest_refresh_page(ManifestRefreshPageUnsigned {
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                requester_account: self.account_id(),
                responder_account: self.account_id(),
                target_manifest_id: target.manifest_id,
                target_governance_heads: target.id_body.governance_heads.clone(),
                responder_device_id: self.first.device_id(),
                responder_device_generation: self.first.generation(),
                initiator_endpoint_id: self.second_endpoint,
                responder_endpoint_id: self.first_endpoint,
                closure_id: derive_manifest_refresh_closure_id(&refresh.closure).unwrap(),
                page_index: 0,
                envelopes: ManifestRefreshPageEnvelopes::new(refresh.envelopes).unwrap(),
                next_cursor: None,
                complete: true,
                route_card: Some(refresh.route_card),
            })
            .unwrap();
        (target, request, vec![page])
    }
}

#[tokio::test]
async fn binds_signatures_endpoints_and_live_authority() {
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

    let fixture = Fixture::new_at(first_endpoint, second_endpoint);
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.account_id()).unwrap();
    app.rebuild_current_account_authority(fixture.account_id())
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
            binding(&fixture.root, &third, THIRD_ENDPOINT),
            fixture.bundle.manifest.id_body.mailbox_inbox_id,
            fixture.bundle.manifest.id_body.governance_heads.clone(),
            2,
        )
        .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(authorization);
    let (target, request, pages) = fixture.signed_refresh(governance);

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
    let mut bad_pages = pages.clone();
    bad_pages[0].responder_signature = Ed25519Signature::from_bytes([97; 64]);
    assert!(matches!(
        app.adopt_same_account_manifest_refresh(transport, &request, &bad_pages, 1),
        Err(SameAccountManifestRefreshError::Crypto(_))
    ));
    assert!(
        app.store()
            .manifests()
            .get(fixture.account_id(), target.manifest_id)
            .unwrap()
            .is_none()
    );
    app.revalidate_sync_peer(&old_context).unwrap();
    let mut account_changes = app.subscribe_account_state_changes();

    let report = app
        .adopt_same_account_manifest_refresh(transport, &request, &pages, 1)
        .unwrap();
    assert_eq!(
        account_changes.try_recv().unwrap().account_id(),
        fixture.account_id()
    );
    assert_eq!(report.durable.manifest_id, target.manifest_id);
    assert_eq!(report.live.manifest_id, target.manifest_id);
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
        .complete_pairing_catch_up(fixture.account_id())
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
            fixture.bundle.manifest.id_body.governance_heads.clone(),
            2,
        )
        .unwrap();
    let mut revoked_governance = fixture.governance.clone();
    revoked_governance.push(revoke);
    let (revoked_target, revoked_request, revoked_pages) =
        fixture.signed_refresh(revoked_governance);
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

    let conflict_directory = tempfile::tempdir().unwrap();
    let conflict_app = HubApp::open(Some(conflict_directory.path())).unwrap();
    fixture.install_and_record(&conflict_app, &evidence);
    conflict_app
        .complete_pairing_catch_up(fixture.account_id())
        .unwrap();
    conflict_app
        .rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    let old_authority = validate_complete_governance(fixture.account_id(), &fixture.governance)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let conflicting = fixture
        .first
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.first.device_id(),
            device_generation: fixture.first.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([95; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    assert!(matches!(
        conflict_app
            .store()
            .transport_bindings()
            .install_update(&old_authority, &conflicting),
        Err(
            hub_store::TransportBindingStoreError::AddressingGenerationConflicted { generation: 1 }
        )
    ));
    let mut conflict_changes = conflict_app.subscribe_account_state_changes();
    let post_commit = conflict_app
        .adopt_same_account_manifest_refresh(transport, &request, &pages, 1)
        .unwrap_err();
    assert_eq!(
        conflict_changes.try_recv().unwrap().account_id(),
        fixture.account_id()
    );
    match post_commit {
        SameAccountManifestRefreshError::PostCommit { adoption, .. } => {
            assert_eq!(adoption.manifest_id, target.manifest_id);
            assert!(!adoption.transport_conflicts.is_empty());
        }
        other => panic!("expected post-commit rebuild error, got {other:?}"),
    }
    assert!(
        conflict_app
            .store()
            .manifests()
            .get(fixture.account_id(), target.manifest_id)
            .unwrap()
            .is_some()
    );

    connection.close(0u8.into(), b"test complete");
    decoy_connection.close(0u8.into(), b"test complete");
    client.close().await;
    router.shutdown().await.unwrap();
    decoy_router.shutdown().await.unwrap();
}
