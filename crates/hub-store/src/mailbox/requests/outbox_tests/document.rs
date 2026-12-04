//! Real redb transactions bind request intent, document, quotas and repair source.
use super::*;
use crate::mailbox::MailboxPool;
use crate::relationship::request_nodes;
use hub_core::{
    mailbox::storage_types::client_control::ClientControlUsage,
    relationship_publication::RelationshipDocumentRecord,
};

fn prepare(
    f: &Fixture,
    request: &RequestPlain,
    recipient: &FriendDiscovery,
) -> super::super::outbox::PreparedRequestIntent {
    f.store
        .mailbox()
        .prepare_request_intent(
            request.clone(),
            recipient,
            1100,
            |_| Some(owner_service().public_key()),
            &mut Entropy(41),
        )
        .unwrap()
}
fn document(f: &Fixture, r: &RequestPlain) -> Option<crate::RelationshipDocumentSnapshot> {
    let read = f.store.database().begin_read().unwrap();
    crate::documents::load_relationship_document_in_read(
        &read,
        &request_nodes::descriptor(r.sender, r.recipient).unwrap(),
    )
    .unwrap()
}

#[test]
fn request_document_and_durable_node_are_atomic_with_intent_and_survive_restart() {
    let (f, r, recipient) = outgoing();
    let before = f.store.relationships().usage(r.sender).unwrap();
    let first = f
        .store
        .mailbox()
        .persist_request_intent(prepare(&f, &r, &recipient))
        .unwrap();
    let descriptor = request_nodes::descriptor(r.sender, r.recipient).unwrap();
    let snapshot = document(&f, &r).unwrap();
    let record = RelationshipDocumentRecord::mailbox_request(&r).unwrap();
    let node = record.event_id.unwrap();
    let retained = f
        .store
        .relationships()
        .requested_node(r.sender, r.recipient, node)
        .unwrap()
        .unwrap();
    assert_eq!(retained.as_bytes(), record.value.as_slice());
    assert!(
        f.store
            .relationships()
            .requested_node(
                r.sender,
                hub_core::ids::AccountId::from_bytes([99; 32]),
                node
            )
            .unwrap()
            .is_none()
    );
    let mut doc =
        hub_viewbase::RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)
            .unwrap();
    assert!(doc.records().unwrap().contains(&record));
    let after = f.store.relationships().usage(r.sender).unwrap();
    assert_eq!(after.event_count, before.event_count + 1);
    assert_eq!(
        after.event_bytes,
        before.event_bytes + record.value.as_slice().len() as u64
    );
    assert!(
        f.store
            .relationships()
            .load_lane(
                r.sender,
                hub_viewbase::RelationshipLaneSelector {
                    event_account: r.sender,
                    peer_account: r.recipient,
                    device_id: f.local.device.device_id(),
                    device_generation: f.local.device.generation(),
                    incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                }
            )
            .unwrap()
            .is_none()
    );
    let repeated = f
        .store
        .mailbox()
        .persist_request_intent(prepare(&f, &r, &recipient))
        .unwrap();
    assert_eq!(repeated.seed, first.seed);
    assert_eq!(f.store.relationships().usage(r.sender).unwrap(), after);
    crate::relationship::audit(&f.store.database()).unwrap();
    let directory = f.directory;
    drop(f.store);
    let reopened = crate::Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .mailbox()
            .request_intent(r.sender, r.request_id)
            .unwrap()
            .unwrap()
            .request
            .as_bytes(),
        first.request.as_bytes()
    );
    let read = reopened.database().begin_read().unwrap();
    let stored = crate::documents::load_relationship_document_in_read(&read, &descriptor)
        .unwrap()
        .unwrap();
    let mut doc =
        hub_viewbase::RelationshipDocument::load(descriptor.id_body, &stored.bytes).unwrap();
    assert!(doc.records().unwrap().contains(&record));
    assert_eq!(reopened.relationships().usage(r.sender).unwrap(), after);
}

