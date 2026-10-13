use hub_core::{
    bounded::BoundedString,
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{DeviceActivatedPayload, GovernanceEnvelope, GovernanceRefs, GovernanceSigner},
    ids::{AccountId, DeliveryId, IrohEndpointId, MailboxInboxId, ManifestId},
    limits::RELAY_URL_BYTES,
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DeviceManifestCheckpointUnsigned,
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectRouteAddress, ManifestIdBody, RelayUrls, derive_manifest_id,
    },
    packet::PacketEnvelope,
    pairing_bootstrap::PairingBootstrapHash,
    wire::{ContentType, GovernanceActionKind, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, RootSigningKey,
    decrypt_packet, encrypt_packet, verify_device_route_signature,
    verify_governance_operation_crypto, verify_packet_signature,
};

const HUB_VECTOR: &str = include_str!("../../../testdata/crypto-v1/hub-protocol-crypto-v1.txt");
const DEVICE_ROUTE_VECTOR: &str = include_str!("../../../testdata/crypto-v1/device-route-v1.txt");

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
    for (name, bytes) in build_vectors().vectors {
        println!("{name}={}", data_encoding::HEXLOWER.encode(&bytes));
    }
}

#[test]
#[ignore = "manual DeviceRouteEnvelope fixture regeneration"]
fn print_device_route_vectors() {
    let (_, vectors) = build_device_route_vectors();
    let lines = vectors
        .iter()
        .map(|(name, route, _)| {
            format!(
                "{name}={}",
                data_encoding::HEXLOWER.encode(&encode_canonical_body(route).unwrap())
            )
        })
        .collect::<Vec<_>>();
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        let mut output = String::from(
            "# Canonical signed DeviceRouteEnvelope KATs. Packet and receipt fixtures remain separate.\n",
        );
        output.push_str(&lines.join("\n"));
        output.push('\n');
        std::fs::write(path, output).unwrap();
    } else {
        for line in lines {
            println!("{line}");
        }
    }
}

#[test]
fn hub_binding_governance_manifest_and_current_packet_vectors_are_exact() {
    let fixture = build_vectors();
    for (name, bytes) in &fixture.vectors {
        let expected = data_encoding::HEXLOWER
            .decode(field(name).as_bytes())
            .unwrap();
        assert_eq!(
            bytes.as_slice(),
            expected.as_slice(),
            "changed Hub crypto vector: {name}"
        );
    }

    fixture.current_packet.validate_integrity().unwrap();
    verify_packet_signature(
        fixture.sender.signing_key().public_key(),
        &fixture.current_packet,
    )
    .unwrap();
    let plaintext = decrypt_packet(
        &fixture.recipient,
        &fixture.recipient_manifest,
        &fixture.sender_manifest,
        &fixture.current_packet,
    )
    .unwrap();
    assert_eq!(plaintext.as_slice(), b"hub-kat-payload");

    // The pending authorization is root-signed and the activation is the new device's own.
    let account_id = fixture.sender_manifest.id_body.account_id;
    verify_governance_operation_crypto(account_id, &fixture.pending_authorization).unwrap();
    assert_eq!(
        fixture
            .pending_authorization
            .unsigned
            .id_body
            .action_schema_version,
        2
    );
    verify_governance_operation_crypto(account_id, &fixture.activation).unwrap();
    assert_eq!(
        fixture.activation.signer,
        GovernanceSigner::Device {
            signing_public_key: fixture.activated.signing_key().public_key()
        }
    );
    assert_eq!(
        fixture.activation.unsigned.id_body.action_kind,
        GovernanceActionKind::DEVICE_ACTIVATED
    );
    let payload = decode_canonical_body::<DeviceActivatedPayload>(
        fixture
            .activation
            .unsigned
            .id_body
            .action_payload
            .as_slice(),
    )
    .unwrap();
    assert_eq!(
        payload.authorization_op_id,
        fixture.pending_authorization.unsigned.governance_op_id
    );
    assert_eq!(
        fixture.activation.unsigned.id_body.parents.as_slice(),
        &[fixture.pending_authorization.unsigned.governance_op_id]
    );
    // Another key's signature over the same activation never verifies.
    let mut forged = fixture.activation.clone();
    forged.signer = GovernanceSigner::Device {
        signing_public_key: fixture.sender.signing_key().public_key(),
    };
    assert!(verify_governance_operation_crypto(account_id, &forged).is_err());
}

