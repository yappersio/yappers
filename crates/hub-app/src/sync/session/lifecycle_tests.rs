use std::sync::Arc;

use hub_core::{
    bounded::BoundedBytes,
    device_sync::SyncBudget,
    governance::{OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::AccountId,
    wire::{DeviceOperationKind, WireVersion},
};
use hub_store::OutboxState;

use crate::{
    DeliveryRetryReport, DeliveryRetryTarget, RelationshipDeliveryClosed, RelationshipDeliveryKey,
    friend_private_decision::lifecycle_tests::AcceptedFixture,
    sync::{DocumentActor, DocumentLimits},
};

#[tokio::test]
async fn account_core_receive_fences_real_retry_and_invalidates_checkpoint() {
    let fixture = Arc::new(AcceptedFixture::new());
    let queued = fixture.enqueue_generic(161);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let (_replica_directory, replica) = fixture.install_second_device_app();
    let replica_device = fixture.local.device(1);
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: fixture.local.account_id(),
        scope_id: fixture.descriptor.body.scope_id,
        document_id: fixture.descriptor.document_id,
        author_device_id: replica_device.device_id(),
        author_device_generation: replica_device.generation(),
        author_manifest_id: fixture.local.proof.manifest.manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 4_000,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).unwrap(),
    };
    let operation = replica_device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    replica
        .local_documents()
        .publish(
            &replica_device.prove_locally_authored(&operation).unwrap(),
            None,
            fixture.descriptor.clone(),
            DocumentActor::new(replica_device.device_id(), replica_device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();

    let remote_open = replica
        .build_document_sync_open(
            &fixture.descriptor,
            &replica_device,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let local_device = fixture.local.device(0);
    let local_context = fixture
        .app
        .authorize_sync_peer(
            fixture.local.account_id(),
            replica_device.device_id(),
            replica_device.generation(),
            fixture.local.endpoint_id(1),
        )
        .unwrap();
    let mut local_session = fixture
        .app
        .open_document_sync_session(
            local_context,
            &remote_open,
            fixture.descriptor.clone(),
            DocumentActor::new(local_device.device_id(), local_device.generation()).unwrap(),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let local_open = fixture
        .app
        .build_document_sync_open(
            &fixture.descriptor,
            &local_device,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let remote_context = replica
        .authorize_sync_peer(
            fixture.local.account_id(),
            local_device.device_id(),
            local_device.generation(),
            fixture.local.endpoint_id(0),
        )
        .unwrap();
    let mut remote_session = replica
        .open_document_sync_session(
            remote_context,
            &local_open,
            fixture.descriptor.clone(),
            DocumentActor::new(replica_device.device_id(), replica_device.generation()).unwrap(),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let local_message = local_session.next_message().unwrap().unwrap();
    remote_session.receive_message(&local_message).unwrap();
    let message = remote_session.next_message().unwrap().unwrap();
    let decoded = super::decode_message_exact(
        message.message.as_slice(),
        SyncBudget::profile_maximum().max_session_changes as usize,
    )
    .unwrap();
    assert!(!decoded.changes.is_empty());

    let other_local = AccountId::from_bytes([241; 32]);
    let unrelated_key = RelationshipDeliveryKey::new(other_local, fixture.peer.account_id());
    let unrelated = fixture
        .app
        .relationship_delivery()
        .acquire(unrelated_key)
        .unwrap();
    let mut stalled = fixture.start_stalled_retry().await;
    let received = local_session.receive_message(&message).unwrap();

    assert!(received.applied_changes > 0);
    assert!(
        fixture
            .app
            .store()
            .account_views()
            .load_current_checkpoint(fixture.local.account_id())
            .unwrap()
            .is_none()
    );
    assert!(!unrelated.is_cancelled());
    assert!(
        fixture
            .app
            .relationship_delivery()
            .acquire(unrelated_key)
            .is_ok()
    );
    assert!(matches!(
        fixture
            .app
            .relationship_delivery()
            .acquire(RelationshipDeliveryKey::new(
                fixture.local.account_id(),
                fixture.peer.account_id(),
            )),
        Err(RelationshipDeliveryClosed::ClosedBeforeStart)
    ));
    assert_eq!(
        stalled.finish_cancelled().await,
        DeliveryRetryReport::default()
    );
    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(after.state, OutboxState::Pending);
    assert_eq!(after.attempt_count, before.attempt_count);
    assert_eq!(after.next_retry_at_ms, before.next_retry_at_ms);

    let destination = stalled.router.endpoint().addr();
    let blocked = fixture
        .app
        .delivery_retry()
        .flush_route(
            &stalled.endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: None,
                local_device: local_device.as_ref(),
                local_account: fixture.local.account_id(),
                peer_account: fixture.peer.account_id(),
            },
            4_001,
            10,
        )
        .await
        .unwrap();
    assert_eq!(blocked, DeliveryRetryReport::default());
    assert_eq!(
        stalled.accepts.load(std::sync::atomic::Ordering::Acquire),
        1
    );

    drop(local_session);
    assert!(
        fixture
            .app
            .relationship_delivery()
            .acquire(RelationshipDeliveryKey::new(
                fixture.local.account_id(),
                fixture.peer.account_id(),
            ))
            .is_ok()
    );
    let checkpoint_blocked = fixture
        .app
        .delivery_retry()
        .flush_route(
            &stalled.endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: None,
                local_device: local_device.as_ref(),
                local_account: fixture.local.account_id(),
                peer_account: fixture.peer.account_id(),
            },
            4_002,
            10,
        )
        .await
        .unwrap();
    assert_eq!(checkpoint_blocked, DeliveryRetryReport::default());
    assert_eq!(
        stalled.accepts.load(std::sync::atomic::Ordering::Acquire),
        1
    );

    fixture
        .app
        .rebuild_account_view(fixture.local.account_id())
        .unwrap();
    let fresh = fixture.spawn_retry_to(stalled.endpoint.clone(), destination, 4_003);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while stalled.accepts.load(std::sync::atomic::Ordering::Acquire) != 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("fresh retry reached network after checkpoint rebuild");
    fresh.abort();
    let _ = fresh.await;
    stalled.shutdown().await;
}
