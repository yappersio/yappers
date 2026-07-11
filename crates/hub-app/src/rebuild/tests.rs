use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    domain::{
        AccountOperationBodyV1, AccountOperationPayloadV1, OperationCausalParentsV1, ProfileSetV1,
    },
    governance::{
        DomainOperationPayloadV1, GovernanceRefsV1, OperationIdBodyV1, ScopeIdBodyV1,
        SignedOpUnsignedV1, derive_document_id, derive_operation_id, derive_scope_id,
    },
    ids::{IrohEndpointId, MailboxInboxId, OperationId},
    manifest::{DirectAddressesV1, RelayUrlsV1, TransportBindingUnsignedV1},
    wire::{AccountOperationKindV1, DeviceOperationKindV1, DocumentKindV1, WireVersionV1},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, LocallyAuthoredSourceOperation,
};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};

use super::*;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn governance_frontier_mutation_after_load_fails_closed() {
    let fixture = fixture();
    let result = fixture.rebuild_with(|checkpoint| {
        if checkpoint == RebuildCheckpoint::GovernanceSnapshot {
            fixture
                .store
                .governance()
                .append(&fixture.next_governance, &[fixture.governance_head])
                .expect("append concurrent governance operation");
        }
    });

    assert!(matches!(
        result,
        Err(AccountRebuildError::ConcurrentMutation(
            "governance frontier changed after rebuild"
        ))
    ));
}

#[test]
fn source_head_mutation_after_catalog_load_fails_closed() {
    let fixture = fixture();
    let result = fixture.rebuild_with(|checkpoint| {
        if checkpoint == RebuildCheckpoint::SourceCatalogPinned {
            fixture
                .store
                .local_sources()
                .append(&fixture.next_source, Some(fixture.source_head))
                .expect("append concurrent source operation");
        }
    });

    assert!(matches!(
        result,
        Err(AccountRebuildError::ConcurrentMutation(
            "source head changed during rebuild"
        ))
    ));
}

#[test]
fn source_usage_mutation_after_chain_load_fails_closed() {
    let fixture = fixture();
    let result = fixture.rebuild_with(|checkpoint| {
        if checkpoint == RebuildCheckpoint::SourceChainsComplete {
            fixture
                .store
                .local_sources()
                .append(&fixture.next_source, Some(fixture.source_head))
                .expect("append concurrent source operation");
        }
    });

    assert!(matches!(
        result,
        Err(AccountRebuildError::ConcurrentMutation(
            "source usage changed during rebuild"
        ))
    ));
}

#[test]
fn trusted_manifest_mutation_after_load_fails_closed() {
    let fixture = fixture();
    let result = fixture.rebuild_with(|checkpoint| {
        if checkpoint == RebuildCheckpoint::ManifestSnapshot {
            fixture
                .store
                .manifests()
                .put_trusted(&fixture.extra_manifest)
                .expect("append concurrent trusted manifest");
        }
    });

    assert!(matches!(
        result,
        Err(AccountRebuildError::ConcurrentMutation(
            "trusted manifest set changed during rebuild"
        ))
    ));
}

#[test]
fn replicated_evidence_full_path_enforces_count_byte_and_selector_limits() {
    let fixture = fixture();
    let usage = fixture
        .store
        .local_sources()
        .usage(fixture.account_id)
        .expect("local source usage");
    let evidence = std::slice::from_ref(&fixture.replicated_source);

    let count = fixture.rebuild_with_evidence(
        evidence,
        RebuildLimits {
            max_source_operations: usage.operation_count,
            max_source_bytes: u64::MAX,
            max_source_selectors: usize::MAX,
        },
    );
    assert!(matches!(
        count,
        Err(AccountRebuildError::SourceOperationLimit {
            actual: 2,
            limit: 1
        })
    ));

    let bytes = fixture.rebuild_with_evidence(
        evidence,
        RebuildLimits {
            max_source_operations: 2,
            max_source_bytes: usage.encoded_bytes,
            max_source_selectors: usize::MAX,
        },
    );
    assert!(matches!(
        bytes,
        Err(AccountRebuildError::SourceByteLimit { limit })
            if limit == usage.encoded_bytes
    ));

    let selectors = fixture.rebuild_with_evidence(
        evidence,
        RebuildLimits {
            max_source_operations: 2,
            max_source_bytes: u64::MAX,
            max_source_selectors: 1,
        },
    );
    assert!(matches!(
        selectors,
        Err(AccountRebuildError::SourceSelectorLimit {
            actual: 2,
            limit: 1
        })
    ));
}

#[test]
fn exact_replicated_copy_is_free_but_signature_sibling_consumes_budget() {
    let fixture = fixture();
    let selector = SourceSelector {
        account_id: fixture.account_id,
        device_id: fixture
            .next_source
            .operation()
            .unsigned
            .id_body
            .author_device_id,
        device_generation: fixture
            .next_source
            .operation()
            .unsigned
            .id_body
            .author_device_generation,
    };
    let local = fixture
        .store
        .local_sources()
        .load_page(selector, 1, 1)
        .expect("load local operation")
        .operations
        .into_iter()
        .next()
        .expect("local operation exists");
    let mut sibling = fixture.replicated_source.clone();
    sibling.device_signature = hub_core::wire::Ed25519SignatureV1::from_bytes([77; 64]);
    let evidence = vec![local, fixture.replicated_source.clone(), sibling];

    fixture
        .rebuild_with_evidence(
            &evidence,
            RebuildLimits {
                max_source_operations: 3,
                max_source_bytes: u64::MAX,
                max_source_selectors: usize::MAX,
            },
        )
        .expect("exact local copy must not consume duplicate budget");
    let over = fixture.rebuild_with_evidence(
        &evidence,
        RebuildLimits {
            max_source_operations: 2,
            max_source_bytes: u64::MAX,
            max_source_selectors: usize::MAX,
        },
    );
    assert!(matches!(
        over,
        Err(AccountRebuildError::SourceOperationLimit {
            actual: 3,
            limit: 2
        })
    ));
}