#[test]
fn historical_packet_vector_keeps_fixed_manifest_selectors_and_signature() {
    let fixture = build_vectors();
    let expected = data_encoding::HEXLOWER
        .decode(field("PACKET_ENVELOPE").as_bytes())
        .unwrap();
    let packet = decode_canonical_body::<PacketEnvelope>(&expected).unwrap();

    assert_eq!(encode_canonical_body(&packet).unwrap(), expected);
    let sender_manifest_id = ManifestId::from_bytes([
        0x49, 0x9f, 0x66, 0xbf, 0x77, 0x9c, 0x4d, 0x7e, 0x94, 0x01, 0xee, 0x9d, 0x2e, 0xb1, 0xbf,
        0xd6, 0xea, 0x04, 0x35, 0x8e, 0x78, 0x96, 0x12, 0x2f, 0x4f, 0x82, 0x6e, 0xf6, 0x73, 0x37,
        0x08, 0x93,
    ]);
    let recipient_manifest_id = ManifestId::from_bytes([
        0x39, 0x72, 0x1a, 0xfa, 0x35, 0xd8, 0x93, 0xaa, 0x92, 0xaf, 0x3a, 0x45, 0xd5, 0x0f, 0xfb,
        0x91, 0x4b, 0x26, 0x34, 0xd1, 0x33, 0x04, 0x09, 0x9f, 0x83, 0x5d, 0xa9, 0xeb, 0x18, 0xc9,
        0xce, 0x9d,
    ]);
    assert_eq!(packet.sender_manifest_id, sender_manifest_id);
    assert_eq!(packet.recipient_manifest_id, recipient_manifest_id);
    let packet_aad = packet.packet_aad();
    assert_eq!(packet_aad.sender_manifest_id, sender_manifest_id);
    assert_eq!(packet_aad.recipient_manifest_id, recipient_manifest_id);
    packet.validate_integrity().unwrap();
    verify_packet_signature(fixture.sender.signing_key().public_key(), &packet).unwrap();
}

#[test]
fn device_route_vectors_are_exact_and_semantically_valid() {
    let (device, vectors) = build_device_route_vectors();
    assert_eq!(vectors.len(), 4);
    for (name, route, expected_mode) in vectors {
        let expected = data_encoding::HEXLOWER
            .decode(device_route_field(name).as_bytes())
            .unwrap();
        assert_eq!(
            encode_canonical_body(&route).unwrap(),
            expected,
            "changed DeviceRouteEnvelope vector: {name}"
        );
        verify_device_route_signature(device.signing_key().public_key(), &route).unwrap();
        route.unsigned.validate_shape().unwrap();
        assert_eq!(route.unsigned.hint_mode, expected_mode);
        assert_eq!(
            route.unsigned.direct_addresses.as_slice().is_empty(),
            matches!(
                expected_mode,
                DeviceRouteHintMode::ENDPOINT_ONLY | DeviceRouteHintMode::RELAY_ONLY
            )
        );
        assert_eq!(
            route.unsigned.relay_urls.as_slice().is_empty(),
            matches!(
                expected_mode,
                DeviceRouteHintMode::ENDPOINT_ONLY | DeviceRouteHintMode::DIRECT_ONLY
            )
        );
    }
}

