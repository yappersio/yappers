#[path = "support/source.rs"]
mod source_support;

use std::sync::{Arc, Barrier};

use hub_store::{SourceStoreError, Store};
use source_support::LocalSourceAuthor;

#[test]
fn local_source_expected_head_survives_restart_and_rejects_stale_append() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let author = LocalSourceAuthor::new(4);
    let selector = author.selector();
    let first = author.operation(1, None, 10);
    let first_signed = first.operation().clone();
    let first_head = store
        .local_sources()
        .append(&first, None)
        .expect("append first");
    let second = author.operation(2, Some(first_head.operation_id), 11);
    let second_signed = second.operation().clone();
    let second_head = store
        .local_sources()
        .append(&second, Some(first_head))
        .expect("append second");

    let stale = author.operation(2, Some(first_head.operation_id), 12);
    assert!(matches!(
        store.local_sources().append(&stale, Some(first_head)),
        Err(SourceStoreError::HeadConflict {
            expected: Some(expected),
            actual: Some(actual),
        }) if expected == first_head && actual == second_head
    ));
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened.local_sources().head(selector).unwrap(),
        Some(second_head)
    );
    assert_eq!(
        reopened.local_sources().load_chain(selector).unwrap(),
        vec![first_signed, second_signed]
    );
}

#[test]
fn concurrent_same_local_head_allows_exactly_one_append() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(Store::open(Some(temp.path())).expect("store"));
    let author = LocalSourceAuthor::new(4);
    let selector = author.selector();
    let first = author.operation(1, None, 20);
    let head = store.local_sources().append(&first, None).expect("first");
    let barrier = Arc::new(Barrier::new(3));
    let candidates = [
        author.operation(2, Some(head.operation_id), 21),
        author.operation(2, Some(head.operation_id), 22),
    ];
    let handles: Vec<_> = candidates
        .into_iter()
        .map(|candidate| {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                store.local_sources().append(&candidate, Some(head))
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("join"))
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(SourceStoreError::HeadConflict { .. })))
            .count(),
        1
    );
    assert_eq!(store.local_sources().load_chain(selector).unwrap().len(), 2);
}

#[test]
fn mismatched_local_link_does_not_mutate_head() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let author = LocalSourceAuthor::new(4);
    let selector = author.selector();
    let first = author.operation(1, None, 30);
    let first_signed = first.operation().clone();
    let head = store.local_sources().append(&first, None).expect("first");
    let wrong = author.operation(3, Some(head.operation_id), 31);
    assert!(matches!(
        store.local_sources().append(&wrong, Some(head)),
        Err(SourceStoreError::SourceLinkMismatch)
    ));
    assert_eq!(store.local_sources().head(selector).unwrap(), Some(head));
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened.local_sources().load_chain(selector).unwrap(),
        vec![first_signed]
    );
    let valid = author.operation(2, Some(head.operation_id), 32);
    reopened
        .local_sources()
        .append(&valid, Some(head))
        .expect("valid append after aborted transaction");
    assert_eq!(
        reopened.local_sources().load_chain(selector).unwrap().len(),
        2
    );
}

#[test]
fn paged_rebuild_covers_complete_local_chain() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let author = LocalSourceAuthor::new(4);
    let selector = author.selector();
    let first = author.operation(1, None, 40);
    let first_signed = first.operation().clone();
    let head1 = store.local_sources().append(&first, None).unwrap();
    let second = author.operation(2, Some(head1.operation_id), 41);
    let second_signed = second.operation().clone();
    let head2 = store.local_sources().append(&second, Some(head1)).unwrap();
    let third = author.operation(3, Some(head2.operation_id), 42);
    let third_signed = third.operation().clone();
    let head3 = store.local_sources().append(&third, Some(head2)).unwrap();

    let page1 = store.local_sources().load_page(selector, 1, 2).unwrap();
    assert_eq!(page1.operations, vec![first_signed, second_signed]);
    assert_eq!(page1.next_source_seq, Some(3));
    assert_eq!(page1.chain_head, Some(head3));
    let page2 = store
        .local_sources()
        .load_page(selector, page1.next_source_seq.unwrap(), 2)
        .unwrap();
    assert_eq!(page2.operations, vec![third_signed]);
    assert_eq!(page2.next_source_seq, None);
    assert_eq!(page2.chain_head, Some(head3));
}
