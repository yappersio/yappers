use std::{path::Path, sync::Arc, time::Duration};

use hub_app::{
    DeviceCatalogIngressV2, HubApp, PeerGovernanceIngressV2, SyncAuthorityStateError,
    sync::{
        AccountDocumentDescriptor, AuthorizedPeerError, DeviceSyncClient, DeviceSyncHandler,
        DeviceSyncNetworkError, DeviceSyncRuntimeConfig, DeviceSyncTarget, DocumentActor,
        DocumentLimits, DocumentRegistry,
    },
};
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    device_sync_v2::{DeviceSyncBodyV2, DeviceSyncRecordV2, SyncOpenV2},
    document_v2::RelationshipDocumentIdBodyV1,
    document_v2::SyncDocumentDescriptorV2,
    governance::{
        DocumentIdBodyV1, GovernanceRefsV1, OperationIdBodyV1, ScopeIdBodyV1, SignedOpUnsignedV1,
        SignedOpV1, derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, FriendRequestId, IrohEndpointId, MailboxInboxId, ManifestId},
    manifest::{
        DirectAddressesV1, GovernanceProofOperationsV1, ManifestGovernanceProofV1,
        ManifestProofBytesV1, RelayUrlsV1, TransportBindingUnsignedV1,
    },
    message::MessageTypeV2,
    relationship::{
        RelationshipCausalParentsV1, RelationshipContactRequestedV1, RelationshipEventIdBodyV1,
        RelationshipEventUnsignedV1, SignedRelationshipEventV1, derive_relationship_event_id,
    },
    relationship_publication::RelationshipDocumentRecordV1,
    wire::{DeviceOperationKindV1, DocumentKindV1, RelationshipEventKindV1, WireVersionV1},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_net::{
    DeviceCatalogHandlerV2, EndpointConfig, EndpointMode, HubBiStream, HubConnection, HubDialer,
    HubProtocol, HubRouterBuilder, IrohEndpoint, IrohSecretKey, PeerGovernanceHandlerV2,
    ProtocolLimits, read_frame_v2, write_v2_frame,
};
use hub_store::{
    DocumentSnapshot, PeerSyncKey, PeerSyncStateSnapshot, RelationshipDocumentDescriptor, Store,
};
use hub_viewbase::{
    ExternalContactEvidenceCatalog, ManifestCatalog, RelationshipLaneInput,
    RelationshipLaneQuarantine, RelationshipLaneSelector, reduce_relationship_lane,
    validate_complete_governance,
};
use tempfile::TempDir;
use tokio::time::timeout;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const TEST_TIMEOUT: Duration = Duration::from_secs(10);

struct Fixture {
    _dir_a: TempDir,
    _dir_b: TempDir,
    app_a: Arc<HubApp>,
    app_b: Arc<HubApp>,
    device_a: Arc<DeviceKeyBundle>,
    device_b: Arc<DeviceKeyBundle>,
    endpoint_a: IrohEndpoint,
    endpoint_b: IrohEndpoint,
    descriptor: AccountDocumentDescriptor,
    manifest_id: ManifestId,
}

impl Fixture {
    async fn new(key_seed: u8, bind_manifest_to_router: bool) -> Self {
        Self::new_with_bindings(key_seed, true, bind_manifest_to_router).await
    }

