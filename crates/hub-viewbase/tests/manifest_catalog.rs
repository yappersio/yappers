use hub_core::{
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{GovernanceOpId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDevices, DeviceManifest, DeviceManifestCheckpointUnsigned, derive_manifest_id,
    },
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
#[path = "../src/error.rs"]
mod error;
#[allow(dead_code)]
#[path = "../src/governance.rs"]
mod governance;
pub use error::{GovernanceReduceError, ManifestError};
pub use governance::{
    MAX_DERIVED_MANIFESTS, historical_manifests, reduce_governance, validate_complete_governance,
};
#[path = "../src/manifest_catalog.rs"]
#[allow(dead_code)]
mod manifest_catalog;

use manifest_catalog::{
    HistoricalPacketAuthorError, MAX_MANIFEST_GOVERNANCE_BYTES, MAX_MANIFEST_GOVERNANCE_OPERATIONS,
    MAX_TRUSTED_MANIFESTS, ManifestCatalog, ManifestCatalogError, ManifestCatalogLimits,
    evaluate_historical_packet_author,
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
fn trusted_catalog_inserts_valid_historical_manifest() {
    let fixture = Fixture::new(MNEMONIC_A);
    let historical_op = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let historical = manifest(&fixture, std::slice::from_ref(&historical_op));
    let current_op = fixture.authorize(&fixture.device(2, 1), refs([id(&historical_op)]), 1, 11);
    let current = manifest(&fixture, &[historical_op.clone(), current_op.clone()]);

    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(
            &current,
            &[historical_op.clone(), current_op.clone()],
            &validate_complete_governance(fixture.root.account_id(), &[historical_op, current_op])
                .unwrap(),
        )
        .unwrap();
    let mut cached = catalog.clone();
    let anchor = cached.trusted_manifest_anchor(current.manifest_id).unwrap();
    cached
        .validate_and_insert_from_trusted_anchor_token(&historical, &anchor)
        .unwrap();

    assert_eq!(cached.manifest(historical.manifest_id), Some(&historical));
}

#[test]
fn trusted_historical_manifest_returns_exact_deterministic_ancestor_closure() {
    let fixture = Fixture::new(MNEMONIC_A);
    let root = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let left = fixture.authorize(&fixture.device(2, 1), refs([id(&root)]), 1, 11);
    let right = fixture.authorize(&fixture.device(3, 1), refs([id(&root)]), 1, 12);
    let historical = manifest(&fixture, &[root.clone(), left.clone(), right.clone()]);
    let mut descendant_parents = vec![id(&left), id(&right)];
    descendant_parents.sort_unstable();
    let descendant = fixture.authorize(
        &fixture.device(4, 1),
        GovernanceRefs::new(descendant_parents).unwrap(),
        2,
        13,
    );
    let operations = vec![right.clone(), descendant, root.clone(), left.clone()];
    let current = manifest(&fixture, &operations);
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&current, &operations, &complete)
        .unwrap();
    let anchor = catalog
        .trusted_manifest_anchor(current.manifest_id)
        .unwrap();

    let trusted = catalog
        .validate_historical_manifest(&historical, &anchor)
        .unwrap();
    let mut expected_ids = vec![id(&root), id(&left), id(&right)];
    expected_ids.sort_unstable();
    assert_eq!(trusted.manifest(), &historical);
    assert_eq!(trusted.operation_ids(), expected_ids);
    assert_eq!(
        trusted
            .operations()
            .map(|operation| operation.unsigned.governance_op_id)
            .collect::<Vec<_>>(),
        expected_ids
    );
    assert!(catalog.historical_source_shares_catalog_storage(&trusted));
    let shared = trusted.closure_source().clone();
    assert!(trusted.closure_source().shares_source_with(&shared));
}

#[test]
fn historical_packet_author_accepts_unchanged_entry_and_benign_device_advance() {
    let fixture = Fixture::new(MNEMONIC_A);
    let historical_op = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let historical = manifest(&fixture, std::slice::from_ref(&historical_op));
    let added = fixture.authorize(&fixture.device(2, 1), refs([id(&historical_op)]), 1, 11);
    let operations = vec![historical_op, added];
    let current = manifest(&fixture, &operations);
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&current, &operations, &complete)
        .unwrap();
    let anchor = catalog
        .trusted_manifest_anchor(current.manifest_id)
        .unwrap();
    let trusted = catalog
        .validate_historical_manifest(&historical, &anchor)
        .unwrap();

    assert_eq!(
        evaluate_historical_packet_author(
            &trusted,
            &anchor,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
        ),
        Ok(())
    );
}

