#[path = "support/source.rs"]
mod source_support;

use hub_core::{
    governance::DocumentIdBody,
    ids::{DocumentId, GovernanceOpId, ScopeId},
    wire::{DocumentKind, WireVersion},
};
use hub_store::{
    DocumentDescriptor, DocumentStoreError, SourceAppendOutcome, SourceStoreError, Store,
};
use source_support::LocalSourceAuthor;

#[test]
fn exact_source_retry_is_idempotent_even_after_head_advances() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let author = LocalSourceAuthor::new(4);
    let first = author.operation(1, None, 1);
    let first_head = store.local_sources().append(&first, None).unwrap();
    let second = author.operation(2, Some(first_head.operation_id), 2);
    store
        .local_sources()
        .append(&second, Some(first_head))
        .unwrap();

    assert_eq!(
        store
            .local_sources()
            .append_idempotent(&first, None)
            .unwrap(),
        SourceAppendOutcome::AlreadyPresent(first_head)
    );
    let conflicting = author.operation(1, None, 9);
    assert!(matches!(
        store.local_sources().append_idempotent(&conflicting, None),
        Err(SourceStoreError::DuplicateOperation)
    ));
}

#[test]
fn failed_new_document_validation_rolls_back_source_append() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let author = LocalSourceAuthor::new(5);
    let operation = author.operation(1, None, 1);
    let descriptor = DocumentDescriptor {
        account_id: author.account_id(),
        id_body: DocumentIdBody {
            version: WireVersion::new(),
            scope_id: ScopeId::from_bytes([2; 32]),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        },
        document_id: DocumentId::from_bytes([3; 32]),
    };

    assert!(matches!(
        store.local_sources().append_with_new_document(
            &operation,
            None,
            &descriptor,
            &[],
            b"opaque-document",
        ),
        Err(SourceStoreError::Document(
            DocumentStoreError::InvalidDescriptor
        ))
    ));
    assert!(
        store
            .local_sources()
            .head(author.selector())
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .documents()
            .get(author.account_id(), descriptor.document_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn governance_frontier_change_blocks_source_append() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let author = LocalSourceAuthor::new(6);
    let operation = author.operation(1, None, 1);

    assert!(matches!(
        store
            .local_sources()
            .append_idempotent_at_governance_frontier(
                &operation,
                None,
                &[GovernanceOpId::from_bytes([9; 32])],
            ),
        Err(SourceStoreError::Governance(_))
    ));
    assert!(
        store
            .local_sources()
            .head(author.selector())
            .unwrap()
            .is_none()
    );
}
