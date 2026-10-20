use super::*;

pub(super) fn author_unseen_operation(
    joiner: &Joiner,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: hub_core::ids::ManifestId,
) -> SignedOp {
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 2,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: BoundedString::new("unseen-c".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: AccountOperationBody::new(encode_canonical_body(&profile).unwrap())
            .unwrap(),
    };
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: joiner.device.device_id(),
        author_device_generation: joiner.device.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 10,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let operation = joiner
        .device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let local = operation.clone();
    joiner
        .app
        .local_documents()
        .publish(
            &local,
            None,
            descriptor.clone(),
            DocumentActor::new(joiner.device.device_id(), joiner.device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    operation
}

pub(super) fn revoke_empty_source(
    approver_app: &HubApp,
    fixture: &Fixture,
    target: &Joiner,
    descriptor: &AccountDocumentDescriptor,
) -> hub_core::manifest::DeviceManifest {
    let before = current_manifest(approver_app, fixture.root.account_id());
    let parents =
        GovernanceRefs::new(before.id_body.governance_heads.clone().into_inner()).unwrap();
    // C authored no operation accepted by A/B, so the exact accepted source head is empty.
    let revoke = fixture
        .root
        .revoke_device(
            target.device.device_id(),
            target.device.generation(),
            0,
            None,
            parents,
            u64::from(before.id_body.generation),
        )
        .unwrap();
    approver_app
        .store()
        .governance()
        .append(&revoke, before.id_body.governance_heads.as_slice())
        .unwrap();
    let operations = governance_operations(approver_app, fixture.root.account_id());
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let manifest = complete.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    approver_app
        .store()
        .manifests()
        .put_trusted(&catalog.validated_manifest(manifest.manifest_id).unwrap())
        .unwrap();
    approver_app
        .rebuild_account(
            fixture.root.account_id(),
            std::slice::from_ref(&descriptor.body),
        )
        .unwrap();
    manifest
}

pub(super) async fn assert_revoked_sync_fails(
    approver_app: &Arc<HubApp>,
    fixture: &Fixture,
    revoked: &Joiner,
    descriptor: &AccountDocumentDescriptor,
) {
    let server = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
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
    let client = EndpointConfig::new(revoked.transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let target = DeviceSyncTarget::new(
        fixture.approver.device_id(),
        fixture.approver.generation(),
        router.endpoint().addr(),
    )
    .unwrap();
    let error = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production())
        .sync_document(
            &revoked.app,
            &client,
            target,
            &revoked.device,
            descriptor.clone(),
        )
        .await
        .unwrap_err();
    // Since fb86a5f3 the responder answers a revoked device with a typed
    // Unauthorized error instead of closing the stream mid-frame.
    assert!(
        matches!(
            error,
            DeviceSyncNetworkError::RemoteError {
                detail: crate::sync::DeviceSyncErrorDetail::Unauthorized,
                ..
            }
        ),
        "unexpected revoked sync error: {error:?}"
    );
    client.close().await;
    router.shutdown().await.unwrap();
}

pub(super) fn assert_unseen_is_frozen(
    approver_app: &HubApp,
    revoked: &Joiner,
    unseen: &SignedOp,
    historical_manifest: &hub_core::manifest::DeviceManifest,
    current_manifest: &hub_core::manifest::DeviceManifest,
) {
    let account_id = historical_manifest.id_body.account_id;
    let operations = governance_operations(approver_app, account_id);
    let governance = validate_complete_governance(account_id, &operations).unwrap();
    let mut manifests = ManifestCatalog::new();
    manifests
        .validate_and_insert(historical_manifest, &operations)
        .unwrap();
    manifests
        .validate_and_insert(current_manifest, &operations)
        .unwrap();
    let reduction = reduce_source_generation(
        account_id,
        revoked.device.device_id(),
        revoked.device.generation(),
        &governance,
        std::slice::from_ref(unseen),
        &manifests,
    )
    .unwrap();
    assert!(reduction.accepted().is_empty());
    assert_eq!(reduction.rejected().len(), 1);
    assert_eq!(
        reduction.rejected()[0].reason,
        SourceRejectionReason::FreezeExcluded
    );
    let stored = revoked
        .app
        .store()
        .local_sources()
        .load_chain(SourceSelector {
            account_id,
            device_id: revoked.device.device_id(),
            device_generation: revoked.device.generation(),
        })
        .unwrap();
    assert_eq!(stored, vec![unseen.clone()]);
}
