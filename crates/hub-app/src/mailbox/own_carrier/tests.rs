//! Bounded entropy is consumed once; source-history integration has real-redb tests in hub-store.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::{mailbox::copy::InnerKind, manifest::derive_manifest_id};
use hub_store::mailbox::{
    send_intent::{PacketSendOptions, SendKey},
    test_support::{Entropy, Fixture, evidence, owner_image, owner_service},
};
use std::sync::Arc;
#[test]
fn entropy_exhaustion_is_typed_and_never_reuses_prior_bytes() {
    let mut tape = EntropyTape {
        bytes: Zeroizing::new(vec![1, 2, 3, 4]),
        position: 0,
    };
    let mut first = [0; 3];
    tape.fill(&mut first).unwrap();
    assert_eq!(first, [1, 2, 3]);
    let mut oversized = [0; 2];
    assert!(tape.fill(&mut oversized).is_err());
    let mut last = [0; 1];
    tape.fill(&mut last).unwrap();
    assert_eq!(last, [4]);
    assert!(tape.fill(&mut last).is_err());
}

#[test]
fn current_authoring_adapter_freezes_an_author_excluded_carrier_in_the_original_history_commit() {
    let f = Fixture::new();
    let account = f.local.account();
    let peer = f.peer.account();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(account, owner_image(&f, 1, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let app = crate::HubApp::from_shared_store(Arc::new(f.store));
    let authority = app.current_manifest_authority(account).unwrap();
    let sender = authority.manifest();
    let mut recipient = sender.clone();
    recipient.id_body.account_id = peer;
    recipient.id_body.active_devices = f.peer.manifest().id_body.active_devices.clone();
    recipient.id_body.governance_heads = f.peer.manifest().id_body.governance_heads.clone();
    recipient.manifest_id = derive_manifest_id(&recipient.id_body).unwrap();
    let delivery = author_and_enqueue(
        &app,
        AuthoredPacket {
            sender: hub_store::SenderSelector {
                account_id: account,
                device_id: f.local.device.device_id(),
                device_generation: 1,
            },
            peer,
            expected_frontier: sender.id_body.governance_heads.as_slice(),
            local_device: &f.local.device,
            content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            plaintext: &hub_core::direct_message::DirectMessage::encode_text(
                "adapter source",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            admitted_at_ms: 1000,
            completes: None,
            carry_to_siblings: true,
            owed_poll: None,
            mailbox: PacketSendOptions {
                intent_seed: [9; 32],
                receipts_allowed: true,
            },
        },
        &mut Entropy(100),
        |allocation, entropy| {
            let packet = hub_crypto::encrypt_packet_with_nonce(
                &f.local.device,
                sender,
                &recipient,
                PacketMetadata {
                    delivery_id: allocation.delivery_id,
                    delivery_revision: allocation.delivery_revision,
                    packet_seq: allocation.packet_seq,
                    created_at_ms: 1000,
                    expires_at_ms: None,
                    kind: PacketKind::GENERIC,
                    content_type: ContentType::new(
                        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                    )
                    .unwrap(),
                    schema_version: 1,
                    payload_class: PayloadClass::INLINE,
                },
                allocation.nonce,
                &hub_core::direct_message::DirectMessage::encode_text(
                    "adapter source",
                    None,
                    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                )
                .unwrap(),
                entropy,
            )?;
            Ok((packet, b"sealed source".to_vec()))
        },
    )
    .unwrap();
    assert_eq!(app.store().message_archive().history_log().unwrap().1, 1);
    let rows = app
        .store()
        .mailbox()
        .due_sends(account, 1000, None, 64)
        .unwrap()
        .rows;
    let own = rows
        .iter()
        .find(|row| row.kind == InnerKind::OWN_HISTORY)
        .unwrap();
    assert_eq!(own.source_revision, 1);
    assert_eq!(own.semantic_id, delivery.envelope.delivery_id);
    let stored = app
        .store()
        .mailbox()
        .load_send(SendKey::of(own))
        .unwrap()
        .unwrap();
    let artifact = stored.artifact.unwrap();
    let packet: hub_core::packet::PacketEnvelope =
        hub_core::codec::decode_canonical_body(&artifact).unwrap();
    assert!(
        packet
            .recipient_key_slots
            .as_slice()
            .iter()
            .all(|slot| slot.target_device != f.local.device.device_id())
    );
    assert_ne!(packet.delivery_id, delivery.envelope.delivery_id);
    let proof = evidence(
        account,
        &f.local.device,
        &f.local.certificate,
        f.local.manifest(),
        &artifact,
    );
    let verified =
        hub_crypto::mailbox::verify_packet_artifact(&proof, &artifact, account, account, |_, _| {
            false
        })
        .unwrap();
    let verified = match verified {
        hub_crypto::mailbox::AuthenticatedArtifact::Known(verified) => Some(verified),
        hub_crypto::mailbox::AuthenticatedArtifact::Unknown(_) => None,
    }
    .unwrap();
    let opened =
        hub_crypto::decrypt_verified_mailbox_packet(&f.sibling, account, &verified, 2000).unwrap();
    let copy: DmSiblingCopy = hub_core::codec::decode_canonical_body(opened.plaintext()).unwrap();
    assert_eq!(copy.entry.seq, own.source_revision);
    assert_eq!(
        app.store()
            .mailbox()
            .send_pool_usage()
            .unwrap()
            .frozen_items,
        1
    );
}
