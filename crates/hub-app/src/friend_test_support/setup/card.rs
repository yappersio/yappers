//! Public fixture cards use the actual authorized device, endpoint and complete signed governance.
#![allow(clippy::unwrap_used)]
use hub_core::{
    codec::{CanonicalBytes, encode_canonical_body},
    hub_card::{HubCard, HubCardUnsigned},
    limits::{INLINE_HUB_CARD_BYTES, MANIFEST_PROOF_OPERATIONS},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_viewbase::ValidatedMailboxAuthority;

pub(super) fn compose(device: &DeviceKeyBundle, authority: &ValidatedMailboxAuthority) -> HubCard {
    let manifest = authority.manifest().unwrap();
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .unwrap();
    let proof = (authority.operations().len() <= MANIFEST_PROOF_OPERATIONS).then(|| {
        let mut operations = authority.operations().to_vec();
        operations.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
        ManifestProofBytes::new(
            encode_canonical_body(&ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest: CanonicalBytes::from_value(manifest).unwrap(),
                governance_operations: GovernanceProofOperations::new(operations).unwrap(),
                checkpoint: None,
                ext: Default::default(),
            })
            .unwrap(),
        )
        .unwrap()
    });
    let mut unsigned = HubCardUnsigned {
        version: WireVersion::new(),
        account_id: authority.account(),
        rotation_epoch: 1,
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        signer_public_key: device.signing_key().public_key(),
        iroh_endpoint_id: entry.iroh_endpoint_id,
        route: None,
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        inline_manifest_proof: proof,
        ext: Default::default(),
    };
    let card = device.sign_hub_card(unsigned.clone()).unwrap();
    if encode_canonical_body(&card).unwrap().len() <= INLINE_HUB_CARD_BYTES {
        return card;
    }
    unsigned.inline_manifest_proof = None;
    device.sign_hub_card(unsigned).unwrap()
}
