//! Exact current governance operations and portable offline proof construction.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    governance::{
        DeviceAuthorizedPayload, GovernanceActionKind, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceUnsigned, derive_governance_op_id,
    },
    governance::{GovernanceActionPayload, GovernanceRefs},
    ids::{GovernanceOpId, IrohEndpointId},
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute, OfflineAuthority},
        service::StoreIntroduction,
    },
    wire::{Ed25519Signature, WireVersion},
};

/// Signs exact current device authorization for isolated tests.
pub fn authorize(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
    parents: Vec<GovernanceOpId>,
    height: u64,
) -> GovernanceEnvelope {
    let payload = DeviceAuthorizedPayload {
        version: WireVersion::new(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id: endpoint,
        ext: Default::default(),
    };
    let body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        parents: GovernanceRefs::new(parents).unwrap(),
        logical_height: height,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: GovernanceActionPayload::new(encode_canonical_body(&payload).unwrap())
            .unwrap(),
        ext: Default::default(),
    };
    root.sign_mailbox_governance(GovernanceUnsigned {
        version: WireVersion::new(),
        governance_op_id: derive_governance_op_id(&body).unwrap(),
        id_body: body,
    })
    .unwrap()
}
/// Certifies an isolated test device under its real test root.
pub fn certificate(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    authorization_id: [u8; 32],
) -> DeviceCertificate {
    root.sign_mailbox_device_certificate(DeviceCertificate {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_key: device.signing_key().public_key().into_bytes(),
        encryption_key: device.encryption_key().public_key().into_bytes(),
        pending: false,
        authorization_id,
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}
pub(crate) fn locator(manifest: &DeviceManifest) -> AuthorityLocator {
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&StoreIntroduction {
            store_id: StoreId::from_bytes([1; 16]),
            endpoint: [8; 32],
            service_key: [9; 32],
            relay_hint: BoundedBytes::new(vec![]).unwrap(),
            expires_at: 900_000,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap(),
        record_id: [1; 32],
        read_grant: GrantId::from_bytes([2; 16]),
        read_seed: [3; 32],
        ext: Default::default(),
    };
    AuthorityLocator {
        manifest_id: manifest.manifest_id.into_bytes(),
        revision: 1,
        plaintext_hash: [4; 32],
        seal_key: [5; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: Default::default(),
    }
}
/// Signs exact offline artifact authority with the designated test device.
pub fn evidence(
    account: AccountId,
    device: &DeviceKeyBundle,
    certificate: &DeviceCertificate,
    manifest: &DeviceManifest,
    artifact: &[u8],
) -> OfflineAuthority {
    let proof = OfflineAuthority {
        certificate: CanonicalBytes::from_value(certificate).unwrap(),
        account: CanonicalBytes::from_value(&locator(manifest)).unwrap(),
        activation: None,
        artifact_hash: *blake3::hash(artifact).as_bytes(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    device
        .sign_mailbox_offline_authority(account, proof, artifact)
        .unwrap()
}
