//! Owner request 2026-11-06: a trusted friend's copy pulled on a working device lists what it
//! would add, and its merge adds only that: nothing this device holds is removed, and a newer
//! local record (a removal, a newer copy) stands.
use super::*;
use hub_core::{ids::RoomId, wire::ContactState};
use std::collections::BTreeSet;

/// A Space `app` creates and records in its account's directory.
fn create_space(app: &Arc<HubApp>, server: &BuddyServer, name: &str) -> RoomId {
    let rooms = app.scoped_rooms();
    let room_id = rooms
        .create_space(server.node.signing_device(), name, now_ms())
        .unwrap()
        .room_id;
    rooms.reconcile_space_directory_for_test(server.node.signing_device(), now_ms());
    room_id
}

fn listed_spaces(app: &HubApp) -> BTreeSet<RoomId> {
    crate::scoped_room::local_space_directory(app)
        .unwrap()
        .entries()
        .iter()
        .map(|entry| entry.room_id)
        .collect()
}

fn friends_of(app: &HubApp, account: AccountId) -> BTreeSet<AccountId> {
    app.current_checkpoint(account)
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == ContactState::ACCEPTED)
        .map(|contact| contact.peer_account)
        .collect()
}

/// The stored relationship document of `local` with `peer`, as bytes.
fn relationship_document(app: &HubApp, local: AccountId, peer: AccountId) -> Option<Vec<u8>> {
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(
        hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: local,
            peer_account: peer,
            generation: 1,
        },
    )
    .unwrap();
    app.store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .map(|stored| stored.bytes)
}

