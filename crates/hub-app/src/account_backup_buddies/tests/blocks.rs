//! BKP-03: an account that blocked a friend, blocked a stranger, ignored a request and trusts
//! two buddies seals a backup one buddy holds, and a device restored from the words gets the
//! copy back with the friend and its name, both blocks, the ignore still in force, and both
//! buddies listed while the second is offline, and seals a new copy itself.
use super::*;
use crate::AccountContactState;
use hub_core::codec::decode_canonical_body;
use std::collections::BTreeMap;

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
async fn blocks_an_ignore_and_two_buddies_survive_a_buddy_restore() {
    let (owner, _owner_dir) = account();
    let (buddy, _buddy_dir) = account();
    let (second, _second_dir) = account();
    let (blocked, _blocked_dir) = account();
    let (asker, _asker_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let buddy_server = bounded(BuddyServer::start(buddy.clone())).await;
    let blocked_server = bounded(BuddyServer::start(blocked.clone())).await;
    let asker_server = bounded(BuddyServer::start(asker.clone())).await;
    let second_server = bounded(BuddyServer::start(second.clone())).await;
    let local = owner_server.account();
    befriend(&owner, &owner_server, &buddy, &buddy_server).await;
    befriend(&owner, &owner_server, &second, &second_server).await;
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
    let ignored_at = now_ms();
    owner
        .friend_private_decisions()
        .ignore(
            owner_server.node.signing_device(),
            asker_server.account(),
            asked.request_id,
            ignored_at,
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
    owner
        .set_backup_buddy(Some(&owner_root), second_server.account(), true)
        .unwrap();
    second
        .set_backup_buddy(Some(&root(&second)), local, true)
        .unwrap();
    let backup = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .expect("a blocked friend, a blocked stranger and an ignored request export");
    let snapshot: hub_core::account_state_export::AccountStateExport =
        decode_canonical_body(&owner_root.open_account_backup(backup.bytes()).unwrap()).unwrap();
    assert_eq!(snapshot.blocks.len(), 2);
    assert_eq!(
        snapshot
            .ext
            .ignores
            .as_ref()
            .map(|ignores| ignores.as_slice().to_vec()),
        Some(vec![hub_core::account_state_export::ExportIgnore {
            account_id: asker_server.account(),
            ignored_at_ms: ignored_at,
        }]),
        "the ignore travels with its signed time"
    );
    assert_eq!(
        snapshot.ext.buddy_trust.as_ref().map(|trust| trust.len()),
        Some(2)
    );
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

    // The second buddy goes offline before the loss.
    let second_account = second_server.account();
    bounded(second_server.shutdown()).await;

    // Full loss: a device restored from the words fetches the copy from the online buddy.
    let (target, _target_dir) = fresh_sibling(&owner);
    assert!(target.open_restore_backup_search(now_ms()));
    let target_server = bounded(BuddyServer::start(target.clone())).await;
    let target_root = root(&target);
    assert!(
        matches!(
            bounded(retrieve_backup_for_restore(
                &target,
                target_server.node.endpoint(),
                buddy_server.node.endpoint().addr(),
                target_root.root(),
                target_server.node.identity().iroh_endpoint_id(),
            ))
            .await,
            crate::account_backup_buddies::RetrieveOutcome::Copies {
                journaled: true,
                ..
            }
        ),
        "the buddy copy arrives"
    );
    let pending = target.pending_account_backup_adoption().unwrap().unwrap();
    let copy = pending.blob().to_vec();
    let (adopted, decision) = target
        .adopt_restore_account_backup(&target_root, &copy, pending.ciphertext_hash)
        .unwrap();
    assert!(adopted.is_complete());
    assert!(target.finish_account_backup_reviewed(&decision).unwrap());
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
    // An ignored request is not a friendship to win back: the ignore stays in force.
    assert_eq!(
        state(&target, local, asker_server.account()),
        Some(AccountContactState::Ignored),
        "the ignored requester stays ignored"
    );
    assert_eq!(
        state(&target, local, stranger),
        Some(AccountContactState::Blocked),
        "the blocked stranger stays blocked"
    );
    // Both buddies list at once from the carried statements, the second one offline.
    let buddies = target.backup_buddies_status().unwrap().buddies;
    for peer in [buddy_server.account(), second_account] {
        assert!(
            buddies
                .iter()
                .any(|buddy| buddy.account == peer && buddy.trusted),
            "a buddy of the lost device is a buddy at once"
        );
    }
    // Remove lifts a restored ignore, which has no request of its own here, and a merge of the
    // older copy does not bring it back.
    target
        .friend_private_decisions()
        .remove_restored_ignore(asker_server.account())
        .unwrap();
    assert_eq!(
        state(&target, local, asker_server.account()),
        None,
        "Remove lifts it"
    );
    target.merge_account_backup(&target_root, &copy).unwrap();
    assert_eq!(
        state(&target, local, asker_server.account()),
        None,
        "a merge does not bring a removed ignore back"
    );
    // The ignore stands again for the rest of the run.
    target
        .store()
        .keep_restored_ignores(
            local,
            &BTreeMap::from([(asker_server.account(), ignored_at)]),
        )
        .unwrap();
    // A new request from the ignored account inside the cooldown is filed with the ignore:
    // listed ignored at once, then ignored for real by the friend re-sync.
    crate::friend_test_support::know_peer(&target, &asker);
    let target_card = target
        .prepared_local_hub_card(now_ms())
        .unwrap()
        .unwrap()
        .card()
        .clone();
    let asked_again = asker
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
            &target_card,
            hub_core::friend::FriendDisplayName::new("Asker".to_owned()).unwrap(),
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &target,
        target_server.node.signing_device(),
        &asked_again.request,
        asker
            .current_manifest_authority(asker_server.account())
            .unwrap()
            .operations(),
        now_ms(),
    )
    .unwrap();
    target.rebuild_account_view(local).unwrap();
    assert_eq!(
        state(&target, local, asker_server.account()),
        Some(AccountContactState::Ignored),
        "a new request inside the cooldown lists ignored"
    );
    // No request notice in the window before the re-sync ignores it: the snapshot holds no
    // pending row the user can accept, which is what the friend watcher tells.
    assert!(
        !target
            .project_account(local, now_ms())
            .unwrap()
            .contacts
            .iter()
            .any(|contact| contact.state == AccountContactState::Pending && contact.can_accept),
        "no friend request notice before the settle"
    );
    let view = target.current_checkpoint(local).unwrap();
    crate::friend_resync::settle_restored_ignores(
        &target,
        target_server.node.signing_device(),
        &view,
        local,
        Some(asker_server.account()),
    );
    target.rebuild_account_view(local).unwrap();
    assert!(target.store().restored_ignores(local).unwrap().is_empty());
    let view = target.current_checkpoint(local).unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == asker_server.account()
                    && contact.state == hub_core::wire::ContactState::IGNORED
                    && contact.request_id == Some(asked_again.request_id)
            }),
        "the new request is ignored for real"
    );
    assert_eq!(
        state(&target, local, asker_server.account()),
        Some(AccountContactState::Ignored)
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