#[test]
fn intent_capacity_failure_rolls_back_node_document_reservation_and_usage() {
    let (f, r, recipient) = outgoing();
    let prepared = prepare(&f, &r, &recipient);
    let before = f.store.relationships().usage(r.sender).unwrap();
    let previous_document = document(&f, &r);
    // Inject an exhausted shared control allocator so failure occurs after the
    // document/node writes, at the final intent charge, inside the same writer.
    let prior_usage = {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        let mut table = tx.open_table(schema::MAILBOX_CONTROL).unwrap();
        let old = table
            .get(b"usage".as_slice())
            .unwrap()
            .map(|v| v.value().to_vec())
            .unwrap();
        let mut usage: ClientControlUsage = decode_canonical_body(&old).unwrap();
        usage.rows = 400_000;
        table
            .insert(
                b"usage".as_slice(),
                encode_canonical_body(&usage).unwrap().as_slice(),
            )
            .unwrap();
        drop(table);
        tx.commit().unwrap();
        old
    };
    assert!(matches!(
        f.store.mailbox().persist_request_intent(prepared),
        Err(MailboxError::Capacity(MailboxPool::Control))
    ));
    assert!(
        f.store
            .mailbox()
            .request_intent(r.sender, r.request_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(document(&f, &r), previous_document);
    assert_eq!(f.store.relationships().usage(r.sender).unwrap(), before);
    let read = f.store.database().begin_read().unwrap();
    assert!(
        request_nodes::rows::records(
            r.sender,
            r.recipient,
            &read
                .open_table(crate::schema::RELATIONSHIP_REQUEST_NODES)
                .unwrap()
        )
        .unwrap()
        .is_empty()
    );
    drop(read);
    let tx = crate::durable_write(&f.store.database()).unwrap();
    tx.open_table(schema::MAILBOX_CONTROL)
        .unwrap()
        .insert(b"usage".as_slice(), prior_usage.as_slice())
        .unwrap();
    tx.commit().unwrap();
    crate::relationship::audit(&f.store.database()).unwrap();
}

#[test]
fn request_node_repairs_an_unloadable_document_from_exact_signed_durable_rows() {
    let (f, r, recipient) = outgoing();
    f.store
        .mailbox()
        .persist_request_intent(prepare(&f, &r, &recipient))
        .unwrap();
    let snapshot = document(&f, &r).unwrap();
    let descriptor = request_nodes::descriptor(r.sender, r.recipient).unwrap();
    let before = f.store.relationships().usage(r.sender).unwrap();
    let key = [
        r.sender.as_bytes().as_slice(),
        descriptor.document_id.as_bytes().as_slice(),
    ]
    .concat();
    let tx = crate::durable_write(&f.store.database()).unwrap();
    let mut table = tx.open_table(crate::schema::DOCUMENTS).unwrap();
    let mut row = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
    let offset = row.len() - snapshot.bytes.len();
    row.get_mut(offset..).unwrap().fill(0);
    table.insert(key.as_slice(), row.as_slice()).unwrap();
    drop(table);
    tx.commit().unwrap();
    crate::relationship::rebuild_derived(&f.store).unwrap();
    crate::relationship::audit(&f.store.database()).unwrap();
    let repaired = document(&f, &r).unwrap();
    let mut doc =
        hub_viewbase::RelationshipDocument::load(descriptor.id_body, &repaired.bytes).unwrap();
    assert!(
        doc.records()
            .unwrap()
            .contains(&RelationshipDocumentRecord::mailbox_request(&r).unwrap())
    );
    assert_eq!(f.store.relationships().usage(r.sender).unwrap(), before);
}

#[test]
fn a_new_request_requires_its_current_own_author_manifest_anchor() {
    let (f, mut r, recipient) = outgoing();
    r.ext.author_manifest_id = Some([99; 32]);
    let r = f.local.device.sign_mailbox_request(r).unwrap();
    assert!(matches!(
        f.store.mailbox().prepare_request_intent(
            r.clone(),
            &recipient,
            1100,
            |_| Some(owner_service().public_key()),
            &mut Entropy(42)
        ),
        Err(MailboxError::InvalidInput(_))
    ));
    assert!(document(&f, &r).is_none());
    assert!(
        f.store
            .mailbox()
            .request_intent(r.sender, r.request_id)
            .unwrap()
            .is_none()
    );
}
