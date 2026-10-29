//! A physically full compact pool cannot abort the existing outbox authoring transaction.

use super::*;

#[test]
fn authoring_succeeds_with_real_metadata_rows_at_capacity() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new(&store);
    let write = crate::durable_write(&store.database()).unwrap();
    let mut filled = 0;
    for id in 1..=50_000_u32 {
        let mut logical = [0; 16];
        logical[..4].copy_from_slice(&id.to_be_bytes());
        let draft = CompactSend::new(
            SendKey {
                account: fixture.local,
                logical_id: DeliveryId::from_bytes(logical),
                revision: 0,
                kind: InnerKind::PACKET,
            },
            fixture.peer,
            DeliveryId::from_bytes(logical),
            1,
            [16; 32],
        )
        .unwrap();
        match crate::mailbox::send_intent::insert_compact_send_in_write(&write, &draft) {
            Ok(_) => filled += 1,
            Err(error) => {
                assert!(matches!(
                    error,
                    MailboxError::Capacity(crate::mailbox::MailboxPool::Metadata)
                ));
                break;
            }
        }
    }
    assert!(filled > 10_000);
    write.commit().unwrap();
    let delivery = fixture.author(&store).unwrap();
    let key = SendKey {
        account: fixture.local,
        logical_id: delivery.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    assert_eq!(
        store.mailbox().send_availability(key).unwrap(),
        crate::mailbox::send_intent::SendAvailability::LiveOnly
    );
    assert!(
        store
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(store.message_archive().history_log().unwrap().1, 1);
}
