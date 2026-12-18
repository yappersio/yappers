use super::tests::{BuddyServer, account, befriend, bounded, fresh_sibling, root};
use crate::{AccountSyncDisposition, ProfileUpdate};
use hub_core::domain::ProfileDisplayName;
use hub_crypto::OsEntropy;
use std::sync::Arc;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn buddy_grant_and_removal_converge_through_own_device_catalog() {
    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let (friend, _friend_dir) = account();
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&first, &first_server, &friend, &friend_server).await;
    let second_server = bounded(BuddyServer::start(second.clone())).await;
    let peer = friend_server.account();
    first
        .set_backup_buddy(Some(&root(&first)), peer, true)
        .unwrap();
    assert!(second.backup_buddies_status().unwrap().buddies.is_empty());
    for (source, server, target, target_server, granted) in [
        (&first, &first_server, &second, &second_server, true),
        (&second, &second_server, &first, &first_server, false),
    ] {
        if !granted {
            source
                .set_backup_buddy(Some(&root(source)), peer, false)
                .unwrap();
        }
        let report = bounded(target.account_sync().sync_peer(
            &target_server.node,
            server.node.endpoint().addr(),
            server.node.identity().device_id(),
            server.node.identity().device_generation(),
            &mut OsEntropy,
        ))
        .await
        .unwrap();
        assert!(
            report.changed,
            "a buddy-only change counts even with identical document heads"
        );
        let status = target.backup_buddies_status().unwrap();
        let buddy = status
            .buddies
            .iter()
            .find(|buddy| buddy.account == peer)
            .unwrap();
        assert_eq!(buddy.trusted, granted);
    }
    assert_eq!(
        first
            .store()
            .backup_buddies()
            .trust(first_server.account(), peer)
            .unwrap()
            .own,
        second
            .store()
            .backup_buddies()
            .trust(second_server.account(), peer)
            .unwrap()
            .own
    );
    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn account_sync_catalog_memo_makes_an_unchanged_pass_defer() {
    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let second_server = bounded(BuddyServer::start(second.clone())).await;
    let identity = second_server.node.identity();
    let destination = first_server.node.endpoint().addr();
    let source = (
        first_server.node.identity().device_id(),
        first_server.node.identity().device_generation(),
    );

    // A change on the responder before the first pass: pass 1 pulls it, so its local catalog
    // id moves and no memo may be stored.
    first
        .profile_authoring()
        .set(
            first_server.node.signing_device(),
            ProfileUpdate {
                display_name: ProfileDisplayName::new("Initial sibling change".to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            1,
        )
        .unwrap();
    let first_pass = sync_pass(
        &second,
        &second_server.node,
        destination.clone(),
        source.0,
        source.1,
    )
    .await;
    assert_ne!(
        first_pass.disposition,
        AccountSyncDisposition::DeferredToPeer
    );

    // Pass 2 is full (no memo was kept) and, with nothing left to exchange, stores the memo.
    let second_pass = sync_pass(
        &second,
        &second_server.node,
        destination.clone(),
        source.0,
        source.1,
    )
    .await;
    assert_ne!(
        second_pass.disposition,
        AccountSyncDisposition::DeferredToPeer
    );

    // Only the pass after that sends the known id and sees one data-empty page.
    let third_pass = sync_pass(
        &second,
        &second_server.node,
        destination.clone(),
        source.0,
        source.1,
    )
    .await;
    assert_eq!(
        third_pass.disposition,
        AccountSyncDisposition::DeferredToPeer
    );
    assert_eq!(third_pass.refreshed_peer_governance, 0);
    assert!(
        third_pass
            .documents
            .iter()
            .all(|document| Some(document.document_id) == third_pass.account_core_document_id),
        "an unchanged catalog runs no relationship or other account-document session"
    );

    // A local change on the requester invalidates its memo: the next pass is full again.
    second
        .profile_authoring()
        .set(
            second_server.node.signing_device(),
            ProfileUpdate {
                display_name: ProfileDisplayName::new("Changed locally".to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            1,
        )
        .unwrap();
    let fourth_pass = sync_pass(
        &second,
        &second_server.node,
        destination.clone(),
        source.0,
        source.1,
    )
    .await;
    assert_ne!(
        fourth_pass.disposition,
        AccountSyncDisposition::DeferredToPeer
    );

    // A change on the responder changes the id it computes: the next pass is full again.
    first
        .profile_authoring()
        .set(
            first_server.node.signing_device(),
            ProfileUpdate {
                display_name: ProfileDisplayName::new("Sibling changed".to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            1,
        )
        .unwrap();
    let fifth_pass = sync_pass(
        &second,
        &second_server.node,
        destination.clone(),
        source.0,
        source.1,
    )
    .await;
    assert_ne!(
        fifth_pass.disposition,
        AccountSyncDisposition::DeferredToPeer
    );
    assert_eq!(identity.account_id(), fifth_pass.account_id);

    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
}
async fn sync_pass(
    app: &Arc<crate::HubApp>,
    node: &crate::LocalDeviceNode,
    destination: hub_net::IrohEndpointAddr,
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
) -> crate::AccountSyncReport {
    bounded(app.account_sync().sync_peer(
        node,
        destination,
        device_id,
        device_generation,
        &mut OsEntropy,
    ))
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn account_sync_responder_rebuilds_once_when_a_connection_ends() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use crate::sync::{
        AccountDocumentDescriptor, DeviceSyncClient, DeviceSyncRuntimeConfig, DeviceSyncTarget,
        DocumentActor, DocumentLimits,
    };
    use hub_core::{
        governance::{
            DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id,
        },
        wire::{DeviceOperationKind, WireVersion},
    };

    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let second_server = bounded(BuddyServer::start(second.clone())).await;
    let account_id = second_server.node.identity().account_id();
    let device = second_server.node.signing_device();
    let mut descriptors = Vec::new();
    for partition in 0..1 {
        let descriptor = AccountDocumentDescriptor::note(account_id, partition, 1).unwrap();
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            scope_id: descriptor.body.scope_id,
            document_id: descriptor.document_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: second
                .current_manifest_authority(account_id)
                .unwrap()
                .manifest()
                .manifest_id,
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: u64::from(partition) + 1,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(vec![partition as u8 + 1]).unwrap(),
        };
        let operation = device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        second
            .local_documents()
            .publish(
                &operation,
                None,
                descriptor.clone(),
                DocumentActor::new(device.device_id(), device.generation()).unwrap(),
                DocumentLimits::production(),
            )
            .unwrap();
        descriptors.push(descriptor);
    }
    let rebuilds = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&rebuilds);
    crate::account_view_publication::set_rebuilt_view_pre_publish_hook_for_app(
        first.as_ref(),
        Box::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let client = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production());
    let target = DeviceSyncTarget::new(
        first_server.node.identity().device_id(),
        first_server.node.identity().device_generation(),
        first_server.node.endpoint().addr(),
    )
    .unwrap();
    let mut pass = client.open_pass(target.clone());
    for descriptor in descriptors {
        client
            .sync_managed_document(
                &second,
                second_server.node.endpoint(),
                target.clone(),
                device,
                descriptor,
                &mut pass,
            )
            .await
            .unwrap();
    }
    drop(pass);
    tokio::time::timeout(Duration::from_secs(10), async {
        while rebuilds.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the responder rebuilds the view when the connection ends");
    assert_eq!(rebuilds.load(Ordering::SeqCst), 1);

    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pushed_label_only_declaration_refreshes_the_receivers_device_cache() {
    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let second_server = bounded(BuddyServer::start(second.clone())).await;
    let now = hub_core::time::unix_now_ms_saturating();
    let second_device = second_server.node.signing_device();
    let key = (
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
    );
    let active = crate::DeviceAuthorityStatus::Active;
    assert_eq!(
        first
            .own_device_seen(key, active, now)
            .unwrap()
            .name,
        None,
        "the receiver has not learned the shifted declaration yet"
    );
    second.set_local_device_label("Work phone", "android");
    assert!(
        second
            .account_checkpoints()
            .declare_device(second_device, now)
            .unwrap()
            .is_some()
    );
    let mut invalidations = first.subscribe_state_invalidations();
    // Second drives this pass, pushing its newer account core to the responding first device.
    sync_pass(
        &second,
        &second_server.node,
        first_server.node.endpoint().addr(),
        first_server.node.identity().device_id(),
        first_server.node.identity().device_generation(),
    )
    .await;
    let seen = first.own_device_seen(key, active, now).unwrap();
    assert_eq!(seen.name.as_deref(), Some("Work phone"));
    assert_eq!(seen.platform.as_deref(), Some("android"));
    assert!(
        std::iter::from_fn(|| invalidations.try_recv().ok()).any(|event| {
            event.account_id == first_server.account()
                && event
                    .scopes
                    .as_slice()
                    .contains(&crate::StateInvalidationScope::AccountProjection)
        }),
        "the receiver invalidates the projection after refreshing declarations"
    );
    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
}

/// #81: an interrupted push that commits on the responder before its connection drops must still
/// refresh the receiver's device cache, so a later zero-change retry does not leave the old name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interrupted_pushed_declaration_refreshes_the_receivers_device_cache() {
    use crate::sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits};
    use hub_core::{
        device_sync::{DeviceSyncBody, DeviceSyncRecord, SyncBudget},
        message::MessageType,
    };
    use hub_net::{
        HubBiStream, HubDialer, HubProtocol, ProtocolLimits, read_frame, write_wire_body,
    };

    async fn write_sync_record(stream: &mut HubBiStream, record: &DeviceSyncRecord) {
        let carrier = DeviceSyncBody::from_record(record).expect("wrap scripted sync record");
        write_wire_body(
            stream.send_mut(),
            &carrier,
            ProtocolLimits::for_protocol(HubProtocol::DeviceSync).frame_write_timeout,
        )
        .await
        .expect("write scripted sync record");
    }

    async fn read_sync_record(
        stream: &mut HubBiStream,
    ) -> Result<DeviceSyncRecord, Box<dyn std::error::Error>> {
        let frame = read_frame(
            stream.recv_mut(),
            &[MessageType::DeviceSync],
            ProtocolLimits::for_protocol(HubProtocol::DeviceSync).frame_read_timeout,
        )
        .await?;
        let carrier: DeviceSyncBody = frame.decode()?;
        Ok(carrier.decode_record()?)
    }

    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let second_server = bounded(BuddyServer::start(second.clone())).await;
    let now = hub_core::time::unix_now_ms_saturating();
    let second_device = second_server.node.signing_device();
    let key = (
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
    );
    let active = crate::DeviceAuthorityStatus::Active;
    assert_eq!(
        first.own_device_seen(key, active, now).unwrap().name,
        None,
        "the receiver has not learned the shifted declaration yet"
    );
    second.set_local_device_label("Work phone", "android");
    assert!(
        second
            .account_checkpoints()
            .declare_device(second_device, now)
            .unwrap()
            .is_some()
    );
    let mut invalidations = first.subscribe_state_invalidations();
    let account_id = first_server.account();
    let descriptor = AccountDocumentDescriptor::account_core(account_id).unwrap();
    let budget = SyncBudget::profile_maximum();
    let context = second
        .authorize_sync_peer(
            account_id,
            first_server.node.identity().device_id(),
            first_server.node.identity().device_generation(),
            first_server.node.identity().iroh_endpoint_id(),
        )
        .unwrap();
    let local_open = second
        .build_document_sync_open(&descriptor, second_device, budget)
        .unwrap();
    let connection = HubDialer::new(HubProtocol::DeviceSync)
        .connect(
            second_server.node.endpoint(),
            first_server.node.endpoint().addr(),
        )
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    write_sync_record(
        &mut stream,
        &DeviceSyncRecord::from_sync_open(&local_open).unwrap(),
    )
    .await;
    let remote_open = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        read_sync_record(&mut stream),
    )
    .await
    .expect("responder open timeout")
    .expect("responder open")
    .decode_sync_open()
    .unwrap();
    let mut session = second
        .open_document_sync_session(
            context,
            &remote_open,
            descriptor.clone(),
            DocumentActor::new(second_device.device_id(), second_device.generation()).unwrap(),
            DocumentLimits::production(),
            budget,
        )
        .unwrap();
    let message = session
        .next_message()
        .unwrap()
        .expect("the pushed declaration has a change to send");
    write_sync_record(
        &mut stream,
        &DeviceSyncRecord::from_automerge_message(&message).unwrap(),
    )
    .await;
    // The responder only answers after its receive turn committed the declaration.
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        read_sync_record(&mut stream),
    )
    .await
    .expect("responder answer timeout")
    .expect("responder answer");
    // Drop the connection before the closing handshake.
    drop(stream);
    connection.close(0u8.into(), b"dropped after commit");
    drop(session);

    let retry = sync_pass(
        &second,
        &second_server.node,
        first_server.node.endpoint().addr(),
        first_server.node.identity().device_id(),
        first_server.node.identity().device_generation(),
    )
    .await;
    assert!(
        retry
            .documents
            .iter()
            .all(|document| document.sync.applied_changes == 0),
        "the retry after the interrupted push has no changes to apply"
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let seen = first.own_device_seen(key, active, now).unwrap();
        if seen.name.as_deref() == Some("Work phone") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the interrupted push left the receiver showing the old name: {seen:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        std::iter::from_fn(|| invalidations.try_recv().ok()).any(|event| {
            event.account_id == account_id
                && event
                    .scopes
                    .as_slice()
                    .contains(&crate::StateInvalidationScope::AccountProjection)
        }),
        "the receiver invalidates the projection after recovering the interrupted push"
    );
    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
}

/// #76/#81: when the initiator pulls a renamed sibling's declaration and the connection drops
/// after the commit, the initiator still refreshes its device cache; a later equal-head retry
/// then cannot leave the old name on screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interrupted_pulled_declaration_refreshes_the_initiators_device_cache() {
    use crate::sync::DeviceSyncRuntimeConfig;

    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let second_server = bounded(BuddyServer::start_with_device_sync(
        second.clone(),
        |app, device| {
            let inner = crate::sync::DeviceSyncHandler::new(
                app.clone(),
                device.clone(),
                DeviceSyncRuntimeConfig::production(),
            );
            InterruptingOncePullResponder {
                app,
                device,
                inner,
                connections: std::sync::atomic::AtomicUsize::new(0),
                committed: None,
                hold_after_send: None,
            }
        },
    ))
    .await;
    let now = hub_core::time::unix_now_ms_saturating();
    let second_device = second_server.node.signing_device();
    let key = (
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
    );
    let active = crate::DeviceAuthorityStatus::Active;
    assert_eq!(
        first.own_device_seen(key, active, now).unwrap().name,
        None,
        "the initiator has not learned the renamed declaration yet"
    );
    second.set_local_device_label("Work phone", "android");
    assert!(
        second
            .account_checkpoints()
            .declare_device(second_device, now)
            .unwrap()
            .is_some()
    );
    let mut invalidations = first.subscribe_state_invalidations();
    let interrupted = bounded(first.account_sync().sync_peer(
        &first_server.node,
        second_server.node.endpoint().addr(),
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
        &mut OsEntropy,
    ))
    .await;
    assert!(
        interrupted.is_err(),
        "the dropped connection returns its transport error"
    );
    assert_eq!(
        first
            .own_device_seen(key, active, now)
            .unwrap()
            .name
            .as_deref(),
        Some("Work phone"),
        "the initiator refreshes its device cache before any retry"
    );
    assert!(
        std::iter::from_fn(|| invalidations.try_recv().ok()).any(|event| {
            event.account_id == second_server.node.identity().account_id()
                && event
                    .scopes
                    .as_slice()
                    .contains(&crate::StateInvalidationScope::AccountProjection)
        }),
        "the initiator invalidates the projection after recovering the interrupted pull"
    );

    let progress = crate::account_sync::PassProgress::default();
    let retry = bounded(first.account_sync().sync_peer_background(
        &first_server.node,
        second_server.node.endpoint().addr(),
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
        &mut OsEntropy,
        &progress,
    ))
    .await
    .unwrap();
    assert!(
        retry
            .documents
            .iter()
            .all(|document| document.sync.applied_changes == 0),
        "the background retry after the interrupted pull has equal heads"
    );
    assert_eq!(
        first
            .own_device_seen(key, active, now)
            .unwrap()
            .name
            .as_deref(),
        Some("Work phone"),
    );
    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
}

/// #76/#81: cancelling a background pull after the core commit (as a route change or idle
/// timeout does) must still refresh declarations on the next equal-head pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_background_pull_refreshes_on_the_next_equal_head_pass() {
    use crate::account_sync::PassProgress;
    use crate::sync::DeviceSyncRuntimeConfig;

    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let committed = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let script_committed = Arc::clone(&committed);
    let script_release = Arc::clone(&release);
    let second_server = bounded(BuddyServer::start_with_device_sync(
        second.clone(),
        move |app, device| {
            let inner = crate::sync::DeviceSyncHandler::new(
                app.clone(),
                device.clone(),
                DeviceSyncRuntimeConfig::production(),
            );
            InterruptingOncePullResponder {
                app,
                device,
                inner,
                connections: std::sync::atomic::AtomicUsize::new(0),
                committed: Some((script_committed, script_release)),
                hold_after_send: None,
            }
        },
    ))
    .await;
    let now = hub_core::time::unix_now_ms_saturating();
    let second_device = second_server.node.signing_device();
    let key = (
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
    );
    let active = crate::DeviceAuthorityStatus::Active;
    second.set_local_device_label("Work phone", "android");
    assert!(
        second
            .account_checkpoints()
            .declare_device(second_device, now)
            .unwrap()
            .is_some()
    );
    let mut invalidations = first.subscribe_state_invalidations();
    {
        let progress = PassProgress::default();
        let mut entropy = OsEntropy;
        let sync = first.account_sync();
        let attempt = sync.sync_peer_background(
            &first_server.node,
            second_server.node.endpoint().addr(),
            second_server.node.identity().device_id(),
            second_server.node.identity().device_generation(),
            &mut entropy,
            &progress,
        );
        tokio::pin!(attempt);
        tokio::select! {
            result = &mut attempt => {
                panic!("the scripted pull should still be in flight: {result:?}")
            }
            _ = committed.notified() => {}
        }
        // Leaving this scope drops the in-flight pull after the commit.
    }
    assert_eq!(
        first.own_device_seen(key, active, now).unwrap().name,
        None,
        "the cancelled task did not refresh the cache before it was dropped"
    );
    release.notify_one();

    let progress = PassProgress::default();
    let retry = bounded(first.account_sync().sync_peer_background(
        &first_server.node,
        second_server.node.endpoint().addr(),
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
        &mut OsEntropy,
        &progress,
    ))
    .await
    .unwrap();
    assert!(
        retry
            .documents
            .iter()
            .all(|document| document.sync.applied_changes == 0),
        "the retry after cancellation has equal heads"
    );
    assert_eq!(
        first
            .own_device_seen(key, active, now)
            .unwrap()
            .name
            .as_deref(),
        Some("Work phone"),
        "the pending declaration refresh runs on the next pass"
    );
    assert!(
        std::iter::from_fn(|| invalidations.try_recv().ok()).any(|event| {
            event.account_id == second_server.node.identity().account_id()
                && event
                    .scopes
                    .as_slice()
                    .contains(&crate::StateInvalidationScope::AccountProjection)
        }),
        "the next pass invalidates the projection after consuming the pending refresh"
    );
    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
}

/// #76/#81: a route change can cancel the waiting pull after the database worker was admitted
/// to commit. The worker still finishes and records the pending device refresh for the next pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pull_cancelled_during_commit_admission_refreshes_on_the_next_equal_head_pass() {
    use crate::account_sync::PassProgress;
    use crate::sync::{AccountDocumentDescriptor, DeviceSyncRuntimeConfig};

    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let release_responder = Arc::new(tokio::sync::Notify::new());
    let script_release = Arc::clone(&release_responder);
    let second_server = bounded(BuddyServer::start_with_device_sync(
        second.clone(),
        move |app, device| {
            let inner = crate::sync::DeviceSyncHandler::new(
                app.clone(),
                device.clone(),
                DeviceSyncRuntimeConfig::production(),
            );
            InterruptingOncePullResponder {
                app,
                device,
                inner,
                connections: std::sync::atomic::AtomicUsize::new(0),
                committed: None,
                hold_after_send: Some(script_release),
            }
        },
    ))
    .await;
    let now = hub_core::time::unix_now_ms_saturating();
    let second_device = second_server.node.signing_device();
    let key = (
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
    );
    let active = crate::DeviceAuthorityStatus::Active;
    let account_id = second_server.node.identity().account_id();
    second.set_local_device_label("Work phone", "android");
    assert!(
        second
            .account_checkpoints()
            .declare_device(second_device, now)
            .unwrap()
            .is_some()
    );
    let descriptor = AccountDocumentDescriptor::account_core(account_id).unwrap();
    let document_id = descriptor.document_id;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    crate::sync::set_commit_admitted_hook_for_app(&first, move || {
        let _ = entered_tx.send(());
        release_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    });
    let mut invalidations = first.subscribe_state_invalidations();
    {
        let progress = PassProgress::default();
        let mut entropy = OsEntropy;
        let sync = first.account_sync();
        let attempt = sync.sync_peer_background(
            &first_server.node,
            second_server.node.endpoint().addr(),
            second_server.node.identity().device_id(),
            second_server.node.identity().device_generation(),
            &mut entropy,
            &progress,
        );
        tokio::pin!(attempt);
        tokio::select! {
            result = &mut attempt => {
                panic!("the paused worker must not finish the pull: {result:?}")
            }
            signal = entered_rx => signal.expect("commit-admitted hook entered"),
        }
        // Drop the waiting future while the admitted worker is paused inside the write.
    }
    release_tx.send(()).unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let first_document = first
            .store()
            .documents()
            .get(account_id, document_id)
            .unwrap();
        let second_document = second
            .store()
            .documents()
            .get(account_id, document_id)
            .unwrap();
        if first_document.is_some()
            && first_document.as_ref().map(|snapshot| &snapshot.heads)
                == second_document.as_ref().map(|snapshot| &snapshot.heads)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the admitted worker did not finish its commit"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    release_responder.notify_one();

    let progress = PassProgress::default();
    let retry = bounded(first.account_sync().sync_peer_background(
        &first_server.node,
        second_server.node.endpoint().addr(),
        second_server.node.identity().device_id(),
        second_server.node.identity().device_generation(),
        &mut OsEntropy,
        &progress,
    ))
    .await
    .unwrap();
    assert!(
        retry
            .documents
            .iter()
            .all(|document| document.sync.applied_changes == 0),
        "the retry after the cancelled commit has equal heads"
    );
    assert_eq!(
        first
            .own_device_seen(key, active, now)
            .unwrap()
            .name
            .as_deref(),
        Some("Work phone"),
        "the worker-recorded refresh runs on the next pass"
    );
    assert!(
        std::iter::from_fn(|| invalidations.try_recv().ok()).any(|event| {
            event.account_id == account_id
                && event
                    .scopes
                    .as_slice()
                    .contains(&crate::StateInvalidationScope::AccountProjection)
        }),
        "the next pass invalidates the projection after the cancelled commit"
    );
    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
}

struct InterruptingOncePullResponder {
    app: Arc<crate::HubApp>,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    inner: crate::sync::DeviceSyncHandler,
    connections: std::sync::atomic::AtomicUsize,
    committed: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    hold_after_send: Option<Arc<tokio::sync::Notify>>,
}

impl std::fmt::Debug for InterruptingOncePullResponder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InterruptingOncePullResponder")
            .finish_non_exhaustive()
    }
}

