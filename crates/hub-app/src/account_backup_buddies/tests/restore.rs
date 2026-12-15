use super::*;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    wire::ContactState,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sibling_serves_its_own_sealed_copy_only_to_the_signed_endpoint() {
    let (source, _source_dir) = account();
    let (target, _target_dir) = fresh_sibling(&source);
    let from = bounded(BuddyServer::start(source.clone())).await;
    let to = bounded(BuddyServer::start(target.clone())).await;
    let backup = source
        .export_account_state(Some(&root(&source)), preferences(), &mut OsEntropy)
        .unwrap();
    source
        .keep_own_backup_for_buddies(backup.bytes(), now_ms())
        .unwrap();
    let signer = root(&target);
    let endpoint = to.node.endpoint();
    let address = from.node.endpoint().addr();
    let claimant = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
    let wrong = protocol::fetch_held_copies(
        endpoint,
        address.clone(),
        signer.root(),
        IrohEndpointId::from_bytes([9; 32]),
    )
    .await;
    assert!(wrong.is_err());
    let copies = bounded(protocol::fetch_held_copies(
        endpoint,
        address,
        signer.root(),
        claimant,
    ))
    .await
    .unwrap();
    assert!(
        copies
            .iter()
            .any(|(_, bytes)| bytes.as_slice() == backup.bytes())
    );
    to.shutdown().await;
    from.shutdown().await;
}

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
            .current_checkpoint(local)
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
    let incomplete_adoption = target
        .adopt_account_backup(Some(&target_root), &incomplete)
        .unwrap();
    assert_eq!(
        incomplete_adoption.contacts, 0,
        "a snapshot contact without its request is not a restored friendship"
    );
    assert!(
        target
            .finish_account_backup_adoption(incomplete_adoption.ciphertext_hash)
            .unwrap()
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
                == crate::account_backup_buddies::RetrieveOutcome::Kept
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
        crate::read_account_backup_file(&path).unwrap().state
    };
    let adopted = target
        .adopt_account_backup(Some(&target_root), &bytes)
        .unwrap();
    assert_eq!(adopted.contacts, 1);
    let view = target.current_checkpoint(local).unwrap();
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
            hub_core::wire::ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "after restore",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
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

/// #65 follow-up: the device that sealed a backup is removed by the device first restored from
/// it, and that one is lost too. A device restored after both holds the removal, signed into
/// governance, but none of the lane cutoffs it committed. The same copy must still bring back
/// the friend the removed device asked, the friend whose request it accepted, and its Space.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_sealed_by_a_device_removed_since_restores_its_friends_and_spaces() {
    restore_after_the_author_is_removed(RemovedAuthorCopy::Exact).await;
}

/// The removing device held more than the older copy restored later: a friendship the removed
/// device made after sealing it. The older copy stays unresolved even after the removing
/// device is gone. The copy whose heads reproduce the commitment brings all three friends back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_backup_than_the_removal_saw_requires_a_proved_opening() {
    restore_after_the_author_is_removed(RemovedAuthorCopy::Older).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cutoff_003_offline_author_after_removal() {
    restore_after_the_author_is_removed(RemovedAuthorCopy::Offline).await;
}

