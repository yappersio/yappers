use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    domain::{AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileSet},
    governance::{
        DomainOperationPayload, GovernanceRefs, OperationIdBody, ScopeIdBody, SignedOpUnsigned,
        derive_document_id, derive_operation_id, derive_scope_id,
    },
    ids::{IrohEndpointId, MailboxInboxId, OperationId},
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, LocallyAuthoredSourceOperation,
};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};

use super::*;
use crate::{
    CurrentManifestAuthority,
    account_view_publication::prepare_rebuilt_account_view_with_authority,
    canonical_governance_set_matches,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn cached_authority_rebuild_matches_full_rebuild_with_historical_manifest() {
    let fixture = fixture();
    fixture
        .store
        .manifests()
        .put_trusted(&fixture.extra_manifest)
        .expect("persist historical manifest");
    let authority = current_authority(&fixture);

    let full =
        prepare_rebuilt_account_view_with_authority(&fixture.store, fixture.account_id, None)
            .expect("full rebuild");
    let cached = prepare_rebuilt_account_view_with_authority(
        &fixture.store,
        fixture.account_id,
        Some(&authority),
    )
    .expect("cached rebuild");

    assert!(!full.used_cached_authority);
    assert!(cached.used_cached_authority);
    assert_eq!(cached.base, full.base);
    assert_eq!(cached.checkpoint.checkpoint(), full.checkpoint.checkpoint());
}

#[test]
fn stale_cached_authority_falls_back_and_same_id_tampering_is_rejected() {
    let fixture = fixture();
    let authority = current_authority(&fixture);
    let prepared_before = prepare_rebuilt_account_view_with_authority(
        &fixture.store,
        fixture.account_id,
        Some(&authority),
    )
    .expect("prepare cached checkpoint before frontier advance");
    assert!(prepared_before.used_cached_authority);
    let mut tampered = authority.operations().to_vec();
    tampered[0].root_signature = hub_core::wire::Ed25519Signature::from_bytes([42; 64]);
    assert!(!canonical_governance_set_matches(
        authority.operations(),
        &tampered
    ));

    fixture
        .store
        .governance()
        .append(&fixture.next_governance, &[fixture.governance_head])
        .expect("advance durable governance frontier");
    assert!(matches!(
        fixture
            .store
            .account_views()
            .publish_rebuilt_checkpoint(&prepared_before.evidence, &prepared_before.checkpoint,),
        Err(hub_store::AccountViewCheckpointStoreError::CandidateChanged)
    ));
    let full =
        prepare_rebuilt_account_view_with_authority(&fixture.store, fixture.account_id, None)
            .expect("full rebuild after frontier advance");
    let stale = prepare_rebuilt_account_view_with_authority(
        &fixture.store,
        fixture.account_id,
        Some(&authority),
    )
    .expect("stale cache falls back to full rebuild");

    assert!(!full.used_cached_authority);
    assert!(!stale.used_cached_authority);
    assert_eq!(stale.base, full.base);
    assert_eq!(stale.checkpoint.checkpoint(), full.checkpoint.checkpoint());
}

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
    sibling.device_signature = hub_core::wire::Ed25519Signature::from_bytes([77; 64]);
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
    document: DocumentIdBody,
    governance_head: hub_core::ids::GovernanceOpId,
    next_governance: RootGovernanceEnvelope,
    source_head: SourceHead,
    next_source: LocallyAuthoredSourceOperation,
    replicated_source: SignedOp,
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
        evidence: &[SignedOp],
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

fn current_authority(fixture: &RebuildFixture) -> CurrentManifestAuthority {
    let loaded = load_governance(&fixture.store, fixture.account_id).expect("load governance");
    let governance =
        validate_complete_governance(fixture.account_id, &loaded.operations).expect("governance");
    let manifest = governance
        .authority_snapshot()
        .expect("current authority snapshot")
        .manifest()
        .clone();
    CurrentManifestAuthority::from_validated(manifest, loaded.operations, governance)
        .expect("current manifest authority")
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
            GovernanceRefs::new(Vec::new()).expect("empty governance refs"),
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
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id])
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
            GovernanceRefs::new(vec![authorize_b.unsigned.governance_op_id])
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
    document: &DocumentIdBody,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    display_name: &str,
) -> SignedOp {
    let parents = previous_operation_id.into_iter().collect::<Vec<_>>();
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: source_seq,
        profile_parents: OperationCausalParents::new(parents.clone()).expect("profile parents"),
        display_name: BoundedString::new(display_name.to_owned()).expect("display name"),
        about: None,
        status: None,
        small_avatar: None,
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

fn transport_binding(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_byte: u8,
) -> hub_core::manifest::TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_byte; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).expect("direct addresses"),
            relay_urls: RelayUrls::new(Vec::new()).expect("relay urls"),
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
