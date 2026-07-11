use hub_core::{
    bounded::BoundedString,
    governance::{GovernanceRefsV1, RootGovernanceEnvelopeV1},
    ids::{GovernanceOpId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDevicesV1, DeviceManifestCheckpointUnsignedV1, DeviceManifestV1, DirectAddressesV1,
        RelayUrlsV1, TransportBindingUnsignedV1, derive_manifest_id,
    },
    wire::WireVersionV1,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
#[path = "../src/error.rs"]
mod error;
#[allow(dead_code)]
#[path = "../src/governance.rs"]
mod governance;
pub use error::{GovernanceReduceError, ManifestError};
pub use governance::reduce_governance;
#[path = "../src/manifest_catalog.rs"]
#[allow(dead_code)]
mod manifest_catalog;

use manifest_catalog::{
    MAX_MANIFEST_GOVERNANCE_BYTES, MAX_MANIFEST_GOVERNANCE_OPERATIONS, MAX_TRUSTED_MANIFESTS,
    ManifestCatalog, ManifestCatalogError, ManifestCatalogLimits,
};

const MNEMONIC_A: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const MNEMONIC_B: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

#[test]
fn full_catalog_insert_enforces_injected_manifest_governance_and_byte_limits() {
    let fixture = Fixture::new(MNEMONIC_A);
    let operation = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let advertised = manifest(&fixture, std::slice::from_ref(&operation));
    let encoded_bytes = hub_core::codec::encode_canonical_body(&operation)
        .unwrap()
        .len();
    let exact = ManifestCatalogLimits {
        max_governance_operations: 1,
        max_governance_bytes: encoded_bytes,
        max_trusted_manifests: 1,
    };

    let mut accepted = ManifestCatalog::new();
    accepted
        .validate_and_insert_inner(&advertised, std::slice::from_ref(&operation), None, exact)
        .unwrap();

    let foreign = Fixture::new(MNEMONIC_B);
    let foreign_operation = foreign.authorize(&foreign.device_a, refs([]), 0, 11);
    let foreign_manifest = manifest(&foreign, std::slice::from_ref(&foreign_operation));
    let foreign_bytes = hub_core::codec::encode_canonical_body(&foreign_operation)
        .unwrap()
        .len();
    let cumulative_exact = ManifestCatalogLimits {
        max_governance_operations: 2,
        max_governance_bytes: encoded_bytes + foreign_bytes,
        max_trusted_manifests: 2,
    };
    let mut cumulative = accepted.clone();
    cumulative
        .validate_and_insert_inner(
            &foreign_manifest,
            std::slice::from_ref(&foreign_operation),
            None,
            cumulative_exact,
        )
        .unwrap();
    assert_eq!(
        accepted.validate_and_insert_inner(
            &foreign_manifest,
            std::slice::from_ref(&foreign_operation),
            None,
            ManifestCatalogLimits {
                max_governance_operations: 1,
                max_governance_bytes: encoded_bytes + foreign_bytes,
                max_trusted_manifests: 2,
            },
        ),
        Err(ManifestCatalogError::GovernanceQuotaExceeded { limit: 1 })
    );

    for (limits, expected) in [
        (
            ManifestCatalogLimits {
                max_trusted_manifests: 0,
                ..exact
            },
            ManifestCatalogError::ManifestQuotaExceeded { limit: 0 },
        ),
        (
            ManifestCatalogLimits {
                max_governance_operations: 0,
                ..exact
            },
            ManifestCatalogError::InputLimit {
                actual: 1,
                limit: 0,
            },
        ),
        (
            ManifestCatalogLimits {
                max_governance_bytes: encoded_bytes - 1,
                ..exact
            },
            ManifestCatalogError::EvidenceBytesExceeded {
                limit: encoded_bytes - 1,
            },
        ),
    ] {
        let mut catalog = ManifestCatalog::new();
        assert_eq!(
            catalog.validate_and_insert_inner(
                &advertised,
                std::slice::from_ref(&operation),
                None,
                limits,
            ),
            Err(expected)
        );
    }

    let mut public_catalog = ManifestCatalog::new();
    public_catalog
        .validate_and_insert(&advertised, std::slice::from_ref(&operation))
        .unwrap();
    let mut production_catalog = ManifestCatalog::new();
    production_catalog
        .validate_and_insert_inner(
            &advertised,
            std::slice::from_ref(&operation),
            None,
            ManifestCatalogLimits {
                max_governance_operations: MAX_MANIFEST_GOVERNANCE_OPERATIONS,
                max_governance_bytes: MAX_MANIFEST_GOVERNANCE_BYTES,
                max_trusted_manifests: MAX_TRUSTED_MANIFESTS,
            },
        )
        .unwrap();
    assert_eq!(public_catalog, production_catalog);
}

#[test]
fn catalogs_valid_historical_and_current_manifests() {
    let fixture = Fixture::new(MNEMONIC_A);
    let historical_op = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let historical = manifest(&fixture, std::slice::from_ref(&historical_op));
    let device_b = fixture.device(2, 1);
    let current_op = fixture.authorize(&device_b, refs([id(&historical_op)]), 1, 11);
    let current = manifest(&fixture, &[historical_op.clone(), current_op.clone()]);

    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&historical, &[current_op.clone(), historical_op.clone()])
        .unwrap();
    catalog
        .validate_and_insert(&current, &[current_op, historical_op])
        .unwrap();

    assert_eq!(catalog.manifest(historical.manifest_id), Some(&historical));
    assert_eq!(catalog.manifest(current.manifest_id), Some(&current));
    assert!(
        catalog
            .active_device(
                fixture.root.account_id(),
                historical.manifest_id,
                fixture.device_a.device_id(),
                fixture.device_a.generation(),
            )
            .is_some()
    );
    assert!(
        catalog
            .active_device(
                fixture.root.account_id(),
                historical.manifest_id,
                device_b.device_id(),
                1
            )
            .is_none()
    );
    assert!(
        catalog
            .active_device(
                fixture.root.account_id(),
                current.manifest_id,
                device_b.device_id(),
                1
            )
            .is_some()
    );
}