#[test]
fn cutoff_003_changed_attempt_cannot_begin_the_reviewed_file() {
    use hub_store::RestoreBackupSearchWindow;
    use std::time::Duration;

    let (app, _dir) = account();
    let root = root(&app);
    let local = root.root().account_id();
    let backup = app
        .export_account_state(Some(&root), preferences(), &mut OsEntropy)
        .unwrap();
    let other = app
        .export_account_state(Some(&root), preferences(), &mut OsEntropy)
        .unwrap();
    let now = now_ms();
    let window = RestoreBackupSearchWindow {
        opened_ms: now,
        until_ms: now + 60_000,
        skipped: false,
        started_empty: false,
    };
    app.store()
        .write_restore_backup_search_window(window)
        .unwrap();
    app.store()
        .account_backup_adoptions()
        .offer(local, other.bytes())
        .unwrap();
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    assert!(matches!(
        app.adopt_account_backup_if_current(&root, backup.bytes(), held.ciphertext_hash),
        Err(crate::AccountBackupImportError::Changed)
    ));
    let (entered, release) =
        crate::account_state_import::pause_restore_adoption_at_begin(Some(local));
    let worker = Arc::clone(&app);
    let adoption = std::thread::spawn(move || {
        worker.adopt_account_backup_if_current(&root, held.blob(), held.ciphertext_hash)
    });
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    let changed = app
        .store()
        .write_restore_backup_search_window(RestoreBackupSearchWindow {
            opened_ms: now + 1,
            ..window
        });
    release.send(()).unwrap();
    changed.unwrap();
    assert!(matches!(
        adoption.join().unwrap(),
        Err(crate::AccountBackupImportError::Changed)
    ));
    let still_held = app.pending_account_backup_adoption().unwrap().unwrap();
    assert_eq!(still_held.blob(), other.bytes());
    assert!(!still_held.begun());
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RemovedAuthorCopy {
    Exact,
    Older,
    Offline,
}

async fn restore_after_the_author_is_removed(case: RemovedAuthorCopy) {
    let (author, _author_dir) = account();
    let (asked, _asked_dir) = account();
    let (asker, _asker_dir) = account();
    let (later, _later_dir) = account();
    let author_server = bounded(BuddyServer::start(author.clone())).await;
    let asked_server = bounded(BuddyServer::start(asked.clone())).await;
    let asker_server = bounded(BuddyServer::start(asker.clone())).await;
    let later_server = bounded(BuddyServer::start(later.clone())).await;
    // Both lane kinds a removal freezes: the acceptance of the author's own request, and the
    // author's acceptance of a request.
    befriend(&author, &author_server, &asked, &asked_server).await;
    befriend(&asker, &asker_server, &author, &author_server).await;
    let local = author_server.account();
    let device = author_server.node.signing_device();
    let space = author
        .scoped_rooms()
        .create_space(device, "Kept", now_ms())
        .unwrap();
    assert_eq!(
        author
            .scoped_rooms()
            .reconcile_space_directory_for_test(device, now_ms()),
        1
    );
    let backup = author
        .export_account_state(Some(&root(&author)), preferences(), &mut OsEntropy)
        .unwrap()
        .bytes()
        .to_vec();
    let identity = author.store().local_identity().unwrap().unwrap();
    let removed = (identity.device_id(), identity.device_generation());
    let held = if case == RemovedAuthorCopy::Older {
        befriend(&author, &author_server, &later, &later_server).await;
        author
            .export_account_state(Some(&root(&author)), preferences(), &mut OsEntropy)
            .unwrap()
            .bytes()
            .to_vec()
    } else {
        backup.clone()
    };

    let (survivor, _survivor_dir) = fresh_sibling(&author);
    let adopted = survivor
        .adopt_account_backup(Some(&root(&survivor)), &held)
        .unwrap();
    let proved_contacts = if case == RemovedAuthorCopy::Older {
        3
    } else {
        2
    };
    assert_eq!(adopted.contacts, proved_contacts);
    let (reports, failure) = survivor.devices().revoke_many(root(&survivor), &[removed]);
    assert!(failure.is_none(), "{failure:?}");
    assert_eq!(reports.len(), 1);

    let (restored, _restored_dir) = fresh_sibling(&survivor);
    install_derived_manifest_history(&restored, local);
    if case == RemovedAuthorCopy::Older {
        let waiting = restored
            .adopt_account_backup(Some(&root(&restored)), &backup)
            .unwrap();
        assert_eq!(waiting.contacts, 0);
        assert!(waiting.lanes_left > 0);
    }
    if case != RemovedAuthorCopy::Exact {
        let identity = survivor.store().local_identity().unwrap().unwrap();
        let (_, failure) = restored.devices().revoke_many(
            root(&restored),
            &[(identity.device_id(), identity.device_generation())],
        );
        assert!(failure.is_none(), "{failure:?}");
    }
    if case == RemovedAuthorCopy::Offline {
        // The original author never receives the removal. A relationship event alone does
        // not move its account-core source sequence.
        befriend(&later, &later_server, &author, &author_server).await;
        let author_root = root(&author);
        let later_copy = author
            .export_account_state(Some(&author_root), preferences(), &mut OsEntropy)
            .unwrap();
        let open = |blob| {
            decode_canonical_body::<hub_core::account_state_export::AccountStateExport>(
                &author_root.open_account_backup(blob).unwrap(),
            )
            .unwrap()
        };
        let earlier_snapshot = open(backup.as_slice());
        let later_snapshot = open(later_copy.bytes());
        let author_seq = |snapshot: &hub_core::account_state_export::AccountStateExport| {
            snapshot
                .account_carry
                .as_slice()
                .iter()
                .map(|op| &op.unsigned.id_body)
                .filter(|body| (body.author_device_id, body.author_device_generation) == removed)
                .map(|body| body.source_seq)
                .max()
                .unwrap_or_default()
        };
        assert_eq!(author_seq(&earlier_snapshot), author_seq(&later_snapshot));
        assert!(author_seq(&later_snapshot) <= reports[0].frozen_seq);
        assert_eq!(later_snapshot.relationships.len(), 3);
        let peer = later_server.account();
        let later_pair = later_snapshot
            .relationships
            .as_slice()
            .iter()
            .find(|pair| pair.descriptor.peer_account == peer)
            .unwrap();
        assert!(later_pair.records.as_slice().iter().any(|record| {
            decode_canonical_body::<hub_core::relationship::SignedRelationshipEvent>(
                record.value.as_slice(),
            )
            .is_ok_and(|event| {
                let body = event.unsigned.id_body;
                body.account_id == local
                    && (body.author_device_id, body.author_device_generation) == removed
            })
        }));
        let frontier = restored.store().governance().frontier(local).unwrap();
        let adopted = restored
            .adopt_account_backup(Some(&root(&restored)), later_copy.bytes())
            .unwrap();
        assert_eq!(
            restored.store().governance().frontier(local).unwrap(),
            frontier,
            "adopting the offline copy must not sign a new cutoff"
        );
        assert!(
            !restored
                .current_checkpoint(local)
                .unwrap()
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| contact.peer_account == peer
                    && contact.state == ContactState::ACCEPTED)
        );
        assert!(adopted.lanes_left > 0);
        assert!(
            restored
                .store()
                .parked_backup_relationships(local)
                .unwrap()
                .iter()
                .any(|pair| pair.descriptor.peer_account == peer)
        );
        assert_eq!(
            restored
                .pending_account_backup_adoption()
                .unwrap()
                .unwrap()
                .blob(),
            later_copy.bytes(),
        );
        assert!(
            restored
                .store()
                .own_account_backup_versions()
                .state(local)
                .unwrap()
                .adopted_floor
                .is_none()
        );
        assert!(
            restored
                .finish_account_backup_adoption(adopted.ciphertext_hash)
                .unwrap()
        );
        assert!(
            restored
                .store()
                .found_restore_copies()
                .unwrap()
                .iter()
                .any(|(hash, blob)| *hash == adopted.ciphertext_hash && blob == later_copy.bytes())
        );
    }
    if case == RemovedAuthorCopy::Older {
        let frontier = restored.store().governance().frontier(local).unwrap();
        let waiting = restored
            .adopt_account_backup(Some(&root(&restored)), &backup)
            .unwrap();
        assert_eq!(
            waiting.contacts, 0,
            "a backup alone cannot extend the removal's commitment"
        );
        // R-H1: an adoption that left the friends' frozen lanes out is no descendant of the
        // copy, so the next backup of this device does not name it.
        assert!(
            restored
                .store()
                .own_account_backup_versions()
                .state(local)
                .unwrap()
                .adopted_floor
                .is_none(),
            "a restore that refused records does not raise the adopted floor"
        );
        assert_eq!(
            restored.store().governance().frontier(local).unwrap(),
            frontier
        );
        assert!(
            restored
                .finish_account_backup_adoption(waiting.ciphertext_hash)
                .unwrap()
        );
    }
    let frontier = restored.store().governance().frontier(local).unwrap();
    let adopted = restored
        .adopt_account_backup(Some(&root(&restored)), &held)
        .unwrap();
    assert_eq!(adopted.contacts, proved_contacts);
    assert_eq!(adopted.contacts_failed, 0);
    assert_eq!(adopted.spaces, 1);
    assert_eq!(
        restored.store().governance().frontier(local).unwrap(),
        frontier
    );
    let view = restored.current_checkpoint(local).unwrap();
    for friend in [asked_server.account(), asker_server.account()] {
        assert!(
            view.snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| contact.peer_account == friend
                    && contact.state == ContactState::ACCEPTED),
            "friend {friend:?} is back"
        );
    }
    assert!(
        view.snapshot
            .id_body
            .space_directory
            .as_slice()
            .iter()
            .any(|entry| entry.room_id == space.room_id)
    );
    // The removal stands: the restored copy brings back no authority.
    let listed = restored.devices().list().unwrap().devices;
    assert!(listed.iter().any(|listed| {
        (listed.device_id, listed.device_generation) == removed
            && listed.status == crate::DeviceAuthorityStatus::Revoked
    }));
    // Resuming the same copy uses the same proved cutoffs.
    let frontier = restored.store().governance().frontier(local).unwrap();
    let again = restored
        .adopt_account_backup(Some(&root(&restored)), &held)
        .unwrap();
    assert_eq!(again.contacts, proved_contacts);
    assert_eq!(
        restored.store().governance().frontier(local).unwrap(),
        frontier
    );
    bounded(later_server.shutdown()).await;
    bounded(asker_server.shutdown()).await;
    bounded(asked_server.shutdown()).await;
    bounded(author_server.shutdown()).await;
}

/// What a recovery-word restore installs (`hub_store::account_restore`): every earlier manifest
/// of the account, derived from its verified governance.
pub(super) fn install_derived_manifest_history(app: &HubApp, account: AccountId) {
    let authority = app.current_manifest_authority(account).unwrap();
    let governance =
        hub_viewbase::validate_complete_governance(account, authority.operations()).unwrap();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest(), authority.operations())
        .unwrap();
    for manifest in hub_viewbase::historical_manifests(&governance, authority.operations()) {
        catalog
            .validate_and_insert_from_trusted_anchor(&manifest, authority.manifest().manifest_id)
            .unwrap();
        app.store()
            .manifests()
            .put_trusted(&catalog.validated_manifest(manifest.manifest_id).unwrap())
            .unwrap();
    }
    app.rebuild_account_view(account).unwrap();
}
