//! Exact source log sequence, author exclusion and atomic history/material rollback use real redb.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::mailbox::test_support::{Entropy, Fixture, evidence, owner_image, owner_service};
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    dm_history::{DecodedDmHistoryEntry, DmHistoryEntry, DmHistoryMessage, DmSiblingCopy},
    wire::{ActivityDirection, ContentType, PacketNonce, WireVersion},
};
use hub_crypto::{LocalMessageDirection, PacketMetadata};
mod pending;

struct Composer<'a>(&'a DeviceKeyBundle);
impl OwnHistoryComposer for Composer<'_> {
    fn compose(
        &self,
        manifest: &DeviceManifest,
        intent: &DmSiblingCarrierIntent,
        entry: &MessageArchiveHistoryEntry,
    ) -> MailboxResult<ComposedOwnCarrier> {
        let entry = match entry {
            MessageArchiveHistoryEntry::Read {
                history_seq,
                peer_account_id,
                through_created_at_ms,
            } => DmHistoryEntry::encode(
                *history_seq,
                *peer_account_id,
                &DecodedDmHistoryEntry::Read(hub_core::dm_history::DmHistoryRead {
                    through_created_at_ms: *through_created_at_ms,
                    ext: Default::default(),
                }),
            )?,
            MessageArchiveHistoryEntry::Message {
                history_seq,
                message,
            } => {
                let binding = message
                    .binding(self.0)
                    .map_err(|_| MailboxError::InvalidInput("fixture binding"))?;
                let body = hub_crypto::open_local_message_body(self.0, &binding, message.sealed())
                    .map_err(|_| MailboxError::InvalidInput("fixture opening"))?;
                DmHistoryEntry::encode(
                    *history_seq,
                    message.peer_account_id(),
                    &DecodedDmHistoryEntry::Message(DmHistoryMessage {
                        direction: ActivityDirection::SENT,
                        delivery_id: message.delivery_id(),
                        packet_id: message.packet_id(),
                        created_at_ms: message.created_at_ms(),
                        content_type: ContentType::new(
                            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                        )
                        .unwrap(),
                        body: BoundedBytes::new(body).unwrap(),
                        ext: Default::default(),
                    }),
                )?
            }
            _ => panic!("fixture kind"),
        };
        let payload = encode_canonical_body(&DmSiblingCopy {
            version: WireVersion::new(),
            entry,
            ext: Default::default(),
        })?;
        let targets = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .filter(|entry| entry.device_id != self.0.device_id())
            .cloned()
            .collect::<Vec<_>>();
        let packet = hub_crypto::encrypt_mailbox_packet_for_devices(
            self.0,
            manifest,
            manifest,
            &targets,
            metadata(
                intent.delivery_id,
                intent.revision,
                intent.created_at_ms,
                DM_SIBLING_COPY_CONTENT_TYPE,
            ),
            PacketNonce::from_bytes([77; 24]),
            &payload,
            &mut Entropy(99),
        )?;
        Ok(ComposedOwnCarrier {
            packet,
            intent_seed: [88; 32],
        })
    }
}
fn metadata(
    delivery_id: hub_core::ids::DeliveryId,
    revision: u32,
    created_at_ms: u64,
    content: &str,
) -> PacketMetadata {
    PacketMetadata {
        delivery_id,
        delivery_revision: revision,
        packet_seq: u64::from(revision),
        created_at_ms,
        expires_at_ms: None,
        kind: PacketKind::GENERIC,
        content_type: ContentType::new(content.to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
    }
}
fn fixture() -> Fixture {
    let f = Fixture::new();
    let image = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner_image(&f, 1, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
    f
}
fn stage(f: &Fixture, commit: bool) -> SendKey {
    let composer = Composer(&f.local.device);
    let author = f
        .store
        .mailbox()
        .prepare_own_history_author(&f.local.device, &composer)
        .unwrap()
        .unwrap();
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.local.device,
        f.local.manifest(),
        f.peer.manifest(),
        metadata(
            crate::dm_id_fixtures::bound_id(f.local.account(), 61),
            1,
            1000,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        ),
        &hub_core::direct_message::DirectMessage::encode_text(
            "source history",
            None,
            crate::dm_id_fixtures::fixture_salt(61),
        )
        .unwrap(),
        &mut Entropy(60),
    )
    .unwrap();
    let prepared = crate::message_archive::prepare_direct_message(
        &f.store,
        &f.local.device,
        f.local.account(),
        LocalMessageDirection::Outgoing,
        &packet,
        &hub_core::direct_message::DirectMessage::encode_text(
            "source history",
            None,
            crate::dm_id_fixtures::fixture_salt(61),
        )
        .unwrap(),
        1000,
        &mut Entropy(65),
    )
    .unwrap();
    let write = crate::durable_write(&f.store.database()).unwrap();
    let mark = crate::message_archive::carrier_mark_in_write(&write).unwrap();
    crate::message_archive::apply_prepared_direct_message_in_write(&write, &prepared).unwrap();
    assert!(crate::message_archive::note_carrier_in_write(&write, mark, &prepared, 1000).unwrap());
    assert!(stage_own_history_in_write(&f.store, &write, &author, &prepared).unwrap());
    let table = write.open_table(schema::MAILBOX_SEND_META).unwrap();
    let (_, raw) = table.iter().unwrap().next().unwrap().unwrap();
    let row: ClientSendRow = decode_canonical_body(raw.value()).unwrap();
    let key = SendKey::of(&row);
    assert_eq!(row.kind, InnerKind::OWN_HISTORY);
    assert_eq!(row.source_revision, 1);
    let artifact = write
        .open_table(schema::MAILBOX_SEND_ARTIFACT)
        .unwrap()
        .get(key.encode().as_slice())
        .unwrap()
        .unwrap()
        .value()
        .to_vec();
    let own: PacketEnvelope = decode_canonical_body(&artifact).unwrap();
    assert!(
        own.recipient_key_slots
            .as_slice()
            .iter()
            .all(|slot| slot.target_device != f.local.device.device_id())
    );
    assert_eq!(own.recipient_key_slots.len(), 1);
    let proof = evidence(
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        f.local.manifest(),
        &artifact,
    );
    let verified = hub_crypto::mailbox::verify_packet_artifact(
        &proof,
        &artifact,
        f.local.account(),
        f.local.account(),
        |_, _| false,
    )
    .unwrap();
    let hub_crypto::mailbox::AuthenticatedArtifact::Known(verified) = verified else {
        panic!("known fixture")
    };
    let opened =
        hub_crypto::decrypt_verified_mailbox_packet(&f.sibling, f.local.account(), &verified, 2000)
            .unwrap();
    let body: DmSiblingCopy = decode_canonical_body(opened.plaintext()).unwrap();
    assert_eq!(body.entry.seq, row.source_revision);
    drop(raw);
    drop(table);
    if commit {
        write.commit().unwrap();
    }
    key
}

#[test]
fn carrier_is_sealed_once_in_the_source_history_commit_with_the_actual_log_sequence() {
    let f = fixture();
    let key = stage(&f, true);
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 1);
    let first = f
        .store
        .mailbox()
        .load_send(key)
        .unwrap()
        .unwrap()
        .artifact
        .unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .artifact
            .unwrap(),
        first
    );
    assert_eq!(f.store.mailbox().send_pool_usage().unwrap().frozen_items, 1);
}
#[test]
fn dropping_the_source_writer_rolls_back_history_and_all_own_material() {
    let f = fixture();
    let key = stage(&f, false);
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 0);
    assert!(f.store.mailbox().load_send(key).unwrap().is_none());
    assert_eq!(f.store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
}

