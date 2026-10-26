//! Exact current-manifest selectors use the existing signed packet and recipient AEAD.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use hub_core::{
    account_format_next::{ManifestIdBody, derive_manifest_id},
    bounded::BoundedVec,
    codec::{CanonicalWireError, decode_canonical_body_preserving_unknown},
    ids::{AccountId, DeliveryId, IrohEndpointId},
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};

struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), crate::EntropyError> {
        bytes.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}
fn manifest(account: u8, device: &DeviceKeyBundle, endpoint: u8) -> DeviceManifest {
    let body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([account; 32]),
        generation: 1,
        governance_heads: BoundedVec::new(vec![]).unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint; 32]),
        }])
        .unwrap(),
        ext: Default::default(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&body).unwrap(),
        id_body: body,
    }
}
fn metadata() -> PacketMetadata {
    PacketMetadata {
        delivery_id: DeliveryId::from_bytes([1; 16]),
        delivery_revision: 0,
        packet_seq: 1,
        created_at_ms: 1000,
        expires_at_ms: None,
        kind: PacketKind::GENERIC,
        content_type: ContentType::new("text/plain; charset=utf-8".to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
    }
}

#[test]
fn current_manifest_ids_and_exact_recipient_slots_are_signed_and_openable() {
    let sender = DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap();
    let recipient = DeviceKeyBundle::generate(1, &mut Entropy(20)).unwrap();
    let from = manifest(1, &sender, 3);
    let to = manifest(2, &recipient, 4);
    let packet = encrypt_mailbox_packet(
        &sender,
        &from,
        &to,
        metadata(),
        b"current packet",
        &mut Entropy(30),
    )
    .unwrap();
    packet.validate_integrity().unwrap();
    assert_eq!(packet.sender_manifest_id, from.manifest_id);
    assert_eq!(packet.recipient_manifest_id, to.manifest_id);
    assert_eq!(
        crate::envelope::open_recipient_slot(&recipient, &packet).unwrap(),
        b"current packet"
    );
    crate::signing::verify_packet_signature(sender.signing_key().public_key(), &packet).unwrap();
}

#[test]
fn unknown_critical_manifest_and_unserved_recipient_never_reach_sealing() {
    let sender = DeviceKeyBundle::generate(1, &mut Entropy(40)).unwrap();
    let recipient = DeviceKeyBundle::generate(1, &mut Entropy(50)).unwrap();
    let from = manifest(1, &sender, 3);
    let mut to = manifest(2, &recipient, 4);
    let outsider = from.id_body.active_devices.as_slice();
    assert!(matches!(
        encrypt_mailbox_packet_for_devices(
            &sender,
            &from,
            &to,
            outsider,
            metadata(),
            PacketNonce::from_bytes([1; 24]),
            b"x",
            &mut Entropy(60)
        ),
        Err(CryptoError::SelectorMismatch)
    ));
    let mut bytes = encode_canonical_body(&to.id_body).unwrap();
    bytes.extend_from_slice(&[3, 3, 1, 9]);
    let (body, unknown) =
        decode_canonical_body_preserving_unknown::<ManifestIdBody>(&bytes).unwrap();
    assert!(unknown.is_some());
    to.manifest_id = derive_manifest_id(&body).unwrap();
    to.id_body = body;
    assert!(matches!(
        decode_canonical_body::<DeviceManifest>(&encode_canonical_body(&to).unwrap()),
        Err(CanonicalWireError::Unknown(_))
    ));
    assert!(matches!(
        encrypt_mailbox_packet(&sender, &from, &to, metadata(), b"x", &mut Entropy(70)),
        Err(CryptoError::InvalidProtocolBody)
    ));
}
