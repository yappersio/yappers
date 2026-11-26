//! Proof-bearing parked ordinary packets bypass transport dedup only under exact replay CAS.
use super::*;

fn park(f: &Fixture, id: u8) -> (PacketCase, crate::ParkedUnknown) {
    let case = PacketCase::new(
        f,
        id,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "a future decoder now understands this",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    // The initial reader models an older content registry; crypto/addressing is real.
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(f, ReceiveContent::UnknownContent),
            &f.local.device,
            &mut Entropy(id),
        )
        .unwrap();
    f.store.mailbox().commit_receive(prepared).unwrap();
    for server in Fixture::stores() {
        let acks = f
            .store
            .mailbox()
            .pending_acks(f.local.account(), server, 64)
            .unwrap();
        f.store
            .mailbox()
            .acknowledge_entries(f.local.account(), server, &acks)
            .unwrap();
    }
    let row = f
        .store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap()
        .remove(0);
    level(&f.store, &row, 0);
    (case, row)
}
fn level(store: &crate::Store, row: &crate::ParkedUnknown, value: u32) {
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    write
        .open_table(crate::schema::PARKED_UNKNOWN)
        .unwrap()
        .insert(
            row.key.encode().as_slice(),
            crate::parked_unknown::encode_value(value, &row.bytes).as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
}

#[test]
fn known_replay_after_transport_expiry_applies_history_once_without_ack_or_receipt_feedback() {
    let f = Fixture::new();
    let (case, original) = park(&f, 75);
    let page = f
        .store
        .mailbox()
        .cleanup_receive(f.local.account(), 900_000, ReceiveCleanupCursor::default())
        .unwrap();
    let held = f
        .store
        .mailbox()
        .cleanup_receive(f.local.account(), 900_000, page.next.unwrap())
        .unwrap();
    assert_eq!(
        held.removed, 0,
        "parked custody still needs its replay witness"
    );
    assert!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
            .unwrap()
            .messages
            .is_empty()
    );
    let page = f
        .store
        .mailbox()
        .parked_mailbox_page(f.local.account(), hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].exact_bytes(), original.bytes);
    let prepared = f
        .store
        .mailbox()
        .prepare_receive_replay(
            &page.rows[0],
            &f.local.device,
            &[],
            &mut Entropy(175),
            ReceiveContent::DirectMessage,
        )
        .unwrap();
    let result = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(result.new_delivery);
    assert!(!result.receipt_queued);
    assert_eq!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 900_000)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert!(
        f.store
            .mailbox()
            .parked_mailbox_page(f.local.account(), hub_core::FORMAT_LEVEL, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
    for server in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), server, 64)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries
            .len(),
        1
    );
    assert!(matches!(
        f.store
            .mailbox()
            .prepare_receive_replay(
                &page.rows[0],
                &f.local.device,
                &[],
                &mut Entropy(176),
                ReceiveContent::DirectMessage
            )
            .and_then(|prepared| f.store.mailbox().commit_receive(prepared)),
        Err(MailboxError::StateChanged)
    ));
    assert_eq!(result.logical_id, case.packet.delivery_id);
}

#[test]
fn still_unknown_replay_keeps_exact_evidence_and_runs_once_per_format() {
    let f = Fixture::new();
    let (_, original) = park(&f, 76);
    let page = f
        .store
        .mailbox()
        .parked_mailbox_page(f.local.account(), hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_receive_replay(
            &page.rows[0],
            &f.local.device,
            &[],
            &mut Entropy(177),
            ReceiveContent::UnknownContent,
        )
        .unwrap();
    let result = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(!result.new_delivery);
    assert!(!result.receipt_queued);
    let retained = f
        .store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].bytes, original.bytes);
    assert_eq!(retained[0].format_level, hub_core::FORMAT_LEVEL);
    assert!(
        f.store
            .mailbox()
            .parked_mailbox_page(f.local.account(), hub_core::FORMAT_LEVEL, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
    for server in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), server, 64)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn changed_parked_row_rejects_prepared_semantic_replay_without_dropping_evidence() {
    let f = Fixture::new();
    let (_, original) = park(&f, 77);
    let page = f
        .store
        .mailbox()
        .parked_mailbox_page(f.local.account(), hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_receive_replay(
            &page.rows[0],
            &f.local.device,
            &[],
            &mut Entropy(178),
            ReceiveContent::DirectMessage,
        )
        .unwrap();
    level(&f.store, &original, 1);
    assert!(matches!(
        f.store.mailbox().commit_receive(prepared),
        Err(MailboxError::StateChanged)
    ));
    let retained = f
        .store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap();
    assert_eq!(retained[0].bytes, original.bytes);
    assert_eq!(retained[0].format_level, 1);
    assert!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn future_live_control_replay_keeps_proof_without_activating_a_session() {
    let f = Fixture::new();
    let audio = super::categories::audio_offer(&f);
    let case = super::categories::control(
        &f,
        78,
        hub_core::audio::AUDIO_OFFER_CONTENT_TYPE,
        &encode_canonical_body(&audio).unwrap(),
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::UnknownContent),
            &f.local.device,
            &mut Entropy(179),
        )
        .unwrap();
    f.store.mailbox().commit_receive(prepared).unwrap();
    let original = f
        .store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap()
        .remove(0);
    level(&f.store, &original, 0);
    let page = f
        .store
        .mailbox()
        .parked_mailbox_page(f.local.account(), hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_receive_replay(
            &page.rows[0],
            &f.local.device,
            &[],
            &mut Entropy(180),
            ReceiveContent::OtherKnown,
        )
        .unwrap();
    let result = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(!result.new_delivery);
    assert!(!result.receipt_queued);
    assert!(
        f.store
            .audio_sessions()
            .get(f.local.account(), audio.context.session_id)
            .unwrap()
            .is_none()
    );
    let held = f
        .store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap();
    assert_eq!(held[0].bytes, original.bytes);
    assert!(
        f.store
            .mailbox()
            .parked_mailbox_page(f.local.account(), hub_core::FORMAT_LEVEL, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
}
