use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use automerge::{
    AutoCommit,
    sync::{State, SyncDoc},
};
use hub_app::{
    DeviceCatalogIngress, HubApp, LocalDiagnosticDirection, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, PeerGovernanceIngress, StateInvalidationScope,
    SyncAuthorityStateError,
    sync::{
        AccountDocumentDescriptor, AuthorizedPeerError, DeviceSyncAppliedDocument,
        DeviceSyncClient, DeviceSyncHandler, DeviceSyncNetworkError, DeviceSyncRuntimeConfig,
        DeviceSyncTarget, DocumentActor, DocumentLimits, DocumentRegistry,
    },
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    device_sync::{
        AutomergeMessageBytes, AutomergeSyncMessage, DeviceSyncBody, DeviceSyncRecord, SyncBudget,
        SyncOpen, SyncSessionClose,
    },
    document::RelationshipDocumentIdBody,
    document::SyncDocumentDescriptor,
    domain::{
        AccountOperationBody, AccountOperationPayload, OperationCausalParents, SpaceDirectoryJoined,
    },
    governance::{
        DocumentIdBody, DomainOperationPayload, GovernanceRefs, OperationIdBody, ScopeIdBody,
        SignedOp, SignedOpUnsigned, derive_operation_id, derive_scope_id,
    },
    ids::{
        AccountId, FriendRequestId, IrohEndpointId, MailboxInboxId, ManifestId, RoomId,
        RoomOperationId,
    },
    message::MessageType,
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_publication::RelationshipDocumentRecord,
    wire::{
        AccountOperationKind, DeviceOperationKind, DeviceSyncErrorCode, DocumentKind,
        RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_net::{
    AuthenticatedTransportPeer, DeviceCatalogHandler, EndpointConfig, EndpointMode, HubBiStream,
    HubConnection, HubDialer, HubProtocol, HubRouterBuilder, IrohEndpoint, IrohSecretKey,
    PeerGovernanceHandler, PeerGovernanceService, PeerGovernanceServiceError, ProtocolLimits,
    read_frame, write_wire_body,
};
use hub_store::{
    DocumentSnapshot, PeerSyncKey, PeerSyncStateSnapshot, RelationshipDocumentDescriptor, Store,
};
use hub_viewbase::{
    ManifestCatalog, RelationshipLaneInput, RelationshipLaneQuarantine, RelationshipLaneSelector,
    reduce_relationship_lane, validate_complete_governance,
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
    let relationship = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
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
    let first_record = RelationshipDocumentRecord::relationship_event(&first).unwrap();
    fixture
        .app_b
        .store()
        .relationships()
        .publish_authored_relationship(
            account_id,
            first.unsigned.event_id,
            &first_reduction,
            std::slice::from_ref(&first_record),
        )
        .unwrap();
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
            &[RelationshipDocumentRecord::relationship_event(&second).unwrap()],
        )
        .unwrap();
    let mut invalidations = fixture.app_a.subscribe_state_invalidations();

    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let destination = router.endpoint().addr();
    let report = timeout(
        TEST_TIMEOUT,
        DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()).sync_relationship_document(
            &fixture.app_a,
            &fixture.endpoint_a,
            DeviceSyncTarget::new(
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                destination.clone(),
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
        report.applied_document,
        Some(DeviceSyncAppliedDocument::Relationship)
    );
    let invalidation = timeout(TEST_TIMEOUT, invalidations.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(invalidation.account_id, account_id);
    assert_eq!(
        invalidation.scopes.as_ref(),
        &[
            StateInvalidationScope::AccountProjection,
            StateInvalidationScope::NetworkRoutes,
        ]
    );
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
    let synced = fixture
        .app_a
        .store()
        .relationships()
        .load_event(account_id, second.unsigned.event_id)
        .unwrap()
        .unwrap();
    let preview = decode_canonical_body::<RelationshipContactRequested>(
        synced.unsigned.id_body.event_body.as_slice(),
    )
    .unwrap();
    assert_eq!(preview.display_name.as_str(), "Peer");
    let document_before_replay = fixture
        .app_a
        .store()
        .documents()
        .get_relationship(&relationship)
        .unwrap()
        .unwrap();
    assert_eq!(document_before_replay.revision, 1);
    let checkpoint_before_replay = fixture
        .app_a
        .store()
        .account_views()
        .load_current_checkpoint(account_id)
        .unwrap()
        .expect("first relationship sync publishes a current checkpoint");
    let relationship_peer_key = PeerSyncKey::new(
        account_id,
        relationship.document_id,
        fixture.device_b.device_id(),
        fixture.device_b.generation(),
    )
    .unwrap();
    let peer_state_before_replay = peer_state(&fixture.app_a, relationship_peer_key)
        .expect("first relationship sync persists peer state");

    let replay = timeout(
        TEST_TIMEOUT,
        DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()).sync_relationship_document(
            &fixture.app_a,
            &fixture.endpoint_a,
            DeviceSyncTarget::new(
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                destination,
            )
            .unwrap(),
            &fixture.device_a,
            relationship.clone(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(replay.applied_changes, 0);
    assert_eq!(replay.applied_document, None);
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get_relationship(&relationship)
            .unwrap()
            .unwrap(),
        document_before_replay
    );
    assert_eq!(
        fixture
            .app_a
            .store()
            .account_views()
            .load_current_checkpoint(account_id)
            .unwrap(),
        Some(checkpoint_before_replay.clone())
    );
    let peer_state_after_replay = peer_state(&fixture.app_a, relationship_peer_key)
        .expect("relationship replay advances peer state");
    assert!(peer_state_after_replay.revision > peer_state_before_replay.revision);
    assert!(matches!(
        invalidations.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    fixture.endpoint_a.close().await;
    router.shutdown().await.unwrap();
    let path_a = fixture._dir_a.path().to_path_buf();
    let path_b = fixture._dir_b.path().to_path_buf();
    drop(fixture.app_a);
    drop(fixture.app_b);
    let reopened_a = Store::open(Some(&path_a)).unwrap();
    assert_eq!(
        reopened_a
            .documents()
            .get_relationship(&relationship)
            .unwrap()
            .unwrap(),
        document_before_replay
    );
    assert_eq!(
        reopened_a
            .account_views()
            .load_current_checkpoint(account_id)
            .unwrap(),
        Some(checkpoint_before_replay)
    );
    assert_eq!(
        reopened_a
            .documents()
            .peer_sync_state(relationship_peer_key)
            .unwrap(),
        Some(peer_state_after_replay)
    );
    assert_eq!(
        reopened_a
            .relationships()
            .load_event(account_id, second.unsigned.event_id)
            .unwrap()
            .unwrap(),
        synced
    );
    Store::open(Some(&path_b)).unwrap();
}

/// A relationship document reaches a sibling that holds none of it when the device holding it
/// opens the session (a push): the opener's first turn names its heads and carries no
/// changes, which the responder answers without committing an empty document.
#[tokio::test]
async fn relationship_document_push_reaches_a_sibling_without_the_document() {
    let fixture = Fixture::new(121, true).await;
    let account_id = fixture.descriptor.account_id;
    let peer_account = AccountId::from_bytes([202; 32]);
    let relationship = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account_id,
        peer_account,
        generation: 1,
    })
    .unwrap();
    let governance = fixture
        .app_b
        .store()
        .governance()
        .load_page(account_id, None, 512)
        .unwrap()
        .operations;
    let complete = validate_complete_governance(account_id, &governance).unwrap();
    let mut manifests = ManifestCatalog::new();
    manifests
        .validate_and_insert(complete.reduction().manifest.as_ref().unwrap(), &governance)
        .unwrap();
    let event = relationship_event(
        &fixture.device_b,
        account_id,
        peer_account,
        fixture.manifest_id,
        1,
        None,
    );
    let reduction = reduce_relationship_lane(RelationshipLaneInput {
        selector: relationship_selector(&event),
        governance: &complete,
        events: std::slice::from_ref(&event),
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
            event.unsigned.event_id,
            &reduction,
            &[RelationshipDocumentRecord::relationship_event(&event).unwrap()],
        )
        .unwrap();
    assert!(
        fixture
            .app_a
            .store()
            .documents()
            .get_relationship(&relationship)
            .unwrap()
            .is_none()
    );

    let router = HubRouterBuilder::new(fixture.endpoint_a)
        .accept_handler(
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                fixture.app_a.clone(),
                fixture.device_a.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let report = timeout(
        TEST_TIMEOUT,
        DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()).sync_relationship_document(
            &fixture.app_b,
            &fixture.endpoint_b,
            DeviceSyncTarget::new(
                fixture.device_a.device_id(),
                fixture.device_a.generation(),
                router.endpoint().addr(),
            )
            .unwrap(),
            &fixture.device_b,
            relationship.clone(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(report.applied_changes, 0);
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get_relationship(&relationship)
            .unwrap()
            .expect("the pushed document is committed on the responder")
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
    assert_eq!(
        fixture
            .app_a
            .store()
            .relationships()
            .load_event(account_id, event.unsigned.event_id)
            .unwrap(),
        Some(event)
    );

    fixture.endpoint_b.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn signed_device_catalog_fetches_current_account_descriptors() {
    let fixture = Fixture::new(61, true).await;
    let growth_started = Instant::now();
    let authority_a = grow_governance_to_operation_count(&fixture, 513);
    eprintln!("catalog authority fixture: {:?}", growth_started.elapsed());
    let authority_b = fixture
        .app_b
        .current_manifest_authority(fixture.descriptor.account_id)
        .unwrap();
    assert_eq!(authority_a.manifest(), authority_b.manifest());
    assert_eq!(authority_a.commitment().operation_count, 513);
    assert!(authority_a.inline_manifest_proof().is_none());
    let operation = signed_operation(
        &fixture.device_b,
        &fixture.descriptor,
        authority_a.manifest().manifest_id,
    );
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
    let ingress = DeviceCatalogIngress::new_with_manifest(
        Arc::clone(&fixture.app_b),
        Arc::clone(&fixture.device_b),
        authority_b.manifest().clone(),
    )
    .unwrap();
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let fetched = timeout(
        Duration::from_secs(120),
        fixture.app_a.device_catalog().fetch_with_authority(
            &fixture.endpoint_a,
            router.endpoint().addr(),
            &fixture.device_a,
            &authority_a,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            &mut ScriptEntropy {
                values: [[150; 32], [151; 32], [152; 32]],
                index: 0,
            },
        ),
    )
    .await
    .expect("catalog authority request timed out")
    .unwrap();
    assert_eq!(
        fetched
            .entries()
            .iter()
            .map(|entry| entry.descriptor.clone())
            .collect::<Vec<_>>(),
        vec![SyncDocumentDescriptor::account(
            fixture.descriptor.body.clone()
        )]
    );
    let expected_heads = fixture
        .app_b
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap()
        .unwrap()
        .heads;
    assert_eq!(fetched.entries()[0].heads.as_slice(), expected_heads);

    fixture.endpoint_a.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn signed_peer_governance_refresh_promotes_verified_closure() {
    let fixture = Fixture::new(71, true).await;
    let local_account = fixture.descriptor.account_id;
    let growth_started = Instant::now();
    let authority_a = grow_governance_to_operation_count(&fixture, 513);
    eprintln!(
        "peer governance authority fixture: {:?}",
        growth_started.elapsed()
    );
    let authority_b = fixture
        .app_b
        .current_manifest_authority(local_account)
        .unwrap();
    assert_eq!(authority_a.manifest(), authority_b.manifest());
    assert_eq!(authority_a.commitment().operation_count, 513);
    assert!(authority_a.inline_manifest_proof().is_none());
    let peer_root = AccountMnemonic::import(PEER_MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let peer_device = device(120);
    let peer_authorize = peer_root
        .authorize_device(
            &peer_device,
            stable_endpoint(
                peer_root.account_id(),
                &peer_device,
                IrohEndpointId::from_bytes([121; 32]),
            ),
            MailboxInboxId::from_bytes([122; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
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
    let ingress = PeerGovernanceIngress::new_with_manifest(
        Arc::clone(&fixture.app_b),
        Arc::clone(&fixture.device_b),
        authority_b.manifest().clone(),
    )
    .unwrap();
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::PeerGovernance,
            PeerGovernanceHandler::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let result = timeout(
        Duration::from_secs(120),
        fixture.app_a.peer_governance().refresh_with_authority(
            &fixture.endpoint_a,
            router.endpoint().addr(),
            &fixture.device_a,
            &authority_a,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            peer_root.account_id(),
            peer_manifest,
            vec![peer_authorize.unsigned.governance_op_id],
            &mut ScriptEntropy {
                values: [[123; 32], [124; 32], [125; 32]],
                index: 0,
            },
        ),
    )
    .await
    .expect("peer governance authority request timed out")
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

struct FrontierChangingPeerGovernanceService {
    ingress: PeerGovernanceIngress,
    requester: Arc<HubApp>,
}

impl std::fmt::Debug for FrontierChangingPeerGovernanceService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FrontierChangingPeerGovernanceService")
            .finish_non_exhaustive()
    }
}

impl FrontierChangingPeerGovernanceService {
    fn revoke_requester_authority(
        &self,
        account_id: AccountId,
    ) -> Result<(), hub_store::GovernanceStoreError> {
        let root = AccountMnemonic::import(MNEMONIC)
            .expect("import fixture mnemonic")
            .derive_root_signing_key()
            .expect("derive fixture root");
        let before = self
            .requester
            .store()
            .governance()
            .persisted_frontier_token(account_id)?;
        let temporary = device(251);
        let authorize = root
            .authorize_device(
                &temporary,
                stable_endpoint(
                    account_id,
                    &temporary,
                    IrohEndpointId::from_bytes([251; 32]),
                ),
                MailboxInboxId::from_bytes([252; 32]),
                GovernanceRefs::new(before.clone()).expect("governance parent"),
                2,
            )
            .expect("authorize temporary device");
        let authorized_frontier = self
            .requester
            .store()
            .governance()
            .append(&authorize, &before)?;
        let revoke = root
            .revoke_device(
                temporary.device_id(),
                temporary.generation(),
                0,
                None,
                GovernanceRefs::new(authorized_frontier.clone()).expect("governance parent"),
                3,
            )
            .expect("revoke temporary device");
        self.requester
            .store()
            .governance()
            .append(&revoke, &authorized_frontier)?;
        Ok(())
    }
}

impl PeerGovernanceService for FrontierChangingPeerGovernanceService {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: hub_core::peer_governance_exchange::PeerGovernanceRequest,
        manifest_authority: hub_core::manifest_authority::ManifestAuthorityCarrier,
        authority_pages: Vec<hub_core::manifest_authority::ManifestAuthorityPage>,
    ) -> Result<
        Vec<hub_core::peer_governance_exchange::PeerGovernancePage>,
        PeerGovernanceServiceError,
    > {
        let pages = self
            .ingress
            .handle(peer, request.clone(), manifest_authority, authority_pages)
            .await?;
        self.revoke_requester_authority(request.unsigned.local_account)
            .map_err(|_| PeerGovernanceServiceError::Rejected)?;
        Ok(pages)
    }
}

#[tokio::test]
async fn peer_governance_frontier_change_before_persistence_fails_closed() {
    let fixture = Fixture::new(76, true).await;
    let local_account = fixture.descriptor.account_id;
    let authority_a = fixture
        .app_a
        .current_manifest_authority(local_account)
        .expect("load requester authority");
    let authority_b = fixture
        .app_b
        .current_manifest_authority(local_account)
        .expect("load responder authority");
    let peer_root = AccountMnemonic::import(PEER_MNEMONIC)
        .expect("import peer mnemonic")
        .derive_root_signing_key()
        .expect("derive peer root");
    let peer_device = device(126);
    let peer_authorize = peer_root
        .authorize_device(
            &peer_device,
            stable_endpoint(
                peer_root.account_id(),
                &peer_device,
                IrohEndpointId::from_bytes([127; 32]),
            ),
            MailboxInboxId::from_bytes([128; 32]),
            GovernanceRefs::new(Vec::new()).expect("empty governance refs"),
            0,
        )
        .expect("authorize peer device");
    let peer_manifest = validate_complete_governance(
        peer_root.account_id(),
        std::slice::from_ref(&peer_authorize),
    )
    .expect("validate peer governance")
    .authority_snapshot()
    .expect("peer authority")
    .manifest()
    .manifest_id;
    fixture
        .app_b
        .store()
        .peer_governance()
        .merge_verified_closure(
            local_account,
            peer_root.account_id(),
            std::slice::from_ref(&peer_authorize),
        )
        .expect("install responder closure");

    let ingress = PeerGovernanceIngress::new_with_manifest(
        Arc::clone(&fixture.app_b),
        Arc::clone(&fixture.device_b),
        authority_b.manifest().clone(),
    )
    .expect("build responder ingress");
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::PeerGovernance,
            PeerGovernanceHandler::new(FrontierChangingPeerGovernanceService {
                ingress,
                requester: Arc::clone(&fixture.app_a),
            }),
        )
        .expect("register peer-governance handler")
        .spawn()
        .expect("spawn responder router");

    let error = fixture
        .app_a
        .peer_governance()
        .refresh_with_authority(
            &fixture.endpoint_a,
            router.endpoint().addr(),
            &fixture.device_a,
            &authority_a,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            peer_root.account_id(),
            peer_manifest,
            vec![peer_authorize.unsigned.governance_op_id],
            &mut ScriptEntropy {
                values: [[129; 32], [130; 32], [131; 32]],
                index: 0,
            },
        )
        .await
        .expect_err("frontier change must reject before staging");
    assert!(matches!(
        error,
        hub_app::PeerGovernanceError::AuthorityChanged
    ));
    assert!(
        fixture
            .app_a
            .store()
            .peer_governance_refresh()
            .marker(local_account, peer_root.account_id())
            .expect("read refresh marker")
            .is_none(),
        "a failed refresh aborts the marker it created"
    );
    assert!(
        fixture
            .app_a
            .store()
            .peer_governance()
            .snapshot(local_account, peer_root.account_id())
            .expect("read peer governance")
            .is_none()
    );

    fixture.endpoint_a.close().await;
    router.shutdown().await.expect("shutdown responder router");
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
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            )
            .with_local_diagnostics(fixture.descriptor.account_id),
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
    assert!(matches!(
        &error,
        DeviceSyncNetworkError::RemoteError { code, .. }
            if *code == DeviceSyncErrorCode::UNAUTHORIZED
    ));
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
    let inbound = fixture
        .app_b
        .activity()
        .recent_local_diagnostics(fixture.descriptor.account_id, 50)
        .unwrap()
        .into_iter()
        .filter(|record| {
            record.observation.protocol == LocalDiagnosticProtocol::DeviceSync
                && record.observation.direction == LocalDiagnosticDirection::Inbound
        })
        .collect::<Vec<_>>();
    assert_eq!(inbound.len(), 1);
    assert_eq!(
        inbound[0].observation.outcome,
        LocalDiagnosticOutcome::Rejected
    );
    assert!(inbound[0].observation.byte_count > 0);
    let outbound = fixture
        .app_a
        .activity()
        .recent_local_diagnostics(fixture.descriptor.account_id, 50)
        .unwrap()
        .into_iter()
        .filter(|record| {
            record.observation.protocol == LocalDiagnosticProtocol::DeviceSync
                && record.observation.direction == LocalDiagnosticDirection::Outbound
        })
        .collect::<Vec<_>>();
    assert_eq!(outbound.len(), 1);
    assert_eq!(
        outbound[0].observation.outcome,
        LocalDiagnosticOutcome::Rejected
    );
    assert!(outbound[0].observation.byte_count > 0);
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
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");

    let mut wrong_manifest: SyncOpen = fixture
        .app_a
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_a,
            DeviceSyncRuntimeConfig::production().budget,
        )
        .expect("build A sync open");
    assert_eq!(
        wrong_manifest.document,
        SyncDocumentDescriptor::account(fixture.descriptor.body.clone())
    );
    wrong_manifest.manifest_id = ManifestId::from_bytes([112; 32]);
    let (wrong_connection, mut wrong_stream) =
        scripted_connection(&fixture.endpoint_a, router.endpoint().addr()).await;
    write_sync_record(
        &mut wrong_stream,
        &DeviceSyncRecord::from_sync_open(&wrong_manifest).unwrap(),
    )
    .await;
    let wrong_manifest_error = timeout(TEST_TIMEOUT, read_sync_record(&mut wrong_stream))
        .await
        .expect("wrong manifest response timeout")
        .expect("wrong manifest returns a bounded session error")
        .decode_session_error()
        .expect("decode wrong manifest session error");
    assert_eq!(
        wrong_manifest_error.error_code,
        DeviceSyncErrorCode::INVALID_OPEN
    );
    wrong_connection.close(0u8.into(), b"hostile test complete");

    let valid_open: SyncOpen = fixture
        .app_a
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_a,
            DeviceSyncRuntimeConfig::production().budget,
        )
        .expect("build valid A sync open");
    let (second_connection, mut second_stream) =
        scripted_connection(&fixture.endpoint_a, router.endpoint().addr()).await;
    let open_record = DeviceSyncRecord::from_sync_open(&valid_open).unwrap();
    write_sync_record(&mut second_stream, &open_record).await;
    read_sync_record(&mut second_stream)
        .await
        .expect("B returns its local open")
        .decode_sync_open()
        .expect("decode B open");
    write_sync_record(&mut second_stream, &open_record).await;
    let second_open_error = timeout(TEST_TIMEOUT, read_sync_record(&mut second_stream))
        .await
        .expect("second open response timeout")
        .expect("second open returns a bounded session error")
        .decode_session_error()
        .expect("decode second-open session error");
    assert_eq!(second_open_error.error_code, DeviceSyncErrorCode::PROTOCOL);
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
async fn empty_peers_confirm_idle_with_two_sided_close() {
    let fixture = Fixture::new(91, true).await;
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            )
            .with_local_diagnostics(fixture.descriptor.account_id),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");
    let client = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production());
    let mut expected_session_bytes = Vec::new();

    for _ in 0..2 {
        let expected_bytes = idle_sync_body_bytes(
            &fixture.app_a,
            &fixture.app_b,
            &fixture.device_a,
            &fixture.device_b,
            &fixture.descriptor,
        );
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
        assert!(report.sent_bytes > 0);
        assert!(report.received_bytes > 0);
        assert_eq!(report.total_bytes(), expected_bytes);
        expected_session_bytes.push(expected_bytes);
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
    for (app, direction) in [
        (&fixture.app_a, LocalDiagnosticDirection::Outbound),
        (&fixture.app_b, LocalDiagnosticDirection::Inbound),
    ] {
        let diagnostics = app
            .activity()
            .recent_local_diagnostics(fixture.descriptor.account_id, 50)
            .unwrap()
            .into_iter()
            .filter(|record| {
                record.observation.protocol == LocalDiagnosticProtocol::DeviceSync
                    && record.observation.direction == direction
            })
            .collect::<Vec<_>>();
        assert_eq!(diagnostics.len(), 2, "{direction:?}: {diagnostics:?}");
        assert!(
            diagnostics
                .iter()
                .all(|record| { record.observation.outcome == LocalDiagnosticOutcome::Accepted })
        );
        assert_eq!(
            diagnostics
                .iter()
                .map(|record| record.observation.byte_count)
                .collect::<Vec<_>>(),
            expected_session_bytes
                .iter()
                .rev()
                .copied()
                .collect::<Vec<_>>()
        );
    }
}

#[tokio::test]
async fn device_sync_reports_peer_that_never_opens_stream() {
    let fixture = Fixture::new(96, true).await;
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                fixture.app_b.clone(),
                fixture.device_b.clone(),
                DeviceSyncRuntimeConfig::production(),
            )
            .with_local_diagnostics(fixture.descriptor.account_id),
        )
        .expect("register device-sync handler")
        .spawn()
        .expect("spawn B router");
    let connection = HubDialer::new(HubProtocol::DeviceSync)
        .connect(&fixture.endpoint_a, router.endpoint().addr())
        .await
        .expect("connect without opening stream");

    let diagnostic = timeout(Duration::from_secs(17), async {
        loop {
            if let Some(record) = fixture
                .app_b
                .activity()
                .recent_local_diagnostics(fixture.descriptor.account_id, 1)
                .unwrap()
                .pop()
            {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("device-sync no-stream diagnostic timeout");
    assert_eq!(
        diagnostic.observation.direction,
        LocalDiagnosticDirection::Inbound
    );
    assert_eq!(
        diagnostic.observation.protocol,
        LocalDiagnosticProtocol::DeviceSync
    );
    assert_eq!(
        diagnostic.observation.outcome,
        LocalDiagnosticOutcome::TimedOut
    );
    assert_eq!(diagnostic.observation.byte_count, 0);

    connection.close(0u8.into(), b"done");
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
            HubProtocol::DeviceSync,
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
    let mut invalidations = fixture.app_a.subscribe_state_invalidations();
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
            HubProtocol::DeviceSync,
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
    assert_eq!(
        report.applied_document,
        Some(DeviceSyncAppliedDocument::AccountCore)
    );
    assert!(report.turns > 0);
    assert!(matches!(
        invalidations.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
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
async fn concurrent_signed_space_directory_converges_across_account_devices() {
    let fixture = Fixture::new(131, true).await;
    let mut invalidations = fixture.app_a.subscribe_state_invalidations();
    let hint_endpoint = IrohEndpointId::from_bytes([204; 32]);
    let hint = (AccountId::from_bytes([203; 32]), hint_endpoint);
    let joined = SpaceDirectoryJoined {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([201; 32]),
        membership_operation_id: RoomOperationId::from_bytes([202; 32]),
        bootstrap: BoundedVec::new(vec![hint]).unwrap(),
        ext: Default::default(),
    };
    let operation_a = signed_space_directory_joined(
        &fixture.device_a,
        &fixture.descriptor,
        fixture.manifest_id,
        &joined,
    );
    let operation_b = signed_space_directory_joined(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        &joined,
    );
    for (app, device, operation) in [
        (&fixture.app_a, &fixture.device_a, &operation_a),
        (&fixture.app_b, &fixture.device_b, &operation_b),
    ] {
        app.local_documents()
            .publish(
                &device
                    .prove_locally_authored(operation)
                    .expect("prove space directory record"),
                None,
                fixture.descriptor.clone(),
                actor(device),
                DocumentLimits::production(),
            )
            .expect("publish space directory record");
    }
    let router = HubRouterBuilder::new(fixture.endpoint_b)
        .accept_handler(
            HubProtocol::DeviceSync,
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
    .expect("space directory sync timeout")
    .expect("space directory sync succeeds");
    assert_eq!(
        report.applied_document,
        Some(DeviceSyncAppliedDocument::AccountCore)
    );
    let invalidation = invalidations.try_recv().unwrap();
    assert_eq!(invalidation.account_id, fixture.descriptor.account_id);
    // Plan slice S37f: a changed Space directory changes the Space list too.
    assert_eq!(
        invalidation.scopes.as_ref(),
        &[
            StateInvalidationScope::AccountProjection,
            StateInvalidationScope::SpaceList
        ]
    );

    let reduction_a = fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
        )
        .expect("rebuild A");
    let reduction_b = fixture
        .app_b
        .rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
        )
        .expect("rebuild B");
    assert_eq!(
        reduction_a.account.space_directory().entries(),
        reduction_b.account.space_directory().entries()
    );
    let entries = reduction_a.account.space_directory().entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].room_id, joined.room_id);
    assert_eq!(
        entries[0].membership_operation_id,
        joined.membership_operation_id
    );
    assert_eq!(entries[0].bootstrap, joined.bootstrap);
    assert_eq!(entries[0].joined_at_ms, 1);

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
            HubProtocol::DeviceSync,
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
            stable_endpoint(account_id, device_a, endpoint_a_id),
            mailbox,
            GovernanceRefs::new(Vec::new()).expect("empty governance refs"),
            0,
        )
        .expect("authorize A");
    let authorize_b = root
        .authorize_device(
            device_b,
            stable_endpoint(account_id, device_b, endpoint_b_id),
            mailbox,
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id])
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
        app.rebuild_account(account_id, std::slice::from_ref(&descriptor.body))
            .expect("install account authority");
    }
    (app_a, app_b, descriptor, manifest_id)
}

fn grow_governance_to_operation_count(
    fixture: &Fixture,
    target: usize,
) -> hub_app::CurrentManifestAuthority {
    let root = AccountMnemonic::import(MNEMONIC)
        .expect("import fixture mnemonic")
        .derive_root_signing_key()
        .expect("derive fixture root");
    let account_id = root.account_id();
    let current = fixture
        .app_a
        .current_manifest_authority(account_id)
        .expect("load fixture authority");
    let mut operations = current.operations().to_vec();
    let mut frontier = current
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec();
    let mut entropy = CounterEntropy { next: 1 };
    let mut logical_height = operations
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap_or(0)
        + 1;

    while operations.len() < target {
        let device = DeviceKeyBundle::generate(1, &mut entropy).expect("generate temporary device");
        let endpoint = endpoint_for_operation(operations.len());
        let temporary_device_id = device.device_id();
        let authorize = root
            .authorize_device(
                &device,
                stable_endpoint(account_id, &device, endpoint),
                MailboxInboxId::from_bytes([9; 32]),
                GovernanceRefs::new(frontier.clone()).expect("governance parent"),
                logical_height,
            )
            .expect("authorize temporary device");
        frontier = vec![authorize.unsigned.governance_op_id];
        logical_height += 1;
        operations.push(authorize);
        if operations.len() == target {
            break;
        }
        let revoke = root
            .revoke_device(
                temporary_device_id,
                1,
                0,
                None,
                GovernanceRefs::new(frontier.clone()).expect("governance parent"),
                logical_height,
            )
            .expect("revoke temporary device");
        frontier = vec![revoke.unsigned.governance_op_id];
        logical_height += 1;
        operations.push(revoke);
    }

    let reduction = validate_complete_governance(account_id, &operations)
        .expect("accepted temporary governance closure");
    assert_eq!(reduction.reduction().accepted.len(), target);
    assert!(reduction.reduction().rejected.is_empty());
    let expected_manifest = reduction
        .authority_snapshot()
        .expect("authority snapshot")
        .manifest()
        .clone();
    for app in [&fixture.app_a, &fixture.app_b] {
        app.store()
            .governance()
            .merge_closure(&operations, &frontier)
            .expect("persist accepted governance closure");
        app.rebuild_current_account_authority(account_id)
            .expect("rebuild accepted governance closure");
    }
    let authority = fixture
        .app_a
        .current_manifest_authority(account_id)
        .expect("load rebuilt authority");
    assert_eq!(authority.operations().len(), target);
    assert_eq!(authority.commitment().operation_count, target as u32);
    assert_eq!(authority.manifest(), &expected_manifest);
    authority
}

fn endpoint_for_operation(operation_count: usize) -> IrohEndpointId {
    let mut bytes = [0_u8; 32];
    bytes[..8].copy_from_slice(&(operation_count as u64).to_le_bytes());
    IrohEndpointId::from_bytes(bytes)
}

fn idle_sync_body_bytes(
    app_a: &HubApp,
    app_b: &HubApp,
    device_a: &DeviceKeyBundle,
    device_b: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
) -> u64 {
    let open_a = app_a
        .build_document_sync_open(descriptor, device_a, SyncBudget::profile_maximum())
        .unwrap();
    let open_b = app_b
        .build_document_sync_open(descriptor, device_b, SyncBudget::profile_maximum())
        .unwrap();
    let close = SyncSessionClose {
        version: WireVersion::new(),
    };
    let mut empty_document = AutoCommit::new();
    let empty_message = empty_document
        .sync()
        .generate_sync_message(&mut State::new())
        .unwrap();
    let empty_message = AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(empty_message.encode()).unwrap(),
    };
    [
        DeviceSyncRecord::from_sync_open(&open_a).unwrap(),
        DeviceSyncRecord::from_sync_open(&open_b).unwrap(),
        DeviceSyncRecord::from_automerge_message(&empty_message).unwrap(),
        DeviceSyncRecord::from_automerge_message(&empty_message).unwrap(),
        DeviceSyncRecord::from_session_close(&close).unwrap(),
        DeviceSyncRecord::from_session_close(&close).unwrap(),
    ]
    .iter()
    .map(device_sync_body_len)
    .sum()
}

fn device_sync_body_len(record: &DeviceSyncRecord) -> u64 {
    let body = DeviceSyncBody::from_record(record).unwrap();
    u64::try_from(encode_canonical_body(&body).unwrap().len()).unwrap()
}

fn endpoint_id(secret: &IrohSecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

fn stable_endpoint(
    _account_id: AccountId,
    _device: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
) -> IrohEndpointId {
    endpoint_id
}

fn signed_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
) -> SignedOp {
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).expect("bounded operation payload"),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).expect("derive operation id"),
            id_body,
        })
        .expect("sign operation")
}

fn signed_space_directory_joined(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    joined: &SpaceDirectoryJoined,
) -> SignedOp {
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::SPACE_DIRECTORY_JOINED,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: AccountOperationBody::new(encode_canonical_body(joined).unwrap()).unwrap(),
    };
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn relationship_event(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    peer_account: AccountId,
    manifest_id: ManifestId,
    lane_seq: u16,
    previous_event_id: Option<hub_core::ids::RelationshipEventId>,
) -> SignedRelationshipEvent {
    let selected = RelationshipContactRequested {
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([lane_seq as u8; 16]),
        peer_account,
        display_name: hub_core::bounded::BoundedString::new("Peer".to_owned()).unwrap(),
        avatar_included: false,
    };
    let id_body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id,
        peer_account,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        lane_seq,
        previous_event_id,
        causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
        created_at_ms: u64::from(lane_seq),
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn relationship_selector(event: &SignedRelationshipEvent) -> RelationshipLaneSelector {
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
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id))
                .expect("derive account scope"),
            document_kind: DocumentKind::ACCOUNT_CORE,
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
) -> Vec<SignedOp> {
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
    let connection = HubDialer::new(HubProtocol::DeviceSync)
        .connect(endpoint, destination)
        .await
        .expect("scripted device-sync connect");
    let stream = connection
        .open_bi()
        .await
        .expect("scripted device-sync stream");
    (connection, stream)
}

async fn write_sync_record(stream: &mut HubBiStream, record: &DeviceSyncRecord) {
    let carrier = DeviceSyncBody::from_record(record).expect("wrap scripted sync record");
    write_wire_body(
        stream.send_mut(),
        &carrier,
        ProtocolLimits::for_protocol(HubProtocol::DeviceSync).frame_write_timeout,
    )
    .await
    .expect("write scripted sync record");
}

async fn read_sync_record(
    stream: &mut HubBiStream,
) -> Result<DeviceSyncRecord, Box<dyn std::error::Error>> {
    let frame = read_frame(
        stream.recv_mut(),
        &[MessageType::DeviceSync],
        ProtocolLimits::for_protocol(HubProtocol::DeviceSync).frame_read_timeout,
    )
    .await?;
    let carrier: DeviceSyncBody = frame.decode()?;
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

struct CounterEntropy {
    next: u64,
}

impl EntropySource for CounterEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(0);
        destination[..8].copy_from_slice(&self.next.to_le_bytes());
        self.next += 1;
        Ok(())
    }
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}
