use hub_app::{
    AccountRebuildError, DeferredPersistedSourceReason, HubApp, rebuild_account_from_store,
};
use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    domain::{
        AccountOperationBodyV1, AccountOperationPayloadV1, OperationCausalParentsV1, ProfileSetV1,
    },
    governance::{
        DocumentIdBodyV1, DomainOperationPayloadV1, GovernanceRefsV1, OperationIdBodyV1,
        ScopeIdBodyV1, SignedOpUnsignedV1, SignedOpV1, derive_document_id, derive_operation_id,
        derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, MailboxInboxId, OperationId},
    manifest::{DirectAddressesV1, RelayUrlsV1, TransportBindingUnsignedV1},
    wire::{AccountOperationKindV1, DeviceOperationKindV1, DocumentKindV1, WireVersionV1},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{
    SourceSelector, Store, TransportBindingInstallOutcome, TransportBindingStoreError,
};
use hub_viewbase::{
    AccountReduceError, AccountReducerInput, DocumentCatalog, ExternalContactEvidenceCatalog,
    ManifestCatalog, ManifestError, reduce_account, reduce_source_generation,
    validate_complete_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const SOURCE_PAGE_SIZE: usize = 1_024;
const PROFILE_OPERATION_COUNT: usize = SOURCE_PAGE_SIZE + 1;

#[test]
fn restart_without_governance_evidence_fails_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([77; 32]);
    let external_contacts = ExternalContactEvidenceCatalog::empty();

    for _ in 0..2 {
        let store = Store::open(Some(temp.path())).expect("reopen empty store");
        let error = rebuild_account_from_store(&store, account_id, &[], &external_contacts)
            .expect_err("empty governance must fail closed");
        assert!(matches!(
            error,
            AccountRebuildError::Account(AccountReduceError::Manifest(
                ManifestError::MissingMailbox
            ))
        ));
    }
}

#[test]
fn durable_revoke_invalidates_sync_context_until_full_rebuild() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = AccountMnemonic::import(MNEMONIC)
        .expect("mnemonic")
        .derive_root_signing_key()
        .expect("root key");
    let account_id = root.account_id();
    let device_a = device(1);
    let device_b = device(2);
    let mailbox = MailboxInboxId::from_bytes([9; 32]);
    let authorize_a = root
        .authorize_device(
            &device_a,
            transport_binding(account_id, &device_a, 11),
            mailbox,
            GovernanceRefsV1::new(Vec::new()).expect("empty governance refs"),
            0,
        )
        .expect("authorize device A");
    let authorize_b = root
        .authorize_device(
            &device_b,
            transport_binding(account_id, &device_b, 12),
            mailbox,
            GovernanceRefsV1::new(vec![authorize_a.unsigned.governance_op_id])
                .expect("authorize parent"),
            1,
        )
        .expect("authorize device B");
    let app = HubApp::open(Some(temp.path())).expect("app");
    let first_frontier = app
        .store()
        .governance()
        .append(&authorize_a, &[])
        .expect("persist authorize A");
    let active_frontier = app
        .store()
        .governance()
        .append(&authorize_b, &first_frontier)
        .expect("persist authorize B");
    let external_contacts = ExternalContactEvidenceCatalog::empty();
    let pre_revoke = app
        .rebuild_account(account_id, &[], &external_contacts)
        .expect("install current authority");
    let stale_transport_authority = pre_revoke
        .governance
        .authority_snapshot()
        .expect("pre-revoke transport authority");
    let context = app
        .authorize_sync_peer(
            account_id,
            device_b.device_id(),
            device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .expect("authorize sync peer B");

    let revoke_b = root
        .revoke_device(
            device_b.device_id(),
            device_b.generation(),
            0,
            None,
            GovernanceRefsV1::new(active_frontier.clone()).expect("revoke parent"),
            2,
        )
        .expect("revoke B");
    let device_b_id = device_b.device_id();
    let device_b_generation = device_b.generation();
    let barrier = std::sync::Barrier::new(2);
    let raced_context = std::thread::scope(|scope| {
        let app_ref = &app;
        let barrier_ref = &barrier;
        let authorize = scope.spawn(move || {
            barrier_ref.wait();
            app_ref.authorize_sync_peer(
                account_id,
                device_b_id,
                device_b_generation,
                IrohEndpointId::from_bytes([12; 32]),
            )
        });
        barrier.wait();
        app.store()
            .governance()
            .append(&revoke_b, &active_frontier)
            .expect("persist concurrent revoke B");
        authorize.join().expect("authorize join")
    });
    match raced_context {
        Ok(raced_context) => assert!(matches!(
            app.revalidate_sync_peer(&raced_context),
            Err(hub_app::SyncAuthorityStateError::Authorization(
                hub_app::sync::AuthorizedPeerError::DurableGovernanceChanged
            ))
        )),
        Err(hub_app::SyncAuthorityStateError::Authorization(
            hub_app::sync::AuthorizedPeerError::DurableGovernanceChanged,
        )) => {}
        Err(error) => panic!("unexpected concurrent authorization result: {error}"),
    }
    assert!(matches!(
        app.revalidate_sync_peer(&context),
        Err(hub_app::SyncAuthorityStateError::Authorization(
            hub_app::sync::AuthorizedPeerError::DurableGovernanceChanged
        ))
    ));
    let post_revoke_update = transport_binding_generation(account_id, &device_b, 13, 2);
    assert!(matches!(
        app.store()
            .transport_bindings()
            .install_update(&stale_transport_authority, &post_revoke_update),
        Err(TransportBindingStoreError::GovernanceChanged)
    ));

    app.rebuild_account(account_id, &[], &external_contacts)
        .expect("install post-revoke authority");
    assert!(matches!(
        app.authorize_sync_peer(
            account_id,
            device_b_id,
            device_b_generation,
            IrohEndpointId::from_bytes([12; 32]),
        ),
        Err(hub_app::SyncAuthorityStateError::Authorization(
            hub_app::sync::AuthorizedPeerError::PeerNotActive
        ))
    ));
}

