use hub_app::{
    HubApp,
    sync::{
        AccountDocumentDescriptor, AppendOutcome, DocumentActor, DocumentError, DocumentLimits,
        DocumentRegistry, PublicationError,
    },
};
use hub_core::{
    bounded::BoundedBytes,
    governance::{
        DocumentIdBody, OperationIdBody, ScopeIdBody, SignedOpUnsigned, derive_operation_id,
        derive_scope_id,
    },
    ids::{AccountId, ManifestId},
    wire::{DeviceOperationKind, DocumentKind, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{SourceAppendOutcome, SourceSelector, Store};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 += 1;
        destination.fill(self.0);
        Ok(())
    }
}

fn device() -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut PatternEntropy(0)).unwrap()
}

fn descriptor() -> AccountDocumentDescriptor {
    let account_id = AccountId::from_bytes([7; 32]);
    AccountDocumentDescriptor::new(
        account_id,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        },
    )
    .unwrap()
}

fn other_descriptor() -> AccountDocumentDescriptor {
    let account_id = AccountId::from_bytes([7; 32]);
    AccountDocumentDescriptor::new(
        account_id,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::NOTE,
            partition: 1,
            generation: 1,
        },
    )
    .unwrap()
}

fn operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    source_seq: u64,
    previous_operation_id: Option<hub_core::ids::OperationId>,
) -> hub_core::governance::SignedOp {
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: ManifestId::from_bytes([8; 32]),
        source_seq,
        previous_operation_id,
        created_at_ms: source_seq,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![source_seq as u8]).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn selector(device: &DeviceKeyBundle, descriptor: &AccountDocumentDescriptor) -> SourceSelector {
    SourceSelector {
        account_id: descriptor.account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
    }
}

