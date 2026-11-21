//! A friendship that ended, was retired and was made again reaches every own device: the
//! sibling that did not accept the new request shows the friend accepted after one sync, as
//! for any friendship (real-network swarm, `friends_mismatch` after block, unblock and
//! re-friend). It lives beside the buddy tests for their two-sibling, real-endpoint harness.
use super::*;
use crate::AccountContactState;

fn state(app: &HubApp, owner: AccountId, peer: AccountId) -> Option<AccountContactState> {
    app.project_account(owner, now_ms())
        .unwrap()
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == peer)
        .map(|contact| contact.state)
}

/// One account sync pass of `target` from `source`.
async fn sync_from(target: &Arc<HubApp>, target_server: &BuddyServer, source: &BuddyServer) {
    bounded(target.account_sync().sync_peer(
        &target_server.node,
        source.node.endpoint().addr(),
        source.node.identity().device_id(),
        source.node.identity().device_generation(),
        &mut OsEntropy,
    ))
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_re_friended_peer_reaches_the_sibling_that_did_not_accept() {
    let (first, _first_dir) = account();
    let (second, _second_dir) = fresh_sibling(&first);
    let (friend, _friend_dir) = account();
    let first_server = bounded(BuddyServer::start(first.clone())).await;
    let second_server = bounded(BuddyServer::start(second.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    let local = first_server.account();
    let peer = friend_server.account();
    befriend(&first, &first_server, &friend, &friend_server).await;
    sync_from(&second, &second_server, &first_server).await;
    assert_eq!(
        state(&second, local, peer),
        Some(AccountContactState::Accepted)
    );

    // The friend blocks this account, which ends the friendship here; this account retires the
    // ended pair (as the network runtime does), and so does the sibling once it synced.
    let blocked = friend
        .friend_private_decisions()
        .block_ending_friendship(friend_server.node.signing_device(), local, now_ms())
        .unwrap();
    for ended in blocked.ended {
        let receipt = bounded(hub_net::FriendRequestClient::new().send(
            friend_server.node.endpoint(),
            first_server.node.endpoint().addr(),
            &hub_net::FriendControlBody::decision(ended.decision),
            &ended.authority_plan,
        ))
        .await
        .unwrap();
        friend
            .deliveries()
            .apply_receipt_exchange(&receipt, now_ms())
            .unwrap();
    }
    assert_eq!(state(&first, local, peer), None);
    first
        .friend_private_decisions()
        .retire_ended(first_server.node.signing_device(), peer, now_ms())
        .unwrap()
        .expect("the ended pair retires");
    sync_from(&second, &second_server, &first_server).await;
    assert_eq!(state(&second, local, peer), None);
    // The sibling's own network runtime takes the synced retirement, as the first one's did.
    second
        .friend_private_decisions()
        .retire_ended(second_server.node.signing_device(), peer, now_ms())
        .unwrap()
        .expect("the synced retirement applies here too");
    assert!(
        second
            .store()
            .relationships()
            .peer_is_retired(local, peer)
            .unwrap()
    );

    // The friend unblocks and asks again; the first device accepts.
    friend
        .friend_private_decisions()
        .unblock(friend_server.node.signing_device(), local, now_ms())
        .unwrap();
    befriend(&friend, &friend_server, &first, &first_server).await;
    assert_eq!(
        state(&first, local, peer),
        Some(AccountContactState::Accepted)
    );

    assert!(
        !first
            .store()
            .relationships()
            .peer_is_retired(local, peer)
            .unwrap(),
        "the accepting device lifts the retirement, so its catalog lists the pair again"
    );
    sync_from(&second, &second_server, &first_server).await;
    assert_eq!(
        state(&second, local, peer),
        Some(AccountContactState::Accepted),
        "the re-made friendship reaches the sibling that did not accept it"
    );
    assert!(
        !second
            .store()
            .relationships()
            .peer_is_retired(local, peer)
            .unwrap()
    );
    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
}
