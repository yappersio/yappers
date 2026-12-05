//! A friendship that ended, was retired and was made again reaches every own device: the
//! sibling that did not accept the new request shows the friend accepted after one sync, as
//! for any friendship (real-network swarm, `friends_mismatch` after block, unblock and
//! re-friend). It lives beside the buddy tests for their two-sibling, real-endpoint harness.
use super::*;
use crate::{AccountContact, AccountContactState};
use hub_crypto::{EntropyError, EntropySource};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn state(app: &HubApp, owner: AccountId, peer: AccountId) -> Option<AccountContactState> {
    contact(app, owner, peer).map(|contact| contact.state)
}

fn contact(app: &HubApp, owner: AccountId, peer: AccountId) -> Option<AccountContact> {
    app.project_account(owner, now_ms())
        .unwrap()
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == peer)
}

/// `from` asks `to` at `at_ms`; `renew` withdraws this device's pending request first, as the
/// product's send action does after an unblock.
#[allow(clippy::too_many_arguments)]
fn ask(
    from: &HubApp,
    from_server: &BuddyServer,
    to: &HubApp,
    _to_server: &BuddyServer,
    at_ms: u64,
    renew: bool,
    entropy: u8,
) -> crate::AuthoredFriendRequest {
    crate::friend_test_support::know_peer(from, to);
    let to_card = to
        .prepared_local_hub_card(at_ms)
        .unwrap()
        .unwrap()
        .card()
        .clone();
    from.friend_authoring()
        .request_with_work(
            from_server.node.shared_signing_device(),
            from.current_manifest_authority(from_server.account())
                .unwrap(),
            from.prepared_local_hub_card(at_ms).unwrap().unwrap().card(),
            &to_card,
            hub_core::friend::FriendDisplayName::new("Re-friend".to_owned()).unwrap(),
            None,
            renew,
            at_ms,
            &mut PatternEntropy(entropy),
        )
        .unwrap()
}

/// Admits `request` at `to`, the receiving account's device, as its live request would be.
#[allow(clippy::too_many_arguments)]
fn admit(
    to: &HubApp,
    to_server: &BuddyServer,
    from: &HubApp,
    from_server: &BuddyServer,
    request: &crate::AuthoredFriendRequest,
    at_ms: u64,
) {
    crate::friend_test_support::admit_request(
        to,
        to_server.node.signing_device(),
        &request.request,
        from.current_manifest_authority(from_server.account())
            .unwrap()
            .operations(),
        at_ms,
    )
    .unwrap();
}

/// `to` accepts `request_id` from `from` and sends the decision back over the live endpoint.
#[allow(clippy::too_many_arguments)]
async fn accept(
    to: &HubApp,
    to_server: &BuddyServer,
    from_server: &BuddyServer,
    request: &crate::AuthoredFriendRequest,
    at_ms: u64,
) {
    let card = to
        .prepared_local_hub_card(at_ms)
        .unwrap()
        .unwrap()
        .card()
        .clone();
    let accepted = to
        .friend_authoring()
        .accept(
            to_server.node.shared_signing_device(),
            to.current_manifest_authority(to_server.account()).unwrap(),
            &card,
            from_server.account(),
            request.request_id,
            at_ms,
            &mut OsEntropy,
        )
        .unwrap();
    let receipt = bounded(hub_net::FriendRequestClient::new().send(
        to_server.node.endpoint(),
        from_server.node.endpoint().addr(),
        &hub_net::FriendControlBody::decision(accepted.decision),
        &accepted.authority_plan,
    ))
    .await
    .unwrap();
    to.deliveries()
        .apply_receipt_exchange(&receipt, now_ms())
        .unwrap();
}

