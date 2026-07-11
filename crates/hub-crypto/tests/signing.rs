use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    governance::{
        DeviceRevokedPayloadV1, GovernanceActionPayloadV1, GovernanceOpIdBodyV1, GovernanceRefsV1,
        RootGovernanceUnsignedV1, derive_governance_op_id,
    },
    ids::{
        AccountId, DeliveryId, DeviceId, FriendRequestId, IrohEndpointId, MailboxInboxId,
        ManifestId, PacketId,
    },
    manifest::{
        ActiveDeviceEntryV1, ActiveDevicesV1, DeviceManifestV1, DirectAddressesV1,
        ManifestIdBodyV1, RelayUrlsV1, TransportBindingUnsignedV1, derive_manifest_id,
    },
    receipt::ReceiptUnsignedV1,
    relationship::{
        RelationshipContactRequestedV1, RelationshipEventIdBodyV1, RelationshipEventUnsignedV1,
        derive_relationship_event_id,
    },
    wire::{GovernanceActionKindV1, ReceiptStatusV1, RelationshipEventKindV1, WireVersionV1},
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_receipt_for_manifest, verify_relationship_event_signature, verify_root_governance,
    verify_transport_binding,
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
fn relationship_event_signature_is_device_and_domain_bound() {
    let mut entropy = PatternEntropy(70);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let account_id = AccountId::from_bytes([1; 32]);
    let peer_account = AccountId::from_bytes([2; 32]);
    let selected = RelationshipContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id: FriendRequestId::from_bytes([3; 16]),
        peer_account,
    };
    let id_body = RelationshipEventIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        peer_account,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: ManifestId::from_bytes([4; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        created_at_ms: 5,
        event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    let event = device
        .sign_relationship_event(RelationshipEventUnsignedV1 {
            version: WireVersionV1::new(),
            event_id,
            id_body,
        })
        .unwrap();

    verify_relationship_event_signature(device.signing_key().public_key(), &event).unwrap();
    let mut tampered = event;
    let mut signature = tampered.device_signature.into_bytes();
    signature[0] ^= 1;
    tampered.device_signature = hub_core::wire::Ed25519SignatureV1::from_bytes(signature);
    assert_eq!(
        verify_relationship_event_signature(device.signing_key().public_key(), &tampered)
            .unwrap_err(),
        CryptoError::InvalidSignature
    );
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

#[test]
fn receipt_signature_is_bound_to_the_referenced_manifest_device() {
    let mut entropy = PatternEntropy(80);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let receiver = AccountId::from_bytes([2; 32]);
    let manifest = manifest(receiver, &device);
    let unsigned = ReceiptUnsignedV1 {
        version: WireVersionV1::new(),
        delivery_id: DeliveryId::from_bytes([3; 16]),
        delivery_revision: 0,
        packet_id: PacketId::from_bytes([4; 32]),
        sender_account: AccountId::from_bytes([1; 32]),
        receiver_account: receiver,
        receiving_device: device.device_id(),
        receiving_device_generation: device.generation(),
        recipient_manifest_id: manifest.manifest_id,
        receipt_seq: 1,
        status: ReceiptStatusV1::RECEIVED,
        received_at_ms: 1_000,
    };
    let receipt = device.sign_receipt(unsigned).unwrap();
    let verified = verify_receipt_for_manifest(&receipt, &manifest).unwrap();
    assert_eq!(verified.receipt(), &receipt);

    let mut wrong_manifest = manifest.clone();
    wrong_manifest.id_body.generation += 1;
    wrong_manifest.manifest_id = derive_manifest_id(&wrong_manifest.id_body).unwrap();
    assert_eq!(
        verify_receipt_for_manifest(&receipt, &wrong_manifest).unwrap_err(),
        CryptoError::SelectorMismatch
    );
    let mut tampered = receipt.clone();
    let mut signature = tampered.device_signature.into_bytes();
    signature[0] ^= 1;
    tampered.device_signature = hub_core::wire::Ed25519SignatureV1::from_bytes(signature);
    assert_eq!(
        verify_receipt_for_manifest(&tampered, &manifest).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

fn manifest(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceManifestV1 {
    let binding = device
        .sign_transport_binding(binding_unsigned(
            account_id,
            device.device_id(),
            device.generation(),
            IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
        ))
        .unwrap();
    let id_body = ManifestIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefsV1::new(Vec::new()).unwrap(),
        active_devices: ActiveDevicesV1::new(vec![ActiveDeviceEntryV1 {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            transport_binding: binding,
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
    };
    DeviceManifestV1 {
        version: WireVersionV1::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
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