fn friend_ids(preview: &crate::AccountBackupMergePreview) -> Vec<AccountId> {
    preview
        .friends
        .iter()
        .map(|friend| friend.account_id)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fxa_a_friend_newly_eligible_after_preview_needs_fresh_consent() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let from = bounded(BuddyServer::start(owner.clone())).await;
    let peer = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &from, &friend, &peer).await;
    let copy = owner
        .export_account_state(Some(&root(&owner)), preferences(), &mut OsEntropy)
        .unwrap();
    let (target, _target_dir) = fresh_sibling(&owner);
    let local = bounded(BuddyServer::start(target.clone())).await;
    target.replace_app_password_open_root(Some(root(&target)));
    let device = local.node.signing_device();
    target
        .friend_private_decisions()
        .block(device, peer.account(), now_ms())
        .unwrap();
    let changed = |_| crate::AccountBackupImportError::Changed;
    let review = || {
        HubApp::request_backup_merge_offer(
            async { target.stage_swarm_merge_offer(&root(&target), copy.bytes().to_vec()) },
            changed,
        )
    };
    let (before, id) = review().await.unwrap();
    assert!(before.preview.friends.is_empty());
    target
        .friend_private_decisions()
        .unblock(device, peer.account(), now_ms() + 1)
        .unwrap();
    assert_eq!(
        friend_ids(
            &target
                .preview_account_backup_merge(&root(&target), copy.bytes())
                .unwrap()
        ),
        vec![peer.account()]
    );
    let result =
        HubApp::act_on_backup_merge_offer(id.unwrap(), target.merge_reviewed_backup(), changed)
            .await;
    assert!(
        matches!(result, Err(crate::AccountBackupImportError::Changed)),
        "{result:?}"
    );
    assert!(relationship_document(&target, local.account(), peer.account()).is_none());
    let (after, id) = review().await.unwrap();
    assert_eq!(friend_ids(&after.preview), vec![peer.account()]);
    HubApp::act_on_backup_merge_offer(id.unwrap(), target.merge_reviewed_backup(), changed)
        .await
        .unwrap();
    assert!(friends_of(&target, local.account()).contains(&peer.account()));
    bounded(local.shutdown()).await;
    bounded(peer.shutdown()).await;
    bounded(from.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friends_copy_lists_and_merges_only_what_this_device_lacks() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let shared = create_space(&owner, &owner_server, "Shared");
    let copy = owner
        .export_account_state(Some(&root(&owner)), preferences(), &mut OsEntropy)
        .unwrap();
    let (target, _target_dir) = fresh_sibling(&owner);
    let target_server = bounded(BuddyServer::start(target.clone())).await;
    let target_root = root(&target);
    let only_here = create_space(&target, &target_server, "Only here");

    let preview = target
        .preview_account_backup_merge(&target_root, copy.bytes())
        .unwrap();
    assert_eq!(friend_ids(&preview), vec![friend_server.account()]);
    assert_eq!(preview.spaces, vec![shared]);
    assert_eq!(preview.preferences, preferences());
    assert!(preview.created_at_ms.is_some());
    assert!(
        target.pending_account_backup_adoption().unwrap().is_none(),
        "a preview writes nothing"
    );

    let merged = target
        .merge_account_backup(&target_root, copy.bytes())
        .unwrap();
    assert_eq!((merged.contacts, merged.spaces), (1, 1));
    assert_eq!(merged.preferences, Some(preferences()));
    // Review M1: a merge keeps no journal row, so an interruption never resumes it as a restore.
    assert!(target.pending_account_backup_adoption().unwrap().is_none());
    assert!(target.restore_backup_preferences().is_none());
    let listed = listed_spaces(&target);
    assert!(
        listed.contains(&only_here),
        "a Space only this device has stays"
    );
    assert!(listed.contains(&shared));
    assert!(friends_of(&target, local).contains(&friend_server.account()));
    let again = target
        .preview_account_backup_merge(&target_root, copy.bytes())
        .unwrap();
    assert!(
        again.friends.is_empty() && again.spaces.is_empty(),
        "nothing is left to add"
    );
    bounded(target_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friend_removed_after_the_copy_stays_removed_and_is_not_listed() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let owner_root = root(&owner);
    let copy = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    owner
        .friend_private_decisions()
        .remove_friend(
            owner_server.node.signing_device(),
            friend_server.account(),
            now_ms(),
        )
        .unwrap();
    assert!(!friends_of(&owner, local).contains(&friend_server.account()));

    let preview = owner
        .preview_account_backup_merge(&owner_root, copy.bytes())
        .unwrap();
    assert!(
        preview.friends.is_empty(),
        "the removal is newer than the copy"
    );
    let pair = relationship_document(&owner, local, friend_server.account());
    assert!(pair.is_some());
    let merged = owner
        .merge_account_backup(&owner_root, copy.bytes())
        .unwrap();
    assert_eq!(merged.contacts, 0);
    assert!(
        merged.is_complete(),
        "an intentional removal needs no retry: {merged:?}"
    );
    assert_eq!(
        relationship_document(&owner, local, friend_server.account()),
        pair,
        "the removed friend's pair takes no record from the copy"
    );
    assert!(owner.pending_account_backup_adoption().unwrap().is_none());
    assert!(!friends_of(&owner, local).contains(&friend_server.account()));
    assert!(
        owner
            .store()
            .pending_backup_friends(local, None, 16)
            .unwrap()
            .is_empty(),
        "a removed friend gets no recovery request"
    );
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_friend_stays_removed_when_the_copy_carries_an_unheld_event() {
    use hub_core::{
        codec::decode_canonical_body, relationship::SignedRelationshipEvent,
        relationship_publication::RelationshipDocumentRecordKind, wire::RelationshipEventKind,
    };
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let owner_root = root(&owner);
    let copy = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    let plaintext = owner_root.open_account_backup(copy.bytes()).unwrap();
    let snapshot: hub_core::account_state_export::AccountStateExport =
        decode_canonical_body(&plaintext).unwrap();
    let acceptance = snapshot
        .relationships
        .as_slice()
        .iter()
        .flat_map(|relationship| relationship.records.as_slice())
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT)
        .filter_map(|record| {
            decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice()).ok()
        })
        .find(|event| event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED)
        .expect("the copy holds the acceptance")
        .unsigned
        .event_id;

    owner
        .friend_private_decisions()
        .remove_friend(
            owner_server.node.signing_device(),
            friend_server.account(),
            now_ms(),
        )
        .unwrap();
    assert!(!friends_of(&owner, local).contains(&friend_server.account()));
    // The copy carries one lane this device no longer holds; the removal is still newer.
    owner
        .store()
        .relationships()
        .remove_event_for_test(local, acceptance)
        .unwrap();
    let preview = owner
        .preview_account_backup_merge(&owner_root, copy.bytes())
        .unwrap();
    assert!(
        preview.friends.is_empty(),
        "the removal is newer than the copy's acceptance"
    );
    let merged = owner
        .merge_account_backup(&owner_root, copy.bytes())
        .unwrap();
    assert_eq!(merged.contacts, 0);
    assert!(
        owner
            .store()
            .pending_backup_friends(local, None, 16)
            .unwrap()
            .is_empty(),
        "a removed friend gets no recovery request from an older copy"
    );
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// A peer this device blocked since the copy was made takes nothing from it: no friend comes
/// back and no relationship record of the pair is written, though this device holds none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_blocked_after_the_copy_gets_no_relationship_records() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let copy = owner
        .export_account_state(Some(&root(&owner)), preferences(), &mut OsEntropy)
        .unwrap();
    let (target, _target_dir) = fresh_sibling(&owner);
    let target_server = bounded(BuddyServer::start(target.clone())).await;
    let target_root = root(&target);
    target
        .friend_private_decisions()
        .block(
            target_server.node.signing_device(),
            friend_server.account(),
            now_ms(),
        )
        .unwrap();
    assert!(relationship_document(&target, local, friend_server.account()).is_none());

    let preview = target
        .preview_account_backup_merge(&target_root, copy.bytes())
        .unwrap();
    assert!(preview.friends.is_empty(), "a blocked peer is not listed");
    let merged = target
        .merge_account_backup(&target_root, copy.bytes())
        .unwrap();
    assert_eq!(merged.contacts, 0);
    assert!(
        merged.is_complete(),
        "a blocked peer needs no retry: {merged:?}"
    );
    assert!(
        relationship_document(&target, local, friend_server.account()).is_none(),
        "the blocked peer's pair takes no record from the copy"
    );
    assert!(!friends_of(&target, local).contains(&friend_server.account()));
    assert!(
        target
            .store()
            .own_account_backup_versions()
            .state(local)
            .unwrap()
            .adopted_floor
            .is_none(),
        "a merge that left the blocked pair alone is not a descendant of the copy"
    );
    bounded(target_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_copy_adds_only_its_subset_and_never_lowers_the_lineage() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let owner_root = root(&owner);
    let older = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    let shared = create_space(&owner, &owner_server, "Shared");
    let newer = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    let (target, _target_dir) = fresh_sibling(&owner);
    let target_root = root(&target);

    let from_older = target
        .preview_account_backup_merge(&target_root, older.bytes())
        .unwrap();
    assert_eq!(friend_ids(&from_older), vec![friend_server.account()]);
    assert!(
        from_older.spaces.is_empty(),
        "the older copy predates the Space"
    );
    let from_newer = target
        .preview_account_backup_merge(&target_root, newer.bytes())
        .unwrap();
    assert_eq!(friend_ids(&from_newer), vec![friend_server.account()]);
    assert_eq!(from_newer.spaces, vec![shared]);

    target
        .merge_account_backup(&target_root, newer.bytes())
        .unwrap();
    let lineage = target
        .store()
        .own_account_backup_versions()
        .state(local)
        .unwrap();
    assert!(lineage.adopted_floor.is_some());
    let after = target
        .preview_account_backup_merge(&target_root, older.bytes())
        .unwrap();
    assert!(
        after.friends.is_empty() && after.spaces.is_empty(),
        "the older copy has nothing to add"
    );
    let merged = target
        .merge_account_backup(&target_root, older.bytes())
        .unwrap();
    assert_eq!(merged.relation, crate::AccountBackupVersionRelation::Older);
    assert_eq!((merged.contacts, merged.spaces), (0, 0));
    assert_eq!(
        target
            .store()
            .own_account_backup_versions()
            .state(local)
            .unwrap(),
        lineage,
        "an older copy never moves the device backwards"
    );
    assert!(listed_spaces(&target).contains(&shared));
    assert!(friends_of(&target, local).contains(&friend_server.account()));
    assert!(!crate::account_restore::backup_search::chose_fresh_start(
        &target
    ));
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// R-M3: a friend's last known name this device learned stays: a merge never replaces it with
/// the copy's older one, and a restore-mode adoption keeps names the copy does not carry.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adopting_a_copy_keeps_the_names_this_device_learned() {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let local = owner_server.account();
    let copy = owner
        .export_account_state(Some(&root(&owner)), preferences(), &mut OsEntropy)
        .unwrap();
    let (target, _target_dir) = fresh_sibling(&owner);
    let target_server = bounded(BuddyServer::start(target.clone())).await;
    let target_root = root(&target);
    let later_friend = AccountId::from_bytes([0x5e; 32]);
    target
        .store()
        .remember_contact_last_known_name(local, friend_server.account(), "Newer name")
        .unwrap();
    target
        .store()
        .remember_contact_last_known_name(local, later_friend, "Added later")
        .unwrap();

    target
        .merge_account_backup(&target_root, copy.bytes())
        .unwrap();
    let names = target.store().contact_last_known_names(local).unwrap();
    assert_eq!(
        names.get(&friend_server.account()).map(String::as_str),
        Some("Newer name"),
        "the copy's older name never replaces the newer local one"
    );
    target
        .adopt_account_backup(Some(&target_root), copy.bytes())
        .unwrap();
    let names = target.store().contact_last_known_names(local).unwrap();
    assert_eq!(
        names.get(&later_friend).map(String::as_str),
        Some("Added later"),
        "a restore keeps a name the copy does not carry"
    );
    assert_eq!(
        names.get(&friend_server.account()).map(String::as_str),
        Some("Newer name")
    );
    bounded(target_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}