    async fn new_with_bindings(key_seed: u8, bind_a: bool, bind_b: bool) -> Self {
        let endpoint_a_secret = IrohSecretKey::from_bytes(&[key_seed; 32]);
        let endpoint_b_secret = IrohSecretKey::from_bytes(&[key_seed + 1; 32]);
        let endpoint_a_id = if bind_a {
            endpoint_id(&endpoint_a_secret)
        } else {
            endpoint_id(&IrohSecretKey::from_bytes(&[key_seed + 3; 32]))
        };
        let endpoint_b_id = if bind_b {
            endpoint_id(&endpoint_b_secret)
        } else {
            endpoint_id(&IrohSecretKey::from_bytes(&[key_seed + 2; 32]))
        };
        let endpoint_a = EndpointConfig::new(endpoint_a_secret, EndpointMode::LocalOnly)
            .bind()
            .await
            .expect("bind A endpoint");
        let endpoint_b = EndpointConfig::new(endpoint_b_secret, EndpointMode::LocalOnly)
            .bind()
            .await
            .expect("bind B endpoint");

        let dir_a = tempfile::tempdir().expect("create A data directory");
        let dir_b = tempfile::tempdir().expect("create B data directory");
        let device_a = Arc::new(device(key_seed + 10));
        let device_b = Arc::new(device(key_seed + 20));
        let (app_a, app_b, descriptor, manifest_id) = install_accounts(
            dir_a.path(),
            dir_b.path(),
            &device_a,
            &device_b,
            endpoint_a_id,
            endpoint_b_id,
        );
        let app_a = Arc::new(app_a);
        let app_b = Arc::new(app_b);
        Self {
            _dir_a: dir_a,
            _dir_b: dir_b,
            app_a,
            app_b,
            device_a,
            device_b,
            endpoint_a,
            endpoint_b,
            descriptor,
            manifest_id,
        }
    }
}

#[tokio::test]
async fn relationship_document_sync_commits_lane_rows_and_survives_restart() {
    let fixture = Fixture::new(41, true).await;
    let account_id = fixture.descriptor.account_id;
    let peer_account = AccountId::from_bytes([201; 32]);
    let relationship = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBodyV1 {
        version: WireVersionV1::new(),
        owner_account: account_id,
        peer_account,
        generation: 1,
    })
    .unwrap();
    let governance = fixture
        .app_a
        .store()
        .governance()
        .load_page(account_id, None, 512)
        .unwrap()
        .operations;
    let complete = validate_complete_governance(account_id, &governance).unwrap();
    let manifest = complete.reduction().manifest.clone().unwrap();
    let mut manifests = ManifestCatalog::new();
    manifests
        .validate_and_insert(&manifest, &governance)
        .unwrap();
    let first = relationship_event(
        &fixture.device_a,
        account_id,
        peer_account,
        fixture.manifest_id,
        1,
        None,
    );
    let selector = relationship_selector(&first);
    let first_reduction = reduce_relationship_lane(RelationshipLaneInput {
        selector,
        governance: &complete,
        events: std::slice::from_ref(&first),
        freeze_openings: &[],
        manifests: &manifests,
        quarantine: RelationshipLaneQuarantine::default(),
    })
    .unwrap();
    let first_record = RelationshipDocumentRecordV1::relationship_event(&first).unwrap();
    for app in [&fixture.app_a, &fixture.app_b] {
        app.store()
            .relationships()
            .publish_authored_relationship(
                account_id,
                first.unsigned.event_id,
                &first_reduction,
                std::slice::from_ref(&first_record),
            )
            .unwrap();
    }
    let second = relationship_event(
        &fixture.device_a,
        account_id,
        peer_account,
        fixture.manifest_id,
        2,
        Some(first.unsigned.event_id),
    );
    let second_reduction = reduce_relationship_lane(RelationshipLaneInput {
        selector,
        governance: &complete,
        events: &[first, second.clone()],
        freeze_openings: &[],
        manifests: &manifests,
        quarantine: RelationshipLaneQuarantine::default(),
    })
    .unwrap();
    fixture
        .app_b
        .store()
        .relationships()
        .publish_authored_relationship(
            account_id,
            second.unsigned.event_id,
            &second_reduction,
            &[RelationshipDocumentRecordV1::relationship_event(&second).unwrap()],
        )
        .unwrap();

    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSyncV2,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    timeout(
        TEST_TIMEOUT,
        DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()).sync_relationship_document(
            &fixture.app_a,
            &fixture.endpoint_a,
            DeviceSyncTarget::new(
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                router.endpoint().addr(),
            )
            .unwrap(),
            &fixture.device_a,
            relationship.clone(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get_relationship(&relationship)
            .unwrap()
            .unwrap()
            .heads,
        fixture
            .app_b
            .store()
            .documents()
            .get_relationship(&relationship)
            .unwrap()
            .unwrap()
            .heads
    );

    fixture.endpoint_a.close().await;
    router.shutdown().await.unwrap();
    let path_a = fixture._dir_a.path().to_path_buf();
    let path_b = fixture._dir_b.path().to_path_buf();
    drop(fixture.app_a);
    drop(fixture.app_b);
    Store::open(Some(&path_a)).unwrap();
    Store::open(Some(&path_b)).unwrap();
}

