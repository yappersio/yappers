//! Store-index fixtures only: rows are non-authoritative candidate hints,
//! not fabricated grants or downloads. No mirror producer is started.
use super::*;
use crate::{attachment_refs_key, schema};
use redb::ReadableDatabase;

fn topic(byte: u8) -> RoomScopeId {
    RoomScopeId::from_bytes([byte; 32])
}
fn op(byte: u8) -> RoomOperationId {
    RoomOperationId::from_bytes([byte; 32])
}

fn seed(store: &Store, scope: RoomScopeId, pairs: &[(u8, u8)]) {
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write
            .open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
            .unwrap();
        for (origin, create) in pairs {
            table
                .insert(
                    attachment_refs_key(scope, op(*origin), op(*create)).as_slice(),
                    &[][..],
                )
                .unwrap();
        }
    }
    write.commit().unwrap();
}

#[test]
fn pages_are_bounded_topic_scoped_and_keep_each_reference_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let expected: Vec<_> = (1..=150).map(|byte| (byte, byte)).collect();
    seed(&store, topic(7), &expected);
    seed(&store, topic(6), &[(1, 1)]);
    seed(&store, topic(8), &[(1, 1)]);
    let mut after = None;
    let mut all = Vec::new();
    loop {
        let page = store
            .scoped_attachment_reference_page(topic(7), after, usize::MAX)
            .unwrap();
        assert!(page.candidates.len() <= MAX_SCOPED_ATTACHMENT_REFERENCE_PAGE);
        for candidate in page.candidates {
            all.push((candidate.origin_operation_id, candidate.create_operation_id));
        }
        after = page.resume_after;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(
        all,
        expected
            .into_iter()
            .map(|(a, b)| (op(a), op(b)))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        store
            .scoped_attachment_reference_page(topic(7), after, 64)
            .unwrap()
            .candidates
            .len(),
        0
    );
}

#[test]
fn cursor_resumes_exclusively_even_when_the_last_key_was_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    seed(&store, topic(7), &[(1, 1), (1, 2), (2, 1)]);
    let first = store
        .scoped_attachment_reference_page(topic(7), None, 1)
        .unwrap();
    assert!(first.has_more);
    let cursor = first.resume_after.unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
        .unwrap()
        .remove(attachment_refs_key(topic(7), op(1), op(1)).as_slice())
        .unwrap();
    write.commit().unwrap();
    let next = store
        .scoped_attachment_reference_page(topic(7), Some(cursor), 1)
        .unwrap();
    assert_eq!(
        next.candidates,
        vec![ScopedAttachmentReferenceCandidate {
            origin_operation_id: op(1),
            create_operation_id: op(2),
        }]
    );
}

#[test]
fn encoded_cursor_survives_reopen_but_this_api_persists_no_worker_progress() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    seed(&store, topic(7), &[(1, 1), (2, 2)]);
    let first = store
        .scoped_attachment_reference_page(topic(7), None, 1)
        .unwrap();
    let bytes = first.resume_after.unwrap().encode();
    assert_eq!(bytes.len(), 98);
    assert_eq!(&bytes[..2], &[0, 1]);
    assert_eq!(&bytes[2..34], &[7; 32]);
    assert_eq!(&bytes[34..66], &[1; 32]);
    assert_eq!(&bytes[66..], &[1; 32]);
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    let after = ScopedAttachmentReferenceCursor::decode(&bytes).unwrap();
    let next = store
        .scoped_attachment_reference_page(topic(7), Some(after), 1)
        .unwrap();
    assert_eq!(next.candidates[0].origin_operation_id, op(2));
    assert!(!next.has_more);
    assert_eq!(
        store.schema_version().unwrap(),
        crate::CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn malformed_and_wrong_topic_cursors_never_scan_or_wrap_another_topic() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    seed(&store, topic(8), &[(1, 1)]);
    let mut bytes = [u8::MAX; 98];
    bytes[..2].copy_from_slice(&1u16.to_be_bytes());
    bytes[2..34].copy_from_slice(topic(7).as_bytes());
    let after = ScopedAttachmentReferenceCursor::decode(&bytes).unwrap();
    let page = store
        .scoped_attachment_reference_page(topic(7), Some(after), 64)
        .unwrap();
    assert!(page.candidates.is_empty());
    assert_eq!(page.resume_after, Some(after));
    assert!(!page.has_more);
    assert!(matches!(
        store.scoped_attachment_reference_page(topic(8), Some(after), 64),
        Err(ScopedAttachmentReferencePageError::InvalidCursor),
    ));
    assert!(ScopedAttachmentReferenceCursor::decode(&bytes[..97]).is_err());
    assert!(ScopedAttachmentReferenceCursor::decode(&[]).is_err());
    bytes[1] = 2;
    assert!(ScopedAttachmentReferenceCursor::decode(&bytes).is_err());
}

