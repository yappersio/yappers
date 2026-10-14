use hub_app::{HubApp, rebuild_account_from_store_with_evidence};
use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    governance::{
        DocumentIdBody, DomainOperationPayload, GovernanceEnvelope, GovernanceRefs,
        OperationIdBody, ScopeIdBody, SignedOp, SignedOpUnsigned, derive_document_id,
        derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, MailboxInboxId, ManifestId, OperationId},
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{SourceHead, SourceSelector, Store};
use hub_viewbase::{
    AccountReducerInput, DocumentCatalog, ManifestCatalog, SourceReduction, SourceRejectionReason,
    reduce_account, reduce_source_generation, validate_complete_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn revoked_device_forks_keep_only_its_accepted_prefix_in_any_order() {
    let fixture = Fixture::new();

    let pre_forward = fixture.pre_reduction(false);
    let pre_reverse = fixture.pre_reduction(true);
    assert_eq!(pre_forward.snapshot(), pre_reverse.snapshot());
    assert_eq!(
        pre_forward.snapshot().view_id,
        pre_reverse.snapshot().view_id
    );
    assert_eq!(
        pre_forward.snapshot().id_body.manifest,
        fixture.historical_manifest
    );

    // Store source logs are linear by construction. Fork evidence stays at the
    // reducer boundary; only C's accepted prefix is persisted below.
    let frozen_c = reduce_source_generation(
        fixture.account_id,
        fixture.device_c.device_id(),
        fixture.device_c.generation(),
        &fixture.current_governance,
        &[
            fixture.c_future.clone(),
            fixture.c_backdated.clone(),
            fixture.c_sibling.clone(),
            fixture.c_second.clone(),
            fixture.c_first.clone(),
        ],
        &fixture.manifests,
    )
    .expect("reduce frozen C source");
    assert_eq!(
        accepted_ids(&frozen_c),
        vec![
            operation_id(&fixture.c_first),
            operation_id(&fixture.c_second)
        ]
    );
    assert!(frozen_c.buffered().is_empty());
    assert_eq!(frozen_c.rejected().len(), 3);
    assert_rejected_as_freeze_excluded(&frozen_c, &fixture.c_sibling);
    assert_rejected_as_freeze_excluded(&frozen_c, &fixture.c_future);
    assert_rejected_as_freeze_excluded(&frozen_c, &fixture.c_backdated);

    let post_forward = fixture.post_reduction(frozen_c.clone(), false);
    let post_reverse = fixture.post_reduction(frozen_c, true);
    assert_eq!(post_forward.snapshot(), post_reverse.snapshot());
    assert_eq!(
        post_forward.snapshot().view_id,
        post_reverse.snapshot().view_id
    );
    assert_eq!(
        post_forward.snapshot().id_body.manifest,
        fixture.current_manifest
    );
    assert_manifest_has_devices(
        &fixture.current_manifest,
        &[&fixture.device_a, &fixture.device_b],
    );
    assert!(!manifest_has_device(
        &fixture.current_manifest,
        fixture.device_c.device_id()
    ));

    // Every durable journal below is written only with its owning device key.
    // Two forked C stores model a copied/revoked device key producing unseen
    // branches; A and B consume those rows only as untrusted replicated evidence.
    let client_a_dir = tempfile::tempdir().expect("client A data dir");
    let client_b_dir = tempfile::tempdir().expect("client B data dir");
    let client_c_dir = tempfile::tempdir().expect("client C data dir");
    let client_c_sibling_dir = tempfile::tempdir().expect("client C sibling data dir");
    let client_c_backdated_dir = tempfile::tempdir().expect("client C backdated data dir");
    fixture.persist_client(
        client_a_dir.path(),
        &fixture.device_a,
        &[&fixture.a_operation],
        false,
    );
    fixture.persist_client(
        client_b_dir.path(),
        &fixture.device_b,
        &[&fixture.b_operation],
        true,
    );
    fixture.persist_client(
        client_c_dir.path(),
        &fixture.device_c,
        &[&fixture.c_first, &fixture.c_second, &fixture.c_future],
        false,
    );
    fixture.persist_client(
        client_c_sibling_dir.path(),
        &fixture.device_c,
        &[&fixture.c_first, &fixture.c_sibling],
        true,
    );
    fixture.persist_client(
        client_c_backdated_dir.path(),
        &fixture.device_c,
        &[&fixture.c_first, &fixture.c_second, &fixture.c_backdated],
        false,
    );

    let a_rows = fixture.load_owned_chain(client_a_dir.path(), &fixture.device_a);
    let b_rows = fixture.load_owned_chain(client_b_dir.path(), &fixture.device_b);
    let c_rows = fixture.load_owned_chain(client_c_dir.path(), &fixture.device_c);
    let c_sibling_rows = fixture.load_owned_chain(client_c_sibling_dir.path(), &fixture.device_c);
    let c_backdated_rows =
        fixture.load_owned_chain(client_c_backdated_dir.path(), &fixture.device_c);
    let evidence_for_a: Vec<_> = [
        b_rows.clone(),
        c_rows.clone(),
        c_sibling_rows.clone(),
        c_backdated_rows.clone(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let evidence_for_b: Vec<_> = [a_rows, c_backdated_rows, c_sibling_rows, c_rows]
        .into_iter()
        .flatten()
        .rev()
        .collect();

    let rebuilt_a = {
        let store = Store::open(Some(client_a_dir.path())).expect("reopen client A");
        rebuild_account_from_store_with_evidence(
            &store,
            fixture.account_id,
            std::slice::from_ref(&fixture.document),
            &evidence_for_a,
        )
        .expect("rebuild client A")
    };
    let rebuilt_b = {
        let store = Store::open(Some(client_b_dir.path())).expect("reopen client B");
        rebuild_account_from_store_with_evidence(
            &store,
            fixture.account_id,
            std::slice::from_ref(&fixture.document),
            &evidence_for_b,
        )
        .expect("rebuild client B")
    };

    assert!(rebuilt_a.rejected_manifests.is_empty());
    assert!(rebuilt_b.rejected_manifests.is_empty());
    assert!(rebuilt_a.deferred_sources.is_empty());
    assert!(rebuilt_b.deferred_sources.is_empty());
    assert_persisted_forks_are_frozen(&rebuilt_a.sources, &fixture);
    assert_persisted_forks_are_frozen(&rebuilt_b.sources, &fixture);
    assert_eq!(rebuilt_a.account.snapshot(), post_forward.snapshot());
    assert_eq!(rebuilt_b.account.snapshot(), post_forward.snapshot());
    assert_eq!(
        rebuilt_a.account.snapshot().view_id,
        rebuilt_b.account.snapshot().view_id
    );
    assert_eq!(
        rebuilt_a.account.snapshot().id_body.manifest,
        rebuilt_b.account.snapshot().id_body.manifest
    );
    assert_eq!(
        rebuilt_a.account.snapshot().id_body.manifest,
        fixture.current_manifest
    );
    assert!(!manifest_has_device(
        &rebuilt_a.account.snapshot().id_body.manifest,
        fixture.device_c.device_id()
    ));
    rebuilt_a
        .account
        .snapshot()
        .validate_integrity()
        .expect("client A snapshot integrity");
    rebuilt_b
        .account
        .snapshot()
        .validate_integrity()
        .expect("client B snapshot integrity");
}

struct Fixture {
    account_id: AccountId,
    device_a: DeviceKeyBundle,
    device_b: DeviceKeyBundle,
    device_c: DeviceKeyBundle,
    governance_operations: Vec<GovernanceEnvelope>,
    current_governance: hub_viewbase::CompleteGovernance,
    historical_manifest: hub_core::manifest::DeviceManifest,
    current_manifest: hub_core::manifest::DeviceManifest,
    manifests: ManifestCatalog,
    document: DocumentIdBody,
    a_operation: SignedOp,
    b_operation: SignedOp,
    c_first: SignedOp,
    c_second: SignedOp,
    c_sibling: SignedOp,
    c_future: SignedOp,
    c_backdated: SignedOp,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .expect("mnemonic")
            .derive_root_signing_key()
            .expect("root signing key");
        let account_id = root.account_id();
        let device_a = device(1);
        let device_b = device(2);
        let device_c = device(3);
        let mailbox = MailboxInboxId::from_bytes([9; 32]);

        let authorize_a = root
            .authorize_device(
                &device_a,
                stable_endpoint(account_id, &device_a, 11),
                mailbox,
                governance_refs(&[]),
                0,
            )
            .expect("authorize A");
        let authorize_a_id = authorize_a.unsigned.governance_op_id;
        let authorize_b = root
            .authorize_device(
                &device_b,
                stable_endpoint(account_id, &device_b, 12),
                mailbox,
                governance_refs(&[authorize_a_id]),
                1,
            )
            .expect("authorize B");
        let authorize_c = root
            .authorize_device(
                &device_c,
                stable_endpoint(account_id, &device_c, 13),
                mailbox,
                governance_refs(&[authorize_a_id]),
                1,
            )
            .expect("authorize C");
        let historical_operations = vec![
            authorize_c.clone(),
            authorize_a.clone(),
            authorize_b.clone(),
        ];
        let historical_governance =
            validate_complete_governance(account_id, &historical_operations)
                .expect("pre-revoke governance");
        let historical_manifest = historical_governance
            .reduction()
            .manifest
            .clone()
            .expect("historical manifest");
        assert_manifest_has_devices(&historical_manifest, &[&device_a, &device_b, &device_c]);

        let document = account_core_document(account_id);
        let a_operation = profile_operation(
            account_id,
            &device_a,
            historical_manifest.manifest_id,
            &document,
            1,
            None,
            1,
            &[],
            "account-a",
        );
        let b_operation = profile_operation(
            account_id,
            &device_b,
            historical_manifest.manifest_id,
            &document,
            1,
            None,
            2,
            &[operation_id(&a_operation)],
            "account-b",
        );
        let c_first = profile_operation(
            account_id,
            &device_c,
            historical_manifest.manifest_id,
            &document,
            1,
            None,
            3,
            &[operation_id(&b_operation)],
            "account-c1",
        );
        let c_second = profile_operation(
            account_id,
            &device_c,
            historical_manifest.manifest_id,
            &document,
            2,
            Some(operation_id(&c_first)),
            4,
            &[operation_id(&c_first)],
            "account-c2",
        );
        let c_sibling = profile_operation(
            account_id,
            &device_c,
            historical_manifest.manifest_id,
            &document,
            2,
            Some(operation_id(&c_first)),
            5,
            &[operation_id(&c_first)],
            "excluded-sibling",
        );
        let c_future = profile_operation(
            account_id,
            &device_c,
            historical_manifest.manifest_id,
            &document,
            3,
            Some(operation_id(&c_second)),
            6,
            &[operation_id(&c_second)],
            "excluded-future",
        );
        let c_backdated = with_created_at_ms(
            &device_c,
            profile_operation(
                account_id,
                &device_c,
                historical_manifest.manifest_id,
                &document,
                3,
                Some(operation_id(&c_second)),
                7,
                &[operation_id(&c_second)],
                "excluded-backdated",
            ),
            1,
        );

        let revoke_c = root
            .revoke_device(
                device_c.device_id(),
                device_c.generation(),
                2,
                Some(operation_id(&c_second)),
                governance_refs(&[
                    authorize_b.unsigned.governance_op_id,
                    authorize_c.unsigned.governance_op_id,
                ]),
                2,
            )
            .expect("revoke C at accepted head");
        let governance_operations = vec![authorize_b, revoke_c, authorize_a, authorize_c];
        let current_governance = validate_complete_governance(account_id, &governance_operations)
            .expect("post-revoke governance");
        let current_manifest = current_governance
            .reduction()
            .manifest
            .clone()
            .expect("current manifest");
        assert_ne!(
            historical_manifest.manifest_id,
            current_manifest.manifest_id
        );

        let mut manifests = ManifestCatalog::new();
        manifests
            .validate_and_insert(&historical_manifest, &governance_operations)
            .expect("validate historical manifest");
        manifests
            .validate_and_insert(&current_manifest, &governance_operations)
            .expect("validate current manifest");

        Self {
            account_id,
            device_a,
            device_b,
            device_c,
            governance_operations,
            current_governance,
            historical_manifest,
            current_manifest,
            manifests,
            document,
            a_operation,
            b_operation,
            c_first,
            c_second,
            c_sibling,
            c_future,
            c_backdated,
        }
    }

    fn pre_reduction(&self, reverse: bool) -> hub_viewbase::AccountReduction {
        let operations = &self.governance_operations;
        let pre_operations = if reverse {
            vec![
                operations[3].clone(),
                operations[2].clone(),
                operations[0].clone(),
            ]
        } else {
            vec![
                operations[2].clone(),
                operations[0].clone(),
                operations[3].clone(),
            ]
        };
        let governance = validate_complete_governance(self.account_id, &pre_operations)
            .expect("permuted pre-revoke governance");
        let a = self.reduce_source(
            &governance,
            &self.device_a,
            std::slice::from_ref(&self.a_operation),
        );
        let b = self.reduce_source(
            &governance,
            &self.device_b,
            std::slice::from_ref(&self.b_operation),
        );
        let c_operations = if reverse {
            vec![self.c_second.clone(), self.c_first.clone()]
        } else {
            vec![self.c_first.clone(), self.c_second.clone()]
        };
        let c = self.reduce_source(&governance, &self.device_c, &c_operations);
        let sources = if reverse {
            vec![c, a, b]
        } else {
            vec![a, b, c]
        };
        self.reduce_account(&governance, &sources)
    }

    fn post_reduction(
        &self,
        frozen_c: SourceReduction,
        reverse: bool,
    ) -> hub_viewbase::AccountReduction {
        let a = self.reduce_source(
            &self.current_governance,
            &self.device_a,
            std::slice::from_ref(&self.a_operation),
        );
        let b = self.reduce_source(
            &self.current_governance,
            &self.device_b,
            std::slice::from_ref(&self.b_operation),
        );
        let sources = if reverse {
            vec![frozen_c, b, a]
        } else {
            vec![a, frozen_c, b]
        };
        self.reduce_account(&self.current_governance, &sources)
    }

    fn reduce_source(
        &self,
        governance: &hub_viewbase::CompleteGovernance,
        device: &DeviceKeyBundle,
        operations: &[SignedOp],
    ) -> SourceReduction {
        reduce_source_generation(
            self.account_id,
            device.device_id(),
            device.generation(),
            governance,
            operations,
            &self.manifests,
        )
        .expect("source reduction")
    }

    fn reduce_account(
        &self,
        governance: &hub_viewbase::CompleteGovernance,
        sources: &[SourceReduction],
    ) -> hub_viewbase::AccountReduction {
        let documents = DocumentCatalog::new(self.account_id, std::slice::from_ref(&self.document))
            .expect("document catalog");
        reduce_account(AccountReducerInput {
            account_id: self.account_id,
            governance,
            sources,
            documents: &documents,
        })
        .expect("account reduction")
    }

    fn persist_client(
        &self,
        path: &std::path::Path,
        device: &DeviceKeyBundle,
        source_chain: &[&SignedOp],
        reverse: bool,
    ) {
        let app = HubApp::open(Some(path)).expect("open client store");
        let authorize_a = &self.governance_operations[2];
        let authorize_b = &self.governance_operations[0];
        let authorize_c = &self.governance_operations[3];
        let revoke_c = &self.governance_operations[1];

        let mut frontier = app
            .store()
            .governance()
            .append(authorize_a, &[])
            .expect("persist authorization A");
        for operation in if reverse {
            [authorize_c, authorize_b]
        } else {
            [authorize_b, authorize_c]
        } {
            frontier = app
                .store()
                .governance()
                .append(operation, &frontier)
                .expect("persist concurrent authorization");
        }
        app.store()
            .governance()
            .append(revoke_c, &frontier)
            .expect("persist revoke C");

        app.persist_validated_manifest(&self.manifests, self.historical_manifest.manifest_id)
            .expect("persist historical manifest");
        app.persist_validated_manifest(&self.manifests, self.current_manifest.manifest_id)
            .expect("persist current manifest");

        Self::append_linear_source(app.store(), device, source_chain);
    }

    fn append_linear_source(store: &Store, device: &DeviceKeyBundle, operations: &[&SignedOp]) {
        let mut expected_head: Option<SourceHead> = None;
        for operation in operations {
            assert_eq!(
                device.device_id(),
                operation.unsigned.id_body.author_device_id
            );
            assert_eq!(
                device.generation(),
                operation.unsigned.id_body.author_device_generation
            );
            let local = device
                .prove_locally_authored(operation)
                .expect("prove locally authored source operation");
            expected_head = Some(
                store
                    .local_sources()
                    .append(&local, expected_head)
                    .expect("persist local source operation"),
            );
        }
    }

    fn load_owned_chain(&self, path: &std::path::Path, device: &DeviceKeyBundle) -> Vec<SignedOp> {
        let store = Store::open(Some(path)).expect("reopen owned source journal");
        store
            .local_sources()
            .load_chain(SourceSelector {
                account_id: self.account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
            })
            .expect("load persisted owned source chain")
    }
}

fn accepted_ids(source: &SourceReduction) -> Vec<OperationId> {
    source
        .accepted()
        .iter()
        .map(|accepted| accepted.operation().unsigned.operation_id)
        .collect()
}

fn assert_rejected_as_freeze_excluded(source: &SourceReduction, operation: &SignedOp) {
    assert!(source.rejected().iter().any(|rejected| {
        rejected.operation_id == operation_id(operation)
            && rejected.reason == SourceRejectionReason::FreezeExcluded
    }));
}

fn assert_persisted_forks_are_frozen(sources: &[SourceReduction], fixture: &Fixture) {
    let source = sources
        .iter()
        .find(|source| source.device_id() == fixture.device_c.device_id())
        .expect("persisted C source reduction");
    assert_eq!(
        accepted_ids(source),
        vec![
            operation_id(&fixture.c_first),
            operation_id(&fixture.c_second),
        ]
    );
    assert_eq!(source.rejected().len(), 3);
    assert_rejected_as_freeze_excluded(source, &fixture.c_sibling);
    assert_rejected_as_freeze_excluded(source, &fixture.c_future);
    assert_rejected_as_freeze_excluded(source, &fixture.c_backdated);
}

fn assert_manifest_has_devices(
    manifest: &hub_core::manifest::DeviceManifest,
    devices: &[&DeviceKeyBundle],
) {
    for device in devices {
        assert!(manifest_has_device(manifest, device.device_id()));
    }
}

fn manifest_has_device(
    manifest: &hub_core::manifest::DeviceManifest,
    device_id: hub_core::ids::DeviceId,
) -> bool {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| entry.device_id == device_id)
}

#[allow(clippy::too_many_arguments)]
fn profile_operation(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    manifest_id: ManifestId,
    document: &DocumentIdBody,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    revision: u64,
    profile_parents: &[OperationId],
    display_name: &str,
) -> SignedOp {
    let profile = hub_core::domain::ProfileSet {
        version: WireVersion::new(),
        revision,
        profile_parents: hub_core::domain::OperationCausalParents::new(profile_parents.to_vec())
            .expect("profile parents"),
        display_name: BoundedString::new(display_name.to_owned()).expect("display name"),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    let payload = hub_core::domain::AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: hub_core::domain::OperationCausalParents::new(profile_parents.to_vec())
            .expect("causal parents"),
        operation_body: hub_core::domain::AccountOperationBody::new(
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

fn with_created_at_ms(
    device: &DeviceKeyBundle,
    operation: SignedOp,
    created_at_ms: u64,
) -> SignedOp {
    let mut id_body = operation.unsigned.id_body;
    id_body.created_at_ms = created_at_ms;
    let unsigned = SignedOpUnsigned {
        version: WireVersion::new(),
        operation_id: derive_operation_id(&id_body).expect("backdated operation id"),
        id_body,
    };
    device
        .sign_operation(unsigned)
        .expect("sign backdated operation")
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

fn governance_refs(ids: &[hub_core::ids::GovernanceOpId]) -> GovernanceRefs {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    GovernanceRefs::new(ids).expect("governance refs")
}

fn stable_endpoint(
    _account_id: AccountId,
    _device: &DeviceKeyBundle,
    endpoint_byte: u8,
) -> IrohEndpointId {
    IrohEndpointId::from_bytes([endpoint_byte; 32])
}

fn operation_id(operation: &SignedOp) -> OperationId {
    operation.unsigned.operation_id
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