struct HubVectorFixture {
    vectors: Vec<(&'static str, Vec<u8>)>,
    sender: DeviceKeyBundle,
    recipient: DeviceKeyBundle,
    sender_manifest: DeviceManifest,
    recipient_manifest: DeviceManifest,
    current_packet: PacketEnvelope,
    activated: DeviceKeyBundle,
    pending_authorization: GovernanceEnvelope,
    activation: GovernanceEnvelope,
}

fn build_vectors() -> HubVectorFixture {
    let root_a = root(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    );
    let root_b =
        root("legal winner thank year wave sausage worth useful legal winner thank yellow");
    let device_a = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x10)).unwrap();
    let device_b = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x20)).unwrap();
    let endpoint_a = IrohEndpointId::from_bytes([0x30; 32]);
    let endpoint_b = IrohEndpointId::from_bytes([0x40; 32]);
    let route_a = route(&root_a, &device_a);
    let mailbox_a = MailboxInboxId::from_bytes([0x31; 32]);
    let authorize_a = root_a
        .authorize_device(
            &device_a,
            endpoint_a,
            mailbox_a,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let manifest_a = manifest(
        root_a.account_id(),
        &device_a,
        endpoint_a,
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
        endpoint_b,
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

    // A paired device: root-authorized pending (schema 2), then activated by its own key.
    let device_c = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x50)).unwrap();
    let pending_c = root_a
        .authorize_pending_device(
            &device_c,
            IrohEndpointId::from_bytes([0x51; 32]),
            mailbox_a,
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let activate_c = device_c
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: root_a.account_id(),
                device_id: device_c.device_id(),
                device_generation: device_c.generation(),
                authorization_op_id: pending_c.unsigned.governance_op_id,
                bootstrap_hash: PairingBootstrapHash::from_bytes([0x52; 32]),
            },
            GovernanceRefs::new(vec![pending_c.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();

    let vectors = vec![
        ("DEVICE_ROUTE", encode_canonical_body(&route_a).unwrap()),
        (
            "GOVERNANCE_AUTHORIZE",
            encode_canonical_body(&authorize_a).unwrap(),
        ),
        (
            "GOVERNANCE_AUTHORIZE_PENDING",
            encode_canonical_body(&pending_c).unwrap(),
        ),
        (
            "GOVERNANCE_DEVICE_ACTIVATED",
            encode_canonical_body(&activate_c).unwrap(),
        ),
        (
            "DEVICE_MANIFEST",
            encode_canonical_body(&manifest_a).unwrap(),
        ),
        (
            "MANIFEST_CHECKPOINT",
            encode_canonical_body(&checkpoint_a).unwrap(),
        ),
        (
            "CURRENT_MANIFEST_PACKET_ENVELOPE",
            encode_canonical_body(&packet).unwrap(),
        ),
    ];
    HubVectorFixture {
        vectors,
        sender: device_a,
        recipient: device_b,
        sender_manifest: manifest_a,
        recipient_manifest: manifest_b,
        current_packet: packet,
        activated: device_c,
        pending_authorization: pending_c,
        activation: activate_c,
    }
}

fn root(phrase: &str) -> RootSigningKey {
    AccountMnemonic::import(phrase)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
}

struct RouteFixture {
    route_generation: u64,
    issued_at_ms: u64,
    expires_at_ms: u64,
    hint_mode: DeviceRouteHintMode,
    direct_addresses: Vec<DirectRouteAddress>,
    relay_urls: Vec<BoundedString<RELAY_URL_BYTES>>,
}

fn route(root: &RootSigningKey, device: &DeviceKeyBundle) -> DeviceRouteEnvelope {
    sign_route(
        root.account_id(),
        device,
        RouteFixture {
            route_generation: 1,
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: Vec::new(),
            relay_urls: Vec::new(),
        },
    )
}

fn build_device_route_vectors() -> (
    DeviceKeyBundle,
    Vec<(&'static str, DeviceRouteEnvelope, DeviceRouteHintMode)>,
) {
    let root = root(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    );
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x10)).unwrap();
    let direct = vec![DirectRouteAddress::Ipv4 {
        octets: [127, 0, 0, 1],
        port: 49_152,
    }];
    let relay_a = BoundedString::new("https://relay-a.example.test/".to_owned()).unwrap();
    let relay_b = BoundedString::new("https://relay-b.example.test/".to_owned()).unwrap();
    let relay_combined =
        BoundedString::new("https://relay-combined.example.test/".to_owned()).unwrap();
    let account_id = root.account_id();
    let vectors = vec![
        (
            "DEVICE_ROUTE_ENDPOINT_ONLY",
            sign_route(
                account_id,
                &device,
                RouteFixture {
                    route_generation: 1,
                    issued_at_ms: 1_700_000_000_000,
                    expires_at_ms: 1_700_000_600_000,
                    hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                    direct_addresses: Vec::new(),
                    relay_urls: Vec::new(),
                },
            ),
            DeviceRouteHintMode::ENDPOINT_ONLY,
        ),
        (
            "DEVICE_ROUTE_DIRECT_ONLY",
            sign_route(
                account_id,
                &device,
                RouteFixture {
                    route_generation: 1,
                    issued_at_ms: 1_700_000_000_000,
                    expires_at_ms: 1_700_000_600_000,
                    hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
                    direct_addresses: direct.clone(),
                    relay_urls: Vec::new(),
                },
            ),
            DeviceRouteHintMode::DIRECT_ONLY,
        ),
        (
            "DEVICE_ROUTE_RELAY_ONLY",
            sign_route(
                account_id,
                &device,
                RouteFixture {
                    route_generation: 1,
                    issued_at_ms: 1_700_000_000_000,
                    expires_at_ms: 1_700_000_600_000,
                    hint_mode: DeviceRouteHintMode::RELAY_ONLY,
                    direct_addresses: Vec::new(),
                    relay_urls: vec![relay_a, relay_b],
                },
            ),
            DeviceRouteHintMode::RELAY_ONLY,
        ),
        (
            "DEVICE_ROUTE_DIRECT_AND_RELAY",
            sign_route(
                account_id,
                &device,
                RouteFixture {
                    route_generation: 1,
                    issued_at_ms: 1_700_000_000_000,
                    expires_at_ms: 1_700_000_600_000,
                    hint_mode: DeviceRouteHintMode::DIRECT_AND_RELAY,
                    direct_addresses: direct,
                    relay_urls: vec![relay_combined],
                },
            ),
            DeviceRouteHintMode::DIRECT_AND_RELAY,
        ),
    ];
    (device, vectors)
}

fn sign_route(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    fixture: RouteFixture,
) -> DeviceRouteEnvelope {
    let route = device
        .sign_device_route(DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation: fixture.route_generation,
            issued_at_ms: fixture.issued_at_ms,
            expires_at_ms: fixture.expires_at_ms,
            hint_mode: fixture.hint_mode,
            direct_addresses: DeviceRouteDirectAddresses::new(fixture.direct_addresses).unwrap(),
            relay_urls: RelayUrls::new(fixture.relay_urls).unwrap(),
        })
        .unwrap();
    verify_device_route_signature(device.signing_key().public_key(), &route).unwrap();
    route
}

fn manifest(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    iroh_endpoint_id: IrohEndpointId,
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
            iroh_endpoint_id,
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

fn device_route_field(name: &str) -> &str {
    DEVICE_ROUTE_VECTOR
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .find_map(|line| line.split_once('=').filter(|(key, _)| *key == name))
        .map(|(_, value)| value)
        .unwrap()
}