impl hub_net::HubProtocolHandler for InterruptingOncePullResponder {
    async fn accept(
        &self,
        connection: hub_net::HubConnection,
    ) -> Result<(), hub_net::ProtocolAcceptError> {
        use crate::sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits};

        use hub_core::device_sync::{DeviceSyncBody, DeviceSyncRecord, SyncBudget};
        use hub_core::message::MessageType;
        use hub_net::{
            AuthenticatedTransportPeer, HubBiStream, HubProtocol, ProtocolLimits, read_frame,
            write_wire_body,
        };

        async fn write_record(stream: &mut HubBiStream, record: &DeviceSyncRecord) {
            let carrier = DeviceSyncBody::from_record(record).expect("wrap sync record");
            write_wire_body(
                stream.send_mut(),
                &carrier,
                ProtocolLimits::for_protocol(HubProtocol::DeviceSync).frame_write_timeout,
            )
            .await
            .expect("write sync record");
        }

        async fn read_record(stream: &mut HubBiStream) -> DeviceSyncRecord {
            let frame = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                read_frame(
                    stream.recv_mut(),
                    &[MessageType::DeviceSync],
                    ProtocolLimits::for_protocol(HubProtocol::DeviceSync).frame_read_timeout,
                ),
            )
            .await
            .expect("sync record timeout")
            .expect("read sync frame");
            let carrier: DeviceSyncBody = frame.decode().expect("decode sync body");
            carrier.decode_record().expect("decode sync record")
        }

        if self
            .connections
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            > 0
        {
            return <crate::sync::DeviceSyncHandler as hub_net::HubProtocolHandler>::accept(
                &self.inner,
                connection,
            )
            .await;
        }
        let mut stream = connection.accept_bi().await.expect("accept bi");
        let remote_open = read_record(&mut stream)
            .await
            .decode_sync_open()
            .expect("decode initiator open");
        let account_id = self
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let context = self
            .app
            .authorize_sync_peer(
                account_id,
                remote_open.device_id,
                remote_open.device_generation,
                peer.endpoint_id(),
            )
            .unwrap();
        let descriptor = AccountDocumentDescriptor::account_core(account_id).unwrap();
        let budget = SyncBudget::profile_maximum();
        let local_open = self
            .app
            .build_document_sync_open(&descriptor, &self.device, budget)
            .unwrap();
        write_record(
            &mut stream,
            &DeviceSyncRecord::from_sync_open(&local_open).unwrap(),
        )
        .await;
        let mut session = self
            .app
            .open_document_sync_session(
                context,
                &remote_open,
                descriptor,
                DocumentActor::new(self.device.device_id(), self.device.generation()).unwrap(),
                DocumentLimits::production(),
                budget,
            )
            .unwrap();
        let first_turn = read_record(&mut stream).await;
        if first_turn.record_kind == hub_core::wire::DeviceSyncRecordKind::AUTOMERGE_MESSAGE {
            session
                .receive_message(&first_turn.decode_automerge_message().unwrap())
                .unwrap();
        }
        let message = session
            .next_message()
            .unwrap()
            .expect("the renamed declaration has a change to send");
        write_record(
            &mut stream,
            &DeviceSyncRecord::from_automerge_message(&message).unwrap(),
        )
        .await;
        if let Some(release) = &self.hold_after_send {
            release.notified().await;
            drop(stream);
            connection.close(0u8.into(), b"paused pull released");
            return Ok(());
        }
        let _ = read_record(&mut stream).await;
        if let Some((committed, release)) = &self.committed {
            committed.notify_one();
            release.notified().await;
        }
        drop(stream);
        connection.close(0u8.into(), b"dropped after pull commit");
        Ok(())
    }
}
