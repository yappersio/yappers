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