/// Sends the removal a block authored to the blocked account, as its outbox would.
async fn deliver_removals(
    blocker: &HubApp,
    blocker_server: &BuddyServer,
    blocked_server: &BuddyServer,
    ended: Vec<crate::EndedFriendship>,
) {
    for ended in ended {
        let receipt = bounded(hub_net::FriendRequestClient::new().send(
            blocker_server.node.endpoint(),
            blocked_server.node.endpoint().addr(),
            &hub_net::FriendControlBody::decision(ended.decision),
            &ended.authority_plan,
        ))
        .await
        .unwrap();
        blocker
            .deliveries()
            .apply_receipt_exchange(&receipt, now_ms())
            .unwrap();
    }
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
    // L11: the sibling's view refresh folded the synced RETIRE already, so there is nothing
    // left here for its own runtime to retire.
    assert_eq!(
        second
            .friend_private_decisions()
            .retire_ended(second_server.node.signing_device(), peer, now_ms())
            .unwrap(),
        None,
        "the synced retirement applies here too"
    );
    assert!(
        second
            .store()
            .relationships()
            .pair_is_retired(local, peer)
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
            .pair_is_retired(local, peer)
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
            .pair_is_retired(local, peer)
            .unwrap()
    );
    bounded(second_server.shutdown()).await;
    bounded(first_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
}

/// After a block ends a friendship and an unblock leaves nothing behind, the blocker asks
/// again and the former friend accepts: the removal ended the old accepted request, and the
/// fresh request is a new friendship, not a re-sync or a crossing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blocker_can_ask_again_after_an_unblock() {
    let (alice, _alice_dir) = account();
    let (bob, _bob_dir) = account();
    let alice_server = bounded(BuddyServer::start(alice.clone())).await;
    let bob_server = bounded(BuddyServer::start(bob.clone())).await;
    let local = alice_server.account();
    let peer = bob_server.account();
    befriend(&alice, &alice_server, &bob, &bob_server).await;
    let base = now_ms();

    let blocked = alice
        .friend_private_decisions()
        .block_ending_friendship(alice_server.node.signing_device(), peer, base + 1_000)
        .unwrap();
    deliver_removals(&alice, &alice_server, &bob_server, blocked.ended).await;
    assert_eq!(state(&bob, peer, local), None);
    alice
        .friend_private_decisions()
        .unblock(alice_server.node.signing_device(), peer, base + 2_000)
        .unwrap();
    assert_eq!(state(&alice, local, peer), None);
    assert_eq!(state(&bob, peer, local), None);

    let renewed = ask(
        &alice,
        &alice_server,
        &bob,
        &bob_server,
        base + 3_000,
        false,
        7,
    );
    admit(
        &bob,
        &bob_server,
        &alice,
        &alice_server,
        &renewed,
        base + 3_001,
    );
    accept(&bob, &bob_server, &alice_server, &renewed, base + 3_002).await;

    assert_eq!(
        state(&alice, local, peer),
        Some(AccountContactState::Accepted)
    );
    assert_eq!(
        state(&bob, peer, local),
        Some(AccountContactState::Accepted)
    );
    bounded(alice_server.shutdown()).await;
    bounded(bob_server.shutdown()).await;
}

/// The same after the unblock, with the formerly blocked account asking: its removal already
/// ended the friendship here, so its new request is admitted and the blocker accepts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blocked_account_can_ask_again_after_an_unblock() {
    let (alice, _alice_dir) = account();
    let (bob, _bob_dir) = account();
    let alice_server = bounded(BuddyServer::start(alice.clone())).await;
    let bob_server = bounded(BuddyServer::start(bob.clone())).await;
    let local = alice_server.account();
    let peer = bob_server.account();
    befriend(&alice, &alice_server, &bob, &bob_server).await;
    let base = now_ms();

    let blocked = alice
        .friend_private_decisions()
        .block_ending_friendship(alice_server.node.signing_device(), peer, base + 1_000)
        .unwrap();
    deliver_removals(&alice, &alice_server, &bob_server, blocked.ended).await;
    alice
        .friend_private_decisions()
        .unblock(alice_server.node.signing_device(), peer, base + 2_000)
        .unwrap();

    let renewed = ask(
        &bob,
        &bob_server,
        &alice,
        &alice_server,
        base + 3_000,
        false,
        9,
    );
    admit(
        &alice,
        &alice_server,
        &bob,
        &bob_server,
        &renewed,
        base + 3_001,
    );
    accept(&alice, &alice_server, &bob_server, &renewed, base + 3_002).await;

    assert_eq!(
        state(&alice, local, peer),
        Some(AccountContactState::Accepted)
    );
    assert_eq!(
        state(&bob, peer, local),
        Some(AccountContactState::Accepted)
    );
    bounded(alice_server.shutdown()).await;
    bounded(bob_server.shutdown()).await;
}