#[test]
fn local_publish_journals_before_exposing_document_record() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let device = device();
    let descriptor = descriptor();
    let signed = operation(&device, &descriptor, 1, None);
    let local = device.prove_locally_authored(&signed).unwrap();
    let publisher = app.local_documents();

    let outcome = publisher
        .publish(
            &local,
            None,
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(outcome.document_append, AppendOutcome::Inserted);
    assert!(matches!(
        outcome.source_append,
        SourceAppendOutcome::Inserted(_)
    ));
    assert_eq!(outcome.document_revision, 1);
    assert_eq!(
        store
            .local_sources()
            .head(selector(&device, &descriptor))
            .unwrap(),
        Some(outcome.source_head)
    );

    let registry = DocumentRegistry::new(store);
    let mut persisted = registry
        .load_or_create(
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        persisted.document_mut().extract().unwrap().operations,
        vec![signed.clone()]
    );

    let retry = publisher
        .publish(
            &local,
            None,
            descriptor,
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(retry.document_append, AppendOutcome::AlreadyPresent);
    assert!(matches!(
        retry.source_append,
        SourceAppendOutcome::AlreadyPresent(_)
    ));
    assert_eq!(retry.document_revision, 1);
    assert_eq!(retry.source_head, outcome.source_head);
}

#[test]
fn restart_republishes_journaled_operation_exactly_once() {
    let temp = tempfile::tempdir().unwrap();
    let device = device();
    let descriptor = descriptor();
    let signed = operation(&device, &descriptor, 1, None);
    let local = device.prove_locally_authored(&signed).unwrap();
    {
        let store = Store::open(Some(temp.path())).unwrap();
        store.local_sources().append(&local, None).unwrap();
    }

    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let publisher = app.local_documents();
    let first = publisher
        .recover_document_batch(
            selector(&device, &descriptor),
            1,
            64,
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(first.inserted_operations, 1);
    assert_eq!(first.already_present_operations, 0);
    assert_eq!(first.document_revision, Some(1));
    assert_eq!(first.next_source_seq, 2);

    let second = publisher
        .recover_document_batch(
            selector(&device, &descriptor),
            1,
            64,
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(second.inserted_operations, 0);
    assert_eq!(second.already_present_operations, 1);
    assert_eq!(second.document_revision, Some(1));

    let registry = DocumentRegistry::new(store);
    let mut persisted = registry
        .load_or_create(
            descriptor,
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        persisted.document_mut().extract().unwrap().operations,
        vec![signed]
    );
}

#[test]
fn preexisting_exact_record_still_gains_local_journal_proof_without_document_write() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let device = device();
    let descriptor = descriptor();
    let signed = operation(&device, &descriptor, 1, None);
    let registry = DocumentRegistry::new(store);
    let mut replicated = registry
        .load_or_create(
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    replicated.document_mut().append(&signed).unwrap();
    assert_eq!(
        app.local_documents()
            .persist_candidate(&mut replicated)
            .unwrap(),
        1
    );

    let local = device.prove_locally_authored(&signed).unwrap();
    let outcome = app
        .local_documents()
        .publish(
            &local,
            None,
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(outcome.document_append, AppendOutcome::AlreadyPresent);
    assert!(matches!(
        outcome.source_append,
        SourceAppendOutcome::Inserted(_)
    ));
    assert_eq!(outcome.document_revision, 1);
    assert_eq!(
        store
            .local_sources()
            .head(selector(&device, &descriptor))
            .unwrap(),
        Some(outcome.source_head)
    );
}

#[test]
fn descriptor_mismatch_has_no_journal_or_document_side_effect() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let device = device();
    let descriptor = descriptor();
    let wrong_descriptor = other_descriptor();
    let signed = operation(&device, &descriptor, 1, None);
    let local = device.prove_locally_authored(&signed).unwrap();

    assert!(matches!(
        app.local_documents().publish(
            &local,
            None,
            wrong_descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        ),
        Err(PublicationError::Document(
            DocumentError::OperationDescriptorMismatch
        ))
    ));
    assert!(
        store
            .local_sources()
            .head(selector(&device, &descriptor))
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .documents()
            .get(wrong_descriptor.account_id, wrong_descriptor.document_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn failed_source_cas_does_not_leave_a_new_document() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let device = device();
    let first_descriptor = descriptor();
    let first = operation(&device, &first_descriptor, 1, None);
    let first_local = device.prove_locally_authored(&first).unwrap();
    let publisher = app.local_documents();
    let first_outcome = publisher
        .publish(
            &first_local,
            None,
            first_descriptor,
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();

    let new_descriptor = other_descriptor();
    let second = operation(
        &device,
        &new_descriptor,
        2,
        Some(first_outcome.source_head.operation_id),
    );
    let second_local = device.prove_locally_authored(&second).unwrap();
    assert!(matches!(
        publisher.publish(
            &second_local,
            None,
            new_descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        ),
        Err(PublicationError::Source(
            hub_store::SourceStoreError::SourceLinkMismatch
        ))
    ));
    assert!(
        store
            .documents()
            .get(new_descriptor.account_id, new_descriptor.document_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .local_sources()
            .head(selector(&device, &new_descriptor))
            .unwrap(),
        Some(first_outcome.source_head)
    );
}

#[test]
fn recovery_makes_bounded_progress_while_source_head_advances() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let device = device();
    let descriptor = descriptor();
    let mut previous = None;
    let mut source_head = None;
    for source_seq in 1..=70 {
        let signed = operation(&device, &descriptor, source_seq, previous);
        previous = Some(signed.unsigned.operation_id);
        let local = device.prove_locally_authored(&signed).unwrap();
        source_head = Some(store.local_sources().append(&local, source_head).unwrap());
    }

    let publisher = app.local_documents();
    let first = publisher
        .recover_document_batch(
            selector(&device, &descriptor),
            1,
            64,
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(first.scanned_operations, 64);
    assert_eq!(first.inserted_operations, 64);
    assert_eq!(first.next_source_seq, 65);
    assert_eq!(first.document_revision, Some(1));

    let signed = operation(&device, &descriptor, 71, previous);
    let local = device.prove_locally_authored(&signed).unwrap();
    store.local_sources().append(&local, source_head).unwrap();

    let second = publisher
        .recover_document_batch(
            selector(&device, &descriptor),
            first.next_source_seq,
            64,
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(second.scanned_operations, 7);
    assert_eq!(second.inserted_operations, 7);
    assert_eq!(second.next_source_seq, 72);
    assert_eq!(second.document_revision, Some(2));

    assert!(matches!(
        publisher.recover_document_batch(
            selector(&device, &descriptor),
            1,
            65,
            descriptor,
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        ),
        Err(PublicationError::InvalidRecoveryBatch)
    ));
}
