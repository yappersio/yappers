use hub_app::{
    AccountRebuildError, DeferredPersistedSourceReason, HubApp, rebuild_account_from_store,
};
use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    domain::{AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileSet},
    governance::{
        DocumentIdBody, DomainOperationPayload, GovernanceRefs, OperationIdBody, ScopeIdBody,
        SignedOp, SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, MailboxInboxId, OperationId},
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{SourceSelector, Store};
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
            stable_endpoint(account_id, &device_a, 11),
            mailbox,
            GovernanceRefs::new(Vec::new()).expect("empty governance refs"),
            0,
        )
        .expect("authorize device A");
    let authorize_b = root
        .authorize_device(
            &device_b,
            stable_endpoint(account_id, &device_b, 12),
            mailbox,
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id])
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
    app.rebuild_account(account_id, &[], &external_contacts)
        .expect("install current authority");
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
            GovernanceRefs::new(active_frontier.clone()).expect("revoke parent"),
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
            stable_endpoint(account_id, &device_a, 11),
            mailbox,
            GovernanceRefs::new(Vec::new()).expect("empty governance refs"),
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
            stable_endpoint(account_id, &device_b, 12),
            mailbox,
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id])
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
        let rebuilt = rebuild_account_from_store(
            &reopened,
            account_id,
            std::slice::from_ref(&document),
            &external_contacts,
        )
        .expect("first persisted rebuild");
        // P-ACCOUNT-LOG AL3: every checked signature is kept, the unknown selector's unchecked.
        let verified = reopened
            .account_verified_signatures(account_id)
            .expect("verified signatures");
        assert_eq!(verified.len(), operations.len());
        rebuilt
    };
    let second = {
        let reopened = Store::open(Some(temp.path())).expect("second reopen");
        let rebuilt = rebuild_account_from_store(
            &reopened,
            account_id,
            std::slice::from_ref(&document),
            &external_contacts,
        )
        .expect("second persisted rebuild");
        // P-ACCOUNT-LOG AL3: every checked signature is kept, the unknown selector's unchecked.
        let verified = reopened
            .account_verified_signatures(account_id)
            .expect("verified signatures");
        assert_eq!(verified.len(), operations.len());
        rebuilt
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
    document: &DocumentIdBody,
    count: usize,
) -> Vec<SignedOp> {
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
    document: &DocumentIdBody,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    revision: u64,
    display_name: &str,
) -> SignedOp {
    let parents = previous_operation_id.into_iter().collect::<Vec<_>>();
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision,
        profile_parents: OperationCausalParents::new(parents.clone()).expect("profile parents"),
        display_name: BoundedString::new(display_name.to_owned()).expect("display name"),
        about: None,
        status: None,
        small_avatar: None,
        banner: None,
        ext: Default::default(),
    };
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: OperationCausalParents::new(parents).expect("causal parents"),
        operation_body: AccountOperationBody::new(
            encode_canonical_body(&profile).expect("profile body"),
        )
        .expect("bounded profile body"),
    };
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id,
        scope_id: document.scope_id,
        document_id: derive_document_id(document).expect("document id"),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id,
        created_at_ms: source_seq * 1_000,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(
            encode_canonical_body(&payload).expect("domain payload"),
        )
        .expect("bounded domain payload"),
    };
    let unsigned = SignedOpUnsigned {
        version: WireVersion::new(),
        operation_id: derive_operation_id(&id_body).expect("operation id"),
        id_body,
    };
    device.sign_operation(unsigned).expect("signed operation")
}

fn account_core_document(account_id: AccountId) -> DocumentIdBody {
    DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).expect("scope id"),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    }
}

fn stable_endpoint(
    _account_id: AccountId,
    _device: &DeviceKeyBundle,
    endpoint_byte: u8,
) -> IrohEndpointId {
    IrohEndpointId::from_bytes([endpoint_byte; 32])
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
