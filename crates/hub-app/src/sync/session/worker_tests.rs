//! Real account document-session jobs; no audio/transport performance claim.
use super::*;
use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;
use hub_core::{
    bounded::BoundedBytes,
    governance::{OperationIdBody, SignedOpUnsigned, derive_operation_id},
    wire::DeviceOperationKind,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn caller_cancel_after_real_preparation_cannot_commit_after_owner_fence() {
    preparation_race(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn root_revocation_after_real_preparation_is_rechecked_under_owner_fence() {
    preparation_race(false).await;
}

async fn preparation_race(cancel: bool) {
    let fixture = Arc::new(AcceptedFixture::new());
    let (_replica_directory, replica) = fixture.install_second_device_app();
    let remote_device = fixture.local.device(1);
    let descriptor = fixture.descriptor.clone();
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: remote_device.device_id(),
        author_device_generation: remote_device.generation(),
        author_manifest_id: fixture.local.proof.manifest.decode().unwrap().manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 10,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![0xf0]).unwrap(),
    };
    let signed = remote_device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let local = signed.clone();
    replica
        .local_documents()
        .publish(
            &local,
            None,
            descriptor.clone(),
            DocumentActor::new(remote_device.device_id(), remote_device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    let open = replica
        .build_document_sync_open(&descriptor, &remote_device, SyncBudget::profile_maximum())
        .unwrap();
    let context = fixture
        .app
        .authorize_sync_peer(
            descriptor.account_id,
            remote_device.device_id(),
            remote_device.generation(),
            fixture.local.endpoint_id(1),
        )
        .unwrap();
    let local_device = fixture.local.device(0);
    let mut session = DocumentSyncSession::open_on_cpu(
        &fixture.app,
        context,
        &open,
        descriptor.clone(),
        DocumentActor::new(local_device.device_id(), local_device.generation()).unwrap(),
        DocumentLimits::production(),
        SyncBudget::profile_maximum(),
    )
    .await
    .unwrap();
    let remote_context = replica
        .authorize_sync_peer(
            descriptor.account_id,
            local_device.device_id(),
            local_device.generation(),
            fixture.local.endpoint_id(0),
        )
        .unwrap();
    let local_open = fixture
        .app
        .build_document_sync_open(&descriptor, &local_device, SyncBudget::profile_maximum())
        .unwrap();
    let mut remote_session = DocumentSyncSession::open_on_cpu(
        &replica,
        remote_context,
        &local_open,
        descriptor.clone(),
        DocumentActor::new(remote_device.device_id(), remote_device.generation()).unwrap(),
        DocumentLimits::production(),
        SyncBudget::profile_maximum(),
    )
    .await
    .unwrap();
    // Protocol first exchanges heads, then sends the actual signed change.
    if let Some(message) = session.next_message_on_cpu().await.unwrap() {
        remote_session
            .receive_message_on_cpu(message)
            .await
            .unwrap();
    }
    let incoming = remote_session.next_message_on_cpu().await.unwrap().unwrap();
    assert!(
        !decode_message_exact(incoming.message.as_slice(), 64)
            .unwrap()
            .changes
            .is_empty()
    );
    let before = fixture
        .app
        .store()
        .documents()
        .get(descriptor.account_id, descriptor.document_id)
        .unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
    let (proceed_tx, proceed_rx) = std::sync::mpsc::channel();
    session.core.as_mut().unwrap().before_owner = Some(Arc::new(WorkerCommitPause {
        entered: Mutex::new(Some(entered_tx)),
        proceed: Mutex::new(proceed_rx),
        finished: Mutex::new(Some(finished_tx)),
    }));
    // Borrowing future is pinned locally: Drop cancellation is exercised directly.
    let mut future = Box::pin(session.receive_message_on_cpu(incoming));
    tokio::select! {
        _ = &mut future => panic!("paused worker must not complete"),
        signal = entered_rx => signal.unwrap(),
    }
    if cancel {
        drop(future);
        assert_eq!(
            fixture.app.document_cpu_lane.available_running_for_test(),
            1,
            "actual parsing job still owns its non-abortable running permit"
        );
        proceed_tx.send(()).unwrap();
        finished_rx.await.unwrap();
        assert!(matches!(
            session.next_message(),
            Err(DocumentSyncSessionError::SessionTerminated)
        ));
    } else {
        let frontier = fixture
            .app
            .store()
            .governance()
            .persisted_frontier_token(descriptor.account_id)
            .unwrap();
        let height = fixture
            .local
            .proof
            .governance_operations
            .as_slice()
            .iter()
            .map(|op| op.unsigned.id_body.logical_height)
            .max()
            .unwrap()
            + 1;
        let revoke = fixture
            .local
            .root
            .revoke_device(
                remote_device.device_id(),
                remote_device.generation(),
                0,
                None,
                hub_core::governance::GovernanceRefs::new(frontier.clone()).unwrap(),
                height,
            )
            .unwrap();
        fixture
            .app
            .store()
            .governance()
            .append(&revoke, &frontier)
            .unwrap();
        proceed_tx.send(()).unwrap();
        assert!(matches!(
            future.await,
            Err(DocumentSyncSessionError::Authority(_))
        ));
        finished_rx.await.unwrap();
    }
    assert_eq!(
        fixture
            .app
            .store()
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        before
    );
}
