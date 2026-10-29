//! The real frozen-item ceiling recovers after atomic completion without a restart.

use super::*;

#[test]
fn own_capacity_refusal_leaves_no_material_when_the_surrounding_transaction_commits() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let draft = CompactSend::own_history(
        &fixtures::packet(true),
        DeliveryId::from_bytes([7; 16]),
        1,
        [16; 32],
    )
    .unwrap();
    let write = crate::durable_write(&store.database()).unwrap();
    let mut usage = persistence::usage(&write).unwrap();
    usage.metadata_bytes = MAX_SEND_METADATA_BYTES;
    persistence::save_usage(&write, &usage).unwrap();
    assert!(matches!(
        insert_compact_send_in_write(&write, &draft),
        Err(MailboxError::Capacity(MailboxPool::Metadata))
    ));
    assert_eq!(persistence::usage(&write).unwrap().frozen_items, 0);
    assert_eq!(persistence::usage(&write).unwrap().frozen_bytes, 0);
    write.commit().unwrap();
    assert!(store.mailbox().load_send(draft.key()).unwrap().is_none());
}

#[test]
fn full_frozen_item_pool_releases_on_completion_and_accepts_new_material() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let write = crate::durable_write(&store.database()).unwrap();
    let mut keys = Vec::new();
    for id in 1..=MAX_SEND_FROZEN_ITEMS {
        let mut packet = fixtures::packet(false);
        let mut logical = [0; 16];
        logical[..4].copy_from_slice(&id.to_be_bytes());
        packet.delivery_id = DeliveryId::from_bytes(logical);
        packet.packet_id = hub_core::packet::derive_packet_id(&packet.packet_id_body()).unwrap();
        let draft = CompactSend::packet(
            &packet,
            PacketSendOptions {
                intent_seed: [16; 32],
                receipts_allowed: true,
            },
        )
        .unwrap();
        let row = insert_compact_send_in_write(&write, &draft).unwrap();
        let row = prepare_send_in_write(
            &write,
            draft.key(),
            row.generation,
            &[fixtures::ticket(1, false, 86400)],
        )
        .unwrap();
        let artifact = encode_canonical_body(&packet).unwrap();
        let frozen = materialize_send(
            &row,
            &artifact,
            Some(fixtures::authority(&artifact)),
            2000,
            hub_core::mailbox::copy::Wake::NONE,
        )
        .unwrap();
        freeze_send_in_write(&write, draft.key(), row.generation, &frozen).unwrap();
        keys.push(draft.key());
    }
    write.commit().unwrap();
    assert_eq!(
        store.mailbox().send_pool_usage().unwrap().frozen_items,
        MAX_SEND_FROZEN_ITEMS
    );
    let (extra, row, frozen) = fixtures::frozen(&store, false);
    assert!(matches!(
        store.mailbox().freeze_send(extra, row.generation, &frozen),
        Err(MailboxError::Capacity(MailboxPool::FrozenItems))
    ));
    assert!(
        store
            .mailbox()
            .load_send(extra)
            .unwrap()
            .unwrap()
            .inner
            .is_none()
    );
    let write = crate::durable_write(&store.database()).unwrap();
    for key in keys {
        apply_send_evidence_in_write(
            &write,
            key,
            SendEvidence::Device {
                peer: AccountId::from_bytes([2; 32]),
                device: DeviceId::from_bytes([4; 32]),
                generation: 1,
                read: false,
            },
        )
        .unwrap();
    }
    assert_eq!(persistence::usage(&write).unwrap().frozen_items, 0);
    write.commit().unwrap();
    store
        .mailbox()
        .freeze_send(extra, row.generation, &frozen)
        .unwrap();
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 1);
}

#[test]
fn full_frozen_byte_pool_recovers_in_the_completion_transaction() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let write = crate::durable_write(&store.database()).unwrap();
    let mut first = None;
    let mut blocked = None;
    for id in 1..=400_u32 {
        let mut packet = fixtures::packet(false);
        let mut logical = [0; 16];
        logical[..4].copy_from_slice(&id.to_be_bytes());
        packet.delivery_id = DeliveryId::from_bytes(logical);
        packet.ciphertext = hub_core::bounded::BoundedBytes::new(vec![12; 250_000]).unwrap();
        packet.packet_id = hub_core::packet::derive_packet_id(&packet.packet_id_body()).unwrap();
        let draft = CompactSend::packet(
            &packet,
            PacketSendOptions {
                intent_seed: [16; 32],
                receipts_allowed: true,
            },
        )
        .unwrap();
        let row = insert_compact_send_in_write(&write, &draft).unwrap();
        let row = prepare_send_in_write(
            &write,
            draft.key(),
            row.generation,
            &[fixtures::ticket(1, false, 86400)],
        )
        .unwrap();
        let artifact = encode_canonical_body(&packet).unwrap();
        let frozen = materialize_send(
            &row,
            &artifact,
            Some(fixtures::authority(&artifact)),
            2000,
            hub_core::mailbox::copy::Wake::NONE,
        )
        .unwrap();
        match freeze_send_in_write(&write, draft.key(), row.generation, &frozen) {
            Ok(_) => {
                if first.is_none() {
                    first = Some(draft.key());
                }
            }
            Err(error) => {
                assert!(matches!(
                    error,
                    MailboxError::Capacity(MailboxPool::FrozenBytes)
                ));
                blocked = Some((draft.key(), row, frozen));
                break;
            }
        }
    }
    let usage = persistence::usage(&write).unwrap();
    assert!(usage.frozen_items > 0 && usage.frozen_items < MAX_SEND_FROZEN_ITEMS);
    assert!(usage.frozen_bytes <= MAX_SEND_FROZEN_BYTES);
    let (key, row, frozen) = blocked.unwrap();
    assert!(usage.frozen_bytes + frozen.inner().len() as u64 > MAX_SEND_FROZEN_BYTES);
    apply_send_evidence_in_write(
        &write,
        first.unwrap(),
        SendEvidence::Device {
            peer: AccountId::from_bytes([2; 32]),
            device: DeviceId::from_bytes([4; 32]),
            generation: 1,
            read: false,
        },
    )
    .unwrap();
    freeze_send_in_write(&write, key, row.generation, &frozen).unwrap();
    assert_eq!(
        persistence::usage(&write).unwrap().frozen_items,
        usage.frozen_items
    );
    write.commit().unwrap();
    assert!(
        store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .is_some()
    );
}
