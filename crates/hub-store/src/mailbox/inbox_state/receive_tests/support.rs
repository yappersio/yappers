//! Real packet encryption and portable author evidence for atomic receive tests.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    ids::DeliveryId,
    mailbox::{
        copy::{CopyHeader, Inner, InnerKind, SizeClass, Wake},
        inspect::{InspectedInner, inspect_inner},
    },
    packet::PacketEnvelope,
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_crypto::{PacketMetadata, encrypt_mailbox_packet};

pub(super) struct PacketCase {
    pub(super) packet: PacketEnvelope,
    pub(super) header: CopyHeader,
    pub(super) inner: InspectedInner,
    pub(super) keys: Vec<CopyIdentityKey>,
}
pub(super) fn metadata(id: u8, content: &str) -> PacketMetadata {
    PacketMetadata {
        delivery_id: DeliveryId::from_bytes([id; 16]),
        delivery_revision: 1,
        packet_seq: u64::from(id),
        created_at_ms: 1000,
        expires_at_ms: Some(500_000),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new(content.to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
    }
}
/// [`metadata`] whose delivery id `author`'s fixture salt `id` binds (A1).
pub(super) fn bound_metadata(author: AccountId, id: u8, content: &str) -> PacketMetadata {
    let mut metadata = metadata(id, content);
    metadata.delivery_id = crate::dm_id_fixtures::fixture_delivery(author, content, [id; 16]);
    metadata
}
impl PacketCase {
    pub(super) fn new(f: &Fixture, id: u8, content: &str, plaintext: &[u8]) -> Self {
        // A1: a peer's message carries the id its fixture salt binds to the peer.
        let mut metadata = metadata(id, content);
        metadata.delivery_id =
            crate::dm_id_fixtures::fixture_delivery(f.peer.account(), content, [id; 16]);
        let plaintext = crate::dm_id_fixtures::salted(metadata.delivery_id, content, plaintext);
        let packet = encrypt_mailbox_packet(
            &f.peer.device,
            f.peer.manifest(),
            f.local.manifest(),
            metadata,
            &plaintext,
            &mut Entropy(id),
        )
        .unwrap();
        Self::from_packet(f, packet)
    }
    pub(super) fn from_packet(f: &Fixture, packet: PacketEnvelope) -> Self {
        let artifact = encode_canonical_body(&packet).unwrap();
        let proof = evidence(
            f.peer.account(),
            &f.peer.device,
            &f.peer.certificate,
            f.peer.manifest(),
            &artifact,
        );
        Self::with_evidence(packet, artifact, proof)
    }
    pub(super) fn with_evidence(
        packet: PacketEnvelope,
        artifact: Vec<u8>,
        proof: hub_core::mailbox::authority::OfflineAuthority,
    ) -> Self {
        let keys = Fixture::copy_keys(false);
        let source = Fixture::stores()[0];
        let header = CopyHeader {
            copy_id: hub_crypto::mailbox::copy_id(
                &[40; 32],
                source,
                packet.delivery_id.as_bytes(),
                packet.delivery_revision,
                InnerKind::PACKET.code(),
            )
            .unwrap(),
            grant_id: hub_core::mailbox::ids::GrantId::from_bytes([3; 16]),
            epoch: 1,
            not_after: 500_000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_4,
            ext: Default::default(),
        };
        let inner = inspect_inner(
            &encode_canonical_body(&Inner {
                kind: InnerKind::PACKET,
                not_after: header.not_after,
                authority: Some(CanonicalBytes::from_value(&proof).unwrap()),
                artifact: BoundedBytes::new(artifact).unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        )
        .unwrap();
        Self {
            packet,
            header,
            inner,
            keys,
        }
    }
    pub(super) fn input<'a>(&'a self, f: &Fixture, content: ReceiveContent) -> ReceiveInput<'a> {
        ReceiveInput {
            account: f.local.account(),
            peer: f.peer.account(),
            store: Fixture::stores()[0],
            header: &self.header,
            inner: &self.inner,
            copy_keys: &self.keys,
            now_ms: 2000,
            receipt_delay_ms: 5000,
            content,
        }
    }
}
