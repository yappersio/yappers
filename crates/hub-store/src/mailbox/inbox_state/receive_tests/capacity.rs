//! Optional receipt saturation cannot roll back inbox, history or ACK persistence.

use super::*;
use crate::mailbox::test_support::{TestAccount, install_receive_grants};
use crate::mailbox::{inbox_state::storage, receipt_intent::queue_in_write, schema};
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        copy::{Copy, SizeClass},
        ids::CopyId,
        storage_types::client_receive::QuarantineState,
    },
};

#[test]
fn full_receipt_pool_still_commits_visible_message_and_ack_and_expires_owed_rows() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        83,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "received despite optional pressure",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let write = crate::durable_write(&f.store.database()).unwrap();
    let mut filled = 0;
    for id in 1..=storage::RECEIPTS.rows + 1 {
        let mut identity = [0; 16];
        identity[..4].copy_from_slice(&id.to_be_bytes());
        let row = ClientReceiptIntent {
            account: f.local.account(),
            peer: f.peer.account(),
            logical_id: DeliveryId::from_bytes(identity),
            revision: 1,
            receipt_state: ReceiptState::DELIVERED,
            device: f.local.device.device_id(),
            generation: 1,
            not_after: 0,
            source_not_after: 1000,
            not_before_ms: 0,
            state: ReceiptIntentState::OWED,
            batch_id: None,
            ext: Default::default(),
        };
        if !queue_in_write(&write, &row).unwrap() {
            break;
        }
        filled += 1;
    }
    assert!(filled > 4096);
    write.commit().unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(84),
        )
        .unwrap();
    let committed = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(committed.new_delivery);
    assert!(!committed.receipt_queued);
    assert_eq!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        f.store
            .mailbox()
            .pending_acks(f.local.account(), Fixture::stores()[0], 64)
            .unwrap()
            .len(),
        1
    );
    let cleaned = f
        .store
        .mailbox()
        .cleanup_receipt_intents(f.local.account(), 2000, None)
        .unwrap();
    assert_eq!(cleaned.removed, 64);
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(85),
        )
        .unwrap();
    let duplicate = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(!duplicate.new_delivery);
    assert!(!duplicate.receipt_queued);
}

#[test]
fn a_bad_peers_full_quarantine_does_not_prevent_another_contacts_visible_commit() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let server = Fixture::stores()[0];
    let secret = hub_crypto::mailbox::MailboxSecret::from_bytes([37; 32].into());
    let grant = secret
        .grant_id(
            server,
            f.local
                .mnemonic
                .derive_mailbox_root(server)
                .unwrap()
                .allocation(),
            f.peer.account(),
        )
        .unwrap();
    let case = PacketCase::new(
        &f,
        81,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "bad copy template",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    for id in 1..=65_u32 {
        let mut header = case.header.clone();
        let mut copy_id = [0; 32];
        copy_id[..4].copy_from_slice(&id.to_be_bytes());
        header.copy_id = CopyId::from_bytes(copy_id);
        header.grant_id = grant;
        header.size_class = SizeClass::KIB_1;
        let copy = CanonicalBytes::from_value(&Copy {
            header: CanonicalBytes::from_value(&header).unwrap(),
            enc: [4; 32],
            ciphertext: BoundedBytes::new(vec![5; 1024]).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
        f.store
            .mailbox()
            .quarantine_copy(
                f.local.account(),
                server,
                &copy,
                QuarantineState::INTEGRITY_BLOCKED,
                2000,
            )
            .unwrap();
    }
    let other = TestAccount::new(44);
    f.accept_peer_account(&other);
    let packet = hub_crypto::encrypt_mailbox_packet(
        &other.device,
        other.manifest(),
        f.local.manifest(),
        bound_metadata(
            other.account(),
            82,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        ),
        &hub_core::direct_message::DirectMessage::encode_text(
            "another contact still arrives",
            None,
            crate::dm_id_fixtures::fixture_salt(82),
        )
        .unwrap(),
        &mut Entropy(90),
    )
    .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let proof = evidence(
        other.account(),
        &other.device,
        &other.certificate,
        other.manifest(),
        &artifact,
    );
    let case = PacketCase::with_evidence(packet, artifact, proof);
    let mut input = case.input(&f, ReceiveContent::DirectMessage);
    input.peer = other.account();
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(input, &f.local.device, &mut Entropy(91))
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .commit_receive(prepared)
            .unwrap()
            .new_delivery
    );
    assert_eq!(
        f.store
            .message_archive()
            .page_at(f.local.account(), other.account(), None, 64, 2000)
            .unwrap()
            .messages
            .len(),
        1
    );
}

/// MB-3: a tombstone whose ACK cannot be written because the metadata pool is full makes the
/// copy a plain fetch again; it does not abort the whole store's receive plan.
#[test]
fn a_full_receive_pool_falls_back_to_a_plain_fetch_for_a_tombstone() {
    let f = Fixture::new();
    let source = Fixture::stores()[0];
    let id = CopyId::from_bytes([91; 32]);
    let write = crate::durable_write(&f.store.database()).unwrap();
    crate::mailbox::inbox_state::skips::tombstone(
        &write,
        f.local.account(),
        source,
        id,
        AckDisposition::REJECTED,
        [17; 32],
        500_000,
    )
    .unwrap();
    write
        .open_table(schema::MAILBOX_RECEIVE_USAGE)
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
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), source, &[id])
        .unwrap();
    assert_eq!(plan.missing, vec![id]);
    assert!(plan.acknowledgements.is_empty());
}

#[test]
fn blocked_non_dm_content_gets_a_terminal_rejection_without_holder_or_receipt() {
    let f = Fixture::new();
    crate::mailbox::test_support::record_block_interval(
        &f.store,
        f.local.account(),
        f.peer.account(),
        500,
        None,
    )
    .unwrap();
    let case = PacketCase::new(
        &f,
        89,
        "application/vnd.hub.profile.future.v8",
        b"blocked profile",
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::UnknownContent),
            &f.local.device,
            &mut Entropy(92),
        )
        .unwrap();
    let result = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(result.rejected);
    assert!(!result.new_delivery);
    assert!(!result.receipt_queued);
    let plan = f
        .store
        .mailbox()
        .plan_receive(
            f.local.account(),
            Fixture::stores()[0],
            &[case.header.copy_id],
        )
        .unwrap();
    assert!(plan.missing.is_empty());
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().disposition,
        AckDisposition::REJECTED
    );
}
