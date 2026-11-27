//! Live private-inbox durability lets later Pending copies ACK without downloading a body.
#![allow(clippy::panic)]

use super::*;
use crate::mailbox::{
    inbox_state::live::note_live_held_in_write, test_support::install_receive_grants,
};
use hub_crypto::mailbox::{AuthenticatedArtifact, MailboxSecret, copy_id, verify_packet_artifact};
use redb::ReadableDatabase;

fn opened(f: &Fixture, case: &PacketCase) -> hub_crypto::VerifiedPacket {
    let proof = case.inner.authority().unwrap().decode().unwrap();
    let artifact = verify_packet_artifact(
        &proof,
        case.inner.artifact(),
        f.peer.account(),
        f.local.account(),
        |_, _| false,
    )
    .unwrap();
    let AuthenticatedArtifact::Known(artifact) = artifact else {
        panic!("fixture artifact must be known")
    };
    hub_crypto::decrypt_verified_mailbox_packet(&f.local.device, f.local.account(), &artifact, 2000)
        .unwrap()
}
fn commit(f: &Fixture, case: &PacketCase, now: u64, finish: bool) -> bool {
    let verified = opened(f, case);
    let prepared = f
        .store
        .mailbox()
        .prepare_live_held(&verified, &f.local.device, now)
        .unwrap()
        .unwrap();
    let effect = crate::message_archive::prepare_direct_message(
        &f.store,
        &f.local.device,
        f.local.account(),
        hub_crypto::LocalMessageDirection::Incoming,
        verified.envelope(),
        verified.plaintext(),
        2000,
        &mut Entropy(120),
    )
    .unwrap();
    let sequence = f.store.inbox().next_receipt_sequence(&verified).unwrap();
    let receipt =
        hub_crypto::local_mailbox_receipt(&f.local.device, &verified, sequence, now).unwrap();
    let write = crate::durable_write(&f.store.database()).unwrap();
    f.store
        .inbox()
        .receive_with_kind_effect_in_write(
            &write,
            &verified,
            |_| Ok(receipt),
            |_, _| Ok(()),
            |tx, kind, ()| {
                if kind == crate::InboxReceiveKind::NewDelivery {
                    crate::message_archive::apply_prepared_direct_message_in_write(tx, &effect)?;
                }
                Ok(())
            },
        )
        .unwrap();
    let noted = note_live_held_in_write(&f.store, &write, &prepared, &verified).unwrap();
    if finish {
        write.commit().unwrap();
    }
    noted
}

#[test]
fn live_received_packets_are_known_at_both_stores_without_a_get_or_early_ack() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let case = PacketCase::new(
        &f,
        109,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "live first",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    assert!(commit(&f, &case, 2000, true));
    let secret = MailboxSecret::from_bytes([37; 32].into());
    for store in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), store, 64)
                .unwrap()
                .is_empty()
        );
        let id = copy_id(
            &secret.copy_key(store, f.peer.account()).unwrap(),
            store,
            case.packet.delivery_id.as_bytes(),
            1,
            InnerKind::PACKET.code(),
        )
        .unwrap();
        let plan = f
            .store
            .mailbox()
            .plan_receive(f.local.account(), store, &[id])
            .unwrap();
        assert!(plan.missing.is_empty());
        assert_eq!(plan.acknowledgements.len(), 1);
        assert_eq!(
            plan.acknowledgements[0].decode().unwrap().disposition,
            AckDisposition::STORED
        );
    }
    assert!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
}

