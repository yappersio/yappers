//! Current account payloads share causal activation/revocation rules with the existing reducer.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::{
    account_format_next::{
        DeviceAuthorizedPayload, GovernanceActionKind, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceUnsigned, derive_governance_op_id,
    },
    governance::{
        DeviceActivatedPayload, DeviceRevokedWithLanesPayload, GovernanceActionPayload,
        GovernanceRefs,
    },
    ids::IrohEndpointId,
    wire::{SparseMerkleRoot, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), EntropyError> {
        out.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}
fn root() -> RootSigningKey {
    AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap()
}
fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
}
fn unsigned(
    account: AccountId,
    kind: GovernanceActionKind,
    payload: Vec<u8>,
    parents: Vec<GovernanceOpId>,
    height: u64,
    schema: u16,
) -> GovernanceUnsigned {
    let body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: account,
        parents: GovernanceRefs::new(parents).unwrap(),
        logical_height: height,
        action_kind: kind,
        action_schema_version: schema,
        action_payload: GovernanceActionPayload::new(payload).unwrap(),
        ext: Default::default(),
    };
    GovernanceUnsigned {
        version: WireVersion::new(),
        governance_op_id: derive_governance_op_id(&body).unwrap(),
        id_body: body,
    }
}
fn authorize(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    parents: Vec<GovernanceOpId>,
    height: u64,
    schema: u16,
) -> GovernanceEnvelope {
    root.sign_mailbox_governance(unsigned(
        root.account_id(),
        GovernanceActionKind::AUTHORIZE,
        encode_canonical_body(&DeviceAuthorizedPayload {
            version: WireVersion::new(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
            ext: Default::default(),
        })
        .unwrap(),
        parents,
        height,
        schema,
    ))
    .unwrap()
}
fn activate(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    authorization: &GovernanceEnvelope,
) -> GovernanceEnvelope {
    device
        .sign_mailbox_activation(unsigned(
            root.account_id(),
            GovernanceActionKind::DEVICE_ACTIVATED,
            encode_canonical_body(&DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                authorization_op_id: authorization.unsigned.governance_op_id,
                bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                    [9; 32],
                ),
                ext: Default::default(),
            })
            .unwrap(),
            vec![authorization.unsigned.governance_op_id],
            authorization.unsigned.id_body.logical_height + 1,
            1,
        ))
        .unwrap()
}
#[test]
fn pending_device_requires_its_accepted_activation_and_revocation_survives_union() {
    let root = root();
    let first = device(10);
    let second = device(20);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let pending = authorize(
        &root,
        &second,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    let before = ValidatedMailboxAuthority::validate(
        root.account_id(),
        vec![pending.clone(), genesis.clone()],
    )
    .unwrap();
    assert_eq!(before.manifest().unwrap().id_body.active_devices.len(), 1);
    let active = activate(&root, &second, &pending);
    let current = ValidatedMailboxAuthority::validate(
        root.account_id(),
        vec![active.clone(), genesis.clone(), pending.clone()],
    )
    .unwrap();
    assert_eq!(current.manifest().unwrap().id_body.active_devices.len(), 2);
    let revoke = root
        .sign_mailbox_governance(unsigned(
            root.account_id(),
            GovernanceActionKind::REVOKE_WITH_LANES,
            encode_canonical_body(&DeviceRevokedWithLanesPayload {
                version: WireVersion::new(),
                device_id: second.device_id(),
                device_generation: 1,
                frozen_seq: 0,
                frozen_head: None,
                relationship_lane_map_root: SparseMerkleRoot::from_bytes([0; 32]),
                room_lane_map_root: None,
                ext: Default::default(),
            })
            .unwrap(),
            vec![active.unsigned.governance_op_id],
            3,
            1,
        ))
        .unwrap();
    let newer = ValidatedMailboxAuthority::validate(
        root.account_id(),
        vec![genesis, pending, active, revoke],
    )
    .unwrap();
    for union in [
        current.union(&newer).unwrap(),
        newer.union(&current).unwrap(),
    ] {
        assert!(union.known_revoked(second.device_id(), 1));
        assert!(!union.known_revoked(second.device_id(), 2));
        assert_eq!(union.manifest().unwrap().id_body.active_devices.len(), 1);
        assert_eq!(union.fingerprint(), newer.fingerprint());
    }
}
#[test]
fn incomplete_or_bad_signature_evidence_never_produces_a_closed_witness() {
    let root = root();
    let first = device(30);
    let second = device(40);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let pending = authorize(
        &root,
        &second,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    assert!(matches!(
        ValidatedMailboxAuthority::validate(root.account_id(), vec![pending]),
        Err(MailboxAuthorityError::Incomplete)
    ));
    let mut invalid = genesis;
    invalid.signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert!(matches!(
        ValidatedMailboxAuthority::validate(root.account_id(), vec![invalid]),
        Err(MailboxAuthorityError::Rejected)
    ));
}
#[test]
fn manually_constructed_future_critical_manifest_and_operations_stay_unknown() {
    let root = root();
    let first = device(50);
    let genesis = authorize(&root, &first, vec![], 0, 1);
    let witness =
        ValidatedMailboxAuthority::validate(root.account_id(), vec![genesis.clone()]).unwrap();
    let mut manifest = witness.manifest().unwrap().clone();
    let mut raw = encode_canonical_body(&manifest.id_body).unwrap();
    raw.extend_from_slice(&[3, 3, 1, 7]);
    manifest.id_body = hub_core::codec::decode_canonical_body_preserving_unknown(&raw)
        .unwrap()
        .0;
    manifest.manifest_id =
        hub_core::account_format_next::derive_manifest_id(&manifest.id_body).unwrap();
    assert!(matches!(
        witness.with_manifest(manifest),
        Err(MailboxAuthorityError::Canonical(
            CanonicalWireError::Unknown(_)
        ))
    ));
    let mut operation = genesis;
    let mut raw = encode_canonical_body(&operation.unsigned.id_body).unwrap();
    raw.extend_from_slice(&[3, 3, 1, 8]);
    operation.unsigned.id_body = hub_core::codec::decode_canonical_body_preserving_unknown(&raw)
        .unwrap()
        .0;
    operation.unsigned.governance_op_id =
        derive_governance_op_id(&operation.unsigned.id_body).unwrap();
    assert!(matches!(
        ValidatedMailboxAuthority::validate(root.account_id(), vec![operation]),
        Err(MailboxAuthorityError::Canonical(
            CanonicalWireError::Unknown(_)
        ))
    ));
}
