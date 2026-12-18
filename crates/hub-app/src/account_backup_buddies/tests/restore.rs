use super::*;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    wire::ContactState,
};
use hub_store::{BackupDecisionIntent, BackupDecisionMode, BackupSettingsDisposition};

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
    let (incomplete_adoption, incomplete_review) = target
        .adopt_settings_account_backup(&target_root, &incomplete)
        .unwrap();
    assert_eq!(
        incomplete_adoption.contacts, 0,
        "a snapshot contact without its request is not a restored friendship"
    );
    assert!(
        target
            .finish_account_backup_reviewed(&incomplete_review)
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
        assert!(matches!(
            bounded(retrieve_backup_for_restore(
                &target,
                target_server.node.endpoint(),
                friend_server.node.endpoint().addr(),
                target_root.root(),
                target_server.node.identity().iroh_endpoint_id()
            ))
            .await,
            crate::account_backup_buddies::RetrieveOutcome::Copies {
                journaled: true,
                ..
            }
        ));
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
    let adopted = if via_buddy {
        let now = now_ms();
        target
            .store()
            .write_restore_backup_search_window(hub_store::RestoreBackupSearchWindow {
                opened_ms: now,
                until_ms: now + 60_000,
                skipped: false,
                started_empty: false,
            })
            .unwrap();
        let held = target.pending_account_backup_adoption().unwrap().unwrap();
        target
            .adopt_restore_account_backup(&target_root, &bytes, held.ciphertext_hash)
            .unwrap()
            .0
    } else {
        target
            .adopt_account_backup(Some(&target_root), &bytes)
            .unwrap()
    };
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
async fn cutoff_003_secondary_repairs_parked_events_with_only_new_openings() {
    restore_after_the_author_is_removed(RemovedAuthorCopy::Secondary).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cutoff_003_offline_author_after_removal() {
    restore_after_the_author_is_removed(RemovedAuthorCopy::Offline).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cutoff_003_owner_opening_does_not_cover_a_later_acceptance() {
    restore_after_the_author_is_removed(RemovedAuthorCopy::LatePeerAcceptance).await;
}

fn open_search(app: &HubApp) {
    let now = now_ms();
    app.store()
        .write_restore_backup_search_window(hub_store::RestoreBackupSearchWindow {
            opened_ms: now,
            until_ms: now + 60_000,
            skipped: false,
            started_empty: false,
        })
        .unwrap();
}

fn signed_history(session: &RootVaultSession, state: &[u8]) -> Vec<Vec<u8>> {
    use hub_core::{
        account_state_export::{ACCOUNT_HISTORY_EXPORT_SCHEMA, AccountHistoryPart},
        dm_history::{DecodedDmHistoryEntry, DmHistoryDelete, DmHistoryEntry},
        wire::ActivityDirection,
    };
    let owner = session.root().account_id();
    let signed = hub_core::account_backup::decode_account_backup(state)
        .unwrap()
        .envelope
        .unsigned;
    (0..2)
        .map(|index| {
            let entry = DmHistoryEntry::encode(
                u64::from(index) + 1,
                AccountId::from_bytes([42; 32]),
                &DecodedDmHistoryEntry::Delete(DmHistoryDelete {
                    target: hub_store::dm_id_fixtures::bound_id(owner, index as u8 + 1),
                    direction: ActivityDirection::SENT,
                    deleted_at_ms: now_ms(),
                    ext: Default::default(),
                }),
            )
            .unwrap();
            let part = AccountHistoryPart {
                version: WireVersion::new(),
                owner,
                exported_at_ms: now_ms(),
                index,
                last: index == 1,
                entries: BoundedVec::new(vec![entry]).unwrap(),
                ext: Default::default(),
            };
            session
                .seal_account_backup_with(
                    signed.metadata.backup_version,
                    ACCOUNT_HISTORY_EXPORT_SCHEMA,
                    &encode_canonical_body(&part).unwrap(),
                    signed.ext.clone(),
                    &mut OsEntropy,
                )
                .unwrap()
        })
        .collect()
}

fn select_file(
    app: &HubApp,
    blob: &[u8],
    history: &[Vec<u8>],
) -> hub_store::PendingAccountBackupAdoption {
    let review = app
        .review_account_backup_file_for_restore(blob, history)
        .unwrap();
    assert_eq!(review.intent(), BackupDecisionIntent::Current);
    app.select_account_backup_reviewed(&review, blob, history)
        .unwrap()
}

#[test]
fn cutoff_003_skipped_selection_can_be_imported_manually_after_reopen() {
    let (app, directory) = account();
    let session = root(&app);
    let owner = session.root().account_id();
    let file = app
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let history = signed_history(&session, file.bytes());
    open_search(&app);
    select_file(&app, file.bytes(), &history);
    let manual = |app: &HubApp, parts: &[Vec<u8>]| {
        let review = app.review_account_backup_decision(
            file.bytes(),
            parts,
            BackupDecisionMode::Settings,
            BackupDecisionIntent::Current,
            BackupSettingsDisposition::ApplyReviewed,
        )?;
        app.adopt_account_backup_reviewed(&root(app), &review, file.bytes(), parts, false)?;
        Ok::<_, crate::AccountBackupImportError>(review)
    };
    assert!(matches!(
        manual(&app, &history),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert!(app.skip_restore_backup_search());
    drop(session);
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(matches!(
        manual(&app, &[]),
        Err(crate::AccountBackupImportError::Changed)
    ));
    let decision = manual(&app, &history).unwrap();
    assert!(matches!(
        app.adopt_settings_account_backup(&root(&app), file.bytes()),
        Err(crate::AccountBackupImportError::Changed)
    ));
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    let saved = app
        .store()
        .account_backup_adoptions()
        .resume_decision(owner)
        .unwrap()
        .unwrap();
    assert_eq!(saved.history, history);
    assert_eq!(saved.review.as_ref(), Some(&decision));
    assert!(app.finish_account_backup_reviewed(&decision).unwrap());
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
}

#[test]
fn cutoff_003_skipped_history_offers_a_choice_before_importing_a_different_file() {
    use crate::AccountBackupImportError;
    let (source, _source_dir) = account();
    let signer = root(&source);
    let a = source
        .export_account_state(Some(&signer), preferences(), &mut OsEntropy)
        .unwrap();
    let b = source
        .export_account_state(Some(&signer), preferences(), &mut OsEntropy)
        .unwrap();
    let history = signed_history(&signer, a.bytes());
    let (app, directory) = fresh_sibling(&source);
    let owner = signer.root().account_id();
    open_search(&app);
    let held = select_file(&app, a.bytes(), &history);
    assert!(matches!(
        app.adopt_settings_account_backup(&root(&app), b.bytes()),
        Err(AccountBackupImportError::Changed)
    ));
    assert!(app.skip_restore_backup_search());
    let Err(AccountBackupImportError::SkippedSelectionHasHistory { skipped_hash, .. }) =
        app.adopt_settings_account_backup(&root(&app), b.bytes())
    else {
        panic!("a skipped selection with history needs an actionable choice");
    };
    assert_eq!(skipped_hash, held.ciphertext_hash);
    drop(app);

    // Cancelling leaves the exact selected file available, even without its original path.
    let app = HubApp::open(Some(directory.path())).unwrap();
    let journal = app.store().account_backup_adoptions();
    let saved = journal
        .selected_decision(journal.restore_identity(owner).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(saved.pending, held);
    assert_eq!(saved.history, history);
    let session = root(&app);
    let (_, first) = app
        .adopt_settings_account_backup(&session, saved.pending.blob())
        .unwrap();
    assert_eq!(journal.reviewed_history(&first).unwrap(), Some(history));
    assert!(app.finish_account_backup_reviewed(&first).unwrap());
    let (_, second) = app
        .adopt_settings_account_backup(&session, b.bytes())
        .unwrap();
    drop(session);
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    let (_, resumed) = app.resume_account_backup(&root(&app), b.bytes()).unwrap();
    assert_eq!(resumed.as_ref(), Some(&second));
    assert_eq!(
        app.store()
            .account_backup_adoptions()
            .reviewed_history(&second)
            .unwrap(),
        Some(vec![])
    );
    assert!(app.finish_account_backup_reviewed(&second).unwrap());
}

#[test]
fn cutoff_003_discarding_skipped_history_requires_the_exact_replacement_review() {
    let (source, _dir) = account();
    let signer = root(&source);
    let export = || {
        source
            .export_account_state(Some(&signer), preferences(), &mut OsEntropy)
            .unwrap()
    };
    let (a, b, newer) = (export(), export(), export());
    let (first, second) = (
        signed_history(&signer, a.bytes()),
        signed_history(&signer, b.bytes()),
    );
    let (app, directory) = fresh_sibling(&source);
    open_search(&app);
    let held = select_file(&app, a.bytes(), &first);
    assert!(app.skip_restore_backup_search());
    let session = root(&app);
    let prompt = |intent, settings| {
        let decision = app
            .review_account_backup_decision(
                b.bytes(),
                &second,
                BackupDecisionMode::Settings,
                intent,
                settings,
            )
            .unwrap();
        let Err(crate::AccountBackupImportError::SkippedSelectionHasHistory {
            replacement,
            skipped_hash,
        }) = app.adopt_account_backup_reviewed(&session, &decision, b.bytes(), &second, false)
        else {
            panic!("replacement needs explicit consent");
        };
        assert_eq!(skipped_hash, held.ciphertext_hash);
        assert_eq!(*replacement, decision);
        replacement
    };
    let stale = prompt(
        BackupDecisionIntent::Current,
        BackupSettingsDisposition::ApplyReviewed,
    );
    assert!(
        !app.offer_retrieved_backup_for_restore(newer.bytes())
            .unwrap()
    );
    assert!(matches!(
        app.adopt_settings_replacing_skipped_backup(&session, &stale, b.bytes(), &second),
        Err(crate::AccountBackupImportError::Changed)
    ));
    let exact = prompt(
        BackupDecisionIntent::ConfirmOlder,
        BackupSettingsDisposition::KeepLocal,
    );
    assert!(matches!(
        app.adopt_settings_replacing_skipped_backup(&session, &exact, b.bytes(), &[]),
        Err(crate::AccountBackupImportError::Changed)
    ));
    let journal = app.store().account_backup_adoptions();
    let owner = signer.root().account_id();
    let saved = journal
        .selected_decision(journal.restore_identity(owner).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(saved.pending, held);
    assert_eq!(saved.history, first);
    let result = app
        .adopt_settings_replacing_skipped_backup(&session, &exact, b.bytes(), &second)
        .unwrap();
    assert!(result.preferences.is_none());
    drop(session);
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    let saved = app
        .store()
        .account_backup_adoptions()
        .resume_decision(owner)
        .unwrap()
        .unwrap();
    assert_eq!(saved.pending.blob(), b.bytes());
    assert_eq!(saved.history, second);
    assert_eq!(saved.review.as_ref(), Some(exact.as_ref()));
    assert!(app.finish_account_backup_reviewed(&exact).unwrap());
}

#[test]
fn cutoff_003_middle_file_requires_review_against_newest_offer() {
    let (source, _dir) = account();
    let session = root(&source);
    let export = || {
        source
            .export_account_state(Some(&session), preferences(), &mut OsEntropy)
            .unwrap()
    };
    let (a, b, c) = (export(), export(), export());
    let first = signed_history(&session, a.bytes());
    let second = signed_history(&session, b.bytes());
    let (app, directory) = fresh_sibling(&source);
    open_search(&app);
    let held = select_file(&app, a.bytes(), &first);
    assert!(!app.offer_retrieved_backup_for_restore(c.bytes()).unwrap());
    assert!(matches!(
        app.stage_account_backup_for_restore(b.bytes()),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert!(matches!(
        app.review_account_backup_file_for_restore(b.bytes(), &first),
        Err(crate::AccountBackupImportError::Changed)
    ));
    let cancelled = app
        .review_account_backup_file_for_restore(b.bytes(), &second)
        .unwrap();
    assert_eq!(cancelled.intent(), BackupDecisionIntent::ConfirmOlder);
    assert!(cancelled.newest_known().unwrap() > cancelled.version());
    let selected = |app: &HubApp| {
        let journal = app.store().account_backup_adoptions();
        let attempt = journal
            .restore_identity(session.root().account_id())
            .unwrap();
        journal.selected_decision(attempt).unwrap().unwrap()
    };
    assert_eq!(selected(&app).pending, held);
    assert_eq!(selected(&app).history, first);
    let decision = app
        .review_older_account_backup_for_restore(b.bytes(), &second, held.ciphertext_hash)
        .unwrap();
    assert!(matches!(
        app.select_account_backup_reviewed(&decision, b.bytes(), &first),
        Err(crate::AccountBackupImportError::Changed)
    ));
    app.select_account_backup_reviewed(&decision, b.bytes(), &second)
        .unwrap();
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    let saved = selected(&app);
    assert_eq!(saved.pending.blob(), b.bytes());
    assert_eq!(saved.history, second);
    assert_eq!(saved.settings, BackupSettingsDisposition::KeepLocal);
}

#[test]
fn cutoff_003_older_warning_expires_when_only_the_floor_changes() {
    let (source, _source_directory) = account();
    let session = root(&source);
    let export = || {
        source
            .export_account_state(Some(&session), preferences(), &mut OsEntropy)
            .unwrap()
    };
    let older = export();
    let selected = export();
    let newer = export();
    let (target, _target_directory) = fresh_sibling(&source);
    open_search(&target);
    let selection = target
        .stage_account_backup_for_restore(selected.bytes())
        .unwrap();
    let review = target
        .review_older_account_backup_for_restore(older.bytes(), &[], selection.ciphertext_hash)
        .unwrap();
    assert!(
        !target
            .offer_retrieved_backup_for_restore(newer.bytes())
            .unwrap()
    );
    assert_eq!(
        target.pending_account_backup_adoption().unwrap().unwrap(),
        selection
    );
    assert!(matches!(
        target.select_account_backup_reviewed(&review, older.bytes(), &[]),
        Err(crate::AccountBackupImportError::Changed)
    ));
    // Remembering only the held hash must never let a stale review through.
    assert_eq!(
        target
            .pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .ciphertext_hash,
        selection.ciphertext_hash
    );
    assert!(matches!(
        target.stage_account_backup_for_restore(older.bytes()),
        Err(crate::AccountBackupImportError::Changed)
    ));
    let fresh = target
        .review_older_account_backup_for_restore(older.bytes(), &[], selection.ciphertext_hash)
        .unwrap();
    assert!(matches!(
        target.select_account_backup_reviewed(&fresh, older.bytes(), &[vec![1]]),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert_eq!(
        target
            .select_account_backup_reviewed(&fresh, older.bytes(), &[])
            .unwrap()
            .blob(),
        older.bytes()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cutoff_003_narrower_copy_leaves_other_parked_evidence() {
    use hub_core::{
        account_state_export::{ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport},
        relationship_publication::RelationshipDocumentRecordKind,
    };

    let (source, _source_directory) = account();
    let (peer, _peer_directory) = account();
    let source_server = bounded(BuddyServer::start(source.clone())).await;
    let peer_server = bounded(BuddyServer::start(peer.clone())).await;
    befriend(&source, &source_server, &peer, &peer_server).await;
    let session = root(&source);
    let owner = session.root().account_id();
    source
        .set_backup_buddy(Some(&session), peer_server.account(), true)
        .unwrap();
    let earlier = source
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let full = source
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let mut snapshot: AccountStateExport =
        decode_canonical_body(&session.open_account_backup(full.bytes()).unwrap()).unwrap();
    let parked = snapshot.relationships.as_slice()[0].clone();
    assert!(snapshot.ext.buddy_trust.is_some());
    let mut subset = parked.clone();
    subset.records = BoundedVec::new(
        parked
            .records
            .as_slice()
            .iter()
            .filter(|record| record.record_kind != RelationshipDocumentRecordKind::MAILBOX_REQUEST)
            .cloned()
            .collect(),
    )
    .unwrap();
    assert_ne!(parked.records, subset.records);
    snapshot.relationships = BoundedVec::new(vec![subset]).unwrap();
    let version = hub_core::account_backup::decode_account_backup(earlier.bytes())
        .unwrap()
        .envelope
        .unsigned
        .metadata
        .backup_version;
    let narrow = session
        .seal_account_backup(
            version,
            ACCOUNT_STATE_EXPORT_SCHEMA,
            &encode_canonical_body(&snapshot).unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    let full_hash = hub_core::account_backup::decode_account_backup(full.bytes())
        .unwrap()
        .envelope
        .unsigned
        .ciphertext_hash;
    let (target, _target_directory) = fresh_sibling(&source);
    target
        .store()
        .park_backup_relationships(owner, std::slice::from_ref(&parked))
        .unwrap();
    target
        .store()
        .keep_found_restore_copy(full_hash, full.bytes())
        .unwrap();
    let target_root = root(&target);
    target.set_friend_backup_policy(false, || Ok(())).unwrap();
    let (_, decision) = target
        .adopt_settings_account_backup(&target_root, &narrow)
        .unwrap();
    assert!(!target.friend_backup_exchange_enabled());
    assert!(
        target
            .keep_own_backup_for_buddies(full.bytes(), now_ms())
            .is_err()
    );
    assert!(target.finish_account_backup_reviewed(&decision).unwrap());
    assert_eq!(
        target.store().parked_backup_relationships(owner).unwrap(),
        vec![parked.clone()]
    );
    assert!(
        target
            .store()
            .found_restore_copies()
            .unwrap()
            .iter()
            .any(|(hash, blob)| *hash == full_hash && blob.as_slice() == full.bytes())
    );
    // A new peer device extends both the verified closure and the manifest history.
    let (_sibling, _directory) = fresh_sibling(&peer);
    let authority = peer
        .current_manifest_authority(peer_server.account())
        .unwrap();
    let mut richer = parked.clone();
    richer.peer_governance = BoundedVec::new(authority.operations().to_vec()).unwrap();
    let mut manifests = parked.peer_manifests.as_slice().to_vec();
    manifests.push(authority.manifest().clone());
    richer.peer_manifests = BoundedVec::new(manifests).unwrap();
    assert!(richer.peer_governance.len() > parked.peer_governance.len());
    snapshot.relationships = BoundedVec::new(vec![richer]).unwrap();
    let version = hub_core::account_backup::decode_account_backup(full.bytes())
        .unwrap()
        .envelope
        .unsigned
        .metadata
        .backup_version;
    let extension = session
        .seal_account_backup(
            version,
            ACCOUNT_STATE_EXPORT_SCHEMA,
            &encode_canonical_body(&snapshot).unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    let (adopted, decision) = target
        .adopt_settings_account_backup(&target_root, &extension)
        .unwrap();
    assert!(adopted.is_complete(), "{adopted:?}");
    let store = target.store();
    assert!(store.parked_backup_relationships(owner).unwrap().is_empty());
    let state = store.own_account_backup_versions().state(owner).unwrap();
    assert_eq!(state.adopted_floor, Some(version));
    assert!(target.finish_account_backup_reviewed(&decision).unwrap());
    bounded(peer_server.shutdown()).await;
    bounded(source_server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cutoff_003_damaged_recovery_rows_isolate_only_the_parked_peer() {
    use redb::{ReadableDatabase, TableDefinition};

    let (source, _source_dir) = account();
    let (first, _first_dir) = account();
    let (second, _second_dir) = account();
    let local = bounded(BuddyServer::start(source.clone())).await;
    let damaged = bounded(BuddyServer::start(first.clone())).await;
    let healthy = bounded(BuddyServer::start(second.clone())).await;
    befriend(&source, &local, &first, &damaged).await;
    befriend(&source, &local, &second, &healthy).await;
    let owner = local.account();
    let ignored = AccountId::from_bytes([54; 32]);
    source
        .store()
        .keep_restored_ignores(
            owner,
            &std::collections::BTreeMap::from([(ignored, now_ms())]),
        )
        .unwrap();
    let file = source
        .export_account_state(Some(&root(&source)), preferences(), &mut OsEntropy)
        .unwrap();
    let (target, directory) = fresh_sibling(&source);
    let path = target.store().database_path();
    drop(target);

    let key = |peer: AccountId| [owner.as_bytes().as_slice(), peer.as_bytes()].concat();
    let rows = [
        (
            "parked_backup_relationships",
            key(damaged.account()),
            vec![2, 9, 8],
        ),
        ("restored_ignores", key(healthy.account()), vec![1]),
        ("restored_ignores", key(ignored), vec![1, 2, 3]),
    ];
    {
        let database = hub_store::open_database_file(&path, false).unwrap();
        let write = database.begin_write().unwrap();
        for (name, key, bytes) in &rows {
            write
                .open_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
                .insert(key.as_slice(), bytes.as_slice())
                .unwrap();
        }
        write.commit().unwrap();
    }
    let check = |app: &HubApp, result: &crate::AccountBackupAdoption| {
        assert!(!result.is_complete());
        assert!(result.lanes_left > 0);
        assert_eq!(result.omitted_metadata, 1);
        let view = app.current_checkpoint(owner).unwrap();
        let accepted = |peer| {
            view.snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|row| row.peer_account == peer && row.state == ContactState::ACCEPTED)
        };
        assert!(accepted(healthy.account()));
        assert!(!accepted(damaged.account()));
        assert_eq!(
            app.store()
                .own_account_backup_versions()
                .state(owner)
                .unwrap()
                .adopted_floor,
            None
        );
        assert!(
            app.store()
                .found_restore_copies()
                .unwrap()
                .iter()
                .any(|(hash, bytes)| {
                    *hash == result.ciphertext_hash && bytes.as_slice() == file.bytes()
                })
        );
        // The strict export reader must still report incomplete coverage.
        assert!(matches!(
            app.store().backup_recovery_rows(owner),
            Err(hub_store::StoreError::Corrupt(_))
        ));
    };
    let target = HubApp::open(Some(directory.path())).unwrap();
    let (result, decision) = target
        .adopt_settings_account_backup(&root(&target), file.bytes())
        .unwrap();
    check(&target, &result);
    drop(target);
    let target = HubApp::open(Some(directory.path())).unwrap();
    let (replayed, saved) = target
        .resume_account_backup(&root(&target), file.bytes())
        .unwrap();
    assert_eq!(saved.as_ref(), Some(&decision));
    check(&target, &replayed);
    assert!(target.finish_account_backup_reviewed(&decision).unwrap());
    drop(target);
    {
        let database = hub_store::open_database_file(&path, true).unwrap();
        let read = database.begin_read().unwrap();
        for (name, key, original) in rows {
            let table = read
                .open_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap();
            assert_eq!(
                table.get(key.as_slice()).unwrap().unwrap().value(),
                original.as_slice()
            );
        }
    }
    bounded(healthy.shutdown()).await;
    bounded(damaged.shutdown()).await;
    bounded(local.shutdown()).await;
}

#[test]
fn cutoff_003_adoption_cost_with_unrelated_parked_pairs() {
    use crate::account_state_import::{PARKED_LOOKUPS, PARKED_ROWS_READ};
    use hub_core::account_state_export::{
        ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport, ExportContact, ExportRelationship,
    };

    let (app, _directory) = account();
    let session = root(&app);
    let owner = session.root().account_id();
    let pair = |id| ExportRelationship {
        descriptor: hub_core::document::RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: owner,
            peer_account: AccountId::from_bytes([id; 32]),
            generation: 1,
        },
        records: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance: BoundedVec::new(Vec::new()).unwrap(),
        peer_manifests: BoundedVec::new(Vec::new()).unwrap(),
    };
    let original = app
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let store = app.store();
    let device = store.local_identity().unwrap().unwrap().device_id();
    let backlog: Vec<_> = (100..=227).map(pair).collect();
    store.park_backup_relationships(owner, &backlog).unwrap();
    let mut snapshot: AccountStateExport =
        decode_canonical_body(&session.open_account_backup(original.bytes()).unwrap()).unwrap();
    for n in [8, 16] {
        let pairs: Vec<_> = (1..=n).map(pair).collect();
        let contacts = pairs.iter().map(|row| ExportContact {
            peer_account: row.descriptor.peer_account,
            state: ContactState::ACCEPTED,
            request_id: None,
        });
        snapshot.contacts = BoundedVec::new(contacts.collect()).unwrap();
        snapshot.relationships = BoundedVec::new(pairs).unwrap();
        let version = store
            .own_account_backup_versions()
            .reserve(owner, device)
            .unwrap();
        let blob = session
            .seal_account_backup(
                version,
                ACCOUNT_STATE_EXPORT_SCHEMA,
                &encode_canonical_body(&snapshot).unwrap(),
                &mut OsEntropy,
            )
            .unwrap();
        PARKED_LOOKUPS.set(0);
        PARKED_ROWS_READ.set(0);
        let (_, decision) = app.adopt_settings_account_backup(&session, &blob).unwrap();
        assert!(app.finish_account_backup_reviewed(&decision).unwrap());
        assert_eq!(PARKED_LOOKUPS.get(), usize::from(n));
        assert_eq!(PARKED_ROWS_READ.get(), 0);
        PARKED_LOOKUPS.set(0);
        PARKED_ROWS_READ.set(0);
        let _ = hub_store::take_account_view_bytes_for_test();
        let _ = hub_store::take_durable_writes_for_test();
        let start = std::time::Instant::now();
        let (result, decision) = app.adopt_settings_account_backup(&session, &blob).unwrap();
        assert!(app.finish_account_backup_reviewed(&decision).unwrap());
        eprintln!(
            "pairs={n} input={} view_bytes={} writers={} parked_reads={} elapsed={:?}",
            blob.len(),
            hub_store::take_account_view_bytes_for_test(),
            hub_store::take_durable_writes_for_test(),
            PARKED_ROWS_READ.get(),
            start.elapsed()
        );
        assert_eq!(result.contacts_failed, usize::from(n));
        assert_eq!(PARKED_LOOKUPS.get(), usize::from(n));
        assert_eq!(PARKED_ROWS_READ.get(), 0);
    }
}

#[test]
fn cutoff_003_conflicting_offer_after_begin_cannot_strand_the_journal() {
    let (source, _dir) = account();
    let session = root(&source);
    let file = source
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let unsigned = hub_core::account_backup::decode_account_backup(file.bytes())
        .unwrap()
        .envelope
        .unsigned;
    let conflicting = session
        .seal_account_backup_with(
            unsigned.metadata.backup_version,
            unsigned.metadata.payload_schema,
            &session.open_account_backup(file.bytes()).unwrap(),
            unsigned.ext,
            &mut OsEntropy,
        )
        .unwrap();
    let (app, directory) = fresh_sibling(&source);
    let other = app.clone();
    crate::account_state_import::BEFORE_BACKUP_APPLY.set(Some(Box::new(move || {
        assert!(
            other
                .pending_account_backup_adoption()
                .unwrap()
                .unwrap()
                .begun()
        );
        assert!(
            !other
                .offer_retrieved_backup_for_restore(&conflicting)
                .unwrap()
        );
    })));
    let (_, decision) = app
        .adopt_settings_account_backup(&root(&app), file.bytes())
        .unwrap();
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    let (adopted, resumed) = app
        .resume_account_backup(&root(&app), file.bytes())
        .unwrap();
    assert_eq!(adopted.ciphertext_hash, unsigned.ciphertext_hash);
    assert_eq!(resumed.as_ref(), Some(&decision));
    assert!(app.finish_account_backup_reviewed(&decision).unwrap());
}

#[test]
fn cutoff_003_finish_waits_for_checked_replay_to_apply() {
    use crate::account_state_import::{
        AFTER_BACKUP_APPLY, BACKUP_FINISH_PROBE, BEFORE_BACKUP_APPLY,
    };
    use std::sync::mpsc::channel;

    let (app, directory) = account();
    let session = root(&app);
    let file = app
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let (_, original) = app
        .adopt_settings_account_backup(&session, file.bytes())
        .unwrap();
    let (start, ready) = channel();
    let (probe, attempted) = channel();
    let (applied, completed) = channel();
    let timeout = Duration::from_secs(30);
    let replacement = std::thread::scope(|scope| {
        let other = app.clone();
        let first = original.clone();
        let bytes = file.bytes().to_vec();
        let finish = scope.spawn(move || {
            ready.recv_timeout(timeout).unwrap();
            BACKUP_FINISH_PROBE.set(Some(probe));
            assert!(other.finish_account_backup_reviewed(&first).unwrap());
            completed
                .try_recv()
                .expect("finish overtook replay effects");
            let next = other
                .review_account_backup_decision(
                    &bytes,
                    &[],
                    BackupDecisionMode::Settings,
                    BackupDecisionIntent::Current,
                    BackupSettingsDisposition::KeepLocal,
                )
                .unwrap();
            let result = other
                .adopt_account_backup_reviewed(&root(&other), &next, &bytes, &[], false)
                .unwrap();
            assert!(result.preferences.is_none());
            next
        });
        BEFORE_BACKUP_APPLY.set(Some(Box::new(move || {
            start.send(()).unwrap();
            assert!(
                attempted.recv_timeout(timeout).unwrap(),
                "finish found no replay reader"
            );
        })));
        AFTER_BACKUP_APPLY.set(Some(applied));
        let (result, decision) = app.resume_account_backup(&session, file.bytes()).unwrap();
        assert_eq!(decision.as_ref(), Some(&original));
        assert!(result.preferences.is_some());
        finish.join().unwrap()
    });
    drop(session);
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(!app.finish_account_backup_reviewed(&original).unwrap());
    let (result, saved) = app
        .resume_account_backup(&root(&app), file.bytes())
        .unwrap();
    assert_eq!(saved.as_ref(), Some(&replacement));
    assert!(result.preferences.is_none());
    assert!(app.finish_account_backup_reviewed(&replacement).unwrap());
}

#[test]
fn cutoff_003_delayed_finish_leaves_the_new_decision_after_reopen() {
    let (app, directory) = account();
    let session = root(&app);
    let backup = app
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let review = |app: &HubApp, settings| {
        app.review_account_backup_decision(
            backup.bytes(),
            &[],
            BackupDecisionMode::Settings,
            BackupDecisionIntent::Current,
            settings,
        )
        .unwrap()
    };
    let original = review(&app, BackupSettingsDisposition::ApplyReviewed);
    let adopted = app
        .adopt_account_backup_reviewed(&session, &original, backup.bytes(), &[], false)
        .unwrap();
    let other = app.clone();
    let first = original.clone();
    let bytes = backup.bytes().to_vec();
    crate::account_state_import::BEFORE_REPLAY_CHECK.set(Some(Box::new(move || {
        assert!(other.finish_account_backup_reviewed(&first).unwrap());
        let next = other
            .review_account_backup_decision(
                &bytes,
                &[],
                BackupDecisionMode::Settings,
                BackupDecisionIntent::Current,
                BackupSettingsDisposition::KeepLocal,
            )
            .unwrap();
        let result = other
            .adopt_account_backup_reviewed(&root(&other), &next, &bytes, &[], false)
            .unwrap();
        assert!(result.preferences.is_none());
        let _ = hub_store::take_durable_writes_for_test();
    })));
    assert!(matches!(
        app.resume_account_backup(&session, backup.bytes()),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert_eq!(hub_store::take_durable_writes_for_test(), 0);
    drop(session);
    drop(app);

    let app = HubApp::open(Some(directory.path())).unwrap();
    let (result, replacement) = app
        .resume_account_backup(&root(&app), backup.bytes())
        .unwrap();
    let replacement = replacement.unwrap();
    assert_eq!(
        replacement.settings_disposition(),
        BackupSettingsDisposition::KeepLocal
    );
    assert!(result.preferences.is_none());
    assert!(
        !app.finish_account_backup_adoption(adopted.ciphertext_hash)
            .unwrap()
    );
    assert!(!app.finish_account_backup_reviewed(&original).unwrap());
    let pending = app.pending_account_backup_adoption().unwrap().unwrap();
    assert!(pending.begun());
    assert_eq!(pending.blob(), backup.bytes());
    assert!(app.finish_account_backup_reviewed(&replacement).unwrap());
}

#[test]
fn cutoff_003_manual_file_and_restore_offer_have_distinct_authority() {
    use hub_store::RestoreBackupSearchWindow;

    let (app, _directory) = account();
    let session = root(&app);
    let owner = session.root().account_id();
    let offered = app
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let manual = app
        .export_account_state(Some(&session), preferences(), &mut OsEntropy)
        .unwrap();
    let journal = app.store().account_backup_adoptions();
    journal.offer(owner, offered.bytes()).unwrap();
    let held = journal.pending(owner).unwrap().unwrap();
    assert!(matches!(
        app.adopt_account_backup_if_current(&session, held.blob(), held.ciphertext_hash),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert!(matches!(
        app.install_reviewed_restore_backup(&session, [0; 32]),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert_eq!(journal.pending(owner).unwrap().unwrap(), held);
    let now = now_ms();
    app.store()
        .write_restore_backup_search_window(RestoreBackupSearchWindow {
            opened_ms: now - 10,
            until_ms: now - 1,
            skipped: false,
            started_empty: false,
        })
        .unwrap();
    let result = app
        .adopt_account_backup(Some(&session), manual.bytes())
        .unwrap();
    assert!(result.preferences.is_some());
    assert!(journal.pending(owner).unwrap().unwrap().begun());
    assert!(
        app.store()
            .found_restore_copies()
            .unwrap()
            .iter()
            .any(|(hash, blob)| *hash == held.ciphertext_hash && blob.as_slice() == held.blob())
    );
}

#[test]
fn cutoff_003_declared_omissions_do_not_become_ancestors() {
    use hub_core::account_state_export::{ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport};

    for merge in [false, true] {
        let (app, _directory) = account();
        let session = root(&app);
        let owner = session.root().account_id();
        let original = app
            .export_account_state(Some(&session), preferences(), &mut OsEntropy)
            .unwrap();
        let mut snapshot: AccountStateExport =
            decode_canonical_body(&session.open_account_backup(original.bytes()).unwrap()).unwrap();
        if merge {
            snapshot.omitted.account_records = 1;
        } else {
            snapshot.ext.omitted_relationships = Some(1);
            snapshot.contacts =
                BoundedVec::new(vec![hub_core::account_state_export::ExportContact {
                    peer_account: AccountId::from_bytes([23; 32]),
                    state: ContactState::ACCEPTED,
                    request_id: None,
                }])
                .unwrap();
        }
        let version = hub_core::account_backup::decode_account_backup(original.bytes())
            .unwrap()
            .envelope
            .unsigned
            .metadata
            .backup_version;
        let incomplete = session
            .seal_account_backup(
                version,
                ACCOUNT_STATE_EXPORT_SCHEMA,
                &encode_canonical_body(&snapshot).unwrap(),
                &mut OsEntropy,
            )
            .unwrap();
        let (target, _target_directory) = fresh_sibling(&app);
        let target_root = root(&target);
        let result = if merge {
            target
                .merge_account_backup(&target_root, &incomplete)
                .unwrap()
        } else {
            let (adoption, review) = target
                .adopt_settings_account_backup(&target_root, &incomplete)
                .unwrap();
            assert!(target.finish_account_backup_reviewed(&review).unwrap());
            adoption
        };
        if merge {
            assert_eq!(result.account_records_left, 1);
        } else {
            assert_eq!(result.lanes_left, 1);
        }
        assert!(!result.is_complete());
        assert_eq!(
            target
                .store()
                .own_account_backup_versions()
                .state(owner)
                .unwrap()
                .adopted_floor,
            None
        );
        let next = target
            .export_account_state(Some(&target_root), preferences(), &mut OsEntropy)
            .unwrap();
        if !merge {
            // This friend is still waiting for signed evidence. The next export
            // must not replace a complete file even after finishing the import.
            assert!(next.is_partial());
            let out = tempfile::tempdir().unwrap();
            let path = out.path().join("complete.yabk");
            std::fs::write(&path, original.bytes()).unwrap();
            assert!(matches!(
                next.stage(&target, &path),
                Err(crate::AccountStateExportError::Incomplete)
            ));
            assert_eq!(std::fs::read(path).unwrap(), original.bytes());
        }
        let next = hub_core::account_backup::decode_account_backup(next.bytes()).unwrap();
        assert!(next.envelope.unsigned.ext.based_on.is_none());
    }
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
    let app_lock_available = app.account_backup_operations.try_lock().is_ok();
    let changed = app
        .store()
        .write_restore_backup_search_window(RestoreBackupSearchWindow {
            opened_ms: now + 1,
            ..window
        });
    release.send(()).unwrap();
    assert!(
        app_lock_available,
        "backup admission kept the app lock during review"
    );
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
    Secondary,
    Offline,
    LatePeerAcceptance,
}

async fn restore_after_the_author_is_removed(case: RemovedAuthorCopy) {
    let older = matches!(
        case,
        RemovedAuthorCopy::Older | RemovedAuthorCopy::Secondary
    );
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
    if case != RemovedAuthorCopy::LatePeerAcceptance {
        befriend(&author, &author_server, &asked, &asked_server).await;
    }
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
    let held = if older {
        befriend(&author, &author_server, &later, &later_server).await;
        author
            .export_account_state(Some(&root(&author)), preferences(), &mut OsEntropy)
            .unwrap()
            .bytes()
            .to_vec()
    } else {
        backup.clone()
    };

    // An offline author still uses its last consistent manifest, route and
    // mailbox. Only the survivor learns the new roster in these two cases.
    let offline = matches!(
        case,
        RemovedAuthorCopy::Offline | RemovedAuthorCopy::LatePeerAcceptance
    );
    let (survivor, _survivor_dir) = sibling_with_authority(&author, !offline);
    let adopted = survivor
        .adopt_account_backup(Some(&root(&survivor)), &held)
        .unwrap();
    let proved_contacts = match case {
        RemovedAuthorCopy::Older | RemovedAuthorCopy::Secondary => 3,
        RemovedAuthorCopy::LatePeerAcceptance => 1,
        _ => 2,
    };
    assert_eq!(adopted.contacts, proved_contacts);
    let (reports, failure) = survivor.devices().revoke_many(root(&survivor), &[removed]);
    assert!(failure.is_none(), "{failure:?}");
    assert_eq!(reports.len(), 1);

    let (mut restored, restored_dir) = fresh_sibling(&survivor);
    install_derived_manifest_history(&restored, local);
    if older {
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
    if offline {
        // The original author never receives the removal. A relationship event alone does
        // not move its account-core source sequence.
        if case == RemovedAuthorCopy::LatePeerAcceptance {
            befriend(&author, &author_server, &later, &later_server).await;
        } else {
            befriend(&later, &later_server, &author, &author_server).await;
        }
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
        assert_eq!(later_snapshot.relationships.len(), proved_contacts + 1);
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
                if case == RemovedAuthorCopy::LatePeerAcceptance {
                    body.account_id == peer && body.peer_account == local
                } else {
                    body.account_id == local
                        && (body.author_device_id, body.author_device_generation) == removed
                }
            })
        }));
        let frontier = restored.store().governance().frontier(local).unwrap();
        let now = now_ms();
        restored
            .store()
            .write_restore_backup_search_window(hub_store::RestoreBackupSearchWindow {
                opened_ms: now,
                until_ms: now + 60_000,
                skipped: false,
                started_empty: false,
            })
            .unwrap();
        assert!(
            restored
                .offer_retrieved_backup_for_restore(later_copy.bytes())
                .unwrap()
        );
        let pending = restored.pending_account_backup_adoption().unwrap().unwrap();
        let (adopted, review) = restored
            .adopt_restore_account_backup(&root(&restored), pending.blob(), pending.ciphertext_hash)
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
        assert!(!adopted.is_complete());
        if case == RemovedAuthorCopy::LatePeerAcceptance {
            assert_eq!(adopted.contacts, 1);
        }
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
        assert!(restored.finish_account_backup_reviewed(&review).unwrap());
        drop(restored);
        restored = Arc::new(HubApp::open(Some(restored_dir.path())).unwrap());
        assert!(
            restored
                .store()
                .found_restore_copies()
                .unwrap()
                .iter()
                .any(|(hash, blob)| *hash == adopted.ciphertext_hash && blob == later_copy.bytes())
        );
        let secondary = restored
            .merge_account_backup(&root(&restored), later_copy.bytes())
            .unwrap();
        assert!(!secondary.is_complete());
        assert!(
            restored
                .store()
                .found_restore_copies()
                .unwrap()
                .iter()
                .any(|(hash, blob)| *hash == secondary.ciphertext_hash
                    && blob.as_slice() == later_copy.bytes())
        );
    }
    if older {
        let frontier = restored.store().governance().frontier(local).unwrap();
        let (waiting, review) = restored
            .resume_account_backup(&root(&restored), &backup)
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
                .finish_account_backup_reviewed(&review.unwrap())
                .unwrap()
        );
    }
    let frontier = restored.store().governance().frontier(local).unwrap();
    let secondary = case == RemovedAuthorCopy::Secondary;
    let adopted = if secondary {
        let parked = restored.store().parked_backup_relationships(local).unwrap();
        assert!(!parked.is_empty());
        let preview = restored
            .preview_account_backup_merge(&root(&restored), &held)
            .unwrap();
        assert_eq!(
            preview
                .friends
                .iter()
                .map(|friend| friend.account_id)
                .collect::<std::collections::HashSet<_>>(),
            [
                asked_server.account(),
                asker_server.account(),
                later_server.account()
            ]
            .into_iter()
            .collect(),
            "both proof-only repairs and the new friend must be reviewed"
        );
        let merged = restored
            .merge_account_backup(&root(&restored), &held)
            .unwrap();
        assert!(
            restored
                .store()
                .parked_backup_relationships(local)
                .unwrap()
                .is_empty()
        );
        merged
    } else {
        restored
            .adopt_account_backup(Some(&root(&restored)), &held)
            .unwrap()
    };
    assert_eq!(adopted.contacts, proved_contacts);
    assert_eq!(adopted.contacts_failed, 0);
    if !secondary {
        assert_eq!(adopted.spaces, 1);
    }
    assert_eq!(
        restored.store().governance().frontier(local).unwrap(),
        frontier
    );
    let view = restored.current_checkpoint(local).unwrap();
    let proved_friends = if case == RemovedAuthorCopy::LatePeerAcceptance {
        vec![asker_server.account()]
    } else {
        vec![asked_server.account(), asker_server.account()]
    };
    for friend in proved_friends {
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
    if secondary {
        assert!(
            restored
                .pending_account_backup_adoption()
                .unwrap()
                .is_none()
        );
        let again = restored
            .merge_account_backup(&root(&restored), &held)
            .unwrap();
        assert_eq!(again.contacts, 0);
    } else {
        let (again, _) = restored
            .resume_account_backup(&root(&restored), &held)
            .unwrap();
        assert_eq!(again.contacts, proved_contacts);
    }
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