#[test]
fn live_identity_and_ack_rows_roll_back_with_the_inbox_and_history_effect() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let case = PacketCase::new(
        &f,
        110,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "atomic live",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    assert!(commit(&f, &case, 2000, false));
    assert!(
        f.store
            .inbox()
            .lookup_receipt(case.packet.packet_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 0);
    let key = held_key(
        f.local.account(),
        &identity(
            f.local.account(),
            f.peer.account(),
            case.packet.delivery_id,
            1,
            InnerKind::PACKET,
        ),
    );
    assert!(
        f.store
            .database()
            .begin_read()
            .unwrap()
            .open_table(crate::mailbox::schema::MAILBOX_RECEIVE_IDENTITIES)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_live_commit_racing_an_already_selected_get_requeues_ack_without_a_second_receipt() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let mut case = PacketCase::new(
        &f,
        113,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "live won the race",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    assert!(commit(&f, &case, 2000, true));
    let secret = MailboxSecret::from_bytes([37; 32].into());
    case.keys = Fixture::stores()
        .into_iter()
        .map(|store| {
            CopyIdentityKey::new(
                store,
                secret
                    .grant_id(
                        store,
                        f.local
                            .mnemonic
                            .derive_mailbox_root(store)
                            .unwrap()
                            .allocation(),
                        f.peer.account(),
                    )
                    .unwrap(),
                secret.copy_key(store, f.peer.account()).unwrap(),
            )
        })
        .collect();
    let source = Fixture::stores()[0];
    case.header.copy_id = copy_id(
        &secret.copy_key(source, f.peer.account()).unwrap(),
        source,
        case.packet.delivery_id.as_bytes(),
        1,
        InnerKind::PACKET.code(),
    )
    .unwrap();
    case.header.grant_id = secret
        .grant_id(
            source,
            f.local
                .mnemonic
                .derive_mailbox_root(source)
                .unwrap()
                .allocation(),
            f.peer.account(),
        )
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(121),
        )
        .unwrap();
    let result = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(!result.new_delivery);
    assert!(!result.receipt_queued);
    assert_eq!(
        f.store
            .mailbox()
            .pending_acks(f.local.account(), source, 64)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn duplicate_live_admission_keeps_the_original_index_horizon_and_full_metadata_does_not_fail_live_receive()
 {
    let f = Fixture::new();
    install_receive_grants(&f);
    let case = PacketCase::new(
        &f,
        111,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "live duplicates",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    assert!(commit(&f, &case, 2000, true));
    let key = held_key(
        f.local.account(),
        &identity(
            f.local.account(),
            f.peer.account(),
            case.packet.delivery_id,
            1,
            InnerKind::PACKET,
        ),
    );
    let read = f.store.database().begin_read().unwrap();
    let before = read
        .open_table(crate::mailbox::schema::MAILBOX_RECEIVE_IDENTITIES)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .unwrap()
        .value()
        .to_vec();
    assert!(commit(&f, &case, 3000, true));
    let read = f.store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(crate::mailbox::schema::MAILBOX_RECEIVE_IDENTITIES)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        before
    );
    let write = crate::durable_write(&f.store.database()).unwrap();
    write
        .open_table(crate::mailbox::schema::MAILBOX_RECEIVE_USAGE)
        .unwrap()
        .insert(
            storage::RECEIVE.key,
            encode_canonical_body(
                &hub_core::mailbox::storage_types::client_receive::ClientReceiveUsage {
                    rows: storage::RECEIVE.rows,
                    bytes: storage::RECEIVE.bytes,
                    ext: Default::default(),
                },
            )
            .unwrap()
            .as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    let source = Fixture::stores()[0];
    let secret = MailboxSecret::from_bytes([37; 32].into());
    let known = copy_id(
        &secret.copy_key(source, f.peer.account()).unwrap(),
        source,
        case.packet.delivery_id.as_bytes(),
        1,
        InnerKind::PACKET.code(),
    )
    .unwrap();
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), source, &[known])
        .unwrap();
    assert!(plan.missing.is_empty());
    assert_eq!(plan.acknowledgements.len(), 1);
    let next = PacketCase::new(
        &f,
        112,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "still live",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    assert!(!commit(&f, &next, 3000, true));
    assert!(
        f.store
            .inbox()
            .lookup_receipt(next.packet.packet_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 2);
}

/// A peer's byte share that is full but whose row count is not declines the live held row in
/// the pre-check instead of letting the commit fail capacity after the receipt is built.
#[test]
fn live_precheck_respects_the_peers_byte_share() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let (limit, _) = storage::peer_share(f.local.account(), f.peer.account());
    f.store
        .mailbox()
        .set_peer_share_for_test(f.local.account(), f.peer.account(), 0, limit.bytes);
    let case = PacketCase::new(
        &f,
        116,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "over the bytes",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    assert!(!commit(&f, &case, 2000, true));
}

/// Nit: the live capacity pre-check charges the held row with the peer-share flag the commit
/// adds, so a pool that lacks the flagged row's last bytes declines instead of failing later.
#[test]
fn live_precheck_charges_the_persisted_peer_share_row() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let first = PacketCase::new(
        &f,
        114,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "first live",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    assert!(commit(&f, &first, 2000, true));
    let key = held_key(
        f.local.account(),
        &identity(
            f.local.account(),
            f.peer.account(),
            first.packet.delivery_id,
            1,
            InnerKind::PACKET,
        ),
    );
    let value_len = f
        .store
        .database()
        .begin_read()
        .unwrap()
        .open_table(crate::mailbox::schema::MAILBOX_RECEIVE_IDENTITIES)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .unwrap()
        .value()
        .len();
    let flagged = u64::try_from(key.len() + value_len).unwrap();
    let write = crate::durable_write(&f.store.database()).unwrap();
    write
        .open_table(crate::mailbox::schema::MAILBOX_RECEIVE_USAGE)
        .unwrap()
        .insert(
            storage::RECEIVE.key,
            encode_canonical_body(
                &hub_core::mailbox::storage_types::client_receive::ClientReceiveUsage {
                    rows: 0,
                    bytes: storage::RECEIVE.bytes - flagged + 1,
                    ext: Default::default(),
                },
            )
            .unwrap()
            .as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    let second = PacketCase::new(
        &f,
        115,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "second live",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    // Without the flag the pre-check would pass with one byte to spare and the commit would
    // then overflow; the live write must decline instead of failing the receive.
    assert!(!commit(&f, &second, 3000, true));
}
