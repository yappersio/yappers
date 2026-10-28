//! Codec-valid outbox fixtures exercise transactions, not remote/root authorization.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox_next::{
        authority::{AuthorityLocator, AuthorityRoute, OfflineAuthority},
        ids::GrantId,
        service::StoreIntroduction,
        ticket::{DeviceCertificate, StoreTicket},
    },
    wire::Ed25519Signature,
};
use hub_store::mailbox_next::send_intent::{PacketSendOptions, materialize_send};

pub(super) fn queued(store: &Store) -> (hub_store::OutboxDelivery, SendKey, CopyId) {
    let delivery = store
        .mailbox()
        .author_and_enqueue_packet(
            sender(),
            recipient(),
            &[],
            PacketSendOptions {
                intent_seed: [110; 32],
                receipts_allowed: true,
            },
            &mut TwoFillEntropy::new(112, 113),
            |allocation, entropy| Ok((build_generic_envelope(allocation, entropy)?, vec![1])),
        )
        .unwrap();
    let packet = &delivery.envelope;
    let key = SendKey {
        account: packet.from_account,
        logical_id: packet.delivery_id,
        revision: packet.delivery_revision,
        kind: InnerKind::PACKET,
    };
    let first = store.mailbox().load_send(key).unwrap().unwrap();
    let tickets = [1, 2]
        .into_iter()
        .map(|id| StoreTicket {
            store_id: StoreId::from_bytes([id; 16]),
            grant_id: GrantId::from_bytes([id; 16]),
            grant_revision: 1,
            write_seed: [4; 32],
            outer_key: hub_crypto::mailbox_next::MailboxRecipientKey::from_ikm([5; 32].into())
                .public_key()
                .into_bytes(),
            epoch: 1,
            copy_key: [6; 32],
            retention_seconds: 86400,
            ext: Default::default(),
        })
        .collect::<Vec<_>>();
    let row = store
        .mailbox()
        .prepare_send(key, first.row.generation, &tickets)
        .unwrap();
    let artifact = encode_canonical_body(packet).unwrap();
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(authority(packet, &artifact)),
        2000,
        Wake::NONE,
    )
    .unwrap();
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let copy = row
        .destinations
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap()
        .header
        .unwrap()
        .decode()
        .unwrap()
        .copy_id;
    (delivery, key, copy)
}
fn authority(packet: &PacketEnvelope, artifact: &[u8]) -> CanonicalBytes<OfflineAuthority, 3896> {
    let zero = Ed25519Signature::from_bytes([0; 64]);
    let intro = StoreIntroduction {
        store_id: primary(),
        endpoint: [7; 32],
        service_key: [8; 32],
        relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
        expires_at: u64::MAX,
        signature: zero,
        ext: Default::default(),
    };
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&intro).unwrap(),
        record_id: [9; 32],
        read_grant: GrantId::from_bytes([10; 16]),
        read_seed: [11; 32],
        ext: Default::default(),
    };
    let locator = AuthorityLocator {
        manifest_id: packet.sender_manifest_id.into_bytes(),
        revision: 1,
        plaintext_hash: [12; 32],
        seal_key: [13; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: Default::default(),
    };
    let certificate = DeviceCertificate {
        device_id: packet.from_device,
        device_generation: packet.from_device_generation,
        signing_key: [14; 32],
        encryption_key: [15; 32],
        pending: false,
        authorization_id: [16; 32],
        root_signature: zero,
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&OfflineAuthority {
        certificate: CanonicalBytes::from_value(&certificate).unwrap(),
        account: CanonicalBytes::from_value(&locator).unwrap(),
        activation: None,
        artifact_hash: *blake3::hash(artifact).as_bytes(),
        signature: zero,
        ext: Default::default(),
    })
    .unwrap()
}
pub(super) fn primary() -> StoreId {
    StoreId::from_bytes([1; 16])
}
pub(super) fn uncertain(store: &Store, key: SendKey) {
    store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::Uncertain {
                store: primary(),
                retry_at_ms: 3000,
            },
        )
        .unwrap();
}
pub(super) fn refresh(
    store: &Store,
    delivery: &hub_store::OutboxDelivery,
) -> hub_store::OutboxDelivery {
    store
        .outbox()
        .refresh_revision(
            delivery.envelope.delivery_id,
            &mut TwoFillEntropy::new(117, 118),
            |allocation, entropy| {
                let mut packet = build_generic_envelope(allocation, entropy)?;
                packet.created_at_ms = delivery.envelope.created_at_ms;
                packet.packet_id = derive_packet_id(&packet.packet_id_body()).unwrap();
                Ok(packet)
            },
        )
        .unwrap()
}