#[test]
fn historical_packet_author_rejects_inactive_untrusted_and_incomparable_authority() {
    let fixture = Fixture::new(MNEMONIC_A);
    let historical_op = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let historical = manifest(&fixture, std::slice::from_ref(&historical_op));
    let device_b = fixture.device(2, 1);
    let added = fixture.authorize(&device_b, refs([id(&historical_op)]), 1, 11);
    let revoked = fixture
        .root
        .revoke_device(
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
            0,
            None,
            refs([id(&added)]),
            2,
        )
        .unwrap();
    let operations = vec![historical_op.clone(), added.clone(), revoked];
    let current = manifest(&fixture, &operations);
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&current, &operations, &complete)
        .unwrap();
    let anchor = catalog
        .trusted_manifest_anchor(current.manifest_id)
        .unwrap();
    let trusted = catalog
        .validate_historical_manifest(&historical, &anchor)
        .unwrap();
    assert_eq!(
        evaluate_historical_packet_author(
            &trusted,
            &anchor,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
        ),
        Err(HistoricalPacketAuthorError::CurrentAuthorInactive)
    );

    let older_current = manifest(&fixture, &[historical_op.clone(), added.clone()]);
    let older_complete = validate_complete_governance(
        fixture.root.account_id(),
        &[historical_op.clone(), added.clone()],
    )
    .unwrap();
    let mut older_catalog = ManifestCatalog::new();
    older_catalog
        .seed_from_complete_governance(&older_current, &[historical_op, added], &older_complete)
        .unwrap();
    let older_anchor = older_catalog
        .trusted_manifest_anchor(older_current.manifest_id)
        .unwrap();
    assert_eq!(
        evaluate_historical_packet_author(
            &trusted,
            &older_anchor,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
        ),
        Err(HistoricalPacketAuthorError::UntrustedHistoricalAuthority)
    );

    let foreign = Fixture::new(MNEMONIC_B);
    let foreign_op = foreign.authorize(&foreign.device_a, refs([]), 0, 20);
    let foreign_manifest = manifest(&foreign, std::slice::from_ref(&foreign_op));
    let foreign_complete =
        validate_complete_governance(foreign.root.account_id(), std::slice::from_ref(&foreign_op))
            .unwrap();
    let mut foreign_catalog = ManifestCatalog::new();
    foreign_catalog
        .seed_from_complete_governance(
            &foreign_manifest,
            std::slice::from_ref(&foreign_op),
            &foreign_complete,
        )
        .unwrap();
    let foreign_anchor = foreign_catalog
        .trusted_manifest_anchor(foreign_manifest.manifest_id)
        .unwrap();
    assert_eq!(
        evaluate_historical_packet_author(
            &trusted,
            &foreign_anchor,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
        ),
        Err(HistoricalPacketAuthorError::IncomparableAuthority)
    );
}

