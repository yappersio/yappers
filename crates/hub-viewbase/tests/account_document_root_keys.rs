use automerge::{AutoCommit, ROOT, transaction::Transactable};
use hub_core::ids::AccountId;
use hub_viewbase::{
    AccountDocumentDescriptor, DocumentError, DocumentLimits, RejectedDocumentOperationReason,
    extract_account_document_history, extract_saved_account_document,
};

#[test]
fn current_account_document_reader_rejects_unknown_dock_folder_keys() {
    for generation in [1, 2] {
        let descriptor = AccountDocumentDescriptor::account_core_generation(
            AccountId::from_bytes([91; 32]),
            generation,
        )
        .unwrap();
        for key in [
            "ui/dock/folders/v1",
            "ui/dock/order/v1",
            "ui/dock/folder-art/v1",
        ] {
            let mut document = AutoCommit::new();
            document.put(ROOT, key, "future folder data").unwrap();
            let extracted = extract_account_document_history(
                &mut document,
                &descriptor,
                DocumentLimits::production(),
            )
            .unwrap();
            assert_eq!(extracted.rejected.len(), 1);
            assert_eq!(
                extracted.rejected[0].reason,
                RejectedDocumentOperationReason::UnknownRootKey
            );
            let saved = document.save();
            assert!(matches!(
                extract_saved_account_document(&descriptor, &saved, DocumentLimits::production()),
                Err(DocumentError::SchemaViolations { count: 1 })
            ));
        }
    }
}
