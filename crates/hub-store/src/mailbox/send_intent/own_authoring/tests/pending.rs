//! Deferred carrier work survives a failed composer and stages once under its original identity.
use super::*;
struct Deferred;
impl OwnHistoryComposer for Deferred {
    fn compose(
        &self,
        _: &DeviceManifest,
        _: &DmSiblingCarrierIntent,
        _: &MessageArchiveHistoryEntry,
    ) -> MailboxResult<ComposedOwnCarrier> {
        Err(MailboxError::InvalidInput("fixture unavailable"))
    }
}
fn source(f: &Fixture) -> DmSiblingCarrierIntent {
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.local.device,
        f.local.manifest(),
        f.peer.manifest(),
        metadata(
            crate::dm_id_fixtures::bound_id(f.local.account(), 225),
            1,
            1000,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        ),
        &hub_core::direct_message::DirectMessage::encode_text(
            "deferred source",
            None,
            crate::dm_id_fixtures::fixture_salt(225),
        )
        .unwrap(),
        &mut Entropy(225),
    )
    .unwrap();
    let prepared = crate::message_archive::prepare_direct_message(
        &f.store,
        &f.local.device,
        f.local.account(),
        LocalMessageDirection::Outgoing,
        &packet,
        &hub_core::direct_message::DirectMessage::encode_text(
            "deferred source",
            None,
            crate::dm_id_fixtures::fixture_salt(225),
        )
        .unwrap(),
        1000,
        &mut Entropy(226),
    )
    .unwrap();
    let write = crate::durable_write(&f.store.database()).unwrap();
    let mark = crate::message_archive::carrier_mark_in_write(&write).unwrap();
    crate::message_archive::apply_prepared_direct_message_in_write(&write, &prepared).unwrap();
    assert!(crate::message_archive::note_carrier_in_write(&write, mark, &prepared, 1000).unwrap());
    write.commit().unwrap();
    f.store
        .message_archive()
        .carrier_intents(f.local.account(), 0, 1)
        .unwrap()[0]
}
#[test]
fn deferred_source_stages_once_and_retires_only_its_exact_subject_revision() {
    let f = fixture();
    let intent = source(&f);
    assert!(
        !f.store
            .mailbox()
            .stage_pending_own_history(&f.local.device, &intent, 2000, &Deferred)
            .unwrap()
    );
    assert_eq!(
        f.store
            .message_archive()
            .carrier_intents(f.local.account(), 0, 1)
            .unwrap(),
        [intent]
    );
    assert!(
        f.store
            .mailbox()
            .stage_pending_own_history(&f.local.device, &intent, 2000, &Composer(&f.local.device))
            .unwrap()
    );
    assert!(
        f.store
            .message_archive()
            .carrier_intents(f.local.account(), 0, 1)
            .unwrap()
            .is_empty()
    );
    let key = SendKey {
        account: f.local.account(),
        logical_id: intent.delivery_id,
        revision: intent.revision,
        kind: InnerKind::OWN_HISTORY,
    };
    let retained = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(retained.row.created_at_ms, intent.created_at_ms);
    assert_eq!(retained.row.source_revision, intent.history_seq);
    let packet: PacketEnvelope =
        decode_canonical_body(retained.artifact.as_ref().unwrap()).unwrap();
    assert_eq!(packet.delivery_id, intent.delivery_id);
    assert_eq!(packet.delivery_revision, intent.revision);
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        f.store
            .mailbox()
            .stage_pending_own_history(&f.local.device, &intent, 3000, &Composer(&f.local.device))
            .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}
#[test]
fn wrong_actor_or_no_longer_current_log_sequence_cannot_stage_a_pending_source() {
    let f = fixture();
    let mut intent = source(&f);
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        f.store
            .mailbox()
            .stage_pending_own_history(&f.sibling, &intent, 2000, &Composer(&f.local.device))
            .is_err()
    );
    intent.history_seq += 1;
    assert!(
        !f.store
            .mailbox()
            .stage_pending_own_history(&f.local.device, &intent, 2000, &Composer(&f.local.device))
            .unwrap()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}