#[test]
fn malformed_existing_rows_fail_closed_and_are_not_repaired_or_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let key = attachment_refs_key(topic(7), op(1), op(1));
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
        .unwrap()
        .insert(key.as_slice(), &[1][..])
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.scoped_attachment_reference_page(topic(7), None, 1),
        Err(ScopedAttachmentReferencePageError::InvalidRecord),
    ));
    let read = store.database().begin_read().unwrap();
    let table = read
        .open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
        .unwrap();
    assert_eq!(table.get(key.as_slice()).unwrap().unwrap().value(), &[1]);
}

#[test]
fn a_new_earlier_reference_requires_a_fresh_pass_and_zero_limit_stays_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    seed(&store, topic(7), &[(2, 2)]);
    let first = store
        .scoped_attachment_reference_page(topic(7), None, 0)
        .unwrap();
    assert_eq!(first.candidates.len(), 1);
    assert!(!first.has_more);
    seed(&store, topic(7), &[(1, 1)]);
    assert!(
        store
            .scoped_attachment_reference_page(topic(7), first.resume_after, 64)
            .unwrap()
            .candidates
            .is_empty()
    );
    let fresh = store
        .scoped_attachment_reference_page(topic(7), None, 64)
        .unwrap();
    assert_eq!(fresh.candidates[0].origin_operation_id, op(1));
    assert_eq!(fresh.candidates.len(), 2);
}

#[test]
fn malformed_short_and_max_suffix_overlong_topic_rows_cannot_false_complete() {
    for long in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut key = topic(7).as_bytes().to_vec();
        if long {
            key.extend([u8::MAX; 65]);
        }
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
            .unwrap()
            .insert(key.as_slice(), &[][..])
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            store.scoped_attachment_reference_page(topic(7), None, 64),
            Err(ScopedAttachmentReferencePageError::InvalidRecord)
        ));
        let read = store.database().begin_read().unwrap();
        assert!(
            read.open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
                .unwrap()
                .get(key.as_slice())
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn exhausted_valid_cursor_still_reports_a_later_overlong_max_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let mut key = topic(7).as_bytes().to_vec();
    key.extend([u8::MAX; 64]);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
        .unwrap()
        .insert(key.as_slice(), &[][..])
        .unwrap();
    write.commit().unwrap();
    let cursor = store
        .scoped_attachment_reference_page(topic(7), None, 64)
        .unwrap()
        .resume_after
        .unwrap();
    key.push(0);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
        .unwrap()
        .insert(key.as_slice(), &[][..])
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.scoped_attachment_reference_page(topic(7), Some(cursor), 64),
        Err(ScopedAttachmentReferencePageError::InvalidRecord)
    ));
}

#[test]
fn exact_origin_pages_are_bounded_and_reject_another_origin_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let pairs: Vec<_> = (1..=70).map(|n| (4, n)).collect();
    seed(&store, topic(7), &pairs);
    seed(&store, topic(7), &[(5, 1)]);
    seed(&store, topic(8), &[(4, 1)]);
    let first = store
        .scoped_attachment_origin_reference_page(topic(7), op(4), None, usize::MAX)
        .unwrap();
    assert_eq!(first.candidates.len(), 64);
    assert!(first.has_more);
    assert!(
        first
            .candidates
            .iter()
            .all(|candidate| candidate.origin_operation_id == op(4))
    );
    let second = store
        .scoped_attachment_origin_reference_page(topic(7), op(4), first.resume_after, usize::MAX)
        .unwrap();
    assert_eq!(second.candidates.len(), 6);
    assert!(!second.has_more);
    let foreign = store
        .scoped_attachment_origin_reference_page(topic(7), op(5), None, 64)
        .unwrap();
    assert!(matches!(
        store.scoped_attachment_origin_reference_page(topic(7), op(4), foreign.resume_after, 64),
        Err(ScopedAttachmentReferencePageError::InvalidCursor)
    ));
}
#[test]
fn exact_origin_prefix_includes_malformed_short_and_all_ff_overlong_rows() {
    for long in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut key = vec![255; 64];
        if long {
            key.extend_from_slice(&[255; 33]);
        }
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
            .unwrap()
            .insert(key.as_slice(), &[][..])
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            store.scoped_attachment_origin_reference_page(topic(255), op(255), None, 64),
            Err(ScopedAttachmentReferencePageError::InvalidRecord)
        ));
        let read = store.database().begin_read().unwrap();
        let empty: &[u8] = &[];
        assert_eq!(
            read.open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)
                .unwrap()
                .get(key.as_slice())
                .unwrap()
                .unwrap()
                .value(),
            empty
        );
    }
}
