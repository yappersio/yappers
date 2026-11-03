use super::tests::{BuddyServer, account, befriend, bounded, fresh_sibling, root};
use hub_crypto::OsEntropy;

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
