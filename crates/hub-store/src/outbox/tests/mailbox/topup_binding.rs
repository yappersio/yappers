//! Actual held subjects and the current own manifest bind secondary checkpoints.

use super::*;
use crate::mailbox::{
    test_support::{Entropy, Fixture as CurrentFixture, evidence},
    topup::TopUpCandidate,
};
use hub_core::{
    bounded::BoundedBytes,
    dm_history::{
        DM_SIBLING_COPY_CONTENT_TYPE, DecodedDmHistoryEntry, DmHistoryEntry, DmHistoryMessage,
        DmSiblingCopy,
    },
    ids::PacketId,
    mailbox::storage_types::client_send::ClientSendRow,
    wire::{ActivityDirection, PacketNonce, WireVersion},
};

fn frozen(wrong_subject: bool) -> (CurrentFixture, SendKey, ClientSendRow, Vec<u8>) {
    let f = CurrentFixture::new();
    let subject = crate::dm_id_fixtures::bound_id(f.local.account(), 31);
    let packet_id = PacketId::from_bytes([32; 32]);
    let plaintext = hub_core::direct_message::DirectMessage::encode_text(
        "held ordinary history",
        None,
        crate::dm_id_fixtures::fixture_salt(31),
    )
    .unwrap();
    f.store
        .message_archive()
        .admit_copied(
            &f.local.device,
            f.local.account(),
            crate::CopiedArchiveMessage {
                sibling_device_id: f.sibling.device_id(),
                sibling_device_generation: 1,
                peer_account_id: f.peer.account(),
                direction: hub_crypto::LocalMessageDirection::Outgoing,
                delivery_id: subject,
                packet_id,
                created_at_ms: 1000,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &plaintext,
            },
            2000,
            &mut Entropy(40),
        )
        .unwrap();
    let source = f
        .store
        .message_archive()
        .history_page_at(f.local.account(), 0, 1, 1_048_576, 3000)
        .unwrap()
        .entries
        .remove(0)
        .history_seq();
    let body = DmSiblingCopy {
        version: WireVersion::new(),
        entry: DmHistoryEntry::encode(
            source,
            f.peer.account(),
            &DecodedDmHistoryEntry::Message(DmHistoryMessage {
                direction: ActivityDirection::SENT,
                delivery_id: subject,
                packet_id,
                created_at_ms: 1000,
                content_type: ContentType::new(
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                )
                .unwrap(),
                body: BoundedBytes::new(plaintext.to_vec()).unwrap(),
                ext: Default::default(),
            }),
        )
        .unwrap(),
        ext: Default::default(),
    };
    let targets = f
        .local
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .filter(|entry| entry.device_id == f.sibling.device_id())
        .cloned()
        .collect::<Vec<_>>();
    let packet = hub_crypto::encrypt_mailbox_packet_for_devices(
        &f.local.device,
        f.local.manifest(),
        f.local.manifest(),
        &targets,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([41; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 3000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(DM_SIBLING_COPY_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        PacketNonce::from_bytes([42; 24]),
        &encode_canonical_body(&body).unwrap(),
        &mut Entropy(43),
    )
    .unwrap();
    let semantic = if wrong_subject {
        DeliveryId::from_bytes([230; 16])
    } else {
        subject
    };
    let draft = CompactSend::own_history(&packet, semantic, source, [22; 32]).unwrap();
    let key = draft.key();
    let row = f.store.mailbox().insert_compact_send(&draft).unwrap();
    let ticket = crate::mailbox::send_intent::tests::fixtures::ticket;
    let row = f
        .store
        .mailbox()
        .prepare_send(
            key,
            row.generation,
            &[ticket(1, true, 86400), ticket(2, true, 3600)],
        )
        .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let proof = evidence(
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        f.local.manifest(),
        &artifact,
    );
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(hub_core::codec::CanonicalBytes::from_value(&proof).unwrap()),
        3000,
        Wake::NONE,
    )
    .unwrap();
    let row = f
        .store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    (f, key, row, frozen.inner().to_vec())
}

fn candidate(key: SendKey, row: &ClientSendRow) -> TopUpCandidate {
    TopUpCandidate {
        key,
        expected_generation: row.generation,
        semantic_id: row.semantic_id,
        source_revision: row.source_revision,
        target_manifest: row.target_manifest,
        store: StoreId::from_bytes([2; 16]),
        not_after: row.not_after.unwrap(),
        inner_hash: row.inner_hash.unwrap(),
    }
}

pub(super) fn assert_current_held_checkpoint() {
    let (f, key, row, frozen) = frozen(false);
    let changed = f
        .store
        .mailbox()
        .begin_topup(candidate(key, &row), row.target_manifest, 6000)
        .unwrap();
    assert_eq!(changed.soft_pending, 3);
    assert_eq!(changed.not_after, row.not_after);
    assert_eq!(changed.inner_hash, row.inner_hash);
    assert_eq!(
        f.store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .as_deref(),
        Some(frozen.as_slice())
    );
}

#[test]
fn an_existing_wrong_history_subject_cannot_checkpoint_secondary_work() {
    let (f, key, row, frozen) = frozen(true);
    assert!(matches!(
        f.store
            .mailbox()
            .begin_topup(candidate(key, &row), row.target_manifest, 6000),
        Err(MailboxError::StateChanged)
    ));
    let retained = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert!(retained.row == row);
    assert_eq!(retained.inner.as_deref(), Some(frozen.as_slice()));
}

#[test]
fn a_changed_own_manifest_rejects_stale_topup_selection_without_mutating_frozen_work() {
    let (f, key, row, frozen) = frozen(false);
    let extra = DeviceKeyBundle::generate(1, &mut Entropy(110)).unwrap();
    let operation = crate::mailbox::test_support::authorize(
        &f.local.root,
        &extra,
        hub_core::ids::IrohEndpointId::from_bytes([111; 32]),
        f.local.authority.governance_heads().to_vec(),
        2,
    );
    let mut operations = f.local.authority.operations().to_vec();
    operations.push(operation);
    let authority =
        hub_viewbase::ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), authority)
        .unwrap();
    f.store
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .begin_topup(candidate(key, &row), row.target_manifest, 6000),
        Err(MailboxError::StateChanged)
    ));
    let retained = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert!(retained.row == row);
    assert_eq!(retained.inner.as_deref(), Some(frozen.as_slice()));
}
