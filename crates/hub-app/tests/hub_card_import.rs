//! Current compact cards retain signed authority, explicit local routes and durable conflicts.
use hub_app::{HubApp, ImportHubCardError};
use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::IrohEndpointId,
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, RelayUrls, derive_manifest_id,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_store::{HubCardPutOutcome, HubCardStoreError};
use hub_viewbase::{ManifestCatalog, ManifestCatalogError, validate_complete_governance};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
    authorize: hub_core::governance::GovernanceEnvelope,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(70)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([7; 32]);
        let authorize = root
            .authorize_device(
                &device,
                endpoint_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        Self {
            root,
            device,
            endpoint_id,
            authorize,
        }
    }

    fn proof(&self) -> ManifestGovernanceProof {
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.root.account_id(),
            generation: 1,
            governance_heads: GovernanceRefs::new(vec![self.authorize.unsigned.governance_op_id])
                .unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: self.device.device_id(),
                device_generation: self.device.generation(),
                signing_public_key: self.device.signing_key().public_key(),
                encryption_public_key: self.device.encryption_key().public_key(),
                iroh_endpoint_id: self.endpoint_id,
            }])
            .unwrap(),
        };
        ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(
                &(DeviceManifest {
                    version: WireVersion::new(),
                    manifest_id: derive_manifest_id(&id_body).unwrap(),
                    id_body,
                }),
            )
            .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(vec![self.authorize.clone()])
                .unwrap(),
            checkpoint: None,
        }
    }

    /// A local route install requires the current manifest to be trusted, not only derivable
    /// from governance, so the authorization lands together with its manifest.
    fn install_governance(&self, app: &HubApp) {
        let operations = [self.authorize.clone()];
        let manifest = validate_complete_governance(self.root.account_id(), &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        app.store()
            .append_governance_with_manifest(
                &self.authorize,
                &[],
                &catalog.validated_manifest(manifest.manifest_id).unwrap(),
            )
            .unwrap();
    }

    fn card(&self, proof: &ManifestGovernanceProof, inline: bool, rotation_epoch: u32) -> HubCard {
        self.device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: self.endpoint_id,
                route: None,
                manifest_id: proof.manifest.decode().unwrap().manifest_id,
                manifest_generation: proof.manifest.decode().unwrap().id_body.generation,
                inline_manifest_proof: inline.then(|| {
                    ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap()
                }),
            })
            .unwrap()
    }
}

#[path = "hub_card_import/local_routes.rs"]
mod local_routes;

#[test]
fn stale_own_account_card_cannot_fall_through_peer_import_path() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof();
    let stale = fixture.card(&proof, true, 1);
    app.store()
        .governance()
        .append(&fixture.authorize, &[])
        .unwrap();
    let revoke = fixture
        .root
        .revoke_device(
            fixture.device.device_id(),
            fixture.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![fixture.authorize.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    app.store()
        .governance()
        .append(&revoke, &[fixture.authorize.unsigned.governance_op_id])
        .unwrap();
    assert!(matches!(
        app.import_hub_card(&stale),
        Err(ImportHubCardError::LocalRouteRequiresExplicitInstall)
    ));
}

#[test]
fn imports_semantic_card_into_durable_route_cache() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof();
    let card = fixture.card(&proof, true, 1);
    {
        let app = HubApp::open(Some(temp.path())).unwrap();
        let imported = app.import_hub_card(&card).unwrap();
        assert_eq!(imported.card(), &card);
        assert_eq!(imported.manifest(), &proof.manifest.decode().unwrap());
        assert_eq!(imported.put_outcome(), HubCardPutOutcome::Inserted);
    }

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    let current = reopened
        .store()
        .hub_cards()
        .current(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(current.cards(), std::slice::from_ref(&card));
}

#[test]
fn rejects_crypto_valid_semantic_forgery_before_persistence() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let mut proof = fixture.proof();
    let mut forged = proof.manifest.decode().unwrap();
    let mut devices = forged.id_body.active_devices.as_slice().to_vec();
    devices[0].encryption_public_key = DeviceKeyBundle::generate(1, &mut PatternEntropy(99))
        .unwrap()
        .encryption_key()
        .public_key();
    forged.id_body.active_devices = ActiveDevices::new(devices).unwrap();
    forged.manifest_id = derive_manifest_id(&forged.id_body).unwrap();
    proof.manifest = hub_core::codec::CanonicalBytes::from_value(&forged).unwrap();
    let card = fixture.card(&proof, true, 1);

    assert!(matches!(
        app.import_hub_card(&card),
        Err(ImportHubCardError::Manifest(
            ManifestCatalogError::ManifestMismatch
        ))
    ));
    assert!(
        app.store()
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .is_none()
    );
}

#[path = "hub_card_import/initialized.rs"]
mod initialized;

#[test]
fn import_exposes_durable_signed_route_conflict_instead_of_last_writer() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof();
    let now = hub_core::time::unix_now_ms_saturating();
    let signed = |relay: &str| {
        let route = fixture
            .device
            .sign_device_route(hub_core::manifest::DeviceRouteUnsigned {
                version: WireVersion::new(),
                account_id: fixture.root.account_id(),
                device_id: fixture.device.device_id(),
                device_generation: fixture.device.generation(),
                route_generation: 1,
                issued_at_ms: now,
                expires_at_ms: now + 60_000,
                hint_mode: hub_core::manifest::DeviceRouteHintMode::RELAY_ONLY,
                direct_addresses: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(vec![
                    hub_core::bounded::BoundedString::new(relay.to_owned()).unwrap(),
                ])
                .unwrap(),
                ext: Default::default(),
            })
            .unwrap();
        let base = fixture.card(&proof, true, 1);
        fixture
            .device
            .sign_hub_card(HubCardUnsigned {
                route: Some(route),
                ..base.unsigned
            })
            .unwrap()
    };
    let first = signed("https://relay-a.invalid/");
    let conflict = signed("https://relay-b.invalid/");
    app.import_hub_card(&first).unwrap();

    assert!(matches!(
        app.import_hub_card(&conflict),
        Err(ImportHubCardError::Store(
            HubCardStoreError::RouteGenerationConflicted { generation: 1 }
        ))
    ));
    assert!(matches!(
        app.store().hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::RouteGenerationConflicted { generation: 1 })
    ));
    drop(app);
    let reopened = HubApp::open(Some(temp.path())).unwrap();
    assert!(matches!(
        reopened
            .store()
            .hub_cards()
            .current(fixture.root.account_id()),
        Err(HubCardStoreError::RouteGenerationConflicted { generation: 1 })
    ));
}

#[test]
fn signature_tamper_and_unresolved_card_never_enter_cache() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof();
    let mut tampered = fixture.card(&proof, true, 1);
    tampered.device_signature = flip(tampered.device_signature);
    assert!(matches!(
        app.import_hub_card(&tampered),
        Err(ImportHubCardError::Crypto(
            hub_crypto::CryptoError::InvalidSignature
        ))
    ));

    let unresolved = fixture.card(&proof, false, 1);
    assert!(matches!(
        app.import_hub_card(&unresolved),
        Err(ImportHubCardError::ManifestResolutionRequired)
    ));
    assert!(
        app.store()
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .is_none()
    );
}

fn flip(signature: Ed25519Signature) -> Ed25519Signature {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519Signature::from_bytes(bytes)
}