#[test]
fn trusted_historical_batch_bounds_aggregate_validation_work_atomically() {
    let fixture = Fixture::new(MNEMONIC_A);
    let first = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let first_manifest = manifest(&fixture, std::slice::from_ref(&first));
    let second = fixture.authorize(&fixture.device(2, 1), refs([id(&first)]), 1, 11);
    let second_manifest = manifest(&fixture, &[first.clone(), second.clone()]);
    let third = fixture.authorize(&fixture.device(3, 1), refs([id(&second)]), 2, 12);
    let operations = vec![first, second, third];
    let current = manifest(&fixture, &operations);
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&current, &operations, &complete)
        .unwrap();
    let anchor = catalog
        .trusted_manifest_anchor(current.manifest_id)
        .unwrap();

    assert_eq!(
        catalog.validate_and_insert_from_trusted_anchor_batch_inner(
            [&first_manifest, &second_manifest],
            &anchor,
            2,
        ),
        Err(ManifestCatalogError::TrustedValidationWorkExceeded {
            actual: 3,
            limit: 2,
        })
    );
    assert_eq!(catalog.manifest(first_manifest.manifest_id), None);
    assert_eq!(catalog.manifest(second_manifest.manifest_id), None);

    catalog
        .validate_and_insert_from_trusted_anchor_batch_inner(
            [&first_manifest, &second_manifest],
            &anchor,
            3,
        )
        .unwrap();
    assert_eq!(
        catalog.manifest(first_manifest.manifest_id),
        Some(&first_manifest)
    );
    assert_eq!(
        catalog.manifest(second_manifest.manifest_id),
        Some(&second_manifest)
    );
}

#[test]
fn trusted_seed_checks_current_closure_and_ignores_rejected_or_unrelated_extras() {
    let fixture = Fixture::new(MNEMONIC_A);
    let first = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let second = fixture.authorize(&fixture.device(2, 1), refs([id(&first)]), 1, 11);
    let current = manifest(&fixture, &[first.clone(), second.clone()]);
    let complete =
        validate_complete_governance(fixture.root.account_id(), &[first.clone(), second.clone()])
            .unwrap();
    let foreign = Fixture::new(MNEMONIC_B);
    let foreign_operation = foreign.authorize(&foreign.device_a, refs([]), 0, 10);
    let foreign_manifest = manifest(&foreign, std::slice::from_ref(&foreign_operation));
    let extra = fixture.authorize(&fixture.device(3, 1), refs([]), 0, 12);
    let historical = manifest(&fixture, std::slice::from_ref(&first));
    let mut tampered = second.clone();
    let mut signature = tampered.root_signature.into_bytes();
    signature[0] ^= 1;
    tampered.root_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
    let mut rejected_extra = extra.clone();
    let mut rejected_signature = rejected_extra.root_signature.into_bytes();
    rejected_signature[0] ^= 1;
    rejected_extra.root_signature =
        hub_core::wire::Ed25519Signature::from_bytes(rejected_signature);
    let noisy_complete = validate_complete_governance(
        fixture.root.account_id(),
        &[first.clone(), second.clone(), rejected_extra.clone()],
    )
    .unwrap();
    assert!(!noisy_complete.reduction().rejected.is_empty());

    assert_eq!(
        ManifestCatalog::new().seed_from_complete_governance(
            &current,
            std::slice::from_ref(&first),
            &complete,
        ),
        Err(ManifestCatalogError::MissingEvidence {
            governance_op_id: id(&second),
        })
    );
    for operations in [
        vec![first.clone(), first.clone(), second.clone()],
        vec![first.clone(), tampered],
    ] {
        assert_eq!(
            ManifestCatalog::new().seed_from_complete_governance(&current, &operations, &complete),
            Err(ManifestCatalogError::TrustedGovernanceMismatch)
        );
    }
    let mut cross_account = first.clone();
    cross_account.unsigned.id_body.account_id = foreign.root.account_id();
    assert_eq!(
        ManifestCatalog::new().seed_from_complete_governance(
            &current,
            &[cross_account, second.clone()],
            &complete,
        ),
        Err(ManifestCatalogError::CompleteGovernanceAccountMismatch)
    );
    assert_eq!(
        ManifestCatalog::new().seed_from_complete_governance(
            &historical,
            &[first.clone(), second.clone()],
            &complete,
        ),
        Err(ManifestCatalogError::CompleteGovernanceManifestMismatch)
    );
    assert_eq!(
        ManifestCatalog::new().seed_from_complete_governance(
            &foreign_manifest,
            &[first.clone(), second.clone()],
            &complete,
        ),
        Err(ManifestCatalogError::CompleteGovernanceAccountMismatch)
    );
    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(
            &current,
            &[
                first.clone(),
                second.clone(),
                rejected_extra,
                foreign_operation,
            ],
            &noisy_complete,
        )
        .unwrap();
    let anchor = catalog
        .trusted_manifest_anchor(current.manifest_id)
        .unwrap();
    catalog
        .validate_and_insert_from_trusted_anchor_token(&historical, &anchor)
        .unwrap();
    let extra_manifest = manifest(&fixture, std::slice::from_ref(&extra));
    assert_eq!(
        catalog.validate_and_insert_from_trusted_anchor_token(&extra_manifest, &anchor),
        Err(ManifestCatalogError::MissingEvidence {
            governance_op_id: id(&extra),
        })
    );
}

