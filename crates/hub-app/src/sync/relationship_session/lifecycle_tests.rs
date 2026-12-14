use crate::paired_account_test_support as paired;
use std::sync::Arc;

use hub_core::{
    device_sync::SyncBudget, document::RelationshipDocumentIdBody, ids::AccountId,
    wire::WireVersion,
};
use hub_store::{OutboxState, RelationshipDocumentDescriptor};

use crate::{
    DeliveryRetryReport, DeliveryRetryTarget, RelationshipDeliveryClosed, RelationshipDeliveryKey,
    friend_private_decision::lifecycle_tests::AcceptedFixture,
};

#[tokio::test]
async fn relationship_receive_change_fences_only_exact_peer_and_real_retry() {
    let fixture = Arc::new(AcceptedFixture::new());
    let queued = fixture.enqueue_generic(171);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let (_replica_directory, replica, replica_device) = paired::join(
        &fixture.app,
        &hub_crypto::VaultPassword::new("relationship-lifecycle-test"),
    )
    .await;
    // A real paired author reaffirms the accepted request: the document changes
    // while the public friendship remains accepted after rebuilding the view.
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    let view = replica.current_checkpoint(account).unwrap();
    let selected = view
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap()
        .accepted
        .as_ref()
        .unwrap();
    let accepted = replica
        .store()
        .relationships()
        .load_event(account, selected.event_id)
        .unwrap()
        .unwrap();
    let accepted: hub_core::relationship::RelationshipContactAccepted =
        hub_core::codec::decode_canonical_body(accepted.unsigned.id_body.event_body.as_slice())
            .unwrap();
    let request = replica
        .store()
        .relationships()
        .requested_node(account, peer, accepted.requested_event_id)
        .unwrap()
        .expect("authenticated document catch-up retains its request nodes")
        .decode()
        .unwrap();
    let node = replica
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let card = node.prepare_local_hub_card(&replica, 4_000).unwrap();
    node.shutdown().await;
    assert!(
        replica
            .store()
            .mailbox()
            .load_control_authority(account, peer)
            .unwrap()
            .is_some(),
        "paired relationship governance supplies its mailbox authority index"
    );
    crate::friend_test_support::publish_own_authority(
        replica.store(),
        &replica_device,
        card.card(),
        4_000,
    );
    replica
        .friend_authoring()
        .accept_resync(
            &replica_device,
            replica.current_manifest_authority(account).unwrap(),
            card.card(),
            peer,
            hub_core::ids::FriendRequestId::from_bytes(request.request_id),
            request,
            None,
            4_000,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.local.account_id(),
        peer_account: fixture.peer.account_id(),
        generation: 1,
    })
    .unwrap();
    let remote_open = replica
        .build_relationship_sync_open(&descriptor, &replica_device, SyncBudget::profile_maximum())
        .unwrap();
    let local_device = fixture.local.device(0);
    let local_context = fixture
        .app
        .authorize_sync_peer(
            fixture.local.account_id(),
            replica_device.device_id(),
            replica_device.generation(),
            replica
                .store()
                .local_identity()
                .unwrap()
                .unwrap()
                .iroh_endpoint_id(),
        )
        .unwrap();
    let mut local_session = fixture
        .app
        .open_relationship_sync_session(
            local_context,
            &remote_open,
            descriptor.clone(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let local_open = fixture
        .app
        .build_relationship_sync_open(&descriptor, &local_device, SyncBudget::profile_maximum())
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
        .open_relationship_sync_session(
            remote_context,
            &local_open,
            descriptor,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let local_message = local_session.next_message().unwrap().unwrap();
    remote_session.receive_message(&local_message).unwrap();
    let message = remote_session.next_message().unwrap().unwrap();

    let other_peer = AccountId::from_bytes([242; 32]);
    let unrelated_key = RelationshipDeliveryKey::new(fixture.local.account_id(), other_peer);
    let unrelated = fixture
        .app
        .relationship_delivery()
        .acquire(unrelated_key)
        .unwrap();
    let mut stalled = fixture.start_stalled_retry().await;
    let processed = local_session.receive_message(&message).unwrap();

    assert!(processed > 0);
    assert!(
        fixture
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(fixture.local.account_id())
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
            5_001,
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
    // R-SYNC-5: once the session ends, the retry reads the view rebuilt from what was
    // received, not a missing checkpoint as a closed relationship; the friendship stands, so the
    // retry reaches the network.
    let rebuilt = fixture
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
            5_002,
            10,
        )
        .await
        .unwrap();
    assert_eq!(rebuilt.attempted, 1);
    assert_eq!(rebuilt.deferred, 1);
    assert!(
        fixture
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(fixture.local.account_id())
            .unwrap()
            .is_some()
    );
    stalled.shutdown().await;
}

#[tokio::test]
async fn relationship_turns_run_in_the_document_cpu_lane() {
    let fixture = Arc::new(AcceptedFixture::new());
    let (_replica_directory, replica, replica_device) = paired::join(
        &fixture.app,
        &hub_crypto::VaultPassword::new("relationship-lifecycle-test"),
    )
    .await;
    let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.local.account_id(),
        peer_account: fixture.peer.account_id(),
        generation: 1,
    })
    .unwrap();
    let remote_open = replica
        .build_relationship_sync_open(&descriptor, &replica_device, SyncBudget::profile_maximum())
        .unwrap();
    let context = fixture
        .app
        .authorize_sync_peer(
            fixture.local.account_id(),
            replica_device.device_id(),
            replica_device.generation(),
            replica
                .store()
                .local_identity()
                .unwrap()
                .unwrap()
                .iroh_endpoint_id(),
        )
        .unwrap();
    let mut session = fixture
        .app
        .open_relationship_sync_session(
            context,
            &remote_open,
            descriptor,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let lane = &fixture.app.document_cpu_lane;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let running = [
        lane.admit(deadline).await.unwrap(),
        lane.admit(deadline).await.unwrap(),
    ];
    let waiting = (0..4)
        .map(|_| {
            let lane = Arc::clone(lane);
            tokio::spawn(async move { lane.admit(deadline).await.map(drop).is_ok() })
        })
        .collect::<Vec<_>>();
    while lane.available_queued_for_test() != 0 {
        // Once any admission expires, four queued jobs are impossible.
        assert!(
            std::time::Instant::now() < deadline && !waiting.iter().any(|job| job.is_finished()),
            "the four test jobs did not fill the CPU queue before admission expired"
        );
        tokio::task::yield_now().await;
    }
    assert!(matches!(
        session.next_message_on_cpu().await,
        Err(super::RelationshipSyncSessionError::Codec(error))
            if matches!(*error, crate::sync::DocumentSyncSessionError::CpuUnavailable)
    ));
    drop(running);
    for waiting in waiting {
        assert!(waiting.await.unwrap());
    }
    assert!(session.next_message_on_cpu().await.unwrap().is_some());
}

/// #9: a turn its caller abandoned before the commit writes nothing, though its worker runs on.
#[tokio::test]
async fn an_abandoned_relationship_turn_commits_nothing() {
    let fixture = Arc::new(AcceptedFixture::new());
    let (_replica_directory, replica, replica_device) = paired::join(
        &fixture.app,
        &hub_crypto::VaultPassword::new("relationship-lifecycle-test"),
    )
    .await;
    // A real paired author reaffirms the accepted request: the document changes
    // while the public friendship remains accepted after rebuilding the view.
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    let view = replica.current_checkpoint(account).unwrap();
    let selected = view
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap()
        .accepted
        .as_ref()
        .unwrap();
    let accepted = replica
        .store()
        .relationships()
        .load_event(account, selected.event_id)
        .unwrap()
        .unwrap();
    let accepted: hub_core::relationship::RelationshipContactAccepted =
        hub_core::codec::decode_canonical_body(accepted.unsigned.id_body.event_body.as_slice())
            .unwrap();
    let request = replica
        .store()
        .relationships()
        .requested_node(account, peer, accepted.requested_event_id)
        .unwrap()
        .expect("authenticated document catch-up retains its request nodes")
        .decode()
        .unwrap();
    let node = replica
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let card = node.prepare_local_hub_card(&replica, 4_000).unwrap();
    node.shutdown().await;
    assert!(
        replica
            .store()
            .mailbox()
            .load_control_authority(account, peer)
            .unwrap()
            .is_some(),
        "paired relationship governance supplies its mailbox authority index"
    );
    crate::friend_test_support::publish_own_authority(
        replica.store(),
        &replica_device,
        card.card(),
        4_000,
    );
    replica
        .friend_authoring()
        .accept_resync(
            &replica_device,
            replica.current_manifest_authority(account).unwrap(),
            card.card(),
            peer,
            hub_core::ids::FriendRequestId::from_bytes(request.request_id),
            request,
            None,
            4_000,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.local.account_id(),
        peer_account: fixture.peer.account_id(),
        generation: 1,
    })
    .unwrap();
    let remote_open = replica
        .build_relationship_sync_open(&descriptor, &replica_device, SyncBudget::profile_maximum())
        .unwrap();
    let local_device = fixture.local.device(0);
    let local_context = fixture
        .app
        .authorize_sync_peer(
            fixture.local.account_id(),
            replica_device.device_id(),
            replica_device.generation(),
            replica
                .store()
                .local_identity()
                .unwrap()
                .unwrap()
                .iroh_endpoint_id(),
        )
        .unwrap();
    let mut local_session = fixture
        .app
        .open_relationship_sync_session(
            local_context,
            &remote_open,
            descriptor.clone(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let local_open = fixture
        .app
        .build_relationship_sync_open(&descriptor, &local_device, SyncBudget::profile_maximum())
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
        .open_relationship_sync_session(
            remote_context,
            &local_open,
            descriptor,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let local_message = local_session.next_message().unwrap().unwrap();
    remote_session.receive_message(&local_message).unwrap();
    let message = remote_session.next_message().unwrap().unwrap();
    let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.local.account_id(),
        peer_account: fixture.peer.account_id(),
        generation: 1,
    })
    .unwrap();
    let before = fixture
        .app
        .store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .map(|snapshot| (snapshot.revision, snapshot.heads));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
    let (proceed_tx, proceed_rx) = std::sync::mpsc::channel();
    local_session.core.as_mut().unwrap().before_commit =
        Some(Arc::new(crate::sync::session::WorkerCommitPause {
            entered: std::sync::Mutex::new(Some(entered_tx)),
            proceed: std::sync::Mutex::new(proceed_rx),
            finished: std::sync::Mutex::new(Some(finished_tx)),
        }));
    let mut future = Box::pin(local_session.receive_message_on_cpu(message));
    tokio::select! {
        _ = &mut future => panic!("the paused worker must not complete"),
        signal = entered_rx => signal.unwrap(),
    }
    drop(future);
    proceed_tx.send(()).unwrap();
    finished_rx.await.unwrap();
    let after = fixture
        .app
        .store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .map(|snapshot| (snapshot.revision, snapshot.heads));
    assert_eq!(after, before, "the abandoned turn committed nothing");
    assert!(matches!(
        local_session.next_message(),
        Err(super::RelationshipSyncSessionError::SessionTerminated)
    ));
}

/// #5: a session parses the relationship document once; later turns reuse it while the store
/// holds the same revision.
#[tokio::test]
async fn relationship_turns_reuse_the_sessions_document() {
    let fixture = Arc::new(AcceptedFixture::new());
    let (_replica_directory, replica, replica_device) = paired::join(
        &fixture.app,
        &hub_crypto::VaultPassword::new("relationship-lifecycle-test"),
    )
    .await;
    let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.local.account_id(),
        peer_account: fixture.peer.account_id(),
        generation: 1,
    })
    .unwrap();
    assert!(
        fixture
            .app
            .store()
            .documents()
            .get_relationship(&descriptor)
            .unwrap()
            .is_some(),
        "the accepted friendship has a stored relationship document"
    );
    let remote_open = replica
        .build_relationship_sync_open(&descriptor, &replica_device, SyncBudget::profile_maximum())
        .unwrap();
    let context = fixture
        .app
        .authorize_sync_peer(
            fixture.local.account_id(),
            replica_device.device_id(),
            replica_device.generation(),
            replica
                .store()
                .local_identity()
                .unwrap()
                .unwrap()
                .iroh_endpoint_id(),
        )
        .unwrap();
    let cold_loads = || crate::sync::relationship_registry::COLD_LOADS.with(std::cell::Cell::get);
    let start = cold_loads();
    let mut session = fixture
        .app
        .open_relationship_sync_session(
            context,
            &remote_open,
            descriptor,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert_eq!(cold_loads() - start, 1, "the open parses the document once");
    for _ in 0..3 {
        session.next_message().unwrap();
    }
    assert_eq!(
        cold_loads() - start,
        1,
        "later turns reuse the parsed document"
    );
}
