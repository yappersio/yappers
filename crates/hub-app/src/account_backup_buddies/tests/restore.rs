use super::*;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    wire::ContactState,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_restore_recovers_the_peers_acceptance_and_sends_a_dm() {
    restored_friendship(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn buddy_restore_recovers_the_peers_acceptance_and_sends_a_dm() {
    restored_friendship(true).await;
}

async fn restored_friendship(via_buddy: bool) {
    let (owner, _owner_dir) = account();
    let (friend, _friend_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&owner, &owner_server, &friend, &friend_server).await;
    let owner_root = root(&owner);
    let friend_root = root(&friend);
    let earlier = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    let backup = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    let plaintext = owner_root.open_account_backup(backup.bytes()).unwrap();
    let snapshot: hub_core::account_state_export::AccountStateExport =
        decode_canonical_body(&plaintext).unwrap();
    assert_eq!(snapshot.relationships.len(), 1);
    println!(
        "restore relationship bytes per friend: {}",
        postcard::to_allocvec(&snapshot.relationships.as_slice()[0])
            .unwrap()
            .len()
    );
    let (target, target_dir) = fresh_sibling(&owner);
    let local = owner_server.account();
    let target_server = bounded(BuddyServer::start(target.clone())).await;
    let target_root = root(&target);
    assert!(
        target
            .current_account_view(local)
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .is_empty()
    );
    let mut incomplete = snapshot.clone();
    let mut relationships = incomplete.relationships.into_inner();
    relationships[0].records = BoundedVec::new(
        relationships[0].records.as_slice().iter()
            .filter(|record| record.record_kind != hub_core::relationship_publication::RelationshipDocumentRecordKind::MAILBOX_REQUEST)
            .cloned().collect(),
    ).unwrap();
    incomplete.relationships = BoundedVec::new(relationships).unwrap();
    let older_version = hub_core::account_backup::decode_account_backup(earlier.bytes())
        .unwrap()
        .envelope
        .unsigned
        .metadata
        .backup_version;
    let incomplete = owner_root
        .seal_account_backup(
            older_version,
            hub_core::account_state_export::ACCOUNT_STATE_EXPORT_SCHEMA,
            &encode_canonical_body(&incomplete).unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    assert_eq!(
        target
            .adopt_account_backup(Some(&target_root), &incomplete)
            .unwrap()
            .contacts,
        0,
        "a snapshot contact without its request is not a restored friendship"
    );
    let bytes = if via_buddy {
        owner
            .set_backup_buddy(Some(&owner_root), friend_server.account(), true)
            .unwrap();
        friend
            .set_backup_buddy(Some(&friend_root), local, true)
            .unwrap();
        owner
            .keep_own_backup_for_buddies(backup.bytes(), now_ms())
            .unwrap();
        bounded(protocol::meet(
            &owner,
            owner_server.node.endpoint(),
            friend_server.account(),
            now_ms(),
        ))
        .await
        .unwrap();
        assert!(
            bounded(retrieve_backup_for_restore(
                &target,
                target_server.node.endpoint(),
                friend_server.node.endpoint().addr(),
                target_root.root(),
                target_server.node.identity().iroh_endpoint_id()
            ))
            .await
        );
        target
            .pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .blob()
            .to_vec()
    } else {
        let path = target_dir.path().join("friendship.backup");
        std::fs::write(&path, backup.bytes()).unwrap();
        crate::read_account_backup_file(&path).unwrap()
    };
    let adopted = target
        .adopt_account_backup(Some(&target_root), &bytes)
        .unwrap();
    assert_eq!(adopted.contacts, 1);
    let view = target.current_account_view(local).unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == friend_server.account()
                && contact.state == ContactState::ACCEPTED)
    );
    let delivery = target
        .friend_packet_authoring()
        .enqueue(
            target_server.node.shared_signing_device(),
            target.current_manifest_authority(local).unwrap(),
            friend_server.account(),
            hub_core::wire::ContentType::new(hub_store::MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned())
                .unwrap(),
            b"after restore",
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let authority = target
        .prepare_packet_authority(&delivery.envelope, target_server.node.signing_device())
        .unwrap();
    let packet = hub_core::friend::FriendPacketBody {
        version: WireVersion::new(),
        authority: authority.carrier,
        packet: delivery.envelope.clone(),
        ext: Default::default(),
    };
    let receipt = bounded(hub_net::FriendPacketClient::new().send(
        target_server.node.endpoint(),
        friend_server.node.endpoint().addr(),
        &packet,
        &authority.page_plan,
    ))
    .await
    .unwrap();
    target
        .deliveries()
        .apply_receipt_exchange(&receipt, now_ms())
        .unwrap();
    assert!(
        friend
            .store()
            .inbox()
            .lookup_receipt(delivery.envelope.packet_id)
            .unwrap()
            .is_some()
    );
    bounded(target_server.shutdown()).await;
    bounded(friend_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}
