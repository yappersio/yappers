//! BKP-03: an account that blocked a friend, blocked a stranger and ignored a request seals a
//! backup its buddy holds, and a device restored from the words gets the copy back with the
//! friend and its name and both blocks, never lists the ignored requester as a friend being
//! restored, and seals a new copy itself.
use super::*;
use crate::AccountContactState;
use hub_core::codec::decode_canonical_body;

/// What the friend list shows for `peer` (the projection the app's snapshot carries), and the
/// name it shows.
fn listed(
    app: &HubApp,
    owner: AccountId,
    peer: AccountId,
) -> Option<(AccountContactState, Option<String>)> {
    app.project_account(owner, now_ms())
        .unwrap()
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == peer)
        .map(|contact| {
            (
                contact.state,
                contact.profile.map(|profile| profile.display_name),
            )
        })
}

fn state(app: &HubApp, owner: AccountId, peer: AccountId) -> Option<AccountContactState> {
    listed(app, owner, peer).map(|(state, _)| state)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blocked_friend_a_blocked_stranger_and_an_ignored_request_survive_a_buddy_restore() {
    let (owner, _owner_dir) = account();
    let (buddy, _buddy_dir) = account();
    let (blocked, _blocked_dir) = account();
    let (asker, _asker_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let buddy_server = bounded(BuddyServer::start(buddy.clone())).await;
    let blocked_server = bounded(BuddyServer::start(blocked.clone())).await;
    let asker_server = bounded(BuddyServer::start(asker.clone())).await;
    let local = owner_server.account();
    befriend(&owner, &owner_server, &buddy, &buddy_server).await;
    befriend(&owner, &owner_server, &blocked, &blocked_server).await;
    // The friend is blocked as the product blocks one: the block, then the friendship ends.
    owner
        .friend_private_decisions()
        .block_ending_friendship(
            owner_server.node.signing_device(),
            blocked_server.account(),
            now_ms(),
        )
        .unwrap();
    let stranger = AccountId::from_bytes([0x5c; 32]);
    owner
        .friend_private_decisions()
        .block(owner_server.node.signing_device(), stranger, now_ms())
        .unwrap();
    // A request the owner ignores.
    crate::friend_test_support::know_peer(&owner, &asker);
    crate::friend_test_support::know_peer(&asker, &owner);
    let owner_card = owner
        .prepared_local_hub_card(now_ms())
        .unwrap()
        .unwrap()
        .card()
        .clone();
    let asked = asker
        .friend_authoring()
        .request(
            asker_server.node.shared_signing_device(),
            asker
                .current_manifest_authority(asker_server.account())
                .unwrap(),
            asker
                .prepared_local_hub_card(now_ms())
                .unwrap()
                .unwrap()
                .card(),
            &owner_card,
            hub_core::friend::FriendDisplayName::new("Asker".to_owned()).unwrap(),
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &owner,
        owner_server.node.signing_device(),
        &asked.request,
        asker
            .current_manifest_authority(asker_server.account())
            .unwrap()
            .operations(),
        now_ms(),
    )
    .unwrap();
    owner.rebuild_account_view(local).unwrap();
    owner
        .friend_private_decisions()
        .ignore(
            owner_server.node.signing_device(),
            asker_server.account(),
            asked.request_id,
            now_ms(),
        )
        .unwrap();
    owner.rebuild_account_view(local).unwrap();
    assert_eq!(
        state(&owner, local, blocked_server.account()),
        Some(AccountContactState::Blocked)
    );
    assert_eq!(
        state(&owner, local, asker_server.account()),
        Some(AccountContactState::Ignored)
    );

    let shown_name = listed(&owner, local, buddy_server.account()).and_then(|(_, name)| name);
    // The buddy copy: the export must not refuse the blocks and the ignore.
    let owner_root = root(&owner);
    let buddy_root = root(&buddy);
    owner
        .set_backup_buddy(Some(&owner_root), buddy_server.account(), true)
        .unwrap();
    buddy
        .set_backup_buddy(Some(&buddy_root), local, true)
        .unwrap();
    let backup = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .expect("a blocked friend, a blocked stranger and an ignored request export");
    let snapshot: hub_core::account_state_export::AccountStateExport =
        decode_canonical_body(&owner_root.open_account_backup(backup.bytes()).unwrap()).unwrap();
    assert_eq!(snapshot.blocks.len(), 2);
    owner
        .keep_own_backup_for_buddies(backup.bytes(), now_ms())
        .unwrap();
    bounded(protocol::meet(
        &owner,
        owner_server.node.endpoint(),
        buddy_server.account(),
        now_ms(),
    ))
    .await
    .unwrap();

    // Full loss: a device restored from the words fetches the copy from the online buddy.
    let (target, _target_dir) = fresh_sibling(&owner);
    let target_server = bounded(BuddyServer::start(target.clone())).await;
    let target_root = root(&target);
    assert!(
        bounded(retrieve_backup_for_restore(
            &target,
            target_server.node.endpoint(),
            buddy_server.node.endpoint().addr(),
            target_root.root(),
            target_server.node.identity().iroh_endpoint_id(),
        ))
        .await
            == crate::account_backup_buddies::RetrieveOutcome::Kept,
        "the buddy copy arrives"
    );
    let copy = target
        .pending_account_backup_adoption()
        .unwrap()
        .unwrap()
        .blob()
        .to_vec();
    let adopted = target
        .adopt_account_backup(Some(&target_root), &copy)
        .unwrap();
    assert_eq!(adopted.blocks, 2);
    let (friend_state, friend_name) = listed(&target, local, buddy_server.account()).unwrap();
    assert_eq!(
        friend_state,
        AccountContactState::Accepted,
        "the friend is back"
    );
    assert_eq!(
        friend_name, shown_name,
        "the friend comes back with the name the lost device showed (#181)"
    );
    assert_eq!(
        state(&target, local, blocked_server.account()),
        Some(AccountContactState::Blocked),
        "the blocked friend stays blocked"
    );
    // An ignored request is not a friendship to win back: never listed as restoring.
    assert_ne!(
        state(&target, local, asker_server.account()),
        Some(AccountContactState::Restoring),
        "the ignored requester is not a friend being restored"
    );
    assert_eq!(
        state(&target, local, stranger),
        Some(AccountContactState::Blocked),
        "the blocked stranger stays blocked"
    );
    // The restored device seals its own copy.
    let again = target
        .export_account_state(Some(&target_root), preferences(), &mut OsEntropy)
        .expect("the restored device re-exports");
    target
        .keep_own_backup_for_buddies(again.bytes(), now_ms())
        .unwrap();

    bounded(target_server.shutdown()).await;
    bounded(asker_server.shutdown()).await;
    bounded(blocked_server.shutdown()).await;
    bounded(buddy_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}