#[test]
fn transport_binding_rotation_survives_restart_and_rejects_stale_evidence() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = AccountMnemonic::import(MNEMONIC)
        .expect("mnemonic")
        .derive_root_signing_key()
        .expect("root key");
    let account_id = root.account_id();
    let device_a = device(1);
    let inactive_device = device(2);
    let mailbox = MailboxInboxId::from_bytes([9; 32]);
    let baseline = transport_binding(account_id, &device_a, 11);
    let authorize_a = root
        .authorize_device(
            &device_a,
            baseline.clone(),
            mailbox,
            GovernanceRefsV1::new(Vec::new()).expect("empty governance refs"),
            0,
        )
        .expect("authorize device A");
    let external_contacts = ExternalContactEvidenceCatalog::empty();

    {
        let app = HubApp::open(Some(temp.path())).expect("app");
        app.store()
            .governance()
            .append(&authorize_a, &[])
            .expect("persist authorize A");
        let rebuilt = app
            .rebuild_account(account_id, &[], &external_contacts)
            .expect("install baseline authority");
        let transport_authority = rebuilt
            .governance
            .authority_snapshot()
            .expect("transport authority");
        let stale_context = app
            .authorize_sync_peer(
                account_id,
                device_a.device_id(),
                device_a.generation(),
                IrohEndpointId::from_bytes([11; 32]),
            )
            .expect("authorize baseline endpoint");

        let update = transport_binding_generation(account_id, &device_a, 22, 2);
        assert_eq!(
            app.store()
                .transport_bindings()
                .install_update(&transport_authority, &update)
                .expect("install direct store rotation"),
            TransportBindingInstallOutcome::Updated
        );
        assert!(matches!(
            app.revalidate_sync_peer(&stale_context),
            Err(hub_app::SyncAuthorityStateError::Authorization(
                hub_app::sync::AuthorizedPeerError::EndpointMismatch
            ))
        ));
        assert_eq!(
            app.authorize_sync_peer(
                account_id,
                device_a.device_id(),
                device_a.generation(),
                IrohEndpointId::from_bytes([22; 32]),
            )
            .expect("authorize rotated endpoint")
            .addressing_generation(),
            2
        );

        let conflict = transport_binding_generation(account_id, &device_a, 23, 2);
        assert!(matches!(
            app.install_transport_binding(account_id, &conflict),
            Err(hub_app::SyncAuthorityStateError::TransportBinding(
                TransportBindingStoreError::AddressingGenerationConflicted { generation: 2 }
            ))
        ));
        assert!(matches!(
            app.authorize_sync_peer(
                account_id,
                device_a.device_id(),
                device_a.generation(),
                IrohEndpointId::from_bytes([22; 32]),
            ),
            Err(hub_app::SyncAuthorityStateError::TransportBinding(
                TransportBindingStoreError::AddressingGenerationConflicted { generation: 2 }
            ))
        ));
        assert!(matches!(
            app.install_transport_binding(account_id, &baseline),
            Err(hub_app::SyncAuthorityStateError::TransportBinding(
                TransportBindingStoreError::AddressingGenerationConflicted { generation: 2 }
            ))
        ));

        let mut forged = transport_binding_generation(account_id, &device_a, 24, 3);
        forged.device_signature = hub_core::wire::Ed25519SignatureV1::from_bytes([0; 64]);
        assert!(matches!(
            app.install_transport_binding(account_id, &forged),
            Err(hub_app::SyncAuthorityStateError::TransportBinding(
                TransportBindingStoreError::Crypto(_)
            ))
        ));
        let recovery = transport_binding_generation(account_id, &device_a, 24, 3);
        assert_eq!(
            app.install_transport_binding(account_id, &recovery)
                .expect("resolve conflict with higher generation"),
            TransportBindingInstallOutcome::Updated
        );
        let inactive = transport_binding(account_id, &inactive_device, 31);
        assert!(matches!(
            app.install_transport_binding(account_id, &inactive),
            Err(hub_app::SyncAuthorityStateError::Authorization(
                hub_app::sync::AuthorizedPeerError::PeerNotActive
            ))
        ));
    }

    let reopened = HubApp::open(Some(temp.path())).expect("reopen app");
    reopened
        .rebuild_account(account_id, &[], &external_contacts)
        .expect("rebuild rotated authority");
    assert_eq!(
        reopened
            .authorize_sync_peer(
                account_id,
                device_a.device_id(),
                device_a.generation(),
                IrohEndpointId::from_bytes([24; 32]),
            )
            .expect("rotated endpoint survives restart")
            .addressing_generation(),
        3
    );
    assert!(matches!(
        reopened.authorize_sync_peer(
            account_id,
            device_a.device_id(),
            device_a.generation(),
            IrohEndpointId::from_bytes([11; 32]),
        ),
        Err(hub_app::SyncAuthorityStateError::Authorization(
            hub_app::sync::AuthorizedPeerError::EndpointMismatch
        ))
    ));
}

