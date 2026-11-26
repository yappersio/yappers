//! Real account/packet crypto and redb; scripted transport cannot manufacture app receipts.
use super::*;
use hub_core::{
    mailbox::{copy::Wake, ids::GrantId},
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_crypto::PacketMetadata;
use hub_store::mailbox::{
    send_intent::{CompactSend, PacketSendOptions, materialize_send},
    test_support::{Entropy, Fixture, evidence},
};
/// Creates a real sealed packet, exact immutable Inner and its durable destinations.
pub(crate) fn frozen() -> (Fixture, SendKey) {
    let f = Fixture::new();
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.local.device,
        f.local.manifest(),
        f.peer.manifest(),
        PacketMetadata {
            delivery_id: hub_core::direct_message::dm_delivery_id(f.local.account(), &[121; 16]),
            delivery_revision: 0,
            packet_seq: 121,
            created_at_ms: 3000,
            expires_at_ms: Some(500_000),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &hub_core::direct_message::DirectMessage::encode_text(
            "exact send completion",
            None,
            [121; 16],
        )
        .unwrap(),
        &mut Entropy(121),
    )
    .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let compact = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [122; 32],
            receipts_allowed: true,
        },
    )
    .unwrap();
    let row = f.store.mailbox().insert_compact_send(&compact).unwrap();
    let tickets = Fixture::stores()
        .into_iter()
        .map(|store_id| StoreTicket {
            store_id,
            grant_id: GrantId::from_bytes([3; 16]),
            grant_revision: 1,
            write_seed: [4; 32],
            outer_key: hub_crypto::mailbox::MailboxRecipientKey::from_ikm([5; 32].into())
                .public_key()
                .into_bytes(),
            epoch: 1,
            copy_key: [6; 32],
            retention_seconds: 3600,
            ext: Default::default(),
        })
        .collect::<Vec<_>>();
    let row = f
        .store
        .mailbox()
        .prepare_send(compact.key(), row.generation, &tickets)
        .unwrap();
    let authority = evidence(
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        f.local.manifest(),
        &artifact,
    );
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(CanonicalBytes::from_value(&authority).unwrap()),
        3000,
        Wake::MESSAGE,
    )
    .unwrap();
    f.store
        .mailbox()
        .freeze_send(compact.key(), row.generation, &frozen)
        .unwrap();
    (f, compact.key())
}
/// A no-live-link opportunity with both original authority publications ready.
pub(crate) fn facts(now_ms: u64) -> SendOpportunity {
    SendOpportunity {
        now_ms,
        live_link: false,
        live_started_at_ms: Some(3000),
        authority_ready: 3,
    }
}
pub(super) struct Transport {
    pub(super) ticket: StoreTicket,
    pub(super) calls: std::sync::atomic::AtomicUsize,
    pub(super) stall: bool,
}
impl Transport {
    pub(super) fn new(attempt: &PreparedContactAttempt) -> Self {
        Self {
            ticket: attempt.ticket().clone(),
            calls: Default::default(),
            stall: false,
        }
    }
}
impl ContactTransport for Transport {
    fn ticket(&self) -> &StoreTicket {
        &self.ticket
    }
    async fn put(
        &self,
        _: [u8; 16],
        _: CanonicalBytes<Copy, 278762>,
    ) -> Result<PutReply, ClientError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.stall {
            std::future::pending::<()>().await;
        }
        Ok(PutReply {
            state: PutState::COMMITTED,
            ext: Default::default(),
        })
    }
    async fn status(&self, _: [u8; 16], _: CopyId) -> Result<StatusReply, ClientError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(StatusReply {
            states: hub_core::bounded::BoundedVec::new(vec![StatusState::GONE]).unwrap(),
            ext: Default::default(),
        })
    }
}
