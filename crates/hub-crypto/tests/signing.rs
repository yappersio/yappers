use hub_core::{
    codec::encode_canonical_body,
    governance::{
        DeviceRevokedPayloadV1, GovernanceActionPayloadV1, GovernanceOpIdBodyV1, GovernanceRefsV1,
        RootGovernanceUnsignedV1, derive_governance_op_id,
    },
    ids::{DeviceId, IrohEndpointId},
    manifest::{DirectAddressesV1, RelayUrlsV1, TransportBindingUnsignedV1},
    wire::{GovernanceActionKindV1, WireVersionV1},
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_root_governance, verify_transport_binding,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

#[test]
fn root_governance_signature_is_strict_and_account_bound() {
    let mnemonic = AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let unsigned = governance_unsigned(root.account_id());
    let envelope = root.sign_governance(unsigned).unwrap();

    verify_root_governance(root.account_id(), &envelope).unwrap();

    let other_root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    assert_eq!(
        verify_root_governance(other_root.account_id(), &envelope).unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );

    assert_eq!(
        other_root
            .sign_governance(governance_unsigned(root.account_id()))
            .unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );

    let mut tampered = envelope.clone();
    let mut signature = tampered.root_signature.into_bytes();
    signature[0] ^= 1;
    tampered.root_signature = hub_core::wire::Ed25519SignatureV1::from_bytes(signature);
    assert_eq!(
        verify_root_governance(root.account_id(), &tampered).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn transport_binding_signature_binds_endpoint_and_device_key() {
    let root = AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let mut entropy = PatternEntropy(10);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let binding = device
        .sign_transport_binding(binding_unsigned(
            root.account_id(),
            device.device_id(),
            device.generation(),
            IrohEndpointId::from_bytes([44; 32]),
        ))
        .unwrap();

    verify_transport_binding(device.signing_key().public_key(), &binding).unwrap();

    let mut tampered = binding.clone();
    tampered.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes([45; 32]);
    assert_eq!(
        verify_transport_binding(device.signing_key().public_key(), &tampered).unwrap_err(),
        CryptoError::InvalidSignature
    );

    let other_device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    assert_eq!(
        verify_transport_binding(other_device.signing_key().public_key(), &binding).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn invalid_transport_binding_is_rejected_before_signing() {
    let mut entropy = PatternEntropy(20);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let unsigned = binding_unsigned(
        AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id(),
        device.device_id(),
        0,
        IrohEndpointId::from_bytes([7; 32]),
    );

    assert_eq!(
        device.sign_transport_binding(unsigned).unwrap_err(),
        CryptoError::InvalidProtocolBody
    );

    let mismatched = binding_unsigned(
        AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id(),
        DeviceId::from_bytes([99; 32]),
        device.generation(),
        IrohEndpointId::from_bytes([7; 32]),
    );
    assert_eq!(
        device.sign_transport_binding(mismatched).unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );
}

fn governance_unsigned(account_id: hub_core::ids::AccountId) -> RootGovernanceUnsignedV1 {
    let payload = DeviceRevokedPayloadV1 {
        version: WireVersionV1::new(),
        device_id: DeviceId::from_bytes([9; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
    };
    let id_body = GovernanceOpIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        parents: GovernanceRefsV1::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKindV1::REVOKE,
        action_schema_version: 1,
        action_payload: GovernanceActionPayloadV1::new(encode_canonical_body(&payload).unwrap())
            .unwrap(),
    };
    RootGovernanceUnsignedV1 {
        version: WireVersionV1::new(),
        governance_op_id: derive_governance_op_id(&id_body).unwrap(),
        id_body,
    }
}

fn binding_unsigned(
    account_id: hub_core::ids::AccountId,
    device_id: DeviceId,
    device_generation: u32,
    endpoint_id: IrohEndpointId,
) -> TransportBindingUnsignedV1 {
    TransportBindingUnsignedV1 {
        version: WireVersionV1::new(),
        account_id,
        device_id,
        device_generation,
        iroh_endpoint_id: endpoint_id,
        addressing_generation: 1,
        direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
        relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
    }
}