struct RebuildFixture {
    _temp: tempfile::TempDir,
    store: Store,
    account_id: AccountId,
    document: DocumentIdBodyV1,
    governance_head: hub_core::ids::GovernanceOpId,
    next_governance: RootGovernanceEnvelopeV1,
    source_head: SourceHead,
    next_source: LocallyAuthoredSourceOperation,
    replicated_source: SignedOpV1,
    extra_manifest: ValidatedManifest,
}

impl RebuildFixture {
    fn rebuild_with(
        &self,
        checkpoint: impl FnMut(RebuildCheckpoint),
    ) -> Result<PersistedAccountRebuild, AccountRebuildError> {
        rebuild_account_from_store_with_checkpoint(
            &self.store,
            self.account_id,
            std::slice::from_ref(&self.document),
            &ExternalContactEvidenceCatalog::empty(),
            &[],
            RebuildLimits::PRODUCTION,
            checkpoint,
        )
    }

    fn rebuild_with_evidence(
        &self,
        evidence: &[SignedOpV1],
        limits: RebuildLimits,
    ) -> Result<PersistedAccountRebuild, AccountRebuildError> {
        rebuild_account_from_store_with_checkpoint(
            &self.store,
            self.account_id,
            std::slice::from_ref(&self.document),
            &ExternalContactEvidenceCatalog::empty(),
            evidence,
            limits,
            |_| {},
        )
    }
}

fn fixture() -> RebuildFixture {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let root = AccountMnemonic::import(MNEMONIC)
        .expect("mnemonic")
        .derive_root_signing_key()
        .expect("root key");
    let account_id = root.account_id();
    let device_a = device(1);
    let device_b = device(2);
    let device_c = device(3);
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
    let governance_a = validate_complete_governance(account_id, std::slice::from_ref(&authorize_a))
        .expect("governance A");
    let manifest_a = governance_a
        .reduction()
        .manifest
        .clone()
        .expect("manifest A");

    let authorize_b = root
        .authorize_device(
            &device_b,
            transport_binding(account_id, &device_b, 12),
            mailbox,
            GovernanceRefsV1::new(vec![authorize_a.unsigned.governance_op_id])
                .expect("authorize B parent"),
            1,
        )
        .expect("authorize device B");
    let governance_ab_operations = vec![authorize_a.clone(), authorize_b.clone()];
    let governance_ab =
        validate_complete_governance(account_id, &governance_ab_operations).expect("governance AB");
    let manifest_ab = governance_ab
        .reduction()
        .manifest
        .clone()
        .expect("manifest AB");

    let authorize_c = root
        .authorize_device(
            &device_c,
            transport_binding(account_id, &device_c, 13),
            mailbox,
            GovernanceRefsV1::new(vec![authorize_b.unsigned.governance_op_id])
                .expect("authorize C parent"),
            2,
        )
        .expect("authorize device C");

    let mut current_catalog = ManifestCatalog::new();
    current_catalog
        .validate_and_insert(&manifest_ab, &governance_ab_operations)
        .expect("validate current manifest");
    store
        .manifests()
        .put_trusted(
            &current_catalog
                .validated_manifest(manifest_ab.manifest_id)
                .expect("validated current manifest"),
        )
        .expect("persist current manifest");

    let mut historical_catalog = ManifestCatalog::new();
    historical_catalog
        .validate_and_insert(&manifest_a, std::slice::from_ref(&authorize_a))
        .expect("validate historical manifest");
    let extra_manifest = historical_catalog
        .validated_manifest(manifest_a.manifest_id)
        .expect("validated historical manifest");

    let frontier = store
        .governance()
        .append(&authorize_a, &[])
        .expect("persist authorize A");
    store
        .governance()
        .append(&authorize_b, &frontier)
        .expect("persist authorize B");

    let document = account_core_document(account_id);
    let first_source = profile_operation(
        account_id,
        &device_a,
        manifest_ab.manifest_id,
        &document,
        1,
        None,
        "profile-1",
    );
    let first_local = device_a
        .prove_locally_authored(&first_source)
        .expect("prove first local source operation");
    let source_head = store
        .local_sources()
        .append(&first_local, None)
        .expect("persist first source operation");
    let next_source = profile_operation(
        account_id,
        &device_a,
        manifest_ab.manifest_id,
        &document,
        2,
        Some(first_source.unsigned.operation_id),
        "profile-2",
    );
    let next_source = device_a
        .prove_locally_authored(&next_source)
        .expect("prove next local source operation");
    let replicated_source = profile_operation(
        account_id,
        &device_b,
        manifest_ab.manifest_id,
        &document,
        1,
        None,
        "profile-b",
    );

    RebuildFixture {
        _temp: temp,
        store,
        account_id,
        document,
        governance_head: authorize_b.unsigned.governance_op_id,
        next_governance: authorize_c,
        source_head,
        next_source,
        replicated_source,
        extra_manifest,
    }
}

fn profile_operation(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    manifest_id: ManifestId,
    document: &DocumentIdBodyV1,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    display_name: &str,
) -> SignedOpV1 {
    let parents = previous_operation_id.into_iter().collect::<Vec<_>>();
    let profile = ProfileSetV1 {
        version: WireVersionV1::new(),
        revision: source_seq,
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
