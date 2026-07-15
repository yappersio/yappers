use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    codec::encode_canonical_body,
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{IrohEndpointId, MailboxInboxId, RoomId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, TransportBinding,
        TransportBindingUnsigned, derive_manifest_id,
    },
    room_session::{RoomSessionAuthorityHeads, RoomSessionHello, RoomSessionProtocol},
    wire::{RoomSessionNonce, WireVersion},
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

pub fn session_fixture(
    protocol: RoomSessionProtocol,
    endpoint_a: IrohEndpointId,
    endpoint_b: IrohEndpointId,
    heads_a: Vec<[u8; 32]>,
    heads_b: Vec<[u8; 32]>,
) -> (
    Arc<DeviceKeyBundle>,
    Arc<DeviceKeyBundle>,
    RoomSessionHello,
    RoomSessionHello,
) {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device_a = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(10)).unwrap());
    let device_b = Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(20)).unwrap());
    let proof = manifest_proof(&root, &device_a, &device_b, endpoint_a, endpoint_b);
    let proof_bytes = ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let hello = |device: &DeviceKeyBundle,
                 endpoint_id: IrohEndpointId,
                 nonce: u8,
                 heads: Vec<[u8; 32]>| RoomSessionHello {
        version: WireVersion::new(),
        protocol,
        room_id: RoomId::from_bytes([90; 32]),
        account_id: root.account_id(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        endpoint_id,
        manifest_id: proof.manifest.manifest_id,
        nonce: RoomSessionNonce::from_bytes([nonce; 32]),
        issued_at_ms: now,
        expires_at_ms: now + 30_000,
        room_core_heads: RoomSessionAuthorityHeads::new(heads).unwrap(),
        room_sync_inventory_cursor: None,
        manifest_governance_proof: proof_bytes.clone(),
    };
    let hello_a = hello(&device_a, endpoint_a, 50, heads_a);
    let hello_b = hello(&device_b, endpoint_b, 51, heads_b);
    (device_a, device_b, hello_a, hello_b)
}

fn manifest_proof(
    root: &RootSigningKey,
    device_a: &DeviceKeyBundle,
    device_b: &DeviceKeyBundle,
    endpoint_a: IrohEndpointId,
    endpoint_b: IrohEndpointId,
) -> ManifestGovernanceProof {
    let mailbox = MailboxInboxId::from_bytes([30; 32]);
    let binding_a = binding(root, device_a, endpoint_a);
    let binding_b = binding(root, device_b, endpoint_b);
    let authorize_a = root
        .authorize_device(
            device_a,
            binding_a.clone(),
            mailbox,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let authorize_b = root
        .authorize_device(
            device_b,
            binding_b.clone(),
            mailbox,
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let mut devices = vec![entry(device_a, binding_a), entry(device_b, binding_b)];
    devices.sort_by_key(|device| device.device_id);
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation: 2,
        governance_heads: GovernanceRefs::new(vec![authorize_b.unsigned.governance_op_id]).unwrap(),
        active_devices: ActiveDevices::new(devices).unwrap(),
        mailbox_inbox_id: mailbox,
    };
    let mut operations: Vec<RootGovernanceEnvelope> = vec![authorize_a, authorize_b];
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        },
        governance_operations: GovernanceProofOperations::new(operations).unwrap(),
        checkpoint: None,
    }
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint_id,
            addressing_generation: 1,
            direct_addresses: hub_core::manifest::DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: hub_core::manifest::RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn entry(device: &DeviceKeyBundle, transport_binding: TransportBinding) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        transport_binding,
    }
}
