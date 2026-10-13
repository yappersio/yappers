use hub_app::{CurrentManifestAuthority, HubApp};
use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
use hub_crypto::{DeviceKeyBundle, RootSigningKey};

/// Appends a root-signed authorization of `device` to the account's current
/// governance, installs the resulting manifest and returns the new authority.
pub fn authorize_retained_device(
    app: &HubApp,
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
) -> CurrentManifestAuthority {
    let current = app.current_manifest_authority(root.account_id()).unwrap();
    let logical_height = current
        .operations()
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap_or(0)
        + 1;
    let authorization = root
        .authorize_device(
            device,
            IrohEndpointId::from_bytes([171; 32]),
            current.manifest().id_body.mailbox_inbox_id,
            GovernanceRefs::new(
                current
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            logical_height,
        )
        .unwrap();
    let mut operations = current.operations().to_vec();
    operations.push(authorization.clone());
    let governance =
        hub_viewbase::validate_complete_governance(root.account_id(), &operations).unwrap();
    let manifest = governance.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    app.store()
        .append_governance_with_manifest(
            &authorization,
            current.manifest().id_body.governance_heads.as_slice(),
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
    app.rebuild_current_account_authority(root.account_id())
        .unwrap();
    app.rebuild_account_view(root.account_id()).unwrap();
    app.current_manifest_authority(root.account_id()).unwrap()
}
