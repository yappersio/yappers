use hub_core::{
    governance::{DeviceAuthorizedPayload, GovernanceRefs},
    ids::IrohEndpointId,
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    wire::{GovernanceActionKind, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, VaultPassword, VaultRecordKind};
use hub_store::VaultKey;
use hub_viewbase::{ExternalContactEvidenceCatalog, ManifestCatalog, validate_complete_governance};

use super::*;
use crate::{AccountInitializationOutcome, InitialVaultProtector};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn lists_and_revokes_active_device_at_validated_empty_head() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("device-management-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .import_account(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
    let binding = target
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: target.device_id(),
            device_generation: target.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([70; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();

    let current = load_current_governance(app.store(), account_id).unwrap();
    let complete = validate_complete_governance(account_id, current.operations()).unwrap();
    let payload = DeviceAuthorizedPayload {
        version: WireVersion::new(),
        device_id: target.device_id(),
        device_generation: target.generation(),
        signing_public_key: target.signing_key().public_key(),
        encryption_public_key: target.encryption_key().public_key(),
        initial_transport_binding: binding,
        mailbox_inbox_id: complete.reduction().mailbox_inbox_id.unwrap(),
    };
    let root = unlock_root(&app, account_id, &password);
    let authorization = root
        .root()
        .authorize_device_payload(
            payload,
            GovernanceRefs::new(current.frontier().to_vec()).unwrap(),
            1,
        )
        .unwrap();
    root.lock();
    let mut operations = current.operations().to_vec();
    operations.push(authorization.clone());
    let updated = validate_complete_governance(account_id, &operations).unwrap();
    let manifest = updated.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    app.store()
        .append_governance_with_manifest(
            &authorization,
            current.frontier(),
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
    app.rebuild_account(account_id, &[], &ExternalContactEvidenceCatalog::empty())
        .unwrap();
    app.rebuild_account_view(account_id).unwrap();

    let local = initialized.identity();
    assert!(matches!(
        app.devices()
            .prepare_revoke(local.device_id(), local.device_generation()),
        Err(DeviceManagementError::CannotRevokeLocalDevice)
    ));

    let before = app.devices().list().unwrap();
    assert_eq!(before.devices.len(), 2);
    assert!(before.devices.iter().any(|device| {
        device.device_id == target.device_id()
            && device.status == DeviceAuthorityStatus::Active
            && !device.is_local
    }));

    let prepared = app
        .devices()
        .prepare_revoke(target.device_id(), target.generation())
        .unwrap();
    assert_eq!(prepared.frozen_seq(), 0);
    assert_eq!(prepared.frozen_head(), None);
    let report = app
        .devices()
        .commit_revoke(unlock_root(&app, account_id, &password), prepared)
        .unwrap();
    assert_eq!(report.device_id, target.device_id());

    let after = app.devices().list().unwrap();
    assert!(after.devices.iter().any(|device| {
        device.device_id == target.device_id() && device.status == DeviceAuthorityStatus::Revoked
    }));
    let governance = load_current_governance(app.store(), account_id).unwrap();
    let revoke = governance
        .operations()
        .iter()
        .find(|operation| operation.unsigned.governance_op_id == report.governance_op_id)
        .unwrap();
    assert_eq!(
        revoke.unsigned.id_body.action_kind,
        GovernanceActionKind::REVOKE_WITH_LANES
    );
}

fn unlock_root(app: &HubApp, account_id: AccountId, password: &VaultPassword) -> RootVaultSession {
    app.store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account_id, VaultRecordKind::Root),
            password,
            0,
        )
        .unwrap()
}
