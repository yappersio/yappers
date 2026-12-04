#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    domains::{SignatureDomain, signature_preimage},
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceActionPayload, GovernanceOpIdBody, GovernanceRefs,
        GovernanceUnsigned, derive_governance_op_id,
    },
    ids::{
        AccountId, DeliveryId, DeviceId, FriendRequestId, GovernanceOpId, IrohEndpointId,
        ManifestAuthorityEvidenceSetHash, ManifestId, PacketId,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DeviceRouteDirectAddresses,
        DeviceRouteHintMode, DeviceRouteUnsigned, DirectRouteAddress, ManifestIdBody, RelayUrls,
        derive_manifest_id,
    },
    manifest_authority::ManifestAuthorityCommitment,
    message::MessageType,
    receipt::ReceiptUnsigned,
    relationship::{
        RelationshipContactRemoved, RelationshipEventIdBody, RelationshipEventUnsigned,
        derive_relationship_event_id,
    },
    sender_authority::{ArtifactSubject, CurrentCarriageProofUnsigned},
    wire::{GovernanceActionKind, ReceiptStatus, RelationshipEventKind, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_current_carriage_proof_signature, verify_device_route_signature,
    verify_receipt_for_manifest, verify_relationship_event_signature, verify_root_governance,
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
    let selected = RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([3; 16]),
        peer_account,
        accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([99; 32]),
    };
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id,
        peer_account,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: ManifestId::from_bytes([4; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: BoundedVec::new(vec![hub_core::ids::RelationshipEventId::from_bytes(
            [99; 32],
        )])
        .unwrap(),
        created_at_ms: 5,
        event_kind: RelationshipEventKind::CONTACT_REMOVED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    let event = device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id,
            id_body,
        })
        .unwrap();

    verify_relationship_event_signature(device.signing_key().public_key(), &event).unwrap();
    let mut tampered = event;
    let mut signature = tampered.device_signature.into_bytes();
    signature[0] ^= 1;
    tampered.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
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
    let mut signature = tampered.signature.into_bytes();
    signature[0] ^= 1;
    tampered.signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
    assert_eq!(
        verify_root_governance(root.account_id(), &tampered).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn device_route_signature_binds_all_hint_modes_and_device_key() {
    let root = AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let mut entropy = PatternEntropy(10);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let modes = [
        (DeviceRouteHintMode::ENDPOINT_ONLY, Vec::new(), Vec::new()),
        (
            DeviceRouteHintMode::DIRECT_ONLY,
            vec![DirectRouteAddress::Ipv4 {
                octets: [127, 0, 0, 1],
                port: 49_152,
            }],
            Vec::new(),
        ),
        (
            DeviceRouteHintMode::RELAY_ONLY,
            Vec::new(),
            vec!["https://relay.example/"],
        ),
        (
            DeviceRouteHintMode::DIRECT_AND_RELAY,
            vec![DirectRouteAddress::Ipv4 {
                octets: [127, 0, 0, 1],
                port: 49_152,
            }],
            vec!["https://relay.example/"],
        ),
    ];
    for (mode, direct, relay) in modes {
        let route = device
            .sign_device_route(route_unsigned(
                root.account_id(),
                device.device_id(),
                device.generation(),
                1,
                mode,
                direct,
                relay,
            ))
            .unwrap();
        verify_device_route_signature(device.signing_key().public_key(), &route).unwrap();
    }
    let binding = device
        .sign_device_route(route_unsigned(
            root.account_id(),
            device.device_id(),
            device.generation(),
            1,
            DeviceRouteHintMode::ENDPOINT_ONLY,
            Vec::new(),
            Vec::new(),
        ))
        .unwrap();

    let mut tampered = binding.clone();
    tampered.unsigned.route_generation = 2;
    assert_eq!(
        verify_device_route_signature(device.signing_key().public_key(), &tampered).unwrap_err(),
        CryptoError::InvalidSignature
    );

    let other_device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    assert_eq!(
        verify_device_route_signature(other_device.signing_key().public_key(), &binding)
            .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn invalid_device_route_is_rejected_before_signing() {
    let mut entropy = PatternEntropy(20);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let unsigned = route_unsigned(
        AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id(),
        device.device_id(),
        0,
        1, DeviceRouteHintMode::ENDPOINT_ONLY, Vec::new(), Vec::new(),
    );

    assert_eq!(
        device.sign_device_route(unsigned).unwrap_err(),
        CryptoError::InvalidProtocolBody
    );

    let mismatched = route_unsigned(
        AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id(),
        DeviceId::from_bytes([99; 32]),
        device.generation(),
        1, DeviceRouteHintMode::ENDPOINT_ONLY, Vec::new(), Vec::new(),
    );
    assert_eq!(
        device.sign_device_route(mismatched).unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );
}

#[test]
fn receipt_requires_target_manifest_device() {
    let mut entropy = PatternEntropy(80);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let receiver = AccountId::from_bytes([2; 32]);
    let manifest = manifest(receiver, &device);
    let unsigned = ReceiptUnsigned {
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([3; 16]),
        delivery_revision: 0,
        packet_id: PacketId::from_bytes([4; 32]),
        sender_account: AccountId::from_bytes([1; 32]),
        receiver_account: receiver,
        receiving_device: device.device_id(),
        receiving_device_generation: device.generation(),
        recipient_manifest_id: manifest.manifest_id,
        receipt_seq: 1,
        status: ReceiptStatus::RECEIVED,
        received_at_ms: 1_000,
        ext: Default::default(),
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
    tampered.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
    assert_eq!(
        verify_receipt_for_manifest(&tampered, &manifest).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

fn manifest(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceManifest {
    let endpoint_id = IrohEndpointId::from_bytes(*device.device_id().as_bytes());
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: endpoint_id,
        }])
        .unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn governance_unsigned(account_id: hub_core::ids::AccountId) -> GovernanceUnsigned {
    let payload = DeviceRevokedWithLanesPayload {
        revoked_at_ms: 1,
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([9; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        parents: GovernanceRefs::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: GovernanceActionPayload::new(encode_canonical_body(&payload).unwrap())
            .unwrap(),
    };
    GovernanceUnsigned {
        version: WireVersion::new(),
        governance_op_id: derive_governance_op_id(&id_body).unwrap(),
        id_body,
    }
}

fn route_unsigned(
    account_id: hub_core::ids::AccountId,
    device_id: DeviceId,
    device_generation: u32,
    route_generation: u64,
    hint_mode: DeviceRouteHintMode,
    direct_addresses: Vec<DirectRouteAddress>,
    relays: Vec<&str>,
) -> DeviceRouteUnsigned {
    DeviceRouteUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        device_id,
        device_generation,
        route_generation,
        issued_at_ms: 1,
        expires_at_ms: 600_001,
        hint_mode,
        direct_addresses: DeviceRouteDirectAddresses::new(direct_addresses).unwrap(),
        relay_urls: RelayUrls::new(
            relays
                .into_iter()
                .map(|value| BoundedString::new(value.to_owned()).unwrap())
                .collect(),
        )
        .unwrap(),
    }
}

#[test]
fn current_carriage_proof_signature_is_exact_and_strict() {
    let mut entropy = PatternEntropy(110);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let unsigned = current_carriage_unsigned(&device);
    let canonical = encode_canonical_body(&unsigned).unwrap();
    let preimage = signature_preimage(SignatureDomain::CurrentCarriageProof, &canonical).unwrap();
    let mut expected_preimage = b"HUBSIG".to_vec();
    expected_preimage.extend_from_slice(
        &(SignatureDomain::CurrentCarriageProof.as_bytes().len() as u32).to_be_bytes(),
    );
    expected_preimage.extend_from_slice(SignatureDomain::CurrentCarriageProof.as_bytes());
    expected_preimage.extend_from_slice(&[0, 1, 0, 0x20]);
    expected_preimage.extend_from_slice(&(canonical.len() as u32).to_be_bytes());
    expected_preimage.extend_from_slice(&canonical);
    assert_eq!(preimage, expected_preimage);
    assert_eq!(
        SignatureDomain::CurrentCarriageProof.message_type(),
        MessageType::ArtifactAuthority
    );

    let proof = device
        .sign_current_carriage_proof(unsigned.clone())
        .unwrap();
    let repeated = device
        .sign_current_carriage_proof(unsigned.clone())
        .unwrap();
    assert_eq!(proof.device_signature, repeated.device_signature);
    verify_current_carriage_proof_signature(device.signing_key().public_key(), &proof).unwrap();

    let mut tampered = proof.clone();
    let mut signature = tampered.device_signature.into_bytes();
    signature[0] ^= 1;
    tampered.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
    assert_eq!(
        verify_current_carriage_proof_signature(device.signing_key().public_key(), &tampered)
            .unwrap_err(),
        CryptoError::InvalidSignature
    );

    let other_device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    assert_eq!(
        verify_current_carriage_proof_signature(other_device.signing_key().public_key(), &proof)
            .unwrap_err(),
        CryptoError::InvalidSignature
    );

    let mut wrong_selector = unsigned.clone();
    let mut wrong_device_id = device.device_id().into_bytes();
    wrong_device_id[0] ^= 1;
    wrong_selector.signer_device_id = DeviceId::from_bytes(wrong_device_id);
    assert_eq!(
        device
            .sign_current_carriage_proof(wrong_selector)
            .unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );
    let mut zero_generation = unsigned;
    zero_generation.signer_device_generation = 0;
    assert_eq!(
        device
            .sign_current_carriage_proof(zero_generation)
            .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );

    let mut zero_signature = proof;
    zero_signature.device_signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        verify_current_carriage_proof_signature(device.signing_key().public_key(), &zero_signature)
            .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

fn current_carriage_unsigned(device: &DeviceKeyBundle) -> CurrentCarriageProofUnsigned {
    CurrentCarriageProofUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: ArtifactSubject::packet(PacketId::from_bytes([112; 32])),
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        current_authority: ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([113; 32]),
            target_manifest_id: ManifestId::from_bytes([114; 32]),
            target_manifest_generation: 1,
            target_governance_heads: GovernanceRefs::new(vec![GovernanceOpId::from_bytes(
                [115; 32],
            )])
            .unwrap(),
            evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([116; 32]),
            operation_count: 1,
            aggregate_closure_byte_count: 1,
        },
    }
}
