//! Owner decision 2026-12-05: a backup file brings the account's own DM history back, split in
//! parts under the one-part ceiling, and every restore asks each restored friend once.
use hub_core::{
    account_backup::{MAX_ACCOUNT_BACKUP_BYTES, split_account_backup_file},
    account_state_export::{ACCOUNT_STATE_EXPORT_SCHEMA, ExportPreferences},
    bounded::{BoundedString, BoundedVec},
    dm_history::DmHistoryDelete,
    dm_history_share::DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE,
    ids::AccountId,
    wire::ActivityDirection,
};
use hub_crypto::{OsEntropy, RootVaultSession, VaultPassword, VaultRecordKind};
use hub_store::VaultKey;

use super::serve_tests::{
    FRIEND_WORDS, REQUESTER_WORDS, TestDevice, account, archive_edit_and_reactions,
    archive_message_at, befriend, now_ms,
};
use crate::{AccountBackupFile, account_state_export::HISTORY_PART_ROW_BYTES};

const OTHER_FRIEND_WORDS: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";
const DAY_MS: u64 = 86_400_000;

fn preferences() -> ExportPreferences {
    ExportPreferences {
        language: BoundedString::new("en".to_owned()).unwrap(),
        theme: BoundedString::new("dark".to_owned()).unwrap(),
        requests_with_code: None,
        requests_from_spaces: None,
        protect_trusted_friends: None,
        nicknames: BoundedVec::new(Vec::new()).unwrap(),
        spaces: BoundedVec::new(Vec::new()).unwrap(),
        desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    }
}

fn root(device: &TestDevice) -> RootVaultSession {
    device
        .app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(device.account, VaultRecordKind::Root),
            &VaultPassword::new("dm-history-share-serving-test"),
            1_000,
        )
        .unwrap()
}

const MESSAGES: u8 = 6;
const EDITED: u8 = 2;
const DELETED: u8 = 4;

/// `MESSAGES` DMs to `peer` on `device`, the second one edited and reacted to twice, the fourth
/// deleted for everyone.
fn write_history(device: &TestDevice, peer: AccountId) {
    let start = now_ms().saturating_sub(DAY_MS);
    for marker in 1..=MESSAGES {
        archive_message_at(device, peer, marker, start + u64::from(marker) * 1_000);
    }
    archive_edit_and_reactions(device, peer, EDITED, start + u64::from(EDITED) * 1_000);
    let (deleted, _) = device
        .app
        .store()
        .message_archive()
        .admit_copied_delete_and_cancel_pending(
            device.account,
            peer,
            &DmHistoryDelete {
                target: hub_store::dm_id_fixtures::bound_id(device.account, DELETED),
                direction: ActivityDirection::SENT,
                deleted_at_ms: start + 50_000,
                ext: Default::default(),
            },
            now_ms(),
        )
        .unwrap();
    assert!(deleted);
}

/// What `device` shows of its conversation with `peer`: each DM's marker id, text, whether
/// edited, and its reaction count, oldest first.
fn shown(
    device: &TestDevice,
    peer: AccountId,
) -> Vec<(hub_core::ids::DeliveryId, String, bool, usize)> {
    let page = device
        .app
        .message_history()
        .page(&device.device, device.account, peer, None, 100)
        .unwrap();
    let mut shown: Vec<_> = page
        .messages
        .into_iter()
        .map(|message| {
            (
                message.delivery_id,
                message.text,
                message.edited_at_ms.is_some(),
                message.reactions.len(),
            )
        })
        .collect();
    shown.reverse();
    shown
}