#[test]
fn local_clear_has_no_carrier_and_read_markers_keep_their_source_sequence() {
    let f = fixture();
    stage(&f, true);
    assert!(
        f.store
            .message_archive()
            .clear_conversation_with_outcome_at(f.local.account(), f.peer.account(), 2000)
            .unwrap()
            .1
    );
    let rows = f
        .store
        .mailbox()
        .due_sends(f.local.account(), 2000, None, 64)
        .unwrap()
        .rows;
    assert!(
        rows.iter()
            .all(|row| row.kind != InnerKind::OWN_HISTORY || row.source_revision != 2)
    );
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 1);

    let f = fixture();
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.peer.device,
        f.peer.manifest(),
        f.local.manifest(),
        metadata(
            crate::dm_id_fixtures::bound_id(f.peer.account(), 62),
            1,
            1000,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        ),
        &hub_core::direct_message::DirectMessage::encode_text(
            "incoming",
            None,
            crate::dm_id_fixtures::fixture_salt(62),
        )
        .unwrap(),
        &mut Entropy(60),
    )
    .unwrap();
    let prepared = crate::message_archive::prepare_direct_message(
        &f.store,
        &f.local.device,
        f.local.account(),
        LocalMessageDirection::Incoming,
        &packet,
        &hub_core::direct_message::DirectMessage::encode_text(
            "incoming",
            None,
            crate::dm_id_fixtures::fixture_salt(62),
        )
        .unwrap(),
        1000,
        &mut Entropy(65),
    )
    .unwrap();
    let write = crate::durable_write(&f.store.database()).unwrap();
    crate::message_archive::apply_prepared_direct_message_in_write(&write, &prepared).unwrap();
    write.commit().unwrap();
    let composer = Composer(&f.local.device);
    assert!(
        f.store
            .mailbox()
            .mark_read_with_own_history(
                &f.local.device,
                f.local.account(),
                f.peer.account(),
                1,
                2000,
                &composer
            )
            .unwrap()
            .1
    );
    let rows = f
        .store
        .mailbox()
        .due_sends(f.local.account(), 2000, None, 64)
        .unwrap()
        .rows;
    assert!(
        rows.iter()
            .any(|row| row.kind == InnerKind::OWN_HISTORY && row.source_revision == 2)
    );
    assert_eq!(f.store.message_archive().history_log().unwrap().1, 2);
}