#[test]
fn previously_trusted_checkpoint_supplies_missing_prefix() {
    let fixture = Fixture::new(MNEMONIC_A);
    let historical_op = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let historical = manifest(&fixture, std::slice::from_ref(&historical_op));
    let device_b = fixture.device(2, 1);
    let current_op = fixture.authorize(&device_b, refs([id(&historical_op)]), 1, 11);
    let current = manifest(&fixture, &[historical_op.clone(), current_op.clone()]);
    let checkpoint = fixture
        .root
        .sign_manifest_checkpoint(DeviceManifestCheckpointUnsignedV1 {
            version: WireVersionV1::new(),
            account_id: fixture.root.account_id(),
            manifest_id: historical.manifest_id,
            manifest_generation: historical.id_body.generation,
            governance_heads: historical.id_body.governance_heads.clone(),
        })
        .unwrap();

    let mut catalog = ManifestCatalog::new();
    assert_eq!(
        catalog.validate_and_insert_with_checkpoint(
            &current,
            std::slice::from_ref(&current_op),
            &checkpoint,
        ),
        Err(ManifestCatalogError::UnknownCheckpoint)
    );
    catalog
        .validate_and_insert(&historical, std::slice::from_ref(&historical_op))
        .unwrap();
    catalog
        .validate_and_insert_with_checkpoint(&current, &[current_op], &checkpoint)
        .unwrap();
    assert_eq!(catalog.manifest(current.manifest_id), Some(&current));
}

#[test]
fn rejects_missing_ancestor() {
    let fixture = Fixture::new(MNEMONIC_A);
    let ancestor = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let descendant = fixture.authorize(&fixture.device(2, 1), refs([id(&ancestor)]), 1, 11);
    let advertised = manifest(&fixture, &[ancestor.clone(), descendant.clone()]);

    assert_eq!(
        ManifestCatalog::new().validate_and_insert(&advertised, &[descendant]),
        Err(ManifestCatalogError::MissingEvidence {
            governance_op_id: id(&ancestor),
        })
    );
}

#[test]
fn rejects_forged_manifest_even_with_self_consistent_identifier() {
    let fixture = Fixture::new(MNEMONIC_A);
    let operation = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let mut advertised = manifest(&fixture, std::slice::from_ref(&operation));
    advertised.id_body.active_devices = ActiveDevicesV1::new(Vec::new()).unwrap();
    advertised.manifest_id = derive_manifest_id(&advertised.id_body).unwrap();

    assert_eq!(
        ManifestCatalog::new().validate_and_insert(&advertised, &[operation]),
        Err(ManifestCatalogError::ManifestMismatch)
    );
}

#[test]
fn rejects_signed_but_nonaccepted_governance_evidence() {
    let fixture = Fixture::new(MNEMONIC_A);
    let ancestor = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let target = fixture.device(2, 1);
    let accepted = fixture.authorize(&target, refs([id(&ancestor)]), 1, 11);
    let nonaccepted = fixture.authorize(&target, refs([id(&ancestor)]), 2, 11);
    let mut advertised = manifest(&fixture, &[ancestor.clone(), accepted]);
    advertised.id_body.governance_heads = refs([id(&nonaccepted)]);
    advertised.manifest_id = derive_manifest_id(&advertised.id_body).unwrap();

    assert_eq!(
        ManifestCatalog::new().validate_and_insert(&advertised, &[ancestor, nonaccepted.clone()]),
        Err(ManifestCatalogError::NonAcceptedEvidence {
            governance_op_id: id(&nonaccepted),
        })
    );
}

#[test]
fn extra_descendants_and_unrelated_operations_do_not_change_historical_closure() {
    let fixture = Fixture::new(MNEMONIC_A);
    let historical_op = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let historical = manifest(&fixture, std::slice::from_ref(&historical_op));
    let descendant = fixture.authorize(&fixture.device(2, 1), refs([id(&historical_op)]), 1, 11);
    let unrelated = fixture.authorize(&fixture.device(3, 1), refs([]), 0, 12);

    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&historical, &[descendant, unrelated, historical_op])
        .unwrap();
    assert_eq!(catalog.manifest(historical.manifest_id), Some(&historical));
}