#[test]
fn restart_rebuilds_canonical_account_view_from_persisted_dtos() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = AccountMnemonic::import(MNEMONIC)
        .expect("mnemonic")
        .derive_root_signing_key()
        .expect("root key");
    let account_id = root.account_id();
    let device_a = device(1);
    let device_b = device(2);
    let unknown_device = device(3);
    let mailbox = MailboxInboxId::from_bytes([9; 32]);

    let authorize_a = root
        .authorize_device(
            &device_a,
            transport_binding(account_id, &device_a, 11),
            mailbox,
            GovernanceRefsV1::new(Vec::new()).expect("empty governance refs"),
            0,
        )
        .expect("authorize device A");
    let historical_governance =
        validate_complete_governance(account_id, std::slice::from_ref(&authorize_a))
            .expect("historical governance");
    let historical_manifest = historical_governance
        .reduction()
        .manifest
        .clone()
        .expect("historical manifest");

    let authorize_b = root
        .authorize_device(
            &device_b,
            transport_binding(account_id, &device_b, 12),
            mailbox,
            GovernanceRefsV1::new(vec![authorize_a.unsigned.governance_op_id])
                .expect("authorize parent"),
            1,
        )
        .expect("authorize device B");
    let governance_operations = vec![authorize_a.clone(), authorize_b.clone()];
    let governance = validate_complete_governance(account_id, &governance_operations)
        .expect("complete governance");
    let current_manifest = governance
        .reduction()
        .manifest
        .clone()
        .expect("current manifest");
    assert_ne!(
        historical_manifest.manifest_id,
        current_manifest.manifest_id
    );

    let document = account_core_document(account_id);
    let operations = profile_chain(
        account_id,
        &device_a,
        historical_manifest.manifest_id,
        &document,
        PROFILE_OPERATION_COUNT,
    );
    let unknown_operation = profile_operation(
        account_id,
        &unknown_device,
        current_manifest.manifest_id,
        &document,
        1,
        None,
        1,
        "unknown-device",
    );

    let mut manifest_catalog = ManifestCatalog::new();
    manifest_catalog
        .validate_and_insert(&historical_manifest, &governance_operations)
        .expect("historical manifest catalog entry");
    manifest_catalog
        .validate_and_insert(&current_manifest, &governance_operations)
        .expect("current manifest catalog entry");
    let source = reduce_source_generation(
        account_id,
        device_a.device_id(),
        device_a.generation(),
        &governance,
        &operations,
        &manifest_catalog,
    )
    .expect("direct source reduction");
    let documents = DocumentCatalog::new(account_id, std::slice::from_ref(&document))
        .expect("document catalog");
    let external_contacts = ExternalContactEvidenceCatalog::empty();
    let direct = reduce_account(AccountReducerInput {
        account_id,
        governance: &governance,
        sources: std::slice::from_ref(&source),
        documents: &documents,
        external_contacts: &external_contacts,
    })
    .expect("direct account reduction");

    {
        let app = HubApp::open(Some(temp.path())).expect("open app");
        let store = app.store();
        let frontier = store
            .governance()
            .append(&authorize_a, &[])
            .expect("persist authorize A");
        store
            .governance()
            .append(&authorize_b, &frontier)
            .expect("persist authorize B");
        assert!(
            app.persist_validated_manifest(
                &manifest_catalog,
                hub_core::ids::ManifestId::from_bytes([99; 32]),
            )
            .is_err()
        );
        app.persist_validated_manifest(&manifest_catalog, historical_manifest.manifest_id)
            .expect("persist historical manifest");
        app.persist_validated_manifest(&manifest_catalog, current_manifest.manifest_id)
            .expect("persist current manifest");

        let mut expected_head = None;
        for operation in &operations {
            let local = device_a
                .prove_locally_authored(operation)
                .expect("prove locally authored source operation");
            expected_head = Some(
                store
                    .local_sources()
                    .append(&local, expected_head)
                    .expect("persist source operation"),
            );
        }
        let unknown_local = unknown_device
            .prove_locally_authored(&unknown_operation)
            .expect("prove unknown local selector operation");
        store
            .local_sources()
            .append(&unknown_local, None)
            .expect("persist unknown selector");
    }

    let first = {
        let reopened = Store::open(Some(temp.path())).expect("first reopen");
        rebuild_account_from_store(
            &reopened,
            account_id,
            std::slice::from_ref(&document),
            &external_contacts,
        )
        .expect("first persisted rebuild")
    };
    let second = {
        let reopened = Store::open(Some(temp.path())).expect("second reopen");
        rebuild_account_from_store(
            &reopened,
            account_id,
            std::slice::from_ref(&document),
            &external_contacts,
        )
        .expect("second persisted rebuild")
    };

    assert_eq!(first.account.snapshot(), direct.snapshot());
    assert_eq!(second.account.snapshot(), direct.snapshot());
    assert_eq!(
        first.account.snapshot().view_id,
        second.account.snapshot().view_id
    );
    assert_eq!(first.sources.len(), 1);
    assert_eq!(first.sources[0].accepted().len(), PROFILE_OPERATION_COUNT);
    assert!(first.rejected_manifests.is_empty());
    assert_eq!(first.deferred_sources.len(), 1);
    assert_eq!(first.deferred_sources, second.deferred_sources);
    assert_eq!(
        first.deferred_sources[0].selector,
        SourceSelector {
            account_id,
            device_id: unknown_device.device_id(),
            device_generation: unknown_device.generation(),
        }
    );
    assert_eq!(
        first.deferred_sources[0].reason,
        DeferredPersistedSourceReason::UnknownDeviceGeneration
    );

    let snapshot = first.account.snapshot();
    assert_eq!(snapshot.id_body.source_heads.as_slice().len(), 1);
    assert_eq!(
        snapshot.id_body.source_heads.as_slice()[0].source_seq,
        PROFILE_OPERATION_COUNT as u64
    );
    let profile = snapshot.id_body.profile.as_ref().expect("rebuilt profile");
    assert_eq!(profile.revision, PROFILE_OPERATION_COUNT as u64);
    assert_eq!(
        profile.display_name.as_str(),
        format!("profile-{PROFILE_OPERATION_COUNT}")
    );
    snapshot
        .validate_integrity()
        .expect("valid rebuilt snapshot");
}

