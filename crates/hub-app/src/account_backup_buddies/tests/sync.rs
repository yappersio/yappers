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

    // Pass 1 has no memo: the full catalog is fetched.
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

    // Pass 2 sends the known id; the sibling answers one data-empty page.
    let second_pass = sync_pass(
        &second,
        &second_server.node,
        destination.clone(),
        source.0,
        source.1,
    )
    .await;
    assert_eq!(
        second_pass.disposition,
        AccountSyncDisposition::DeferredToPeer
    );
    assert_eq!(second_pass.refreshed_peer_governance, 0);
    assert!(
        second_pass
            .documents
            .iter()
            .all(|document| Some(document.document_id) == second_pass.account_core_document_id),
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
            },
            1,
        )
        .unwrap();
    let third_pass = sync_pass(
        &second,
        &second_server.node,
        destination.clone(),
        source.0,
        source.1,
    )
    .await;
    assert_ne!(
        third_pass.disposition,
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
    assert_eq!(identity.account_id(), fourth_pass.account_id);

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
