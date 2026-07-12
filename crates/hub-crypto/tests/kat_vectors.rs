use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::{AccountId, DeliveryId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DeviceManifestCheckpointUnsigned,
        DirectAddresses, ManifestIdBody, RelayUrls, TransportBinding, TransportBindingUnsigned,
        derive_manifest_id,
    },
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, RootSigningKey,
    encrypt_packet,
};

const HUB_VECTOR: &str = include_str!("../../../testdata/crypto-v1/hub-protocol-crypto-v1.txt");

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
#[ignore = "manual Hub crypto fixture regeneration"]
fn print_hub_crypto_vectors() {
    for (name, bytes) in build_vectors() {
        println!("{name}={}", data_encoding::HEXLOWER.encode(&bytes));
    }
}

#[test]
fn hub_binding_governance_manifest_and_packet_vectors_are_exact() {
    for (name, bytes) in build_vectors() {
        let expected = data_encoding::HEXLOWER
            .decode(field(name).as_bytes())
            .unwrap();
        assert_eq!(bytes, expected, "changed Hub crypto vector: {name}");
    }
}

fn build_vectors() -> Vec<(&'static str, Vec<u8>)> {
    let root_a = root(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    );
    let root_b =
        root("legal winner thank year wave sausage worth useful legal winner thank yellow");
    let device_a = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x10)).unwrap();
    let device_b = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x20)).unwrap();
    let binding_a = binding(&root_a, &device_a, 0x30);
    let binding_b = binding(&root_b, &device_b, 0x40);
    let mailbox_a = MailboxInboxId::from_bytes([0x31; 32]);
    let authorize_a = root_a
        .authorize_device(
            &device_a,
            binding_a.clone(),
            mailbox_a,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let manifest_a = manifest(
        root_a.account_id(),
        &device_a,
        binding_a.clone(),
        mailbox_a,
        GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
    );
    let checkpoint_a = root_a
        .sign_manifest_checkpoint(DeviceManifestCheckpointUnsigned {
            version: WireVersion::new(),
            account_id: root_a.account_id(),
            manifest_id: manifest_a.manifest_id,
            manifest_generation: manifest_a.id_body.generation,
            governance_heads: manifest_a.id_body.governance_heads.clone(),
        })
        .unwrap();
    let manifest_b = manifest(
        root_b.account_id(),
        &device_b,
        binding_b,
        MailboxInboxId::from_bytes([0x41; 32]),
        GovernanceRefs::new(Vec::new()).unwrap(),
    );
    let packet = encrypt_packet(
        &device_a,
        &manifest_a,
        &manifest_b,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([0x44; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_700_000_000_000,
            expires_at_ms: Some(1_700_000_060_000),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        b"hub-kat-payload",
        &mut PatternEntropy(0x70),
    )
    .unwrap();

    vec![
        (
            "TRANSPORT_BINDING",
            encode_canonical_body(&binding_a).unwrap(),
        ),
        (
            "GOVERNANCE_AUTHORIZE",
            encode_canonical_body(&authorize_a).unwrap(),
        ),
        (
            "DEVICE_MANIFEST",
            encode_canonical_body(&manifest_a).unwrap(),
        ),
        (
            "MANIFEST_CHECKPOINT",
            encode_canonical_body(&checkpoint_a).unwrap(),
        ),
        ("PACKET_ENVELOPE", encode_canonical_body(&packet).unwrap()),
    ]
}

fn root(phrase: &str) -> RootSigningKey {
    AccountMnemonic::import(phrase)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
}

fn binding(root: &RootSigningKey, device: &DeviceKeyBundle, endpoint_byte: u8) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_byte; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn manifest(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    transport_binding: TransportBinding,
    mailbox_inbox_id: MailboxInboxId,
    governance_heads: GovernanceRefs,
) -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads,
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            transport_binding,
        }])
        .unwrap(),
        mailbox_inbox_id,
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn field(name: &str) -> &str {
    HUB_VECTOR
        .lines()
        .find_map(|line| line.split_once('=').filter(|(key, _)| *key == name))
        .map(|(_, value)| value)
        .unwrap()
}