fn profile_chain(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    manifest_id: hub_core::ids::ManifestId,
    document: &DocumentIdBodyV1,
    count: usize,
) -> Vec<SignedOpV1> {
    let mut operations = Vec::with_capacity(count);
    let mut previous = None;
    for revision in 1..=count {
        let operation = profile_operation(
            account_id,
            device,
            manifest_id,
            document,
            revision as u64,
            previous,
            revision as u64,
            &format!("profile-{revision}"),
        );
        previous = Some(operation.unsigned.operation_id);
        operations.push(operation);
    }
    operations
}

#[allow(clippy::too_many_arguments)]
fn profile_operation(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    manifest_id: hub_core::ids::ManifestId,
    document: &DocumentIdBodyV1,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    revision: u64,
    display_name: &str,
) -> SignedOpV1 {
    let parents = previous_operation_id.into_iter().collect::<Vec<_>>();
    let profile = ProfileSetV1 {
        version: WireVersionV1::new(),
        revision,
        profile_parents: OperationCausalParentsV1::new(parents.clone()).expect("profile parents"),
        display_name: BoundedString::new(display_name.to_owned()).expect("display name"),
        about: None,
        status: None,
        small_avatar: None,
    };
    let payload = AccountOperationPayloadV1 {
        version: WireVersionV1::new(),
        operation_kind: AccountOperationKindV1::PROFILE_SET,
        causal_parents: OperationCausalParentsV1::new(parents).expect("causal parents"),
        operation_body: AccountOperationBodyV1::new(
            encode_canonical_body(&profile).expect("profile body"),
        )
        .expect("bounded profile body"),
    };
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        scope_id: document.scope_id,
        document_id: derive_document_id(document).expect("document id"),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id,
        created_at_ms: source_seq * 1_000,
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayloadV1::new(
            encode_canonical_body(&payload).expect("domain payload"),
        )
        .expect("bounded domain payload"),
    };
    let unsigned = SignedOpUnsignedV1 {
        version: WireVersionV1::new(),
        operation_id: derive_operation_id(&id_body).expect("operation id"),
        id_body,
    };
    device.sign_operation(unsigned).expect("signed operation")
}

fn account_core_document(account_id: AccountId) -> DocumentIdBodyV1 {
    DocumentIdBodyV1 {
        version: WireVersionV1::new(),
        scope_id: derive_scope_id(&ScopeIdBodyV1::account(account_id)).expect("scope id"),
        document_kind: DocumentKindV1::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    }
}

fn transport_binding(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_byte: u8,
) -> hub_core::manifest::TransportBindingV1 {
    device
        .sign_transport_binding(TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_byte; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddressesV1::new(Vec::new()).expect("direct addresses"),
            relay_urls: RelayUrlsV1::new(Vec::new()).expect("relay urls"),
        })
        .expect("transport binding")
}

fn transport_binding_generation(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_byte: u8,
    addressing_generation: u32,
) -> hub_core::manifest::TransportBindingV1 {
    device
        .sign_transport_binding(TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_byte; 32]),
            addressing_generation,
            direct_addresses: DirectAddressesV1::new(Vec::new()).expect("direct addresses"),
            relay_urls: RelayUrlsV1::new(Vec::new()).expect("relay urls"),
        })
        .expect("transport binding")
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[seed; 32], [seed + 50; 32], [seed + 100; 32]],
            index: 0,
        },
    )
    .expect("device keys")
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
