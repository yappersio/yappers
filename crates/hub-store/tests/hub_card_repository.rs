//! Shared deterministic fixtures for current authenticated live-card integration tests.

use hub_core::{
    codec::encode_canonical_body,
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::IrohEndpointId,
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, DirectRouteAddress,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes, RelayUrls,
    },
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, CryptographicallyVerifiedHubCard, DeviceKeyBundle, EntropyError,
    EntropySource, RootSigningKey, verify_hub_card,
};
use hub_store::{HubCardPutOutcome, HubCardStoreError, Store};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, reduce_governance};
use redb::{ReadableDatabase, ReadableTableMetadata};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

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

struct Fixture {
    root: RootSigningKey,
    device_a: DeviceKeyBundle,
    device_b: DeviceKeyBundle,
    authorize_a: GovernanceEnvelope,
    authorize_b: GovernanceEnvelope,
    revoke_a: GovernanceEnvelope,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device_a = device(10);
        let device_b = device(20);
        let authorize_a = root
            .authorize_device(
                &device_a,
                IrohEndpointId::from_bytes([40; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_b = root
            .authorize_device(
                &device_b,
                IrohEndpointId::from_bytes([41; 32]),
                GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let revoke_a = root
            .revoke_device(
                device_a.device_id(),
                device_a.generation(),
                0,
                None,
                GovernanceRefs::new(vec![authorize_b.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        Self {
            root,
            device_a,
            device_b,
            authorize_a,
            authorize_b,
            revoke_a,
        }
    }

    fn proof(&self, operations: &[GovernanceEnvelope]) -> ManifestGovernanceProof {
        let reduction = reduce_governance(self.root.account_id(), operations).unwrap();
        assert!(reduction.buffered.is_empty());
        assert!(reduction.rejected.is_empty());
        let mut sorted = operations.to_vec();
        sorted.sort_by_key(|operation| operation.unsigned.governance_op_id);
        ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(reduction.manifest.unwrap()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(sorted).unwrap(),
            checkpoint: None,
        }
    }

    fn card(
        &self,
        proof: &ManifestGovernanceProof,
        signer: &DeviceKeyBundle,
        rotation_epoch: u32,
        route_marker: u8,
    ) -> (ValidatedManifest, CryptographicallyVerifiedHubCard) {
        self.signed_card(proof, signer, rotation_epoch, route_marker)
    }

    fn signed_card(
        &self,
        proof: &ManifestGovernanceProof,
        signer: &DeviceKeyBundle,
        rotation_epoch: u32,

        route_marker: u8,
    ) -> (ValidatedManifest, CryptographicallyVerifiedHubCard) {
        let card = signer
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch,
                signer_device_id: signer.device_id(),
                signer_device_generation: signer.generation(),
                signer_public_key: signer.signing_key().public_key(),
                iroh_endpoint_id: proof
                    .manifest
                    .decode()
                    .unwrap()
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .find(|entry| entry.device_id == signer.device_id())
                    .unwrap()
                    .iroh_endpoint_id,
                route: Some(
                    signer
                        .sign_device_route(DeviceRouteUnsigned {
                            version: WireVersion::new(),
                            account_id: self.root.account_id(),
                            device_id: signer.device_id(),
                            device_generation: signer.generation(),
                            route_generation: u64::from(rotation_epoch),
                            issued_at_ms: 1,
                            expires_at_ms: 600_001,
                            hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
                            direct_addresses: DeviceRouteDirectAddresses::new(vec![
                                DirectRouteAddress::Ipv4 {
                                    octets: [127, 0, 0, route_marker],
                                    port: 9000,
                                },
                            ])
                            .unwrap(),
                            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                            ext: Default::default(),
                        })
                        .unwrap(),
                ),
                manifest_id: proof.manifest.decode().unwrap().manifest_id,
                manifest_generation: proof.manifest.decode().unwrap().id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
                ),
            })
            .unwrap();
        let verified = verify_hub_card(
            &card,
            &hub_crypto::TestValidatedManifest(&proof.manifest.decode().unwrap()),
        )
        .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(
                &proof.manifest.decode().unwrap(),
                proof.governance_operations.as_slice(),
            )
            .unwrap();
        let validated = catalog
            .validated_manifest(proof.manifest.decode().unwrap().manifest_id)
            .unwrap();
        (validated, verified)
    }

    fn detached_card(
        &self,
        proof: &ManifestGovernanceProof,
        signer: &DeviceKeyBundle,
        rotation_epoch: u32,

        route_marker: u8,
    ) -> (ValidatedManifest, CryptographicallyVerifiedHubCard) {
        let (manifest, inline) = self.signed_card(proof, signer, rotation_epoch, route_marker);
        let mut unsigned = inline.card().unsigned.clone();
        unsigned.inline_manifest_proof = None;
        let card = signer.sign_hub_card(unsigned).unwrap();
        let verified = verify_hub_card(
            &card,
            &hub_crypto::TestValidatedManifest(manifest.manifest()),
        )
        .unwrap();
        (manifest, verified)
    }
}

fn install_current_authority(
    store: &Store,
    manifest: &ValidatedManifest,
    proof: &ManifestGovernanceProof,
) {
    store
        .governance()
        .merge_closure(
            proof.governance_operations.as_slice(),
            manifest.manifest().id_body.governance_heads.as_slice(),
        )
        .unwrap();
    store.manifests().put_trusted(manifest).unwrap();
}

fn device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[marker; 32], [marker + 1; 32], [marker + 2; 32]],
            index: 0,
        },
    )
    .unwrap()
}

#[path = "hub_card_repository/local.rs"]
mod local;

#[path = "hub_card_repository/peer.rs"]
mod peer;
