//! Non-archive control work shares the real outbox commit without fabricating message history.
use super::*;
use crate::mailbox::test_support::{Entropy, Fixture};
use hub_core::{
    packet::PacketEnvelope,
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_crypto::PacketMetadata;

fn sender(f: &Fixture) -> crate::SenderSelector {
    crate::SenderSelector {
        account_id: f.local.account(),
        device_id: f.local.device.device_id(),
        device_generation: f.local.device.generation(),
    }
}
fn options() -> PacketSendOptions {
    PacketSendOptions {
        intent_seed: [19; 32],
        receipts_allowed: true,
    }
}
fn build(
    f: &Fixture,
    allocation: crate::OutboxAllocation,
    entropy: &mut Entropy,
    archive: bool,
) -> (PacketEnvelope, Vec<u8>) {
    let content = if archive {
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE
    } else {
        hub_core::restore_locator::RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE
    };
    let body = if archive {
        hub_core::direct_message::DirectMessage::encode_text(
            "control source",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap()
    } else {
        b"control source".to_vec()
    };
    let packet = hub_crypto::encrypt_packet_with_nonce(
        &f.local.device,
        f.local.manifest(),
        f.peer.manifest(),
        PacketMetadata {
            delivery_id: allocation.delivery_id,
            delivery_revision: allocation.delivery_revision,
            packet_seq: allocation.packet_seq,
            created_at_ms: 1000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(content.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        allocation.nonce,
        &body,
        entropy,
    )
    .unwrap();
    let source = hub_crypto::seal_outbox_payload(
        &f.local.device,
        f.local.account(),
        allocation.delivery_id,
        &body,
        entropy,
    )
    .unwrap()
    .encode()
    .unwrap();
    (packet, source)
}
fn control(f: &Fixture, remove_contact: bool) -> MailboxResult<crate::OutboxDelivery> {
    let frontier = f.store.governance().frontier(f.local.account()).unwrap();
    f.store.mailbox().author_and_enqueue_packet(
        sender(f),
        f.peer.account(),
        &frontier,
        options(),
        &mut Entropy(100),
        |allocation, entropy| {
            let result = build(f, allocation, entropy, false);
            if remove_contact {
                f.remove_peer_acceptance();
            }
            Ok(result)
        },
    )
}

#[test]
fn control_packet_and_compact_intent_commit_without_a_history_record() {
    let f = Fixture::new();
    let delivery = control(&f, false).unwrap();
    let key = SendKey {
        account: f.local.account(),
        logical_id: delivery.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    assert!(
        f.store
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap()
            .is_some()
    );
    let intent = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(intent.row.intent_seed, options().intent_seed);
    assert!(intent.inner.is_none());
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 0);
}

#[test]
fn late_contact_removal_rolls_back_both_control_outbox_and_mailbox_work() {
    let f = Fixture::new();
    assert!(matches!(control(&f, true), Err(MailboxError::Outbox(error))
        if matches!(*error, crate::OutboxStoreError::ContactNotAccepted)));
    assert!(
        f.store
            .outbox()
            .pending_account_page(f.local.account(), None, 64)
            .unwrap()
            .0
            .is_empty()
    );
    assert!(
        f.store
            .mailbox()
            .due_sends(f.local.account(), 1000, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 0);
}

#[test]
fn exhausted_metadata_allowance_keeps_control_live_only() {
    let f = Fixture::new();
    let tx = crate::durable_write(&f.store.database()).unwrap();
    let mut usage = persistence::usage(&tx).unwrap();
    usage.metadata_bytes = MAX_SEND_METADATA_BYTES;
    persistence::save_usage(&tx, &usage).unwrap();
    tx.commit().unwrap();
    let delivery = control(&f, false).unwrap();
    let key = SendKey {
        account: f.local.account(),
        logical_id: delivery.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    assert!(
        f.store
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        f.store.mailbox().send_availability(key).unwrap(),
        SendAvailability::LiveOnly
    );
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 0);
}

#[test]
fn archived_effect_still_commits_history_and_compact_intent_together() {
    let f = Fixture::new();
    let frontier = f.store.governance().frontier(f.local.account()).unwrap();
    let delivery = f
        .store
        .mailbox()
        .author_and_enqueue(
            AuthoredPacket {
                sender: sender(&f),
                peer: f.peer.account(),
                expected_frontier: &frontier,
                local_device: &f.local.device,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                plaintext: &hub_core::direct_message::DirectMessage::encode_text(
                    "control source",
                    None,
                    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                )
                .unwrap(),
                admitted_at_ms: 1000,
                completes: None,
                carry_to_siblings: false,
                owed_poll: None,
                mailbox: options(),
            },
            &mut Entropy(100),
            |allocation, entropy| Ok(build(&f, allocation, entropy, true)),
        )
        .unwrap();
    let key = SendKey {
        account: f.local.account(),
        logical_id: delivery.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    assert!(f.store.mailbox().load_send(key).unwrap().is_some());
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 1);
}
