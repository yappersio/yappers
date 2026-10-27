use hub_core::{
    governance::{DeviceActivatedPayload, GovernanceEnvelope},
    pairing_bootstrap::{PairingBootstrapBundle, derive_pairing_bootstrap_hash},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
pub fn pairing_activation(
    device: &DeviceKeyBundle,
    bundle: &PairingBootstrapBundle,
    height: u64,
) -> GovernanceEnvelope {
    device
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: bundle.manifest.decode().unwrap().id_body.account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
                authorization_op_id: bundle.authorization_operation_id,
                bootstrap_hash: derive_pairing_bootstrap_hash(bundle).unwrap(),
            },
            bundle.catch_up.governance_heads.clone(),
            height,
        )
        .unwrap()
}
