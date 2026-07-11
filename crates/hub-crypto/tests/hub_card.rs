use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefsV1,
    hub_card::HubCardUnsignedV1,
    ids::{IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntryV1, ActiveDevicesV1, DeviceManifestCheckpointUnsignedV1, DeviceManifestV1,
        DirectAddressesV1, GovernanceProofOperationsV1, ManifestGovernanceProofV1,
        ManifestIdBodyV1, ManifestProofBytesV1, RelayUrlsV1, TransportBindingUnsignedV1,
        TransportBindingV1, derive_manifest_id,
    },
    wire::{Ed25519SignatureV1, FriendSubmissionSecretV1, WireVersionV1},
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    verify_hub_card,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    proof: ManifestGovernanceProofV1,
}

impl Fixture {
    fn new(addressing_generation: u32) -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let binding = binding(root.account_id(), &device, 9, addressing_generation);
        let mailbox = MailboxInboxId::from_bytes([8; 32]);
        let authorize = root
            .authorize_device(
                &device,
                binding.clone(),
                mailbox,
                GovernanceRefsV1::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let id_body = ManifestIdBodyV1 {
            version: WireVersionV1::new(),
            account_id: root.account_id(),
            generation: 1,
            governance_heads: GovernanceRefsV1::new(vec![authorize.unsigned.governance_op_id])
                .unwrap(),
            active_devices: ActiveDevicesV1::new(vec![ActiveDeviceEntryV1 {
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                transport_binding: binding,
            }])
            .unwrap(),
            mailbox_inbox_id: mailbox,
        };
        let manifest = DeviceManifestV1 {
            version: WireVersionV1::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        };
        let checkpoint = root
            .sign_manifest_checkpoint(DeviceManifestCheckpointUnsignedV1 {
                version: WireVersionV1::new(),
                account_id: root.account_id(),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                governance_heads: manifest.id_body.governance_heads.clone(),
            })
            .unwrap();
        let proof = ManifestGovernanceProofV1 {
            version: WireVersionV1::new(),
            manifest,
            governance_operations: GovernanceProofOperationsV1::new(vec![authorize]).unwrap(),
            checkpoint: Some(checkpoint),
        };
        Self {
            root,
            device,
            proof,
        }
    }

    fn unsigned(&self, transport_binding: TransportBindingV1) -> HubCardUnsignedV1 {
        HubCardUnsignedV1 {
            version: WireVersionV1::new(),
            account_id: self.root.account_id(),
            rotation_epoch: 3,
            signer_device_id: self.device.device_id(),
            signer_device_generation: self.device.generation(),
            signer_public_key: self.device.signing_key().public_key(),
            transport_binding,
            manifest_id: self.proof.manifest.manifest_id,
            manifest_generation: self.proof.manifest.id_body.generation,
            inline_manifest_proof: Some(
                ManifestProofBytesV1::new(encode_canonical_body(&self.proof).unwrap()).unwrap(),
            ),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([21; 32]),
            mailbox_service_direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
            mailbox_inbox_id: self.proof.manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecretV1::from_bytes([22; 16]),
        }
    }

    fn card(&self) -> hub_core::hub_card::HubCardV1 {
        self.device
            .sign_hub_card(
                self.unsigned(
                    self.proof.manifest.id_body.active_devices.as_slice()[0]
                        .transport_binding
                        .clone(),
                ),
            )
            .unwrap()
    }
}

#[test]
fn signed_hub_card_verifies_against_its_resolved_manifest() {
    let fixture = Fixture::new(1);
    let card = fixture.card();

    let verified = verify_hub_card(&card, &fixture.proof.manifest).unwrap();

    assert_eq!(verified.card(), &card);
    assert_eq!(verified.resolved_manifest(), &fixture.proof.manifest);
    assert!(format!("{verified:?}").contains("rotation_epoch: 3"));
}

#[test]
fn hub_card_rejects_signature_and_signed_body_tamper() {
    let fixture = Fixture::new(1);
    let mut signature_tamper = fixture.card();
    signature_tamper.device_signature = tampered(signature_tamper.device_signature);
    assert_eq!(
        verify_hub_card(&signature_tamper, &fixture.proof.manifest).unwrap_err(),
        CryptoError::InvalidSignature
    );

    let mut body_tamper = fixture.card();
    body_tamper.unsigned.rotation_epoch += 1;
    assert_eq!(
        verify_hub_card(&body_tamper, &fixture.proof.manifest).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn hub_card_signing_rejects_wrong_local_selector_and_binding_signature() {
    let fixture = Fixture::new(1);
    let baseline = fixture.proof.manifest.id_body.active_devices.as_slice()[0]
        .transport_binding
        .clone();
    let mut wrong_selector = fixture.unsigned(baseline.clone());
    wrong_selector.signer_device_generation += 1;
    assert_eq!(
        fixture.device.sign_hub_card(wrong_selector).unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );

    let mut bad_binding = baseline;
    bad_binding.device_signature = tampered(bad_binding.device_signature);
    assert_eq!(
        fixture
            .device
            .sign_hub_card(fixture.unsigned(bad_binding))
            .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn hub_card_rejects_tampered_inline_governance_proof() {
    let fixture = Fixture::new(1);
    let mut card = fixture.card();
    let mut proof = fixture.proof.clone();
    let mut operations = proof.governance_operations.into_inner();
    operations[0].root_signature = tampered(operations[0].root_signature);
    proof.governance_operations = GovernanceProofOperationsV1::new(operations).unwrap();
    card.unsigned.inline_manifest_proof =
        Some(ManifestProofBytesV1::new(encode_canonical_body(&proof).unwrap()).unwrap());

    assert_eq!(
        verify_hub_card(&card, &fixture.proof.manifest).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn hub_card_accepts_fresh_binding_and_rejects_rollback_or_equal_conflict() {
    let fixture = Fixture::new(1);
    let fresh = binding(fixture.root.account_id(), &fixture.device, 10, 2);
    let fresh_card = fixture
        .device
        .sign_hub_card(fixture.unsigned(fresh.clone()))
        .unwrap();
    assert_eq!(
        verify_hub_card(&fresh_card, &fixture.proof.manifest)
            .unwrap()
            .card()
            .unsigned
            .transport_binding,
        fresh
    );

    let conflict = binding(fixture.root.account_id(), &fixture.device, 10, 1);
    assert_eq!(
        fixture
            .device
            .sign_hub_card(fixture.unsigned(conflict))
            .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );

    let newer_baseline = Fixture::new(2);
    let rollback = binding(
        newer_baseline.root.account_id(),
        &newer_baseline.device,
        9,
        1,
    );
    assert_eq!(
        newer_baseline
            .device
            .sign_hub_card(newer_baseline.unsigned(rollback))
            .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

fn binding(
    account_id: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    endpoint: u8,
    addressing_generation: u32,
) -> TransportBindingV1 {
    device
        .sign_transport_binding(TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint; 32]),
            addressing_generation,
            direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
            relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn tampered(signature: Ed25519SignatureV1) -> Ed25519SignatureV1 {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519SignatureV1::from_bytes(bytes)
}