/// Exports `old`'s file with history parts of at most `part_row_bytes` rows, restores it on
/// `restored` (the same account's other device, empty), and returns the file's parts.
async fn round_trip(
    old: &TestDevice,
    restored: &TestDevice,
    part_row_bytes: usize,
) -> Vec<Vec<u8>> {
    let old_root = root(old);
    let pending = old
        .app
        .export_account_backup_file_in_parts(
            Some(&old_root),
            &old.device,
            preferences(),
            part_row_bytes,
            &mut OsEntropy,
        )
        .unwrap();
    old_root.lock();
    let file = AccountBackupFile::parse(&pending.file_bytes()).unwrap();
    assert_eq!(file.state, pending.bytes(), "the state part comes first");
    assert_eq!(file.history, pending.history_parts());
    let restored_root = root(restored);
    restored
        .app
        .stage_account_backup_history(&file.history)
        .unwrap();
    restored
        .app
        .adopt_account_backup(Some(&restored_root), &file.state)
        .unwrap();
    let report = restored
        .app
        .import_staged_backup_history(&restored_root, &restored.device)
        .await
        .unwrap();
    assert!(!report.incomplete);
    assert_eq!(report.parts, file.history.len());
    assert!(report.imported > 0);
    assert!(
        !restored.app.store().has_staged_backup_history().unwrap(),
        "imported parts are dropped"
    );
    // Importing the same file again changes nothing: every row dedupes.
    restored
        .app
        .stage_account_backup_history(&file.history)
        .unwrap();
    let again = restored
        .app
        .import_staged_backup_history(&restored_root, &restored.device)
        .await
        .unwrap();
    assert_eq!(again.imported, 0);
    restored_root.lock();
    file.history
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_file_round_trip_brings_dms_edits_deletes_and_reactions_back() {
    let mut devices = account(REQUESTER_WORDS, &[81, 82]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[83]).await.pop().unwrap();
    write_history(&old, friend.account);
    let before = shown(&old, friend.account);
    assert_eq!(before.len(), usize::from(MESSAGES - 1));
    assert!(shown(&restored, friend.account).is_empty());

    let parts = round_trip(&old, &restored, HISTORY_PART_ROW_BYTES).await;

    assert_eq!(parts.len(), 1, "a small history is one part");
    let after = shown(&restored, friend.account);
    assert_eq!(
        after, before,
        "the restored device shows the same conversation"
    );
    let edited = hub_store::dm_id_fixtures::bound_id(old.account, EDITED);
    assert!(after.iter().any(|(id, text, was_edited, reactions)| {
        *id == edited && text == "edited share message" && *was_edited && *reactions == 2
    }));
    let deleted = hub_store::dm_id_fixtures::bound_id(old.account, DELETED);
    assert!(after.iter().all(|(id, ..)| *id != deleted));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_over_cap_history_splits_into_parts_that_restore_in_order_and_buddies_get_one_part() {
    let mut devices = account(REQUESTER_WORDS, &[84, 85]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[86]).await.pop().unwrap();
    write_history(&old, friend.account);
    let before = shown(&old, friend.account);

    // A part's ceiling of a few rows stands in for 16 MiB of history.
    let parts = round_trip(&old, &restored, 512).await;

    assert!(
        parts.len() > 2,
        "the history split into {} parts",
        parts.len()
    );
    assert!(
        parts
            .iter()
            .all(|part| part.len() <= MAX_ACCOUNT_BACKUP_BYTES)
    );
    assert_eq!(
        shown(&restored, friend.account),
        before,
        "edits, reactions and the delete still land after the rows they change"
    );

    // The copy a backup buddy holds is the state part alone, whatever the history.
    let old_root = root(&old);
    let pending = old
        .app
        .export_account_backup_file_in_parts(
            Some(&old_root),
            &old.device,
            preferences(),
            512,
            &mut OsEntropy,
        )
        .unwrap();
    old_root.lock();
    assert!(pending.history_parts().len() > 2);
    let buddy_copy = pending.bytes();
    assert!(buddy_copy.len() <= MAX_ACCOUNT_BACKUP_BYTES);
    assert_eq!(split_account_backup_file(buddy_copy).unwrap().len(), 1);
    assert_eq!(
        hub_crypto::account_backup::verify_account_backup(buddy_copy, old.account)
            .unwrap()
            .envelope()
            .unsigned
            .metadata
            .payload_schema,
        ACCOUNT_STATE_EXPORT_SCHEMA
    );
    old.app
        .keep_own_backup_for_buddies(buddy_copy, now_ms())
        .unwrap();
    let (_, held) = old
        .app
        .store()
        .backup_buddies()
        .held_file(old.account)
        .unwrap()
        .unwrap();
    assert_eq!(held, buddy_copy);
}

/// 0.0.3 review H2: a file whose history lost a part used to mark the friend's conversation as
/// covered through the export time anyway, so the friend's history ask skipped the gap. A gap
/// leaves the conversation uncovered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_history_with_a_missing_part_leaves_the_conversation_uncovered() {
    let mut devices = account(REQUESTER_WORDS, &[88, 89]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[90]).await.pop().unwrap();
    write_history(&old, friend.account);
    let old_root = root(&old);
    let pending = old
        .app
        .export_account_backup_file_in_parts(
            Some(&old_root),
            &old.device,
            preferences(),
            512,
            &mut OsEntropy,
        )
        .unwrap();
    old_root.lock();
    let file = AccountBackupFile::parse(&pending.file_bytes()).unwrap();
    assert!(file.history.len() > 2);
    let mut gapped = file.history.clone();
    gapped.remove(1);
    let restored_root = root(&restored);
    restored.app.stage_account_backup_history(&gapped).unwrap();
    restored
        .app
        .adopt_account_backup(Some(&restored_root), &file.state)
        .unwrap();
    let report = restored
        .app
        .import_staged_backup_history(&restored_root, &restored.device)
        .await
        .unwrap();
    restored_root.lock();
    assert!(report.incomplete);
    let covered = restored
        .app
        .store()
        .restore_history_asks()
        .unwrap()
        .map(|asks| asks.covered)
        .unwrap_or_default();
    assert!(
        !covered.contains_key(&friend.account),
        "a conversation with a gap is not covered: {covered:?}"
    );
}

fn multipart(old: &TestDevice) -> AccountBackupFile {
    let pending = old
        .app
        .export_account_backup_file_in_parts(
            Some(&root(old)),
            &old.device,
            preferences(),
            512,
            &mut OsEntropy,
        )
        .unwrap();
    AccountBackupFile::parse(&pending.file_bytes()).unwrap()
}

fn begin_file(
    restored: &TestDevice,
    file: &AccountBackupFile,
) -> hub_store::ReviewedBackupDecision {
    let review = restored
        .app
        .review_account_backup_decision(
            &file.state,
            &file.history,
            hub_store::BackupDecisionMode::Settings,
            hub_store::BackupDecisionIntent::Current,
            hub_store::BackupSettingsDisposition::ApplyReviewed,
        )
        .unwrap();
    restored
        .app
        .adopt_account_backup_reviewed(&root(restored), &review, &file.state, &file.history, false)
        .unwrap();
    review
}

fn reopen(device: &mut TestDevice, other: &TestDevice) {
    let path = device.app.store().data_dir().to_owned();
    device.app = other.app.clone();
    device.app = std::sync::Arc::new(crate::HubApp::open(Some(&path)).unwrap());
}

#[tokio::test]
async fn history_003_retry() {
    let mut devices = account(REQUESTER_WORDS, &[101, 102]).await;
    let mut restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let peer = account(FRIEND_WORDS, &[103]).await.pop().unwrap();
    write_history(&old, peer.account);
    let file = multipart(&old);
    let review = begin_file(&restored, &file);
    reopen(&mut restored, &old);
    let session = root(&restored);
    let (_, saved) = restored
        .app
        .resume_account_backup(&session, &file.state)
        .unwrap();
    assert_eq!(saved.as_ref(), Some(&review));
    let result = restored
        .app
        .fail_last_backup_history_entry(&session, &restored.device)
        .await;
    assert!(matches!(
        result,
        Err(crate::AccountBackupImportError::History)
    ));
    assert!(!shown(&restored, peer.account).is_empty());
    assert_eq!(
        restored
            .app
            .store()
            .account_backup_adoptions()
            .reviewed_history(&review)
            .unwrap()
            .as_ref(),
        Some(&file.history)
    );
    session.lock();

    reopen(&mut restored, &old);
    let session = root(&restored);
    let (_, saved) = restored
        .app
        .resume_account_backup(&session, &file.state)
        .unwrap();
    assert_eq!(saved.as_ref(), Some(&review));
    let restored_once = restored
        .app
        .import_staged_backup_history(&session, &restored.device)
        .await
        .unwrap();
    assert_eq!(restored_once.parts, file.history.len());
    assert!(!restored_once.incomplete);
    assert_eq!(shown(&restored, peer.account), shown(&old, peer.account));
    let again = restored
        .app
        .import_staged_backup_history(&session, &restored.device)
        .await
        .unwrap();
    assert_eq!(again.imported, 0);
    assert_eq!(shown(&restored, peer.account), shown(&old, peer.account));
    assert!(
        restored
            .app
            .store()
            .restore_history_asks()
            .unwrap()
            .unwrap()
            .covered
            .is_empty()
    );
    assert!(
        restored
            .app
            .finish_account_backup_reviewed(&review)
            .unwrap()
    );
    assert!(
        restored
            .app
            .store()
            .account_backup_adoptions()
            .reviewed_history(&review)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn history_003_never_sorts_a_duplicate_or_an_early_terminal_into_a_valid_file() {
    let mut devices = account(REQUESTER_WORDS, &[104, 105]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let peer = account(FRIEND_WORDS, &[106]).await.pop().unwrap();
    write_history(&old, peer.account);
    let file = multipart(&old);
    let session = root(&restored);
    let mut corrupt = file.clone();
    corrupt.history.swap(0, 1);
    let review = begin_file(&restored, &corrupt);
    assert!(
        restored
            .app
            .import_staged_backup_history(&session, &restored.device)
            .await
            .is_err()
    );
    assert!(shown(&restored, peer.account).is_empty());
    assert!(
        restored
            .app
            .store()
            .account_backup_adoptions()
            .reviewed_history(&review)
            .unwrap()
            .is_some()
    );
    let mut repeated = file.clone();
    repeated.history.push(file.history.last().unwrap().clone());
    assert!(repeated.validate_history(&session).is_err());
    let mut foreign = multipart(&old);
    foreign.history.extend(file.history);
    assert!(foreign.validate_history(&session).is_err());
}

#[tokio::test]
async fn history_003_unbound_parts_must_match_the_begun_signed_state() {
    let mut devices = account(REQUESTER_WORDS, &[107, 108]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let peer = account(FRIEND_WORDS, &[109]).await.pop().unwrap();
    write_history(&old, peer.account);
    let first = multipart(&old);
    let other = multipart(&old);
    let session = root(&restored);
    let store = restored.app.store();
    let begun = store
        .account_backup_adoptions()
        .begin(restored.account, &first.state)
        .unwrap();

    // Even a matching prefix must stay untouched when a later part cannot be bound.
    let mut damaged = first.history[1].clone();
    *damaged.last_mut().unwrap() ^= 1;
    for staged in [
        vec![first.history[0].clone(), damaged],
        vec![first.state.clone()],
        vec![vec![0xff]],
        other.history.clone(),
    ] {
        store.stage_backup_history(&staged).unwrap();
        assert!(
            !restored
                .app
                .has_matching_staged_backup_history(restored.account, &first.state)
                .unwrap()
        );
        let report = restored
            .app
            .import_staged_backup_history(&session, &restored.device)
            .await
            .unwrap();
        assert_eq!(report, crate::AccountHistoryImport::default());
        assert!(shown(&restored, peer.account).is_empty());
        assert_eq!(store.staged_backup_history().unwrap(), staged);
    }
    assert!(
        restored
            .app
            .finish_account_backup_adoption(begun.ciphertext_hash)
            .unwrap()
    );
    assert_eq!(
        restored.app.store().staged_backup_history().unwrap(),
        other.history
    );

    // The original state can still recover the exact bytes left for repair.
    restored
        .app
        .store()
        .account_backup_adoptions()
        .begin(restored.account, &other.state)
        .unwrap();
    let replay = restored
        .app
        .import_staged_backup_history(&session, &restored.device);
    assert!(crate::HubApp::fail_file_ask_save(replay).await.is_err());
    assert_eq!(
        restored.app.store().staged_backup_history().unwrap(),
        other.history
    );
    let report = restored
        .app
        .import_staged_backup_history(&session, &restored.device)
        .await
        .unwrap();
    assert_eq!(report.parts, other.history.len());
    assert!(
        restored
            .app
            .store()
            .staged_backup_history()
            .unwrap()
            .is_empty()
    );
    assert_eq!(shown(&restored, peer.account), shown(&old, peer.account));
}

#[tokio::test]
async fn history_003_refusal_is_partial_and_retains_the_ordered_batch() {
    use hub_core::{
        account_state_export::{ACCOUNT_HISTORY_EXPORT_SCHEMA, AccountHistoryPart},
        bounded::{BoundedBytes, BoundedVec},
        codec::{decode_canonical_body, encode_canonical_body},
    };
    let mut devices = account(REQUESTER_WORDS, &[110, 111]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let peer = account(FRIEND_WORDS, &[112]).await.pop().unwrap();
    write_history(&old, peer.account);
    let mut file = multipart(&old);
    let session = root(&old);
    let last = file.history.pop().unwrap();
    let verified = hub_crypto::account_backup::verify_account_backup(&last, old.account).unwrap();
    let unsigned = &verified.envelope().unsigned;
    let mut part: AccountHistoryPart =
        decode_canonical_body(&session.open_account_backup(&last).unwrap()).unwrap();
    let mut rows = part.entries.as_slice().to_vec();
    // A signed part can contain a row the archive cannot decode.
    rows.last_mut().unwrap().payload = BoundedBytes::new(vec![0xff]).unwrap();
    part.entries = BoundedVec::new(rows).unwrap();
    file.history.push(
        session
            .seal_account_backup_with(
                unsigned.metadata.backup_version,
                ACCOUNT_HISTORY_EXPORT_SCHEMA,
                &encode_canonical_body(&part).unwrap(),
                unsigned.ext.clone(),
                &mut OsEntropy,
            )
            .unwrap(),
    );
    let review = begin_file(&restored, &file);
    let session = root(&restored);
    let report = restored
        .app
        .restore_backup_history(
            &session,
            &restored.device,
            review.ciphertext_hash(),
            Some(&review),
            true,
        )
        .await
        .unwrap();
    assert!(report.incomplete);
    assert_eq!(report.refused, 1);
    assert!(report.imported > 0);
    assert!(
        restored
            .app
            .store()
            .restore_history_asks()
            .unwrap()
            .unwrap()
            .covered
            .is_empty()
    );
    assert_eq!(
        restored
            .app
            .store()
            .account_backup_adoptions()
            .reviewed_history(&review)
            .unwrap(),
        Some(file.history)
    );
}

#[tokio::test]
async fn history_003_picked_parts_follow_the_search_begin_and_not_the_picker_review() {
    let mut devices = account(REQUESTER_WORDS, &[113, 114]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let peer = account(FRIEND_WORDS, &[115]).await.pop().unwrap();
    write_history(&old, peer.account);
    let file = multipart(&old);
    let app = &restored.app;
    assert!(app.open_restore_backup_search(now_ms()));
    let pick = app
        .review_account_backup_file_for_restore(&file.state, &file.history)
        .unwrap();
    app.select_account_backup_reviewed(&pick, &file.state, &file.history)
        .unwrap();
    let session = root(&restored);
    assert!(
        app.import_staged_backup_history(&session, &restored.device)
            .await
            .is_err()
    );
    assert!(app.apply_search_candidate_for_test(&session).unwrap());
    let delivery = app.installed_restore_backup().unwrap();
    let hash = delivery.key.ciphertext_hash;
    assert!(
        app.restore_backup_history(&session, &restored.device, hash, Some(&pick), false)
            .await
            .is_err()
    );
    assert!(shown(&restored, peer.account).is_empty());
    let begun = app
        .store()
        .account_backup_adoptions()
        .resume_decision(restored.account)
        .unwrap()
        .unwrap();
    assert_eq!(begun.history, file.history);
    let report = app
        .restore_backup_history(
            &session,
            &restored.device,
            hash,
            begun.review.as_ref(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(report.parts, file.history.len());
    assert!(!report.incomplete);
    assert_eq!(shown(&restored, peer.account), shown(&old, peer.account));
    assert!(app.finish_installed_restore_backup(delivery.key).unwrap());
}

fn history_requests(device: &TestDevice) -> Vec<AccountId> {
    let (pending, _) = device
        .app
        .store()
        .outbox()
        .pending_account_page(device.account, None, 100)
        .unwrap();
    pending
        .iter()
        .filter(|delivery| {
            delivery.envelope.content_type.as_str() == DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE
        })
        .map(|delivery| delivery.envelope.to_account)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn history_003_stale_parts_allow_friend_asks_and_installed_copy_finish() {
    let mut devices = account(REQUESTER_WORDS, &[116, 117]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let peer = account(FRIEND_WORDS, &[118]).await.pop().unwrap();
    write_history(&old, peer.account);
    let stale = multipart(&old);
    let newer = multipart(&old);
    let app = &restored.app;
    assert!(app.open_restore_backup_search(now_ms()));
    // The old picker wrote an unchosen offer and staged history separately.
    app.store()
        .account_backup_adoptions()
        .pick(restored.account, &stale.state)
        .unwrap();
    app.stage_account_backup_history(&stale.history).unwrap();
    assert_asks_and_finish(restored, peer, &newer.state, stale.history).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn history_003_other_account_parts_allow_friend_asks_and_installed_copy_finish() {
    let mut devices = account(REQUESTER_WORDS, &[119, 120]).await;
    let restored = devices.pop().unwrap();
    let old = devices.pop().unwrap();
    let peer = account(FRIEND_WORDS, &[121]).await.pop().unwrap();
    write_history(&peer, restored.account);
    let mixed = AccountBackupFile {
        state: multipart(&old).state,
        history: multipart(&peer).history,
    };
    assert!(!mixed.history.is_empty());
    // The same parts in an explicitly selected file must still fail validation.
    assert!(matches!(
        mixed.validate_history(&root(&restored)),
        Err(crate::AccountBackupImportError::Changed)
    ));
    // Simulate the global rows left after abandoning the other account's restore in 0.0.3.
    restored
        .app
        .store()
        .stage_backup_history(&mixed.history)
        .unwrap();
    assert!(restored.app.open_restore_backup_search(now_ms()));
    assert_asks_and_finish(restored, peer, &mixed.state, mixed.history).await;
}

async fn assert_asks_and_finish(
    restored: TestDevice,
    peer: TestDevice,
    state: &[u8],
    staged: Vec<Vec<u8>>,
) {
    use crate::account_restore::backup_search::restore_history;

    let app = &restored.app;
    assert!(app.offer_retrieved_backup_for_restore(state).unwrap());

    // An offer has no begun decision. The worker must still schedule the ask pass.
    assert!(
        restore_history(app, restored.identity(), &restored.device)
            .await
            .is_some()
    );
    let session = root(&restored);
    assert!(app.apply_search_candidate_for_test(&session).unwrap());
    let delivery = app.installed_restore_backup().unwrap();
    assert!(
        !app.has_matching_staged_backup_history(restored.account, state)
            .unwrap()
    );
    befriend(&restored, &peer);
    assert!(
        restore_history(app, restored.identity(), &restored.device)
            .await
            .is_none()
    );
    assert_eq!(history_requests(&restored), vec![peer.account]);
    let begun = app
        .store()
        .account_backup_adoptions()
        .resume_decision(restored.account)
        .unwrap()
        .unwrap();
    let report = app
        .restore_backup_history(
            &session,
            &restored.device,
            delivery.key.ciphertext_hash,
            begun.review.as_ref(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(report, crate::AccountHistoryImport::default());
    assert!(app.finish_installed_restore_backup(delivery.key).unwrap());
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
    assert_eq!(app.store().staged_backup_history().unwrap(), staged);
    assert!(shown(&restored, peer.account).is_empty());
    assert_eq!(history_requests(&restored), vec![peer.account]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn history_003_asks_each_friend_once_even_with_old_unprovable_coverage() {
    let restored = account(REQUESTER_WORDS, &[87]).await.pop().unwrap();
    let covered = account(FRIEND_WORDS, &[88]).await.pop().unwrap();
    let uncovered = account(OTHER_FRIEND_WORDS, &[89]).await.pop().unwrap();
    befriend(&restored, &covered);
    befriend(&restored, &uncovered);
    let now = now_ms();
    let app = &restored.app;

    // A restored device's asks wait while its friends' backup may still bring history.
    app.arm_restore_history_asks(now, false);
    let waiting = app.ask_restored_friends_for_history(&restored.device, now);
    assert_eq!(waiting.asked, 0);
    assert!(waiting.settles_at_ms.is_some_and(|at| at > now));
    assert!(history_requests(&restored).is_empty());

    // A previous 0.0.3 importer asserted coverage based on export time alone.
    let mut old = app.store().restore_history_asks().unwrap().unwrap();
    old.covered.insert(covered.account, now - 3 * DAY_MS);
    old.settled = true;
    app.store().write_restore_history_asks(&old).unwrap();
    let pass = app.ask_restored_friends_for_history(&restored.device, now);
    assert_eq!(pass.asked, 2);
    let mut asked = history_requests(&restored);
    asked.sort();
    let mut friends = vec![covered.account, uncovered.account];
    friends.sort();
    assert_eq!(asked, friends, "one request per friend");
    let days = |peer| {
        app.store()
            .dm_history_share_outgoing(restored.account, peer)
            .unwrap()
            .unwrap()
            .days
    };
    assert_eq!(
        days(covered.account),
        0,
        "even a late approval must reach any skipped row"
    );
    assert_eq!(
        days(uncovered.account),
        0,
        "all of a conversation the backup lacked"
    );

    // Later passes never ask again, whatever else the restore notes.
    assert_eq!(
        app.ask_restored_friends_for_history(&restored.device, now + 1)
            .asked,
        0
    );
    app.note_restored_history(Default::default());
    assert_eq!(
        app.ask_restored_friends_for_history(&restored.device, now + 2)
            .asked,
        0
    );
    assert_eq!(history_requests(&restored).len(), 2);
}
