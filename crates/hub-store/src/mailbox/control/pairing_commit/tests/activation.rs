//! Root-free live activation and mailbox indexes commit together or all roll back.
use super::*;
use hub_core::{
    governance::{DeviceActivatedPayload, GovernanceRefs},
    wire::WireVersion,
};
use hub_viewbase::{ManifestCatalog, ValidatedMailboxAuthority};

fn activation(
    f: &Fixture,
    plan: &fixture::Plan,
) -> (
    GovernanceEnvelope,
    ValidatedMailboxAuthority,
    ValidatedManifest,
) {
    let operation = plan
        .device
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: f.local.account(),
                device_id: plan.device.device_id(),
                device_generation: plan.device.generation(),
                authorization_op_id: plan.operation.unsigned.governance_op_id,
                bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                    [201; 32],
                ),
                ext: Default::default(),
            },
            GovernanceRefs::new(plan.authority.governance_heads().to_vec()).unwrap(),
            3,
        )
        .unwrap();
    let mut operations = plan.authority.operations().to_vec();
    operations.push(operation.clone());
    let authority =
        ValidatedMailboxAuthority::validate(f.local.account(), operations.clone()).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest().unwrap(), &operations)
        .unwrap();
    let manifest = catalog
        .validated_manifest(authority.manifest().unwrap().manifest_id)
        .unwrap();
    (operation, authority, manifest)
}

#[test]
fn root_free_activation_updates_live_frontier_manifest_and_point_indexes_together() {
    let f = Fixture::new();
    let plan = plan(&f);
    f.store
        .commit_pairing_authority(prepared(&f, &plan, PairingCommitKind::Append))
        .unwrap();
    let (operation, authority, manifest) = activation(&f, &plan);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), authority.clone())
        .unwrap();
    f.store
        .commit_pairing_activation(
            &operation,
            plan.authority.governance_heads(),
            &manifest,
            prepared,
        )
        .unwrap();
    let point = f
        .store
        .mailbox()
        .control_authority_snapshot(
            f.local.account(),
            f.local.account(),
            plan.device.device_id(),
            plan.device.generation(),
        )
        .unwrap()
        .unwrap();
    assert!(point.active());
    assert_eq!(point.fingerprint(), authority.fingerprint());
    assert_eq!(
        f.store
            .governance()
            .persisted_frontier_token(f.local.account())
            .unwrap(),
        authority.governance_heads()
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), authority)
        .unwrap();
    f.store
        .merge_pairing_governance(&manifest, prepared)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .control_authority_snapshot(
                f.local.account(),
                f.local.account(),
                plan.device.device_id(),
                plan.device.generation()
            )
            .unwrap()
            .unwrap()
            .active()
    );
}

#[test]
fn changed_authority_rolls_back_the_live_activation() {
    let f = Fixture::new();
    let plan = plan(&f);
    f.store
        .commit_pairing_authority(prepared(&f, &plan, PairingCommitKind::Append))
        .unwrap();
    let (operation, authority, manifest) = activation(&f, &plan);
    let stale = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), authority.clone())
        .unwrap();
    let newer = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), authority)
        .unwrap();
    f.store.mailbox().install_control_authority(newer).unwrap();
    assert!(matches!(
        f.store.commit_pairing_activation(
            &operation,
            plan.authority.governance_heads(),
            &manifest,
            stale
        ),
        Err(PairingAuthorityCommitError::Mailbox(
            MailboxError::StateChanged
        ))
    ));
    assert_eq!(
        f.store
            .governance()
            .persisted_frontier_token(f.local.account())
            .unwrap(),
        plan.authority.governance_heads()
    );
}

#[test]
fn stale_bootstrap_owner_rolls_back_its_authority_installation() {
    let f = Fixture::new();
    let plan = plan(&f);
    f.store
        .commit_pairing_authority(prepared(&f, &plan, PairingCommitKind::Append))
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), plan.authority.clone())
        .unwrap();
    let old = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), plan.state.clone(), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    let mut state = plan.state.clone();
    state.publisher_revision += 1;
    let newer = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(newer).unwrap();
    let before = f
        .store
        .mailbox()
        .load_control_authority(f.local.account(), f.local.account())
        .unwrap()
        .unwrap()
        .fingerprint();
    assert!(matches!(
        f.store.install_pairing_mailbox(prepared, Some(old)),
        Err(MailboxError::StateChanged)
    ));
    assert_eq!(
        before,
        f.store
            .mailbox()
            .load_control_authority(f.local.account(), f.local.account())
            .unwrap()
            .unwrap()
            .fingerprint()
    );
}