#[tokio::test]
async fn signed_device_catalog_fetches_current_account_descriptors() {
    let fixture = Fixture::new(61, true).await;
    let operation = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    fixture
        .app_b
        .local_documents()
        .publish(
            &fixture.device_b.prove_locally_authored(&operation).unwrap(),
            None,
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    let proof_a = manifest_proof(&fixture.app_a, fixture.descriptor.account_id);
    let proof_b = manifest_proof(&fixture.app_b, fixture.descriptor.account_id);
    let ingress = DeviceCatalogIngressV2::new(
        Arc::clone(&fixture.app_b),
        Arc::clone(&fixture.device_b),
        proof_b,
    )
    .unwrap();
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceCatalogV2,
            DeviceCatalogHandlerV2::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let fetched = fixture
        .app_a
        .device_catalog()
        .fetch(
            &fixture.endpoint_a,
            router.endpoint().addr(),
            &fixture.device_a,
            &proof_a,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            &mut ScriptEntropy {
                values: [[150; 32], [151; 32], [152; 32]],
                index: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        fetched.descriptors,
        vec![SyncDocumentDescriptorV2::account_v1(
            fixture.descriptor.body.clone()
        )]
    );

    fixture.endpoint_a.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn signed_peer_governance_refresh_promotes_verified_closure() {
    let fixture = Fixture::new(71, true).await;
    let local_account = fixture.descriptor.account_id;
    let peer_root = AccountMnemonic::import(PEER_MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let peer_device = device(120);
    let peer_authorize = peer_root
        .authorize_device(
            &peer_device,
            transport_binding(
                peer_root.account_id(),
                &peer_device,
                IrohEndpointId::from_bytes([121; 32]),
            ),
            MailboxInboxId::from_bytes([122; 32]),
            GovernanceRefsV1::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let peer_manifest = validate_complete_governance(
        peer_root.account_id(),
        std::slice::from_ref(&peer_authorize),
    )
    .unwrap()
    .authority_snapshot()
    .unwrap()
    .manifest()
    .manifest_id;
    let proof_a = manifest_proof(&fixture.app_a, local_account);
    let proof_b = manifest_proof(&fixture.app_b, local_account);
    fixture
        .app_b
        .store()
        .peer_governance()
        .merge_verified_closure(
            local_account,
            peer_root.account_id(),
            std::slice::from_ref(&peer_authorize),
        )
        .unwrap();
    let ingress = PeerGovernanceIngressV2::new(
        Arc::clone(&fixture.app_b),
        Arc::clone(&fixture.device_b),
        proof_b,
    )
    .unwrap();
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::PeerGovernanceV2,
            PeerGovernanceHandlerV2::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let result = fixture
        .app_a
        .peer_governance()
        .refresh(
            &fixture.endpoint_a,
            router.endpoint().addr(),
            &fixture.device_a,
            &proof_a,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            peer_root.account_id(),
            peer_manifest,
            vec![peer_authorize.unsigned.governance_op_id],
            &mut ScriptEntropy {
                values: [[123; 32], [124; 32], [125; 32]],
                index: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(result.manifest_id, peer_manifest);
    assert_eq!(result.frontier.record_count, 1);
    assert_eq!(
        fixture
            .app_a
            .store()
            .peer_governance()
            .snapshot(local_account, peer_root.account_id())
            .unwrap()
            .unwrap()
            .operations,
        vec![peer_authorize]
    );

    fixture.endpoint_a.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn responder_rejects_wrong_remote_endpoint_before_local_open_or_commit() {
    let fixture = Fixture::new_with_bindings(81, false, true).await;
    let peer_key = PeerSyncKey::new(
        fixture.descriptor.account_id,
        fixture.descriptor.document_id,
        fixture.device_a.device_id(),
        fixture.device_a.generation(),
    )
    .expect("A peer-sync key");
    let before_document = document_snapshot(&fixture.app_b, &fixture.descriptor);
    let before_peer = peer_state(&fixture.app_b, peer_key);
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSyncV2,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");

    let error = timeout(
        TEST_TIMEOUT,
        DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()).sync_document(
            &fixture.app_a,
            &fixture.endpoint_a,
            DeviceSyncTarget::new(
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                router.endpoint().addr(),
            )
            .expect("B sync target"),
            &fixture.device_a,
            fixture.descriptor.clone(),
        ),
    )
    .await
    .expect("responder rejection timeout")
    .expect_err("B must reject A's mismatched authenticated endpoint");
    assert!(!matches!(error, DeviceSyncNetworkError::Authority(_)));
    assert_eq!(
        document_snapshot(&fixture.app_b, &fixture.descriptor),
        before_document
    );
    assert_eq!(peer_state(&fixture.app_b, peer_key), before_peer);

    fixture.endpoint_a.close().await;
    timeout(TEST_TIMEOUT, router.shutdown())
        .await
        .expect("router shutdown timeout")
        .expect("router shutdown");
}

#[tokio::test]
async fn responder_rejects_wrong_manifest_and_second_open_without_commit() {
    let fixture = Fixture::new(111, true).await;
    let peer_key = PeerSyncKey::new(
        fixture.descriptor.account_id,
        fixture.descriptor.document_id,
        fixture.device_a.device_id(),
        fixture.device_a.generation(),
    )
    .expect("A peer-sync key");
    let before_document = document_snapshot(&fixture.app_b, &fixture.descriptor);
    let before_peer = peer_state(&fixture.app_b, peer_key);
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSyncV2,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");

    let mut wrong_manifest: SyncOpenV2 = fixture
        .app_a
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_a,
            DeviceSyncRuntimeConfig::production().budget,
        )
        .expect("build A sync open");
    assert_eq!(
        wrong_manifest.document,
        SyncDocumentDescriptorV2::account_v1(fixture.descriptor.body.clone())
    );
    wrong_manifest.manifest_id = ManifestId::from_bytes([112; 32]);
    let (wrong_connection, mut wrong_stream) =
        scripted_connection(&fixture.endpoint_a, router.endpoint().addr()).await;
    write_sync_record(
        &mut wrong_stream,
        &DeviceSyncRecordV2::from_sync_open(&wrong_manifest).unwrap(),
    )
    .await;
    assert!(
        timeout(TEST_TIMEOUT, read_sync_record(&mut wrong_stream))
            .await
            .expect("wrong manifest response timeout")
            .is_err()
    );
    wrong_connection.close(0u8.into(), b"hostile test complete");

    let valid_open: SyncOpenV2 = fixture
        .app_a
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_a,
            DeviceSyncRuntimeConfig::production().budget,
        )
        .expect("build valid A sync open");
    let (second_connection, mut second_stream) =
        scripted_connection(&fixture.endpoint_a, router.endpoint().addr()).await;
    let open_record = DeviceSyncRecordV2::from_sync_open(&valid_open).unwrap();
    write_sync_record(&mut second_stream, &open_record).await;
    read_sync_record(&mut second_stream)
        .await
        .expect("B returns its local open")
        .decode_sync_open()
        .expect("decode B open");
    write_sync_record(&mut second_stream, &open_record).await;
    assert!(
        timeout(TEST_TIMEOUT, read_sync_record(&mut second_stream))
            .await
            .expect("second open response timeout")
            .is_err()
    );
    second_connection.close(0u8.into(), b"hostile test complete");

    assert_eq!(
        document_snapshot(&fixture.app_b, &fixture.descriptor),
        before_document
    );
    assert_eq!(peer_state(&fixture.app_b, peer_key), before_peer);
    fixture.endpoint_a.close().await;
    timeout(TEST_TIMEOUT, router.shutdown())
        .await
        .expect("router shutdown timeout")
        .expect("router shutdown");
}

#[tokio::test]
async fn dial_window_binding_rotation_rejects_before_sync_open() {
    let fixture = Fixture::new(121, true).await;
    let peer_key = PeerSyncKey::new(
        fixture.descriptor.account_id,
        fixture.descriptor.document_id,
        fixture.device_a.device_id(),
        fixture.device_a.generation(),
    )
    .expect("A peer-sync key");
    let before_document = document_snapshot(&fixture.app_b, &fixture.descriptor);
    let before_peer = peer_state(&fixture.app_b, peer_key);
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSyncV2,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");
    let client = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production());
    let rotated_endpoint = endpoint_id(&IrohSecretKey::from_bytes(&[125; 32]));
    let rotation = transport_binding_at_generation(
        fixture.descriptor.account_id,
        &fixture.device_b,
        rotated_endpoint,
        2,
    );
    let error = client
        .sync_document_with_connection_hook(
            &fixture.app_a,
            &fixture.endpoint_a,
            DeviceSyncTarget::new(
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                router.endpoint().addr(),
            )
            .expect("B sync target"),
            &fixture.device_a,
            fixture.descriptor.clone(),
            || async {
                fixture
                    .app_a
                    .install_transport_binding(fixture.descriptor.account_id, &rotation)
                    .expect("rotate B binding during dial window");
            },
        )
        .await
        .expect_err("stale connected target must reject before sync open");
    assert!(
        matches!(
            error,
            DeviceSyncNetworkError::Authority(SyncAuthorityStateError::Authorization(
                AuthorizedPeerError::CurrentBindingChanged | AuthorizedPeerError::EndpointMismatch
            ))
        ),
        "unexpected stale-target error: {error:?}"
    );
    assert_eq!(
        document_snapshot(&fixture.app_b, &fixture.descriptor),
        before_document
    );
    assert_eq!(peer_state(&fixture.app_b, peer_key), before_peer);

    fixture.endpoint_a.close().await;
    timeout(TEST_TIMEOUT, router.shutdown())
        .await
        .expect("router shutdown timeout")
        .expect("router shutdown");
}

#[tokio::test]
async fn empty_peers_confirm_idle_with_two_sided_close() {
    let fixture = Fixture::new(91, true).await;
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSyncV2,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");
    let client = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production());

    for _ in 0..2 {
        let report = timeout(
            TEST_TIMEOUT,
            client.sync_document(
                &fixture.app_a,
                &fixture.endpoint_a,
                DeviceSyncTarget::new(
                    fixture.device_b.device_id(),
                    fixture.device_b.generation(),
                    router.endpoint().addr(),
                )
                .expect("B sync target"),
                &fixture.device_a,
                fixture.descriptor.clone(),
            ),
        )
        .await
        .expect("empty device sync timeout")
        .expect("empty device sync succeeds");
        assert!(report.turns > 0);
    }
    assert_eq!(
        document_snapshot(&fixture.app_a, &fixture.descriptor).map(|snapshot| snapshot.heads),
        document_snapshot(&fixture.app_b, &fixture.descriptor).map(|snapshot| snapshot.heads)
    );

    fixture.endpoint_a.close().await;
    timeout(TEST_TIMEOUT, router.shutdown())
        .await
        .expect("router shutdown timeout")
        .expect("router shutdown");
}

#[tokio::test]
async fn local_iroh_device_sync_converges_two_sided_history() {
    let fixture = Fixture::new(101, true).await;
    let operation_a = signed_operation(&fixture.device_a, &fixture.descriptor, fixture.manifest_id);
    let operation_b = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    for (app, device, operation) in [
        (&fixture.app_a, &fixture.device_a, &operation_a),
        (&fixture.app_b, &fixture.device_b, &operation_b),
    ] {
        app.local_documents()
            .publish(
                &device
                    .prove_locally_authored(operation)
                    .expect("prove local operation"),
                None,
                fixture.descriptor.clone(),
                actor(device),
                DocumentLimits::production(),
            )
            .expect("publish local operation");
    }
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSyncV2,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");

    let report = timeout(
        TEST_TIMEOUT,
        DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()).sync_document(
            &fixture.app_a,
            &fixture.endpoint_a,
            DeviceSyncTarget::new(
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                router.endpoint().addr(),
            )
            .expect("B sync target"),
            &fixture.device_a,
            fixture.descriptor.clone(),
        ),
    )
    .await
    .expect("two-sided device sync timeout")
    .expect("two-sided device sync succeeds");
    assert!(report.sent_messages > 0);
    assert!(report.received_messages > 0);
    assert!(report.applied_changes > 0);
    let snapshot_a = document_snapshot(&fixture.app_a, &fixture.descriptor).unwrap();
    let snapshot_b = document_snapshot(&fixture.app_b, &fixture.descriptor).unwrap();
    assert_eq!(snapshot_a.heads, snapshot_b.heads);
    let mut expected = vec![
        operation_a.unsigned.operation_id,
        operation_b.unsigned.operation_id,
    ];
    expected.sort_unstable();
    for (app, device) in [
        (&fixture.app_a, &fixture.device_a),
        (&fixture.app_b, &fixture.device_b),
    ] {
        let mut actual = document_operations(app, &fixture.descriptor, device)
            .into_iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect::<Vec<_>>();
        actual.sort_unstable();
        assert_eq!(actual, expected);
    }

    fixture.endpoint_a.close().await;
    timeout(TEST_TIMEOUT, router.shutdown())
        .await
        .expect("router shutdown timeout")
        .expect("router shutdown");
}

#[tokio::test]
async fn local_iroh_device_sync_converges_one_sided_history() {
    let fixture = Fixture::new(61, true).await;
    let operation = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    fixture
        .app_b
        .local_documents()
        .publish(
            &fixture
                .device_b
                .prove_locally_authored(&operation)
                .expect("prove B operation"),
            None,
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .expect("publish B operation");
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSyncV2,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");

    let report = timeout(
        TEST_TIMEOUT,
        DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()).sync_document(
            &fixture.app_a,
            &fixture.endpoint_a,
            DeviceSyncTarget::new(
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                router.endpoint().addr(),
            )
            .expect("B sync target"),
            &fixture.device_a,
            fixture.descriptor.clone(),
        ),
    )
    .await
    .expect("device sync timeout")
    .expect("device sync succeeds");

    assert!(report.received_messages > 0);
    assert!(report.applied_changes > 0);
    assert!(report.turns > 0);
    let snapshot_a = document_snapshot(&fixture.app_a, &fixture.descriptor)
        .expect("A document exists after sync");
    let snapshot_b =
        document_snapshot(&fixture.app_b, &fixture.descriptor).expect("B document exists");
    assert_eq!(snapshot_a.heads, snapshot_b.heads);
    assert_eq!(
        document_operations(&fixture.app_a, &fixture.descriptor, &fixture.device_a),
        vec![operation.clone()]
    );
    assert_eq!(
        document_operations(&fixture.app_b, &fixture.descriptor, &fixture.device_b),
        vec![operation]
    );

    fixture.endpoint_a.close().await;
    timeout(TEST_TIMEOUT, router.shutdown())
        .await
        .expect("router shutdown timeout")
        .expect("router shutdown");
}

#[tokio::test]
async fn endpoint_mismatch_rejects_without_advancing_local_sync_state() {
    let fixture = Fixture::new(71, false).await;
    let peer_key = peer_key(&fixture);
    let before_document = document_snapshot(&fixture.app_a, &fixture.descriptor);
    let before_peer = peer_state(&fixture.app_a, peer_key);
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSyncV2,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");

    let error = timeout(
        TEST_TIMEOUT,
        DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()).sync_document(
            &fixture.app_a,
            &fixture.endpoint_a,
            DeviceSyncTarget::new(
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                router.endpoint().addr(),
            )
            .expect("B sync target"),
            &fixture.device_a,
            fixture.descriptor.clone(),
        ),
    )
    .await
    .expect("rejected device sync timeout")
    .expect_err("mismatched B endpoint must be rejected");

    assert!(matches!(
        error,
        DeviceSyncNetworkError::Authority(SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::EndpointMismatch
        ))
    ));
    assert_eq!(
        document_snapshot(&fixture.app_a, &fixture.descriptor),
        before_document
    );
    assert_eq!(peer_state(&fixture.app_a, peer_key), before_peer);

    fixture.endpoint_a.close().await;
    timeout(TEST_TIMEOUT, router.shutdown())
        .await
        .expect("router shutdown timeout")
        .expect("router shutdown");
}

