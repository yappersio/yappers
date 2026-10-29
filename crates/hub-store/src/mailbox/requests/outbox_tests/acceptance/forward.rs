//! Future even row/destination fields survive the same owned control's revision.
use super::*;
use redb::ReadableTable;

/// Models a later writer's optional metadata without granting any new authority.
pub(super) fn inject(f: &Fixture, key: SendKey) {
    let mut row = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    let mut destinations = row.destinations.as_slice().to_vec();
    let mut bytes = encode_canonical_body(&destinations[0].decode().unwrap()).unwrap();
    bytes.extend_from_slice(&[3, 4, 1, 7]);
    destinations[0] = CanonicalBytes::from_bytes(bytes).unwrap();
    row.destinations = hub_core::bounded::BoundedVec::new(destinations).unwrap();
    let mut bytes = encode_canonical_body(&row).unwrap();
    bytes.extend_from_slice(&[3, 4, 1, 9]);
    let write = crate::durable_write(&f.store.database()).unwrap();
    let mut table = write
        .open_table(crate::mailbox::schema::MAILBOX_SEND_META)
        .unwrap();
    assert!(table.get(key.encode().as_slice()).unwrap().is_some());
    table
        .insert(key.encode().as_slice(), bytes.as_slice())
        .unwrap();
    drop(table);
    write.commit().unwrap();
}