#[test]
fn foreign_account_evidence_cannot_satisfy_closure() {
    let owner = Fixture::new(MNEMONIC_A);
    let foreign = Fixture::new(MNEMONIC_B);
    let owner_op = owner.authorize(&owner.device_a, refs([]), 0, 10);
    let advertised = manifest(&owner, std::slice::from_ref(&owner_op));
    let mut forged = foreign.authorize(&foreign.device_a, refs([]), 0, 10);
    forged.unsigned.governance_op_id = id(&owner_op);

    assert_eq!(
        ManifestCatalog::new().validate_and_insert(&advertised, &[forged]),
        Err(ManifestCatalogError::InvalidEvidence {
            governance_op_id: id(&owner_op),
        })
    );
}

#[test]
fn input_permutations_and_duplicates_produce_same_catalog() {
    let fixture = Fixture::new(MNEMONIC_A);
    let first = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let second = fixture.authorize(&fixture.device(2, 1), refs([id(&first)]), 1, 11);
    let advertised = manifest(&fixture, &[first.clone(), second.clone()]);
    let inputs = [first.clone(), second.clone(), first];
    let mut expected = None;

    for order in permutations3() {
        let operations: Vec<_> = order
            .into_iter()
            .map(|index| inputs[index].clone())
            .collect();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&advertised, &operations)
            .unwrap();
        if let Some(expected) = &expected {
            assert_eq!(&catalog, expected);
        } else {
            expected = Some(catalog);
        }
    }
}

#[test]
fn reachable_mixed_valid_and_invalid_duplicates_are_order_independent() {
    let fixture = Fixture::new(MNEMONIC_A);
    let valid = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let advertised = manifest(&fixture, std::slice::from_ref(&valid));
    let mut invalid = valid.clone();
    let mut signature = invalid.root_signature.into_bytes();
    signature[0] ^= 1;
    invalid.root_signature = hub_core::wire::Ed25519SignatureV1::from_bytes(signature);

    let mut first = ManifestCatalog::new();
    first
        .validate_and_insert(&advertised, &[invalid.clone(), valid.clone()])
        .unwrap();
    let mut second = ManifestCatalog::new();
    second
        .validate_and_insert(&advertised, &[valid, invalid])
        .unwrap();
    assert_eq!(first, second);
}

#[test]
fn concurrent_multi_head_closure_derives_exact_manifest() {
    let fixture = Fixture::new(MNEMONIC_A);
    let left = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let right = fixture.authorize(&fixture.device(2, 1), refs([]), 0, 11);
    let advertised = manifest(&fixture, &[left.clone(), right.clone()]);
    assert_eq!(advertised.id_body.governance_heads.len(), 2);

    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&advertised, &[right, left])
        .unwrap();
    assert_eq!(catalog.manifest(advertised.manifest_id), Some(&advertised));
}

fn manifest(fixture: &Fixture, operations: &[RootGovernanceEnvelopeV1]) -> DeviceManifestV1 {
    reduce_governance(fixture.root.account_id(), operations)
        .unwrap()
        .manifest
        .unwrap()
}

struct Fixture {
    root: RootSigningKey,
    device_a: DeviceKeyBundle,
    mailbox: MailboxInboxId,
}

impl Fixture {
    fn new(mnemonic: &str) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        Self {
            root,
            device_a: device(1, 1),
            mailbox: MailboxInboxId::from_bytes([8; 32]),
        }
    }

    fn device(&self, id_byte: u8, generation: u32) -> DeviceKeyBundle {
        device(id_byte, generation)
    }

    fn authorize(
        &self,
        device: &DeviceKeyBundle,
        parents: GovernanceRefsV1,
        height: u64,
        endpoint_byte: u8,
    ) -> RootGovernanceEnvelopeV1 {
        let direct_addresses = DirectAddressesV1::new(vec![
            BoundedString::new(format!("127.0.0.1:{}", 4000 + u16::from(endpoint_byte))).unwrap(),
        ])
        .unwrap();
        let binding = device
            .sign_transport_binding(TransportBindingUnsignedV1 {
                version: WireVersionV1::new(),
                account_id: self.root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_byte; 32]),
                addressing_generation: u32::from(endpoint_byte) + 1,
                direct_addresses,
                relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
            })
            .unwrap();
        self.root
            .authorize_device(device, binding, self.mailbox, parents, height)
            .unwrap()
    }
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

fn device(id_byte: u8, generation: u32) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        generation,
        &mut ScriptEntropy {
            values: [[id_byte; 32], [id_byte + 50; 32], [id_byte + 100; 32]],
            index: 0,
        },
    )
    .unwrap()
}

fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefsV1 {
    GovernanceRefsV1::new(ids.into()).unwrap()
}

fn id(operation: &RootGovernanceEnvelopeV1) -> GovernanceOpId {
    operation.unsigned.governance_op_id
}

fn permutations3() -> [[usize; 3]; 6] {
    [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ]
}