fn install_accounts(
    path_a: &Path,
    path_b: &Path,
    device_a: &DeviceKeyBundle,
    device_b: &DeviceKeyBundle,
    endpoint_a_id: IrohEndpointId,
    endpoint_b_id: IrohEndpointId,
) -> (HubApp, HubApp, AccountDocumentDescriptor, ManifestId) {
    let root = AccountMnemonic::import(MNEMONIC)
        .expect("import fixture mnemonic")
        .derive_root_signing_key()
        .expect("derive fixture root");
    let account_id = root.account_id();
    let mailbox = MailboxInboxId::from_bytes([9; 32]);
    let authorize_a = root
        .authorize_device(
            device_a,
            transport_binding(account_id, device_a, endpoint_a_id),
            mailbox,
            GovernanceRefsV1::new(Vec::new()).expect("empty governance refs"),
            0,
        )
        .expect("authorize A");
    let authorize_b = root
        .authorize_device(
            device_b,
            transport_binding(account_id, device_b, endpoint_b_id),
            mailbox,
            GovernanceRefsV1::new(vec![authorize_a.unsigned.governance_op_id])
                .expect("A governance ref"),
            1,
        )
        .expect("authorize B");
    let manifest_id =
        validate_complete_governance(account_id, &[authorize_a.clone(), authorize_b.clone()])
            .expect("validate fixture governance")
            .reduction()
            .manifest
            .clone()
            .expect("fixture manifest")
            .manifest_id;
    let descriptor = account_core_descriptor(account_id);
    let app_a = HubApp::open(Some(path_a)).expect("open A app");
    let app_b = HubApp::open(Some(path_b)).expect("open B app");
    for app in [&app_a, &app_b] {
        let first = app
            .store()
            .governance()
            .append(&authorize_a, &[])
            .expect("persist A authorization");
        app.store()
            .governance()
            .append(&authorize_b, &first)
            .expect("persist B authorization");
        app.rebuild_account(
            account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .expect("install account authority");
    }
    (app_a, app_b, descriptor, manifest_id)
}

fn endpoint_id(secret: &IrohSecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

fn manifest_proof(app: &HubApp, account_id: AccountId) -> ManifestProofBytesV1 {
    let checkpoint = app.rebuild_account_view_v2(account_id).unwrap();
    let page = app
        .store()
        .governance()
        .load_page(account_id, None, 512)
        .unwrap();
    let proof = ManifestGovernanceProofV1 {
        version: WireVersionV1::new(),
        manifest: checkpoint.snapshot.id_body.manifest,
        governance_operations: GovernanceProofOperationsV1::new(page.operations).unwrap(),
        checkpoint: None,
    };
    ManifestProofBytesV1::new(encode_canonical_body(&proof).unwrap()).unwrap()
}

fn transport_binding(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
) -> hub_core::manifest::TransportBindingV1 {
    transport_binding_at_generation(account_id, device, endpoint_id, 1)
}

fn transport_binding_at_generation(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
    addressing_generation: u32,
) -> hub_core::manifest::TransportBindingV1 {
    device
        .sign_transport_binding(TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint_id,
            addressing_generation,
            direct_addresses: DirectAddressesV1::new(Vec::new()).expect("empty direct addresses"),
            relay_urls: RelayUrlsV1::new(Vec::new()).expect("empty relay URLs"),
        })
        .expect("sign transport binding")
}

fn signed_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
) -> SignedOpV1 {
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).expect("bounded operation payload"),
    };
    device
        .sign_operation(SignedOpUnsignedV1 {
            version: WireVersionV1::new(),
            operation_id: derive_operation_id(&id_body).expect("derive operation id"),
            id_body,
        })
        .expect("sign operation")
}

