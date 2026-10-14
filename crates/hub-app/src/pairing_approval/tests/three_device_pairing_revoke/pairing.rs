use super::*;

pub(super) async fn blind_pair_and_catch_up<E: EntropySource>(
    approver_app: &Arc<HubApp>,
    fixture: &Fixture,
    joiner: &Joiner,
    descriptor: Option<&AccountDocumentDescriptor>,
    mut entropy: E,
) -> AccountDocumentDescriptor {
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&joiner.device),
        IrohEndpointSecret::from_bytes(joiner.transport.to_bytes()),
        PatternEntropy(80),
        // The joiner signs its initial route at the pairing wall clock, which must be nonzero.
        FixedClock::new(PairingNow::new(1, 0)),
        joiner.app.shared_store(),
    );
    service.create_local(joiner.qr_payload()).unwrap();
    let joiner_endpoint = EndpointConfig::new(joiner.transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let joiner_router = HubRouterBuilder::new(joiner_endpoint)
        .accept_handler(HubProtocol::Pairing, PairingHandler::new(service))
        .unwrap()
        .spawn()
        .unwrap();
    let approver_endpoint =
        EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();

    PairingClient::new()
        .confirm(
            &approver_endpoint,
            joiner_router.endpoint().addr(),
            &joiner.transcript,
            &joiner.secret(),
            fixture.approver.encryption_key(),
            &mut entropy,
        )
        .await
        .unwrap();
    let approval = approver_app.pairing_approval();
    let received = approval
        .request_authorization(
            &approver_endpoint,
            joiner_router.endpoint().addr(),
            joiner.transcript.clone(),
        )
        .await
        .unwrap();
    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap();
    let descriptor = match descriptor {
        Some(descriptor) => descriptor.clone(),
        None => add_account_document(approver_app, fixture, fixture.root.account_id()),
    };
    approver_app
        .rebuild_account(
            fixture.root.account_id(),
            std::slice::from_ref(&descriptor.body),
        )
        .unwrap();
    let prepared_bootstrap = approval
        .prepare_bootstrap(Arc::clone(&fixture.approver), &authorized)
        .unwrap();
    approval
        .send_bootstrap(
            &approver_endpoint,
            joiner_router.endpoint().addr(),
            &joiner.secret(),
            &prepared_bootstrap,
            &mut entropy,
        )
        .await
        .unwrap();
    assert_eq!(
        joiner
            .app
            .store()
            .pairing_bootstraps()
            .get(fixture.root.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::CatchingUp
    );
    approver_endpoint.close().await;

    let sync_endpoint =
        EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let ingress = DeviceCatalogIngress::new(
        Arc::clone(approver_app),
        Arc::clone(&fixture.approver),
        manifest_proof(approver_app, fixture.root.account_id()),
    )
    .unwrap();
    let sync_router = HubRouterBuilder::new(sync_endpoint)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(ingress),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                Arc::clone(approver_app),
                Arc::clone(&fixture.approver),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let joiner_proof = manifest_proof(&joiner.app, fixture.root.account_id());
    let fetched = joiner
        .app
        .device_catalog()
        .fetch(
            joiner_router.endpoint(),
            sync_router.endpoint().addr(),
            &joiner.device,
            &joiner_proof,
            fixture.approver.device_id(),
            fixture.approver.generation(),
            &mut entropy,
        )
        .await
        .unwrap();
    joiner
        .app
        .pairing_catch_up()
        .complete(
            joiner.qr_payload().offer.session_id,
            joiner_router.endpoint(),
            sync_router.endpoint().addr(),
            &joiner.device,
            &joiner_proof,
            &fetched,
            &mut entropy,
        )
        .await
        .unwrap();
    assert_eq!(
        joiner
            .app
            .store()
            .pairing_bootstraps()
            .get(fixture.root.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::Ready
    );
    let paired = joiner
        .app
        .store()
        .pending_paired_identity()
        .unwrap()
        .unwrap();
    let identity = joiner.app.store().install_paired_identity(&paired).unwrap();
    assert_eq!(
        joiner.app.store().install_paired_identity(&paired).unwrap(),
        identity
    );
    assert_eq!(identity.kind(), LocalIdentityKind::Paired);
    assert_eq!(identity.account_id(), fixture.root.account_id());
    assert_eq!(identity.device_id(), joiner.device.device_id());
    assert!(
        joiner
            .app
            .store()
            .vault()
            .load(VaultKey::new(
                fixture.root.account_id(),
                hub_crypto::VaultRecordKind::Root,
            ))
            .is_err()
    );

    sync_router.shutdown().await.unwrap();
    joiner_router.shutdown().await.unwrap();
    descriptor
}

pub(super) async fn refresh_joiner_manifest(
    approver_app: &Arc<HubApp>,
    fixture: &Fixture,
    joiner: &Joiner,
    route_epoch: u32,
    seed: u8,
) {
    let ingress = ManifestRefreshIngress::new(
        Arc::clone(approver_app),
        Arc::clone(&fixture.approver),
        ManifestRefreshRoute::new(
            route_epoch,
            endpoint_id(&fixture.approver_transport),
            DirectAddresses::new(Vec::new()).unwrap(),
            RelayUrls::new(Vec::new()).unwrap(),
            FriendSubmissionSecret::from_bytes([seed; 16]),
        ),
    );
    let server = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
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
    let client = EndpointConfig::new(joiner.transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    joiner
        .app
        .manifest_refresh()
        .refresh_same_account(
            &client,
            router.endpoint().addr(),
            fixture.root.account_id(),
            &joiner.device,
            fixture.approver.device_id(),
            fixture.approver.generation(),
            &mut PatternEntropy(seed.wrapping_add(1)),
        )
        .await
        .unwrap();
    client.close().await;
    router.shutdown().await.unwrap();
}

pub(super) async fn sync_joiner_account(
    approver_app: &Arc<HubApp>,
    fixture: &Fixture,
    joiner: &Joiner,
    route_epoch: u32,
    seed: u8,
) -> crate::AccountSyncReport {
    let proof = manifest_proof(approver_app, fixture.root.account_id());
    let catalog = DeviceCatalogIngress::new(
        Arc::clone(approver_app),
        Arc::clone(&fixture.approver),
        proof.clone(),
    )
    .unwrap();
    let peer_governance = PeerGovernanceIngress::new(
        Arc::clone(approver_app),
        Arc::clone(&fixture.approver),
        proof,
    )
    .unwrap();
    let manifest_refresh = ManifestRefreshIngress::new(
        Arc::clone(approver_app),
        Arc::clone(&fixture.approver),
        ManifestRefreshRoute::new(
            route_epoch,
            endpoint_id(&fixture.approver_transport),
            DirectAddresses::new(Vec::new()).unwrap(),
            RelayUrls::new(Vec::new()).unwrap(),
            FriendSubmissionSecret::from_bytes([seed; 16]),
        ),
    );
    let server = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(catalog),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                Arc::clone(approver_app),
                Arc::clone(&fixture.approver),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::PeerGovernance,
            PeerGovernanceHandler::new(peer_governance),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(manifest_refresh),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let node = joiner
        .app
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let report = joiner
        .app
        .account_sync()
        .sync_peer(
            &node,
            router.endpoint().addr(),
            fixture.approver.device_id(),
            fixture.approver.generation(),
            &mut PatternEntropy(seed.wrapping_add(1)),
        )
        .await
        .unwrap();
    node.shutdown().await;
    router.shutdown().await.unwrap();
    report
}