/// Bob's clock is four minutes behind Alice's. His request is sent right after her unblock but
/// is signed before it by his clock; the skew allowance keeps it current, so Alice lists,
/// accepts, and both sides become friends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_four_minutes_behind_can_refriend_after_an_unblock() {
    let (alice, _alice_dir) = account();
    let (bob, _bob_dir) = account();
    let alice_server = bounded(BuddyServer::start(alice.clone())).await;
    let bob_server = bounded(BuddyServer::start(bob.clone())).await;
    let local = alice_server.account();
    let peer = bob_server.account();
    befriend(&alice, &alice_server, &bob, &bob_server).await;
    let base = now_ms();

    let blocked = alice
        .friend_private_decisions()
        .block_ending_friendship(alice_server.node.signing_device(), peer, base + 1_000)
        .unwrap();
    deliver_removals(&alice, &alice_server, &bob_server, blocked.ended).await;
    alice
        .friend_private_decisions()
        .unblock(alice_server.node.signing_device(), peer, base + 2_000)
        .unwrap();

    let renewed = ask(
        &bob,
        &bob_server,
        &alice,
        &alice_server,
        base + 3_000 - 4 * 60 * 1_000,
        false,
        13,
    );
    admit(
        &alice,
        &alice_server,
        &bob,
        &bob_server,
        &renewed,
        base + 3_001,
    );

    let listed = contact(&alice, local, peer).expect("the renewed request is listed");
    assert_eq!(listed.state, AccountContactState::Pending);
    assert!(
        listed.can_accept,
        "the slow peer's request is acceptable: {listed:?}"
    );
    assert_eq!(listed.request_id, Some(renewed.request_id));

    accept(&alice, &alice_server, &bob_server, &renewed, base + 3_002).await;
    assert_eq!(
        state(&alice, local, peer),
        Some(AccountContactState::Accepted)
    );
    assert_eq!(
        state(&bob, peer, local),
        Some(AccountContactState::Accepted)
    );
    bounded(alice_server.shutdown()).await;
    bounded(bob_server.shutdown()).await;
}

/// Old pending requests on both sides, and one device of each account offline through the
/// unblock, do not hide the renewed request: the newest request is the one the peer accepts,
/// and every device converges on the friendship after it syncs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn old_pending_requests_and_offline_devices_do_not_hide_a_renewed_request() {
    let (alice, _alice_dir) = account();
    let (alice_offline, _alice_offline_dir) = fresh_sibling(&alice);
    let (bob, _bob_dir) = account();
    let (bob_offline, _bob_offline_dir) = fresh_sibling(&bob);
    let alice_server = bounded(BuddyServer::start(alice.clone())).await;
    let alice_offline_server = bounded(BuddyServer::start(alice_offline.clone())).await;
    let bob_server = bounded(BuddyServer::start(bob.clone())).await;
    let bob_offline_server = bounded(BuddyServer::start(bob_offline.clone())).await;
    let local = alice_server.account();
    let peer = bob_server.account();
    let base = now_ms();

    // Both sides hold pending requests: Alice's request is Bob's inbound row and Bob's request
    // is Alice's, so each account has both an in and an out row.
    let from_alice = ask(
        &alice,
        &alice_server,
        &bob,
        &bob_server,
        base + 1,
        false,
        11,
    );
    admit(
        &bob,
        &bob_server,
        &alice,
        &alice_server,
        &from_alice,
        base + 2,
    );
    let from_bob = ask(
        &bob,
        &bob_server,
        &alice,
        &alice_server,
        base + 3,
        false,
        12,
    );
    admit(
        &alice,
        &alice_server,
        &bob,
        &bob_server,
        &from_bob,
        base + 4,
    );
    // Every device knows the old state; then the two offline devices stop syncing.
    sync_from(&alice_offline, &alice_offline_server, &alice_server).await;
    sync_from(&bob_offline, &bob_offline_server, &bob_server).await;

    alice
        .friend_private_decisions()
        .block(alice_server.node.signing_device(), peer, base + 100)
        .unwrap();
    alice
        .friend_private_decisions()
        .unblock(alice_server.node.signing_device(), peer, base + 200)
        .unwrap();
    let renewed = ask(
        &alice,
        &alice_server,
        &bob,
        &bob_server,
        base + 300,
        true,
        21,
    );
    admit(
        &bob,
        &bob_server,
        &alice,
        &alice_server,
        &renewed,
        base + 301,
    );

    let listed = contact(&bob, peer, local).expect("the renewed request is listed");
    assert_eq!(listed.state, AccountContactState::Pending);
    assert!(
        listed.can_accept,
        "the renewed request is acceptable: {listed:?}"
    );
    assert_eq!(
        listed.request_id,
        Some(renewed.request_id),
        "an old pending row must not mask the renewed request"
    );
    accept(&bob, &bob_server, &alice_server, &renewed, base + 302).await;
    assert_eq!(
        state(&alice, local, peer),
        Some(AccountContactState::Accepted)
    );

    // The devices that sat out the block, the unblock and the acceptance sync afterwards.
    sync_from(&alice_offline, &alice_offline_server, &alice_server).await;
    sync_from(&bob_offline, &bob_offline_server, &bob_server).await;
    for app in [&alice, &alice_offline] {
        assert_eq!(state(app, local, peer), Some(AccountContactState::Accepted));
    }
    for app in [&bob, &bob_offline] {
        assert_eq!(state(app, peer, local), Some(AccountContactState::Accepted));
    }

    bounded(alice_offline_server.shutdown()).await;
    bounded(bob_offline_server.shutdown()).await;
    bounded(alice_server.shutdown()).await;
    bounded(bob_server.shutdown()).await;
}