fn relationship_event(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    peer_account: AccountId,
    manifest_id: ManifestId,
    lane_seq: u16,
    previous_event_id: Option<hub_core::ids::RelationshipEventId>,
) -> SignedRelationshipEventV1 {
    let selected = RelationshipContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id: FriendRequestId::from_bytes([lane_seq as u8; 16]),
        peer_account,
    };
    let id_body = RelationshipEventIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        peer_account,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        lane_seq,
        previous_event_id,
        causal_parents: RelationshipCausalParentsV1::new(Vec::new()).unwrap(),
        created_at_ms: u64::from(lane_seq),
        event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    device
        .sign_relationship_event(RelationshipEventUnsignedV1 {
            version: WireVersionV1::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn relationship_selector(event: &SignedRelationshipEventV1) -> RelationshipLaneSelector {
    let body = &event.unsigned.id_body;
    RelationshipLaneSelector {
        event_account: body.account_id,
        peer_account: body.peer_account,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
    }
}

fn account_core_descriptor(account_id: AccountId) -> AccountDocumentDescriptor {
    AccountDocumentDescriptor::new(
        account_id,
        DocumentIdBodyV1 {
            version: WireVersionV1::new(),
            scope_id: derive_scope_id(&ScopeIdBodyV1::account(account_id))
                .expect("derive account scope"),
            document_kind: DocumentKindV1::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        },
    )
    .expect("account-core descriptor")
}

fn actor(device: &DeviceKeyBundle) -> DocumentActor {
    DocumentActor::new(device.device_id(), device.generation()).expect("document actor")
}

fn document_snapshot(
    app: &HubApp,
    descriptor: &AccountDocumentDescriptor,
) -> Option<DocumentSnapshot> {
    app.store()
        .documents()
        .get(descriptor.account_id, descriptor.document_id)
        .expect("read document snapshot")
}

fn document_operations(
    app: &HubApp,
    descriptor: &AccountDocumentDescriptor,
    device: &DeviceKeyBundle,
) -> Vec<SignedOpV1> {
    let mut persisted = DocumentRegistry::new(app.store())
        .load_or_create(
            descriptor.clone(),
            actor(device),
            DocumentLimits::production(),
        )
        .expect("load persisted document");
    persisted
        .document_mut()
        .extract()
        .expect("extract persisted operations")
        .operations
}

fn peer_key(fixture: &Fixture) -> PeerSyncKey {
    PeerSyncKey::new(
        fixture.descriptor.account_id,
        fixture.descriptor.document_id,
        fixture.device_b.device_id(),
        fixture.device_b.generation(),
    )
    .expect("B peer-sync key")
}

fn peer_state(app: &HubApp, key: PeerSyncKey) -> Option<PeerSyncStateSnapshot> {
    app.store()
        .documents()
        .peer_sync_state(key)
        .expect("read peer-sync state")
}

async fn scripted_connection(
    endpoint: &IrohEndpoint,
    destination: hub_net::IrohEndpointAddr,
) -> (HubConnection, HubBiStream) {
    let connection = HubDialer::new(HubProtocol::DeviceSyncV2)
        .connect(endpoint, destination)
        .await
        .expect("scripted device-sync connect");
    let stream = connection
        .open_bi()
        .await
        .expect("scripted device-sync stream");
    (connection, stream)
}

async fn write_sync_record(stream: &mut HubBiStream, record: &DeviceSyncRecordV2) {
    let carrier = DeviceSyncBodyV2::from_record(record).expect("wrap scripted sync record");
    write_v2_frame(
        stream.send_mut(),
        &carrier,
        ProtocolLimits::for_protocol(HubProtocol::DeviceSyncV2).frame_write_timeout,
    )
    .await
    .expect("write scripted sync record");
}

async fn read_sync_record(
    stream: &mut HubBiStream,
) -> Result<DeviceSyncRecordV2, Box<dyn std::error::Error>> {
    let frame = read_frame_v2(
        stream.recv_mut(),
        &[MessageTypeV2::DeviceSync],
        ProtocolLimits::for_protocol(HubProtocol::DeviceSyncV2).frame_read_timeout,
    )
    .await?;
    let carrier: DeviceSyncBodyV2 = frame.decode()?;
    Ok(carrier.decode_record()?)
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[seed; 32], [seed + 1; 32], [seed + 2; 32]],
            index: 0,
        },
    )
    .expect("generate device keys")
}

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}
