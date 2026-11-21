//! REC-11 (rank 35): a device restored without a backup re-links with the friends that prove
//! they still hold its restore grant, by a root-signed RELINK and an ordinary friend request.
use super::*;
use crate::account_restore::relink::{RelinkOutcome, needs_relink, relink_holder};

/// A friend answers a RELINK the owner's root signs with its own invite, only while it holds
/// the owner as an accepted friend; an invite must name the friend that was asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friend_answers_a_relink_with_its_invite_only_while_it_holds_the_friendship() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let (stranger, _stranger_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    let stranger_server = bounded(BuddyServer::start(stranger.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let friend_addr = friend_server.node.endpoint().addr();

    let invite = bounded(crate::account_backup_buddies::fetch_relink_invite(
        owner_server.node.endpoint(),
        friend_addr.clone(),
        root(&owner).root(),
        owner_server.node.identity().iroh_endpoint_id(),
        friend_server.account(),
    ))
    .await
    .unwrap()
    .expect("an accepted friend answers with its invite");
    assert_eq!(
        invite.discovery().unwrap().account_id,
        friend_server.account()
    );

    // An invite of another account than the one asked is refused.
    assert!(
        bounded(crate::account_backup_buddies::fetch_relink_invite(
            owner_server.node.endpoint(),
            friend_addr.clone(),
            root(&owner).root(),
            owner_server.node.identity().iroh_endpoint_id(),
            stranger_server.account(),
        ))
        .await
        .is_err()
    );
    // A stranger's root gets nothing: the friend does not hold it as a friend.
    assert!(
        bounded(crate::account_backup_buddies::fetch_relink_invite(
            stranger_server.node.endpoint(),
            friend_addr,
            root(&stranger).root(),
            stranger_server.node.identity().iroh_endpoint_id(),
            friend_server.account(),
        ))
        .await
        .unwrap()
        .is_none()
    );
    bounded(stranger_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// A device of the account with no friendship (as after a restore without a backup) re-links
/// with a proven friend: its friend request reaches the friend's device, whose request admission
/// and re-sync (`crate::friend_resync`, not running in this fixture) then answer it. A friend
/// that is already a contact needs no re-link.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_device_without_friends_sends_a_proven_friend_a_request() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let (restored, _restored_dir) = fresh_sibling(&owner);
    let restored_server = bounded(BuddyServer::start(restored.clone())).await;
    crate::friend_test_support::know_peer(&restored, &friend);
    crate::friend_test_support::know_peer(&friend, &restored);
    assert!(!needs_relink(&owner, local, friend_server.account()));
    assert!(needs_relink(&restored, local, friend_server.account()));

    let outcome = relink_holder(
        &restored,
        restored_server.node.endpoint(),
        restored_server.node.identity(),
        &restored_server.node.shared_signing_device(),
        root(&restored).root(),
        friend_server.node.endpoint().addr(),
        friend_server.account(),
    )
    .await;
    assert_eq!(outcome, RelinkOutcome::Requested);
    // The friend still holds the account as an accepted friend; only its acceptance can make
    // the restored device's contact accepted, never the request itself.
    assert!(!needs_relink(&friend, friend_server.account(), local));
    assert!(
        restored
            .current_view(local)
            .unwrap()
            .contact(friend_server.account())
            .is_none_or(|contact| contact.state != hub_core::wire::ContactState::ACCEPTED)
    );
    bounded(restored_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}