#[test]
fn trusted_catalog_rejects_missing_and_forged_historical_manifests() {
    let fixture = Fixture::new(MNEMONIC_A);
    let operation = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let trusted = manifest(&fixture, std::slice::from_ref(&operation));
    let missing_operation = fixture.authorize(&fixture.device(2, 1), refs([]), 0, 11);
    let missing = manifest(&fixture, std::slice::from_ref(&missing_operation));
    let mut forged = trusted.clone();
    forged.id_body.active_devices = ActiveDevices::new(Vec::new()).unwrap();
    forged.manifest_id = derive_manifest_id(&forged.id_body).unwrap();

    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&trusted, std::slice::from_ref(&operation))
        .unwrap();

    assert_eq!(
        catalog.validate_and_insert_from_trusted_anchor(&missing, trusted.manifest_id),
        Err(ManifestCatalogError::MissingEvidence {
            governance_op_id: id(&missing_operation),
        })
    );
    assert_eq!(
        catalog.validate_and_insert_from_trusted_anchor(&forged, trusted.manifest_id),
        Err(ManifestCatalogError::ManifestMismatch)
    );
}

#[test]
fn trusted_catalog_rejects_unrelated_and_cross_account_anchors() {
    let owner = Fixture::new(MNEMONIC_A);
    let foreign = Fixture::new(MNEMONIC_B);
    let owner_operation = owner.authorize(&owner.device_a, refs([]), 0, 10);
    let owner_manifest = manifest(&owner, std::slice::from_ref(&owner_operation));
    let unrelated_operation = owner.authorize(&owner.device(2, 1), refs([]), 0, 11);
    let unrelated_manifest = manifest(&owner, std::slice::from_ref(&unrelated_operation));
    let foreign_operation = foreign.authorize(&foreign.device_a, refs([]), 0, 10);
    let foreign_manifest = manifest(&foreign, std::slice::from_ref(&foreign_operation));
    let mut outside_anchor = owner_manifest.clone();
    outside_anchor.id_body.governance_heads = refs([id(&unrelated_operation)]);
    outside_anchor.manifest_id = derive_manifest_id(&outside_anchor.id_body).unwrap();

    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&owner_manifest, std::slice::from_ref(&owner_operation))
        .unwrap();
    catalog
        .validate_and_insert(
            &unrelated_manifest,
            std::slice::from_ref(&unrelated_operation),
        )
        .unwrap();
    catalog
        .validate_and_insert(&foreign_manifest, std::slice::from_ref(&foreign_operation))
        .unwrap();

    assert_eq!(
        catalog
            .validate_and_insert_from_trusted_anchor(&outside_anchor, owner_manifest.manifest_id,),
        Err(ManifestCatalogError::EvidenceOutsideAnchor {
            governance_op_id: id(&unrelated_operation),
        })
    );
    assert_eq!(
        catalog
            .validate_and_insert_from_trusted_anchor(&foreign_manifest, owner_manifest.manifest_id),
        Err(ManifestCatalogError::AnchorAccountMismatch)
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
        .sign_manifest_checkpoint(DeviceManifestCheckpointUnsigned {
            version: WireVersion::new(),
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
    advertised.id_body.active_devices = ActiveDevices::new(Vec::new()).unwrap();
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
    invalid.root_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);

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

/// Plan slice S37d: every manifest a linear governance history held is
/// derived from the closure alone, newest first, without the current one,
/// and a trusted catalog anchored at the current manifest takes them all.
#[test]
fn historical_manifests_derive_every_earlier_manifest_of_a_linear_history() {
    let fixture = Fixture::new(MNEMONIC_A);
    let first = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let second = fixture.authorize(&fixture.device(2, 1), refs([id(&first)]), 1, 11);
    let third = fixture.authorize(&fixture.device(3, 1), refs([id(&second)]), 2, 12);
    let operations = vec![third.clone(), first.clone(), second.clone()];
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let current = manifest(&fixture, &operations);

    let derived = historical_manifests(&complete, &operations);
    let expected = vec![
        manifest(&fixture, &[first.clone(), second.clone()]),
        manifest(&fixture, std::slice::from_ref(&first)),
    ];
    assert_eq!(derived, expected);
    assert!(derived.iter().all(|m| m.manifest_id != current.manifest_id));

    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&current, &operations, &complete)
        .unwrap();
    let anchor = catalog
        .trusted_manifest_anchor(current.manifest_id)
        .unwrap();
    catalog
        .validate_and_insert_from_trusted_anchor_batch(&derived, &anchor)
        .unwrap();
    for historical in &derived {
        assert_eq!(catalog.manifest(historical.manifest_id), Some(historical));
    }
}

/// ADR 0055 plan slice S37d: a state over several concurrent heads -- two
/// devices each authorized on its own, before a third operation joined them
/// -- is derived too, so an operation signed under it verifies.
#[test]
fn historical_manifests_derive_a_state_over_concurrent_heads() {
    let fixture = Fixture::new(MNEMONIC_A);
    let left = fixture.authorize(&fixture.device_a, refs([]), 0, 10);
    let right = fixture.authorize(&fixture.device(2, 1), refs([]), 0, 11);
    // A canonical parent set is sorted.
    let mut parents = [id(&left), id(&right)];
    parents.sort();
    let top = fixture.authorize(&fixture.device(3, 1), refs(parents), 1, 12);
    let operations = vec![left.clone(), right.clone(), top];
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();

    let derived = historical_manifests(&complete, &operations);
    let both = manifest(&fixture, &[left, right]);
    assert_eq!(
        derived.first(),
        Some(&both),
        "the state right before the join"
    );
}

/// ADR 0055 plan slice S37d: a wide governance -- ten concurrent heads, a
/// thousand earlier states -- derives at most [`MAX_DERIVED_MANIFESTS`]
/// manifests, each once, the most recent states first.
#[test]
fn historical_manifests_of_a_wide_governance_stay_within_their_bound() {
    let fixture = Fixture::new(MNEMONIC_A);
    let operations: Vec<RootGovernanceEnvelope> = (0..10_u8)
        .map(|index| {
            let device = fixture.device(index + 2, 1);
            fixture.authorize(&device, refs([]), 0, 20 + index)
        })
        .collect();
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();

    let derived = historical_manifests(&complete, &operations);
    assert_eq!(derived.len(), MAX_DERIVED_MANIFESTS);
    let distinct: std::collections::BTreeSet<_> = derived
        .iter()
        .map(|manifest| manifest.manifest_id)
        .collect();
    assert_eq!(distinct.len(), derived.len());
    assert!(
        derived
            .iter()
            .all(|manifest| manifest.id_body.governance_heads.len() >= 6),
        "the states nearest the current one come first"
    );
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

fn manifest(fixture: &Fixture, operations: &[RootGovernanceEnvelope]) -> DeviceManifest {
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
        parents: GovernanceRefs,
        height: u64,
        endpoint_byte: u8,
    ) -> RootGovernanceEnvelope {
        self.root
            .authorize_device(
                device,
                IrohEndpointId::from_bytes([endpoint_byte; 32]),
                self.mailbox,
                parents,
                height,
            )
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

fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
    GovernanceRefs::new(ids.into()).unwrap()
}

fn id(operation: &RootGovernanceEnvelope) -> GovernanceOpId {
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
