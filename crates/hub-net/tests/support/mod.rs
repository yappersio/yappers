use std::sync::Arc;

use hub_core::{
    governance::GovernanceRefs,
    ids::IrohEndpointId,
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, derive_manifest_id,
    },
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct MarkerEntropy(u8);

impl EntropySource for MarkerEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.checked_add(1).ok_or(EntropyError::Unavailable)?;
        Ok(())
    }
}

pub fn single_device_identity(
    marker: u8,
    endpoint_id: IrohEndpointId,
) -> (Arc<DeviceKeyBundle>, ManifestGovernanceProof) {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(marker)).unwrap());
    let proof = single_device_manifest_proof(&root, &device, endpoint_id);
    (device, proof)
}

fn single_device_manifest_proof(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
) -> ManifestGovernanceProof {
    let authorization = root
        .authorize_device(
            device,
            endpoint_id,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation: 1,
        governance_heads: GovernanceRefs::new(vec![authorization.unsigned.governance_op_id])
            .unwrap(),
        active_devices: ActiveDevices::new(vec![entry(device, endpoint_id)]).unwrap(),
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
        governance_operations: GovernanceProofOperations::new(vec![authorization]).unwrap(),
        checkpoint: None,
    }
}

fn entry(device: &DeviceKeyBundle, endpoint_id: IrohEndpointId) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id: endpoint_id,
    }
}
