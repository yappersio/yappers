use super::*;
use std::path::PathBuf;

#[cfg(windows)]
mod hunt_pairing;
#[cfg(windows)]
mod reverse_pairing;

/// F2: every snapshot a command returns runs through `snapshot_for`, which
/// leaves the runtime worker; only the helper names `build_snapshot`.
#[test]
fn no_command_path_builds_the_snapshot_inline() {
    let state = include_str!("../state.rs");
    assert_eq!(
        state.matches("self.build_snapshot(").count(),
        1,
        "only snapshot_for may call build_snapshot"
    );
    for source in [
        include_str!("device.rs"),
        include_str!("friendship.rs"),
        include_str!("joiner_pairing.rs"),
        include_str!("joiner_pairing/completion.rs"),
        include_str!("joiner_pairing/discard.rs"),
        include_str!("packet.rs"),
        include_str!("pairing_invitation.rs"),
        include_str!("profile.rs"),
        include_str!("restore_runtime.rs"),
    ] {
        assert!(
            !source.contains("build_snapshot("),
            "a command path builds the snapshot inline"
        );
    }
}

/// #180: a removal that answered `pending` before the quit is still there after the restart,
/// and it reports failed, never a normal active device.
#[test]
fn a_pending_device_removal_is_not_forgotten_by_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let target = ("11".repeat(32), 2_u32);
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state
        .device_book
        .set_removal(std::slice::from_ref(&target), Some(DeviceRemoval::Removing));
    drop(state);

    let reopened = DesktopState::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened.device_book.removal(&target.0, target.1),
        Some(DeviceRemoval::Failed)
    );
}

/// Answers "they match" on both devices as soon as the approver shows the words.
#[cfg(windows)]
async fn approve_pairing_on_both(
    approver: &Arc<DesktopState>,
    joiner: &Arc<DesktopState>,
    pairing_code: String,
) -> Result<ApprovedPairingResponse, DesktopStateError> {
    let watcher_approver = Arc::clone(approver);
    let watcher_joiner = Arc::clone(joiner);
    let watcher = tokio::spawn(async move {
        loop {
            let session = watcher_approver
                .approver_comparison
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .map(|active| active.session_id);
            if let Some(session) = session {
                let session = encode_id(session.as_bytes());
                let _ = watcher_joiner.answer_pairing_words(
                    session.clone(),
                    true,
                    watcher_joiner.right_picked_words_for_test(),
                );
                let _ = watcher_approver.answer_pairing_words(
                    session,
                    true,
                    watcher_approver.right_picked_words_for_test(),
                );
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    let result = approver.approve_pairing(pairing_code, None).await;
    watcher.abort();
    result
}

/// T49: an answer for a session neither side holds changes nothing.
#[test]
fn answer_pairing_words_for_an_unknown_session_is_pairing_not_active() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(matches!(
        state.answer_pairing_words("11".repeat(16), true, state.right_picked_words_for_test()),
        Err(DesktopStateError::PairingNotActive)
    ));
    assert!(matches!(
        state.answer_pairing_words(
            "not-a-session".to_owned(),
            true,
            state.right_picked_words_for_test()
        ),
        Err(DesktopStateError::PairingNotActive)
    ));
}

/// T49: an answer for the approver's live session reaches its waiting sender.
#[tokio::test]
async fn answer_pairing_words_routes_to_the_approver() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let session = hub_core::ids::PairingSessionId::from_bytes([8; 16]);
    let (answer, decision) = tokio::sync::oneshot::channel();
    *state.approver_comparison.lock().unwrap() = Some(ApproverComparison {
        session_id: session,
        prompt: hub_app::PairingComparisonPrompt {
            session_id: session,
            words: ["merge", "live", "lumber", "hard"],
            account_id: hub_core::ids::AccountId::from_bytes([9; 32]),
            display_name: None,
            expires_in: std::time::Duration::from_secs(120),
        },
        expires_at_ms: 0,
        confirmed: false,
        answer: Some(answer),
        candidates: None,
    });
    state
        .answer_pairing_words(
            encode_id(session.as_bytes()),
            true,
            state.right_picked_words_for_test(),
        )
        .unwrap();
    assert_eq!(
        decision.await.unwrap(),
        hub_app::PairingComparisonDecision::Match
    );
    assert!(
        state
            .approver_comparison
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .confirmed
    );
}

fn picker_comparison(
    state: &DesktopState,
    session: hub_core::ids::PairingSessionId,
    words: [&'static str; 4],
) -> tokio::sync::oneshot::Receiver<hub_app::PairingComparisonDecision> {
    let (answer, decision) = tokio::sync::oneshot::channel();
    let candidates = super::shuffled_word_candidates(
        &words,
        ["acoustic", "across", "action"],
        &mut hub_crypto::OsEntropy,
    )
    .unwrap();
    *state.approver_comparison.lock().unwrap() = Some(ApproverComparison {
        session_id: session,
        prompt: hub_app::PairingComparisonPrompt {
            session_id: session,
            words,
            account_id: hub_core::ids::AccountId::from_bytes([9; 32]),
            display_name: None,
            expires_in: std::time::Duration::from_secs(120),
        },
        expires_at_ms: 0,
        confirmed: false,
        answer: Some(answer),
        candidates: Some(candidates),
    });
    decision
}

/// HUNT-pairing-1: in the picker the host judges the four tapped words. A wrong set pressed
/// as "They match" is a mismatch that ends the pairing, and the snapshot never carries the
/// four words apart from the shuffled candidates.
#[tokio::test]
async fn hunt_pairing_1_a_wrong_pick_is_a_mismatch_and_the_snapshot_hides_the_right_set() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let session = hub_core::ids::PairingSessionId::from_bytes([12; 16]);
    let decision = picker_comparison(&state, session, ["merge", "live", "lumber", "hard"]);
    let shown = state.approver_comparison_snapshot().unwrap();
    assert!(
        shown.words.is_none(),
        "the picker must not learn the right set"
    );
    let mut candidates = shown.candidates.clone().unwrap().to_vec();
    candidates.sort();
    assert_eq!(
        candidates,
        [
            "acoustic", "across", "action", "hard", "live", "lumber", "merge"
        ]
    );
    let wrong = ["merge", "live", "lumber", "action"]
        .map(str::to_owned)
        .to_vec();
    state
        .answer_pairing_words(encode_id(session.as_bytes()), true, Some(wrong))
        .unwrap();
    assert_eq!(
        decision.await.unwrap(),
        hub_app::PairingComparisonDecision::Mismatch
    );
    assert!(
        !state
            .approver_comparison
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .confirmed
    );

    // A "match" without the picked words is a mismatch too.
    let decision = picker_comparison(&state, session, ["merge", "live", "lumber", "hard"]);
    state
        .answer_pairing_words(encode_id(session.as_bytes()), true, None)
        .unwrap();
    assert_eq!(
        decision.await.unwrap(),
        hub_app::PairingComparisonDecision::Mismatch
    );

    // The right set, in any order, matches.
    let decision = picker_comparison(&state, session, ["merge", "live", "lumber", "hard"]);
    let right = ["hard", "merge", "lumber", "live"]
        .map(str::to_owned)
        .to_vec();
    state
        .answer_pairing_words(encode_id(session.as_bytes()), true, Some(right))
        .unwrap();
    assert_eq!(
        decision.await.unwrap(),
        hub_app::PairingComparisonDecision::Match
    );
}

/// HUNT-pairing-2: the four words can repeat (comparison secret seed 171 gives "multiply
/// multiply convince repair"); the picker shows the repeated word twice and the host counts it
/// twice, so the right pick still matches and a single copy does not.
#[tokio::test]
async fn hunt_pairing_2_a_repeated_word_is_picked_and_counted_by_position() {
    let words = ["multiply", "multiply", "convince", "repair"];
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let session = hub_core::ids::PairingSessionId::from_bytes([13; 16]);
    let decision = picker_comparison(&state, session, words);
    let shown = state.approver_comparison_snapshot().unwrap();
    let candidates = shown.candidates.unwrap();
    assert_eq!(
        candidates.iter().filter(|word| *word == "multiply").count(),
        2,
        "a repeated word is offered once per position"
    );
    assert!(!super::picked_words_match(
        &words,
        &["multiply", "convince", "repair", "acoustic"].map(str::to_owned)
    ));
    state
        .answer_pairing_words(
            encode_id(session.as_bytes()),
            true,
            Some(words.map(str::to_owned).to_vec()),
        )
        .unwrap();
    assert_eq!(
        decision.await.unwrap(),
        hub_app::PairingComparisonDecision::Match
    );
}

/// T49: answering must not wait on the network lock, which `approve_pairing` does not hold
/// while it waits for the words.
#[tokio::test]
async fn answer_pairing_words_does_not_wait_for_the_network_lock() {
    let directory = tempfile::tempdir().unwrap();
    let state = std::sync::Arc::new(DesktopState::open(Some(directory.path())).unwrap());
    let session = hub_core::ids::PairingSessionId::from_bytes([10; 16]);
    let (answer, _decision) = tokio::sync::oneshot::channel();
    *state.approver_comparison.lock().unwrap() = Some(ApproverComparison {
        session_id: session,
        prompt: hub_app::PairingComparisonPrompt {
            session_id: session,
            words: ["merge", "live", "lumber", "hard"],
            account_id: hub_core::ids::AccountId::from_bytes([11; 32]),
            display_name: None,
            expires_in: std::time::Duration::from_secs(120),
        },
        expires_at_ms: 0,
        confirmed: false,
        answer: Some(answer),
        candidates: None,
    });
    let _network = state.network.lock().await;
    let answering = std::sync::Arc::clone(&state);
    tokio::time::timeout(std::time::Duration::from_secs(2), async move {
        answering
            .answer_pairing_words(
                encode_id(session.as_bytes()),
                true,
                answering.right_picked_words_for_test(),
            )
            .unwrap();
    })
    .await
    .expect("the answer waited on the network lock");
}

#[cfg(windows)]
use super::friendship::{FriendInvitePublicationTestGate, FriendInvitePublicationTestGates};

#[cfg(windows)]
#[tokio::test]
async fn stalled_friend_invite_publication_does_not_block_text_message_persistence() {
    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    let account_directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        DesktopState::open_with_network(
            Some(account_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    state.create_account().await.unwrap();
    mailbox.configure(&state).await;
    state.start_network().await.unwrap();

    let created = state
        .scoped_create_space("friend invite lock regression".to_owned())
        .await
        .unwrap();
    let created = serde_json::to_value(created).unwrap();
    let space_id = created["spaceId"].as_str().unwrap().to_owned();
    let created_channel = state
        .scoped_create_channel(
            space_id.clone(),
            "general".to_owned(),
            ScopedChannelAccessChoice::Open,
            None,
        )
        .await
        .unwrap();
    let created_channel = serde_json::to_value(created_channel).unwrap();
    let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

    let gate = FriendInvitePublicationTestGate::default();
    *state.friend_invite_publication_gates.lock().await = FriendInvitePublicationTestGates {
        before_network: Some(gate.clone()),
        before_commit: None,
    };
    let publication_state = Arc::clone(&state);
    let publication = tokio::spawn(async move { publication_state.prepare_friend_invite().await });
    tokio::time::timeout(std::time::Duration::from_secs(5), gate.wait_until_entered())
        .await
        .expect("friend invite publication must reach the network gate");

    let sent = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state.scoped_send_message(
            space_id.clone(),
            channel_id.clone(),
            "text survives stalled friend publication".to_owned(),
        ),
    )
    .await
    .expect("text send must not wait for friend publication")
    .expect("text send must durably persist");
    let sent = serde_json::to_value(sent).unwrap();
    let messages = state
        .scoped_channel_messages(space_id, channel_id, None, 16)
        .await
        .unwrap();
    let messages = serde_json::to_value(messages).unwrap();
    assert_eq!(
        messages["messages"][0]["createOperationId"],
        sent["operationId"]
    );
    assert_eq!(
        messages["messages"][0]["content"]["text"],
        "text survives stalled friend publication"
    );

    gate.release();
    tokio::time::timeout(std::time::Duration::from_secs(10), publication)
        .await
        .expect("friend invite publication must finish after gate release")
        .unwrap()
        .unwrap();
    *state.friend_invite_publication_gates.lock().await =
        FriendInvitePublicationTestGates::default();
    state.shutdown_network().await;
    mailbox.shutdown().await;
}

#[cfg(windows)]
#[tokio::test]
async fn stale_friend_invite_result_cannot_commit_after_network_generation_changes() {
    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    let account_directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        DesktopState::open_with_network(
            Some(account_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    state.create_account().await.unwrap();
    mailbox.configure(&state).await;
    state.start_network().await.unwrap();

    let gate = FriendInvitePublicationTestGate::default();
    *state.friend_invite_publication_gates.lock().await = FriendInvitePublicationTestGates {
        before_network: None,
        before_commit: Some(gate.clone()),
    };
    let publication_state = Arc::clone(&state);
    let publication = tokio::spawn(async move { publication_state.prepare_friend_invite().await });
    tokio::time::timeout(std::time::Duration::from_secs(5), gate.wait_until_entered())
        .await
        .expect("friend invite result must reach the final commit gate");

    let revision_before = state.revision();
    let invite_before = state.friend_invite.lock().unwrap().clone();
    let network_before = state.network_diagnostic_condition();
    state.begin_network_generation();
    gate.release();
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(5), publication)
            .await
            .expect("stale friend invite task must finish")
            .unwrap(),
        Err(DesktopStateError::FriendNetworkUnavailable)
    ));
    assert_eq!(state.revision(), revision_before);
    assert_eq!(*state.friend_invite.lock().unwrap(), invite_before);
    assert_eq!(state.network_diagnostic_condition(), network_before);

    *state.friend_invite_publication_gates.lock().await =
        FriendInvitePublicationTestGates::default();
    state.shutdown_network().await;
    mailbox.shutdown().await;
}

#[test]
fn platform_vault_failures_keep_stable_redacted_classes() {
    assert!(matches!(
        map_initialization_error(AccountInitializationError::Vault(
            VaultError::ProtectorUnavailable,
        )),
        DesktopStateError::PlatformVaultUnavailable
    ));
    assert!(matches!(
        map_backup_resume_error(AccountBackupError::Vault(VaultAccessError::Vault(
            VaultError::UnlockFailed,
        ))),
        DesktopStateError::PlatformVaultAccessFailed
    ));
    assert!(matches!(
        device::map_root_unlock_error(hub_app::LocalRootUnlockError::Vault(
            VaultAccessError::Vault(VaultError::ProtectionFailed),
        )),
        DesktopStateError::PlatformVaultAccessFailed
    ));
    assert!(matches!(
        map_device_unlock_error(hub_app::LocalDeviceUnlockError::Vault(
            VaultAccessError::Vault(VaultError::ProtectorUnavailable),
        )),
        DesktopStateError::PlatformVaultUnavailable
    ));
}

#[cfg(windows)]
const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[tokio::test]
async fn incompatible_schema_preserves_vault_files_and_never_opens_embedded_mailbox() {
    let directory = tempfile::tempdir().unwrap();
    let store = hub_store::Store::open(Some(directory.path())).unwrap();
    let database_path = store.database_path();
    drop(store);
    let database = hub_store::open_database_file(database_path, false).unwrap();
    let write = database.begin_write().unwrap();
    {
        // A newer build's store that this reader cannot read: its reader level is above ours.
        let mut meta = write
            .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
            .unwrap();
        meta.insert("schema_version", u64::MAX).unwrap();
        meta.insert("min_reader_level", u64::MAX).unwrap();
    }
    write.commit().unwrap();
    drop(database);
    let vault = directory.path().join("vault");
    std::fs::create_dir(&vault).unwrap();
    let identity = vault.join("preserved-fixture");
    std::fs::write(&identity, b"opaque fixture; not a real secret").unwrap();

    for _ in 0..2 {
        let error = DesktopState::open_runtime_with_options(
            Some(directory.path()),
            false,
            EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .err()
        .expect("schema mismatch must not create desktop state");
        assert_eq!(
            DesktopStartupFailure::from_open_error(&error),
            DesktopStartupFailure::NewerAppRequired
        );
        assert_eq!(
            std::fs::read(&identity).unwrap(),
            b"opaque fixture; not a real secret"
        );
        assert!(!directory.path().join("embedded-mailbox").exists());
        assert!(!std::fs::read_dir(directory.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("incompatible-data-")
        }));
    }
}

/// A store an earlier schema wrote is refused by its version: the start offers to start fresh,
/// and the vault files stay as they were.
#[tokio::test]
async fn a_store_of_an_earlier_schema_offers_a_fresh_start() {
    let directory = tempfile::tempdir().unwrap();
    let store = hub_store::Store::open(Some(directory.path())).unwrap();
    let database_path = store.database_path();
    drop(store);
    let database = hub_store::open_database_file(database_path, false).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", hub_store::CURRENT_SCHEMA_VERSION - 1)
        .unwrap();
    write.commit().unwrap();
    drop(database);
    let vault = directory.path().join("vault");
    std::fs::create_dir(&vault).unwrap();
    let identity = vault.join("preserved-fixture");
    std::fs::write(&identity, b"opaque fixture; not a real secret").unwrap();

    let error = DesktopState::open_runtime_with_options(
        Some(directory.path()),
        false,
        EndpointMode::LocalOnly,
        Default::default(),
    )
    .await
    .err()
    .expect("an earlier schema must not create desktop state");
    assert!(matches!(
        error,
        DesktopOpenError::Store(StoreError::UnsupportedSchema { .. })
    ));
    let failure = DesktopStartupFailure::from_open_error(&error);
    assert_eq!(failure, DesktopStartupFailure::SchemaResetRequired);
    assert_eq!(failure.code(), "store_schema_reset_required");
    assert!(failure.allows_fresh_start());
    assert_eq!(
        std::fs::read(&identity).unwrap(),
        b"opaque fixture; not a real secret"
    );
    assert!(!directory.path().join("embedded-mailbox").exists());
}

/// A store a newer app stamped above this build's reader level is good data: the start asks for
/// an update, never offers to move the folder aside, and the store stays byte for byte.
#[tokio::test]
async fn a_store_from_a_newer_app_asks_for_an_update_and_is_kept() {
    let directory = tempfile::tempdir().unwrap();
    let store = hub_store::Store::open(Some(directory.path())).unwrap();
    let database_path = store.database_path();
    drop(store);
    let database = hub_store::open_database_file(&database_path, false).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut meta = write
            .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
            .unwrap();
        let newer = hub_store::CURRENT_SCHEMA_VERSION + 1;
        meta.insert("schema_version", newer).unwrap();
        meta.insert("min_reader_level", newer).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let error = DesktopState::open_runtime_with_options(
        Some(directory.path()),
        false,
        EndpointMode::LocalOnly,
        Default::default(),
    )
    .await
    .err()
    .expect("a newer store must not create desktop state");
    assert!(matches!(
        error,
        DesktopOpenError::Store(StoreError::NeedsNewerApp(_))
    ));
    let failure = DesktopStartupFailure::from_open_error(&error);
    assert_eq!(failure, DesktopStartupFailure::NewerAppRequired);
    assert_eq!(failure.code(), "store_needs_newer_app");
    assert!(!failure.allows_fresh_start());
    // The store keeps its newer stamp: nothing rewrote or moved it.
    let database = hub_store::open_database_file(&database_path, false).unwrap();
    let read = redb::ReadableDatabase::begin_read(&database).unwrap();
    let meta = read
        .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
        .unwrap();
    let newer = hub_store::CURRENT_SCHEMA_VERSION + 1;
    for key in ["schema_version", "min_reader_level"] {
        let stamp = redb::ReadableTable::get(&meta, key)
            .unwrap()
            .unwrap()
            .value();
        assert_eq!(stamp, newer, "{key}");
    }
    assert!(!directory.path().join("embedded-mailbox").exists());
}

/// R-DESK-3: every open error has a startup failure, so setup never fails and the window always
/// opens on the startup error screen with a stable code.
#[test]
fn every_open_error_maps_to_a_startup_failure() {
    let io = || std::io::Error::other("fixture");
    let database_open = |source| StoreError::DatabaseOpen {
        path: PathBuf::from("hub.redb"),
        source,
    };
    let cases = [
        (
            DesktopOpenError::Store(StoreError::MissingSchema),
            DesktopStartupFailure::SchemaResetRequired,
        ),
        (
            DesktopOpenError::Store(StoreError::UnsupportedSchema {
                found: 126,
                supported: hub_store::CURRENT_SCHEMA_VERSION,
            }),
            DesktopStartupFailure::SchemaResetRequired,
        ),
        (
            DesktopOpenError::Store(StoreError::NeedsNewerApp("fixture")),
            DesktopStartupFailure::NewerAppRequired,
        ),
        (
            DesktopOpenError::Store(StoreError::DataDir(io())),
            DesktopStartupFailure::StoreIo,
        ),
        (
            DesktopOpenError::Store(StoreError::DataDirLocked(PathBuf::from("data"))),
            DesktopStartupFailure::StoreBusy,
        ),
        (
            DesktopOpenError::Store(StoreError::Storage(redb::StorageError::Io(io()))),
            DesktopStartupFailure::StoreIo,
        ),
        (
            DesktopOpenError::Store(database_open(redb::DatabaseError::Storage(
                redb::StorageError::Io(io()),
            ))),
            DesktopStartupFailure::StoreIo,
        ),
        (
            DesktopOpenError::Store(database_open(redb::DatabaseError::Storage(
                redb::StorageError::Io(std::io::Error::from(std::io::ErrorKind::ResourceBusy)),
            ))),
            DesktopStartupFailure::StoreBusy,
        ),
        (
            DesktopOpenError::Store(database_open(redb::DatabaseError::Storage(
                redb::StorageError::Io(std::io::Error::from(std::io::ErrorKind::StorageFull)),
            ))),
            DesktopStartupFailure::StoreDiskFull,
        ),
        (
            DesktopOpenError::Store(StoreError::Corrupt("fixture")),
            DesktopStartupFailure::StoreCorrupt,
        ),
        (
            DesktopOpenError::Store(StoreError::VaultCorrupt { reason: "fixture" }),
            DesktopStartupFailure::StoreCorrupt,
        ),
        (
            DesktopOpenError::Store(database_open(redb::DatabaseError::Storage(
                redb::StorageError::Corrupted("fixture".to_owned()),
            ))),
            DesktopStartupFailure::StoreCorrupt,
        ),
        (
            DesktopOpenError::Store(database_open(redb::DatabaseError::RepairAborted)),
            DesktopStartupFailure::StoreCorrupt,
        ),
        (
            DesktopOpenError::Store(database_open(redb::DatabaseError::UpgradeRequired(1))),
            DesktopStartupFailure::StoreOpen,
        ),
        (
            DesktopOpenError::Store(StoreError::VaultConflict {
                expected: 1,
                actual: 2,
            }),
            DesktopStartupFailure::StoreOpen,
        ),
        (
            DesktopOpenError::PairingRecovery(hub_app::PairingRecoveryError::BootstrapMissing),
            DesktopStartupFailure::PairingJournal,
        ),
        (
            DesktopOpenError::PairingRecovery(hub_app::PairingRecoveryError::Store(
                StoreError::Corrupt("fixture"),
            )),
            DesktopStartupFailure::PairingJournal,
        ),
        (
            DesktopOpenError::PairingRecovery(hub_app::PairingRecoveryError::Store(
                StoreError::DataDir(io()),
            )),
            DesktopStartupFailure::StoreIo,
        ),
        (
            DesktopOpenError::ContentStorage(DesktopContentInitializationError::ShuttingDown),
            DesktopStartupFailure::StoreOpen,
        ),
        (
            DesktopOpenError::AccountActivation(LocalAccountActivationError::IdentityMismatch),
            DesktopStartupFailure::StoreCorrupt,
        ),
        (
            DesktopOpenError::AccountActivation(LocalAccountActivationError::Store(
                StoreError::DataDir(io()),
            )),
            DesktopStartupFailure::StoreIo,
        ),
        // A full disk or an I/O error deeper in the activation is the disk's failure, never a
        // corrupt store: Retry and export, not Start fresh.
        (
            DesktopOpenError::AccountActivation(LocalAccountActivationError::Recovery(Box::new(
                hub_app::AccountCoreRecoveryError::Store(database_open(
                    redb::DatabaseError::Storage(redb::StorageError::Io(
                        std::io::Error::from(std::io::ErrorKind::StorageFull),
                    )),
                )),
            ))),
            DesktopStartupFailure::StoreDiskFull,
        ),
        (
            DesktopOpenError::AccountActivation(LocalAccountActivationError::Recovery(Box::new(
                hub_app::AccountCoreRecoveryError::Store(StoreError::Storage(
                    redb::StorageError::Io(io()),
                )),
            ))),
            DesktopStartupFailure::StoreIo,
        ),
    ];
    for (error, failure) in cases {
        assert_eq!(
            DesktopStartupFailure::from_open_error(&error),
            failure,
            "{error}"
        );
    }
}

/// STA-02/STA-13: a store file held by another program and a full disk are their own startup
/// codes, and neither offers Start fresh: the data is good and Retry is the way forward.
#[cfg(windows)]
#[test]
fn a_held_store_file_and_a_full_disk_are_retry_only_codes() {
    let failure = |code: i32| {
        DesktopStartupFailure::from_open_error(&DesktopOpenError::Store(StoreError::DatabaseOpen {
            path: PathBuf::from("hub.redb"),
            source: redb::DatabaseError::Storage(redb::StorageError::Io(
                std::io::Error::from_raw_os_error(code),
            )),
        }))
    };
    for code in [32, 33] {
        let busy = failure(code);
        assert_eq!(busy, DesktopStartupFailure::StoreBusy, "raw code {code}");
        assert_eq!(busy.code(), "store_busy");
        assert!(!busy.allows_fresh_start());
        assert!(!busy.allows_managed_restart());
    }
    let full = failure(112);
    assert_eq!(full, DesktopStartupFailure::StoreDiskFull);
    assert_eq!(full.code(), "store_disk_full");
    assert!(!full.allows_fresh_start());
    assert!(!full.allows_managed_restart());
}

/// M5/T1: an account whose device vault the OS keystore no longer opens is a failed start that
/// offers Start fresh, never a running app whose network can never start. T2: the check runs
/// after the state exists, with its own deadline.
#[cfg(windows)]
#[tokio::test]
async fn an_unreadable_device_vault_fails_the_start_with_a_fresh_start() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    drop(state);
    let reopen = || {
        DesktopState::open_runtime_with_options(
            Some(directory.path()),
            true,
            EndpointMode::LocalOnly,
            Default::default(),
        )
    };
    let open = reopen().await.expect("a readable vault opens");
    assert_eq!(open.device_vault_check().await, None);
    drop(open);
    let mut damaged = 0;
    for entry in std::fs::read_dir(directory.path().join("vault")).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().ends_with(".device.vault") {
            // The record's last byte, the end of its sealed payload, past the 24-byte header.
            let mut bytes = std::fs::read(&path).unwrap();
            let record_len = u32::from_be_bytes(bytes[18..22].try_into().unwrap()) as usize;
            bytes[24 + record_len - 1] ^= 0x5a;
            std::fs::write(&path, bytes).unwrap();
            damaged += 1;
        }
    }
    assert_eq!(damaged, 1);
    for _ in 0..2 {
        let state = reopen().await.expect("the state still opens");
        let failure = state
            .device_vault_check()
            .await
            .expect("an unreadable vault fails the start");
        assert!(failure.allows_fresh_start());
    }
}

/// T1: only a proven-permanent vault failure offers Start fresh; a keystore that refused or is
/// missing right now is its own code and Retry comes first.
#[test]
fn a_keystore_refusal_is_retried_first_and_damage_offers_a_fresh_start() {
    use hub_app::LocalDeviceUnlockError as Unlock;
    use hub_crypto::VaultError;
    use hub_store::VaultAccessError as Access;
    let keystore = Unlock::Vault(Access::Vault(VaultError::ProtectorUnavailable));
    assert_eq!(
        device_vault_failure(&keystore),
        Some(DesktopStartupFailure::KeystoreUnavailable)
    );
    let damage = Unlock::Vault(Access::Vault(VaultError::InvalidPayload));
    assert_eq!(
        device_vault_failure(&damage),
        Some(DesktopStartupFailure::StoreCorrupt)
    );
    let pre_release = Unlock::Vault(Access::Vault(VaultError::OlderFormat(
        "a pre-release device vault payload",
    )));
    assert_eq!(
        device_vault_failure(&pre_release),
        Some(DesktopStartupFailure::StoreCorrupt),
        "the 0.0.1 layout is refused as that generation, not as a newer app"
    );
    let newer = Unlock::Vault(Access::Vault(VaultError::NeedsNewerApp(
        "a device vault payload",
    )));
    assert_eq!(
        device_vault_failure(&newer),
        Some(DesktopStartupFailure::NewerAppRequired)
    );
    assert_eq!(
        device_vault_failure(&Unlock::DeviceIdentityMismatch),
        Some(DesktopStartupFailure::StoreCorrupt)
    );
    assert_eq!(device_vault_failure(&Unlock::AppPasswordLocked), None);
    let dismissed = Unlock::Vault(Access::Vault(VaultError::UnlockFailed));
    #[cfg(windows)]
    assert_eq!(
        device_vault_failure(&dismissed),
        Some(DesktopStartupFailure::StoreCorrupt),
        "a DPAPI refusal is permanent on Windows"
    );
    #[cfg(not(windows))]
    assert_eq!(
        device_vault_failure(&dismissed),
        Some(DesktopStartupFailure::KeystoreUnavailable),
        "a dismissed keyring is retried first"
    );
}

/// T2: the deadline passing is "not known yet", never a failure.
#[tokio::test]
async fn a_vault_check_past_its_deadline_is_not_known_yet() {
    assert_eq!(
        within_deadline(Duration::from_millis(1), std::future::pending::<bool>()).await,
        None
    );
    assert_eq!(
        within_deadline(Duration::from_secs(5), async { 7 }).await,
        Some(7)
    );
}

#[test]
fn startup_failure_codes_are_stable_and_only_refused_stores_or_pairing_journals_offer_a_fresh_start()
 {
    let failures = [
        (
            DesktopStartupFailure::SchemaResetRequired,
            "store_schema_reset_required",
            true,
        ),
        (
            DesktopStartupFailure::NewerAppRequired,
            "store_needs_newer_app",
            false,
        ),
        (
            DesktopStartupFailure::WipeUnfinished,
            "deadhand_wipe_unfinished",
            false,
        ),
        (
            DesktopStartupFailure::KeystoreUnavailable,
            "keystore_unavailable",
            false,
        ),
        (DesktopStartupFailure::StoreIo, "store_io_failed", true),
        (DesktopStartupFailure::StoreBusy, "store_busy", false),
        (
            DesktopStartupFailure::StoreDiskFull,
            "store_disk_full",
            false,
        ),
        (DesktopStartupFailure::StoreCorrupt, "store_corrupt", true),
        (
            DesktopStartupFailure::PairingJournal,
            "pairing_journal_failed",
            true,
        ),
        (DesktopStartupFailure::StoreOpen, "store_open_failed", true),
    ];
    for (failure, code, fresh_start) in failures {
        assert_eq!(failure.code(), code);
        assert_eq!(failure.allows_fresh_start(), fresh_start, "{code}");
    }
}

/// A data folder that is a file cannot be opened: the start reports an I/O failure, never a
/// setup error, and the file is left as it was.
#[tokio::test]
async fn an_unusable_data_folder_reports_store_io() {
    let directory = tempfile::tempdir().unwrap();
    let blocked = directory.path().join("data");
    std::fs::write(&blocked, b"not a folder").unwrap();
    let error = DesktopState::open_runtime_with_options(
        Some(&blocked),
        false,
        EndpointMode::LocalOnly,
        Default::default(),
    )
    .await
    .err()
    .expect("a file cannot be the data folder");
    assert_eq!(
        DesktopStartupFailure::from_open_error(&error),
        DesktopStartupFailure::StoreIo
    );
    assert_eq!(std::fs::read(&blocked).unwrap(), b"not a folder");
}

#[test]
fn empty_store_reports_uninitialized_account() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let snapshot = state.snapshot().unwrap();

    assert_eq!(snapshot.revision, 0);
    assert!(snapshot.backend.store_open);
    assert_eq!(
        snapshot.backend.schema_version,
        snapshot.backend.supported_schema_version
    );
    assert!(matches!(
        snapshot.account,
        AccountSnapshot::Uninitialized { pairing: None }
    ));
}

#[tokio::test]
async fn explicitly_disabled_network_remains_unconfigured() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();

    assert_eq!(state.start_network().await, None);
    assert_eq!(state.network_failure_code(), None);
    assert!(matches!(
        state.snapshot().unwrap().backend.network,
        NetworkSnapshot::Unconfigured
    ));
    assert!(state.content_blobs.lock().await.is_none());
}

#[tokio::test]
async fn content_runtime_cannot_publish_after_shutdown_begins() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.shutting_down.store(true, Ordering::Release);

    assert!(matches!(
        state.initialize_content_storage().await,
        Err(DesktopContentInitializationError::ShuttingDown)
    ));
    assert!(state.content_blobs.lock().await.is_none());
    assert!(!state.network.lock().await.has_content_runtime());
}

#[tokio::test]
async fn until_shutdown_keeps_the_output_of_a_call_that_ends_first() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert_eq!(state.until_shutdown(async { 7 }).await, Some(7));
    // A new network generation that is no shutdown ends nothing either.
    let call = async {
        state.begin_network_generation();
        tokio::task::yield_now().await;
        8
    };
    assert_eq!(state.until_shutdown(call).await, Some(8));
}

/// Sets its flag when dropped, to show a future was dropped and not merely
/// left behind.
struct SetOnDrop<'a>(&'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[tokio::test]
async fn until_shutdown_drops_a_running_call_and_starts_none_after_shutdown_began() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    // Shutdown publishes `shutting_down`, then a new generation, as
    // `shutdown_network_with_content_deadline` does.
    let dropped = AtomicBool::new(false);
    let parked = state.until_shutdown(async {
        let _dropped_with_the_call = SetOnDrop(&dropped);
        std::future::pending::<()>().await;
    });
    let begin_shutdown = async {
        tokio::task::yield_now().await;
        state.shutting_down.store(true, Ordering::Release);
        state.begin_network_generation();
    };
    let (outcome, ()) = tokio::join!(parked, begin_shutdown);
    assert_eq!(outcome, None);
    assert!(dropped.load(Ordering::Acquire));

    let started = AtomicBool::new(false);
    let late = state
        .until_shutdown(async {
            started.store(true, Ordering::Release);
        })
        .await;
    assert_eq!(late, None);
    assert!(!started.load(Ordering::Acquire));
}

#[test]
fn pairing_network_failure_preserves_nested_refresh_cause() {
    let error = DesktopPairingNetworkError::Approval(
        AccountPairingApprovalError::AccountStateRefreshFailed(Box::new(
            hub_app::AccountNetworkSupervisorError::RestartCounterExhausted,
        )),
    );

    assert_eq!(
        pairing_network_failure(Some(&error)),
        Some(hub_app::AccountNetworkFailureClass::RestartCounterExhausted)
    );
}

#[test]
fn network_generation_overflow_fails_closed() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state
        .network_generation_value
        .store(u64::MAX, Ordering::Release);

    assert_eq!(state.begin_network_generation(), u64::MAX);
    assert!(state.shutting_down.load(Ordering::Acquire));
    assert!(!state.network_generation_is_current(u64::MAX));
    assert_eq!(
        state.network_failure_code(),
        Some("network_generation_exhausted")
    );
}

#[test]
fn content_storage_degradation_is_exposed_and_revisioned() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert_eq!(state.set_content_storage_degraded(true), Some(1));
    assert!(state.snapshot().unwrap().backend.content_storage_degraded);
    assert_eq!(state.set_content_storage_degraded(true), None);
    assert_eq!(state.set_content_storage_degraded(false), Some(2));
    assert!(!state.snapshot().unwrap().backend.content_storage_degraded);
}

#[tokio::test]
async fn content_storage_initializes_reconciles_and_shuts_down() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();

    let report = state.initialize_content_storage().await.unwrap();
    assert_eq!(report.content_pins.scanned_pins, 0);
    assert_eq!(report.content_pins.retained_pins, 0);
    assert_eq!(report.content_pins.removed_orphans, 0);
    assert!(directory.path().join(CONTENT_BLOB_DIRECTORY).is_dir());
    assert!(state.content_blobs.lock().await.is_some());
    assert!(state.network.lock().await.has_content_runtime());

    let repeated = state.initialize_content_storage().await.unwrap();
    assert_eq!(repeated, report);
    state.shutdown_content_storage().await.unwrap();
    assert!(state.content_blobs.lock().await.is_none());
}

#[tokio::test]
async fn concurrent_content_storage_initialization_is_single_flight() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();

    let (first, second) = tokio::join!(
        state.initialize_content_storage(),
        state.initialize_content_storage(),
    );

    let first = first.unwrap();
    let second = second.unwrap();
    assert_eq!(first, second);
    assert!(state.content_blobs.lock().await.is_some());
    assert!(state.network.lock().await.has_content_runtime());
}

#[tokio::test]
async fn content_storage_start_success_publishes_revision_and_clears_degradation() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();
    assert_eq!(state.set_content_storage_degraded(true), Some(1));
    let before = state.revision();

    let revision = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state.start_content_storage(),
    )
    .await
    .expect("start_content_storage must not hang");

    assert_eq!(revision, Some(before + 1));
    assert!(!state.content_storage_degraded.load(Ordering::Acquire));
    assert!(state.content_blobs.lock().await.is_some());

    // A second call is idempotent: content storage is already open and
    // healthy, so nothing visibly changes and no revision is published.
    let repeat_before = state.revision();
    let repeat = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state.start_content_storage(),
    )
    .await
    .expect("repeated start_content_storage must not hang");
    assert_eq!(repeat, None);
    assert_eq!(state.revision(), repeat_before);
}

#[tokio::test]
async fn content_storage_start_failure_marks_degraded_and_publishes_revision() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();
    // Pre-create a plain file where the content blob directory must go, so
    // `FilesystemBlobStore::load` fails deterministically with a real I/O
    // error instead of a simulated one.
    let root = state.app.store().data_dir().join(CONTENT_BLOB_DIRECTORY);
    std::fs::write(&root, b"not a directory").unwrap();
    let before = state.revision();

    let revision = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state.start_content_storage(),
    )
    .await
    .expect("start_content_storage must not hang");

    assert_eq!(revision, Some(before + 1));
    assert!(state.content_storage_degraded.load(Ordering::Acquire));
    assert!(state.content_blobs.lock().await.is_none());
}

#[tokio::test]
async fn content_storage_start_after_shutdown_begins_does_not_mark_degraded() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();
    state.shutting_down.store(true, Ordering::Release);

    let revision = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state.start_content_storage(),
    )
    .await
    .expect("start_content_storage must not hang");

    assert_eq!(revision, None);
    assert!(!state.content_storage_degraded.load(Ordering::Acquire));
    assert!(state.content_blobs.lock().await.is_none());
}

/// Swarm spam run 3: a restarted device took in mailbox items -- peers'
/// routes -- while its network started; the route table changing under its
/// HubCard install failed the start, `start_network` marked the network
/// failed and nothing started it again, so the device stayed offline. Here
/// another writer's HubCard commit (a peer's card taken in) lands before
/// every install apply of the whole first start (every store retry of every
/// supervisor attempt): the start is tried again after a backoff and the
/// network comes up.
#[cfg(windows)]
#[tokio::test]
async fn a_transient_network_start_failure_is_tried_again_until_the_network_runs() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(account_directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    state.create_account().await.unwrap();
    let account_id = state.event_account_id().unwrap();

    // One supervisor start makes at most four runtime attempts, each failing
    // at its first card install after the store's own attempts.
    let first_start = hub_store::LOCAL_ROUTE_INSTALL_ATTEMPTS * 4;
    let commits = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&commits);
    hub_store::local_route_install_hooks::set_before_apply(
        account_id,
        first_start,
        Box::new(move |store: &hub_store::Store| {
            counted.fetch_add(1, Ordering::SeqCst);
            store
                .hub_cards()
                .commit_foreign_card_change_for_test()
                .expect("another writer's card commit");
        }),
    );

    tokio::time::timeout(std::time::Duration::from_secs(120), state.start_network())
        .await
        .expect("the network start ends");
    assert_eq!(commits.load(Ordering::SeqCst), first_start);
    assert_eq!(
        hub_store::local_route_install_hooks::remaining(account_id),
        0
    );
    assert!(matches!(
        state.snapshot().unwrap().backend.network,
        NetworkSnapshot::Ready
    ));
    assert_eq!(state.network_failure_code(), None);
    assert_eq!(state.network.lock().await.owner_kind(), Some("full"));
    assert!(state.shutdown_network().await.is_clean());
}

#[cfg(windows)]
#[tokio::test]
async fn a_transient_restart_recovers_through_startup_retries_and_keeps_its_failure() {
    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    tokio::time::timeout(Duration::from_secs(120), async {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(
            DesktopState::open_with_network(
                Some(directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        state.create_account().await.unwrap();
        mailbox.configure(&state).await;
        let owner = state.clone();
        let published = Arc::new(Mutex::new(Vec::new()));
        let observed = published.clone();
        let runner = tokio::spawn(async move {
            owner
                .keep_starting_network(|_| observed.lock().unwrap().push(owner.network_condition()))
                .await;
        });
        while state.network_condition().status != NetworkStatus::Ready {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let account = state.event_account_id().unwrap();
        let generation = state.network_generation_value.load(Ordering::Acquire);
        crate::network::set_full_network_start_error(
            account,
            generation,
            hub_app::AccountNetworkSupervisorError::AuthorityUnstable,
        );
        let during_retry = Arc::new(Mutex::new(None));
        let observed = during_retry.clone();
        let probe = state.clone();
        crate::network::set_before_full_network_start_hook(
            account,
            generation + 1,
            Box::new(move || {
                *observed.lock().unwrap() = Some(probe.network_condition());
                true
            }),
        );
        {
            let _transition = state.network_owner_transition.lock().await;
            let mut network = state.network.lock().await;
            assert!(
                !state
                    .restart_network_for_settings(&mut network, generation)
                    .await
            );
            assert!(!network.is_running());
        }
        let failure = state.network_condition();
        assert_eq!(failure.status, NetworkStatus::Starting);
        assert!(failure.failure.is_some());
        // A concurrent diagnostic/refresh must not replace the cause with "runtime unavailable".
        state.set_runtime_network_status_for_generation(generation, true, false, None);
        assert_eq!(state.network_condition(), failure);
        state.set_runtime_network_status_for_generation(generation, true, true, None);
        assert_eq!(state.network_condition(), failure);
        while state.network_condition().status != NetworkStatus::Ready {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(*during_retry.lock().unwrap(), Some(failure));
        assert!(published.lock().unwrap().contains(&failure));
        assert_eq!(state.network_failure_code(), None);
        assert_eq!(state.network.lock().await.owner_kind(), Some("full"));

        // Permanent replacement failures retain their error, without requesting another start.
        let generation = state.network_generation_value.load(Ordering::Acquire);
        let before = *state.network_start_retry.borrow();
        crate::network::set_full_network_start_error(
            account,
            generation,
            hub_app::AccountNetworkSupervisorError::Stopped,
        );
        {
            let _transition = state.network_owner_transition.lock().await;
            let mut network = state.network.lock().await;
            assert!(
                !state
                    .restart_network_for_settings(&mut network, generation)
                    .await
            );
        }
        assert_eq!(state.network_condition().status, NetworkStatus::Error);
        assert_eq!(*state.network_start_retry.borrow(), before);
        assert!(state.shutdown_network().await.is_clean());
        runner.await.unwrap();
        mailbox.shutdown().await;
    })
    .await
    .expect("restart recovery must finish");
}

#[cfg(windows)]
#[tokio::test]
async fn a_restart_retry_is_cancelled_by_a_new_generation_or_shutdown() {
    for shutdown in [false, true] {
        let mailbox = super::mailbox_test_support::Mailbox::new().await;
        // Two bounded cases retain at most 120 seconds of flow time, excluding fixture queues.
        tokio::time::timeout(Duration::from_secs(60), async {
            let directory = tempfile::tempdir().unwrap();
            let state = Arc::new(
                DesktopState::open_with_network(
                    Some(directory.path()),
                    Some(DesktopNetworkConfig::local()),
                )
                .unwrap(),
            );
            state.create_account().await.unwrap();
            mailbox.configure(&state).await;
            let owner = state.clone();
            let (waiting, in_backoff) = tokio::sync::oneshot::channel();
            let runner = tokio::spawn(async move {
                let mut waiting = Some(waiting);
                owner
                    .keep_starting_network(|_| {
                        if owner.network_condition().failure.is_some()
                            && owner.network_start_retry.borrow().is_some()
                            && let Some(waiting) = waiting.take()
                        {
                            let _ = waiting.send(());
                        }
                    })
                    .await;
            });
            while state.network_condition().status != NetworkStatus::Ready {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let generation = state.network_generation_value.load(Ordering::Acquire);
            let account = state.event_account_id().unwrap();
            crate::network::set_full_network_start_error(
                account,
                generation,
                hub_app::AccountNetworkSupervisorError::AuthorityUnstable,
            );
            {
                let _transition = state.network_owner_transition.lock().await;
                let mut network = state.network.lock().await;
                assert!(
                    !state
                        .restart_network_for_settings(&mut network, generation)
                        .await
                );
            }
            let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = starts.clone();
            crate::network::set_before_full_network_start_hook(
                account,
                generation + 1,
                Box::new(move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    true
                }),
            );
            in_backoff.await.unwrap();
            assert!(state.operations.try_write().is_ok());
            assert!(state.network.try_lock().is_ok());
            if shutdown {
                assert!(state.shutdown_network().await.is_clean());
            } else {
                // Supersede it even after its timer fires, while it waits for operations.
                let operations = state.operations.write().await;
                tokio::time::sleep(Duration::from_millis(1100)).await;
                let next = state.begin_network_generation();
                drop(operations);
                tokio::task::yield_now().await;
                assert_eq!(state.network_generation_value.load(Ordering::Acquire), next);
            }
            tokio::time::sleep(Duration::from_millis(1100)).await;
            assert_eq!(starts.load(Ordering::SeqCst), 0);
            assert!(!state.network.lock().await.is_running());
            crate::network::clear_before_full_network_start_hook(account, generation + 1);
            if !shutdown {
                assert!(state.shutdown_network().await.is_clean());
            }
            runner.await.unwrap();
            mailbox.shutdown().await;
        })
        .await
        .expect("restart cancellation must finish");
    }
}

// The desktop account helper uses the real platform vault. Linux coverage belongs
// in the native smoke harness, which snapshots and restores Secret Service.
#[cfg(windows)]
#[tokio::test]
async fn failed_network_start_requires_explicit_friend_invite_retry_and_shuts_down_cleanly() {
    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(account_directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    state.create_account().await.unwrap();
    state.initialize_content_storage().await.unwrap();

    let starts = Arc::new(AtomicUsize::new(0));
    let hook_starts = Arc::clone(&starts);
    let account_id = state.event_account_id().unwrap();
    let session = state.network_generation_value.load(Ordering::Acquire) + 1;
    crate::network::set_before_full_network_start_hook(
        account_id,
        session,
        Box::new(move || {
            hook_starts.fetch_add(1, Ordering::SeqCst);
            false
        }),
    );

    mailbox.configure(&state).await;
    let startup_revision = state.start_network().await.unwrap();
    *state.friend_invite.lock().unwrap() = Some("stale-invite".to_owned());
    let cleared = state
        .prepare_friend_invite_if_network_running()
        .await
        .unwrap()
        .expect("clearing a stale invite advances the snapshot");
    assert!(cleared.revision() > startup_revision);
    assert!(
        state
            .prepare_friend_invite_if_network_running()
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert!(matches!(
        state.snapshot().unwrap().backend.network,
        NetworkSnapshot::Error
    ));
    assert_eq!(state.network_failure_code(), Some("supervisor_stopped"));
    assert_eq!(state.network.lock().await.owner_kind(), None);
    assert!(state.friend_invite.lock().unwrap().is_none());

    let retried = state.prepare_friend_invite().await.unwrap();
    assert!(matches!(retried.backend.network, NetworkSnapshot::Ready));
    assert_eq!(state.network_failure_code(), None);
    let AccountSnapshot::Ready(account) = retried.account else {
        panic!("explicit retry should preserve the ready account");
    };
    assert!(account.friend_invite.is_some());
    let owner_generation = {
        let network = state.network.lock().await;
        assert_eq!(network.owner_kind(), Some("full"));
        network.full_owner_generation().unwrap()
    };

    let republished = state.prepare_friend_invite().await.unwrap();
    let AccountSnapshot::Ready(account) = republished.account else {
        panic!("republishing should preserve the ready account");
    };
    assert!(account.friend_invite.is_some());
    {
        let network = state.network.lock().await;
        assert_eq!(network.owner_kind(), Some("full"));
        assert_eq!(network.full_owner_generation(), Some(owner_generation));
    }
    assert_eq!(starts.load(Ordering::SeqCst), 1);

    assert!(state.shutdown_network().await.is_clean());
    assert!(matches!(
        state.snapshot().unwrap().backend.network,
        NetworkSnapshot::Stopped
    ));
    assert_eq!(state.network.lock().await.owner_kind(), None);
    mailbox.shutdown().await;
}

#[cfg(windows)]
#[tokio::test]
async fn content_resource_settings_update_unknown_overrides_and_persist() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();
    state.create_account().await.unwrap();

    let initial = serde_json::to_value(state.content_resource_settings().await.unwrap()).unwrap();
    assert_eq!(initial["policyRevision"], 0);
    assert_eq!(initial["enabled"], true);
    assert_eq!(initial["maxDiskBytes"], 2_147_483_648_u64);
    assert_eq!(initial["maxServeConcurrency"], 2);
    assert_eq!(initial["maxUploadBytesPerSecond"], 1_048_576_u64);
    assert_eq!(initial["networkCondition"], "allow_unknown");
    assert_eq!(initial["batteryCondition"], "allow_unknown");
    assert_eq!(initial["networkSignal"], "unknown");
    assert_eq!(initial["batterySignal"], "unknown");
    assert_eq!(initial["decision"], "allowed");
    assert_eq!(initial["ciphertextBytes"], 0);
    assert_eq!(initial["ownCiphertextBytes"], 0);

    let input = serde_json::from_value(serde_json::json!({
        "expectedRevision": 0,
        "binding": initial["binding"],
        "enabled": true,
        "paused": false,
        "maxDiskBytes": 1_073_741_824_u64,
        "maxContentCount": 1_000,
        "maxServeConcurrency": 2,
        "maxUploadBytesPerSecond": 1_048_576_u64,
        "networkCondition": "allow_unknown",
        "batteryCondition": "allow_unknown"
    }))
    .unwrap();
    let updated = serde_json::to_value(
        state
            .replace_content_resource_settings(input)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(updated["policyRevision"], 1);
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["decision"], "allowed");

    let reloaded = serde_json::to_value(state.content_resource_settings().await.unwrap()).unwrap();
    assert_eq!(reloaded["policyRevision"], 1);
    assert_eq!(reloaded["maxDiskBytes"], 1_073_741_824_u64);
    assert_eq!(reloaded["networkCondition"], "allow_unknown");

    // Test round 1, T38: 0 concurrent transfers means never.
    let input = serde_json::from_value(serde_json::json!({
        "expectedRevision": 1,
        "binding": reloaded["binding"],
        "enabled": true,
        "paused": false,
        "maxDiskBytes": 1_073_741_824_u64,
        "maxContentCount": 1_000,
        "maxServeConcurrency": 0,
        "maxUploadBytesPerSecond": 1_048_576_u64,
        "networkCondition": "allow_unknown",
        "batteryCondition": "allow_unknown"
    }))
    .unwrap();
    let never = serde_json::to_value(
        state
            .replace_content_resource_settings(input)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(never["decision"], "serve_concurrency_limit");

    // A constrained signal the platform reports reaches the decision.
    let changed = state.set_content_resource_signals(hub_app::ContentResourceSignals {
        network: hub_app::ContentResourceCondition::Constrained,
        battery: hub_app::ContentResourceCondition::Allowed,
    });
    assert!(changed);
    let metered = serde_json::to_value(state.content_resource_settings().await.unwrap()).unwrap();
    assert_eq!(metered["networkSignal"], "constrained");
    assert_eq!(metered["decision"], "network_constrained");
}

#[cfg(windows)]
#[tokio::test]
async fn recent_activity_includes_only_redacted_content_provider_diagnostics() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();
    state.create_account().await.unwrap();
    let StartupAccount::Ready(identity) = state.ready_account().unwrap() else {
        panic!("account should be ready");
    };
    state
        .app
        .store()
        .local_diagnostics()
        .append(
            identity.account_id(),
            123,
            hub_store::LocalDiagnosticObservation {
                direction: hub_store::LocalDiagnosticDirection::Outbound,
                protocol: hub_store::LocalDiagnosticProtocol::FriendPacket,
                outcome: hub_store::LocalDiagnosticOutcome::Accepted,
                byte_count: 99,
                provider_detail: None,
            },
        )
        .unwrap();
    state
        .app
        .store()
        .local_diagnostics()
        .append(
            identity.account_id(),
            124,
            hub_store::LocalDiagnosticObservation {
                direction: hub_store::LocalDiagnosticDirection::Outbound,
                protocol: hub_store::LocalDiagnosticProtocol::ContentProvider,
                outcome: hub_store::LocalDiagnosticOutcome::Accepted,
                byte_count: 4_096,
                provider_detail: Some(hub_store::LocalDiagnosticProviderDetail {
                    content_id_prefix: Some([1; 8]),
                    ciphertext_hash_prefix: [2; 8],
                    endpoint_id_prefix: Some([3; 8]),
                    authorized_peer_account_id: None,
                }),
            },
        )
        .unwrap();

    let activity = serde_json::to_value(state.recent_activity().await.unwrap()).unwrap();
    let providers = activity["providerItems"].as_array().unwrap();
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0]["byteCount"], 4_096);
    assert_eq!(providers[0]["contentIdPrefix"], "0101010101010101");
    assert_eq!(providers[0]["ciphertextHashPrefix"], "0202020202020202");
    assert_eq!(providers[0]["endpointIdPrefix"], "0303030303030303");
    assert_eq!(
        providers[0]["authorizedPeerAccountId"],
        serde_json::Value::Null
    );
}

#[tokio::test]
async fn content_storage_recovers_gc_claim_in_background_before_file_admission() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();
    let root = state.app.store().data_dir().join(CONTENT_BLOB_DIRECTORY);
    let blobs = FilesystemBlobStore::load_with_key(&root, state.app.store().data_key())
        .await
        .unwrap();
    let source = directory.path().join("claimed-ciphertext.bin");
    std::fs::write(&source, [17; 32]).unwrap();
    let content_id = hub_core::ids::ContentId::from_bytes([18; 32]);
    let stored = blobs
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    let current_ms = now_ms();
    let created_at_ms = current_ms - hub_store::CONTENT_GC_GRACE_MS - 10;
    let reference = hub_store::ContentPinReference {
        owner_id: hub_store::ContentPinOwnerId::from_bytes([19; 16]),
        reason: hub_store::ContentPinReason::User,
        created_at_ms,
        expires_at_ms: None,
        retain_until_ms: created_at_ms,
    };
    state
        .app
        .store()
        .content_pins()
        .add_reference(
            content_id,
            stored.hash,
            stored.ciphertext_size,
            reference.clone(),
            created_at_ms,
        )
        .unwrap();
    let _removed = state
        .app
        .store()
        .content_pins()
        .remove_reference(content_id, &reference, created_at_ms + 1)
        .unwrap()
        .unwrap();
    let key = hub_store::PhysicalBlobKey::from_bytes(*stored.hash.as_bytes());
    let candidate = state
        .app
        .store()
        .physical_blobs()
        .candidates(current_ms, 1)
        .unwrap()
        .remove(0);
    state
        .app
        .store()
        .content_gc()
        .claim_physical_blob(
            key,
            stored.ciphertext_size,
            candidate.revision,
            hub_store::PhysicalBlobGcClaimToken::from_bytes([20; 16]),
            vec![hub_store::PhysicalBlobTag::Content(content_id)],
            current_ms,
        )
        .unwrap();
    blobs.shutdown().await.unwrap();
    drop(blobs);

    state.initialize_content_storage().await.unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !state
            .app
            .store()
            .physical_blobs()
            .claims(1)
            .unwrap()
            .is_empty()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        state
            .app
            .store()
            .physical_blobs()
            .claims(1)
            .unwrap()
            .is_empty()
    );
    let content_blobs = state.content_blobs.lock().await;
    assert_eq!(
        content_blobs
            .as_ref()
            .unwrap()
            .ciphertext_status(stored.hash)
            .await
            .unwrap(),
        hub_net::CiphertextBlobStatus::Missing
    );
    drop(content_blobs);

    // Seed deliberately historical eligibility without the live observer registering this
    // fresh import as a current unowned arrival (which correctly receives a new GC grace).
    if let Some(runtime) = state.content_reconciliation.lock().await.take() {
        runtime.shutdown().await.unwrap();
    }
    let second_source = directory.path().join("eligible-ciphertext.bin");
    std::fs::write(&second_source, [21; 32]).unwrap();
    let second_id = hub_core::ids::ContentId::from_bytes([22; 32]);
    let second_stored = state
        .content_blobs
        .lock()
        .await
        .as_ref()
        .unwrap()
        .import_pinned_ciphertext(&second_source, second_id)
        .await
        .unwrap();
    let second_reference = hub_store::ContentPinReference {
        owner_id: hub_store::ContentPinOwnerId::from_bytes([23; 16]),
        reason: hub_store::ContentPinReason::User,
        created_at_ms,
        expires_at_ms: None,
        retain_until_ms: created_at_ms,
    };
    state
        .app
        .store()
        .content_pins()
        .add_reference(
            second_id,
            second_stored.hash,
            second_stored.ciphertext_size,
            second_reference.clone(),
            created_at_ms,
        )
        .unwrap();
    state
        .app
        .store()
        .content_pins()
        .remove_reference(second_id, &second_reference, created_at_ms + 1)
        .unwrap();

    // Maintenance remains bounded and yields to any outstanding byte lease.
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            state.run_content_gc_maintenance().await.unwrap();
            if state
                .app
                .store()
                .content_pins()
                .get(second_id)
                .unwrap()
                .is_none()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert!(
        state
            .app
            .store()
            .content_pins()
            .get(second_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        state
            .content_blobs
            .lock()
            .await
            .as_ref()
            .unwrap()
            .ciphertext_status(second_stored.hash)
            .await
            .unwrap(),
        hub_net::CiphertextBlobStatus::Missing
    );
}

#[cfg(windows)]
#[tokio::test]
async fn create_returns_seed_once_and_redacts_debug() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let created = state.create_account().await.unwrap();

    assert_eq!(created.snapshot.revision, 1);
    let AccountSnapshot::Ready(ready) = &created.snapshot.account else {
        panic!("created account should be ready");
    };
    assert!(ready.profile.is_none());
    assert!(ready.friend_invite.is_none());
    assert!(ready.contacts.is_empty());
    let serialized = serde_json::to_value(&created.snapshot.account).unwrap();
    assert_eq!(serialized["state"], "ready");
    assert_eq!(serialized["accountId"], ready.account_id);
    assert_eq!(serialized["profile"], serde_json::Value::Null);
    assert_eq!(serialized["contacts"], serde_json::json!([]));
    assert_eq!(serialized["devices"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(serialized["devices"]["items"][0]["isLocal"], true);
    assert_eq!(serialized["devices"]["items"][0]["status"], "active");
    assert_eq!(serialized["isAdmin"], true);
    assert_eq!(serialized["backupPending"], true);
    assert_eq!(
        created.verification_positions,
        hub_app::BACKUP_VERIFICATION_POSITIONS
    );
    let mut serialized_response = serde_json::to_value(&created).unwrap();
    let response_fields = serialized_response.as_object_mut().unwrap();
    let serialized_positions = response_fields.remove("verificationPositions").unwrap();
    response_fields.remove("backupWords");
    assert_eq!(
        serialized_positions,
        serde_json::json!(hub_app::BACKUP_VERIFICATION_POSITIONS)
    );
    assert_eq!(created.backup_words.split_whitespace().count(), 12);
    assert!(!format!("{created:?}").contains(created.backup_words.as_str()));
    assert!(matches!(
        state.create_account().await,
        Err(DesktopStateError::AccountExists)
    ));
}

#[cfg(windows)]
#[tokio::test]
async fn backup_resume_requires_backend_verification_and_survives_restart() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let created = state.create_account().await.unwrap();
    let phrase = created
        .backup_words
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    drop(created);
    drop(state);

    let reopened = DesktopState::open(Some(directory.path())).unwrap();
    let snapshot = reopened.snapshot().unwrap();
    let AccountSnapshot::Ready(ready) = snapshot.account else {
        panic!("reopened account should be ready");
    };
    assert!(ready.backup_pending);
    let resumed = reopened.resume_account_backup().await.unwrap();
    assert_eq!(
        resumed.verification_positions,
        hub_app::BACKUP_VERIFICATION_POSITIONS
    );
    assert_eq!(
        resumed.backup_words.split_whitespace().count(),
        phrase.len()
    );
    assert!(matches!(
        reopened
            .confirm_account_backup(vec!["wrong".to_owned(); 3])
            .await,
        Err(DesktopStateError::BackupVerificationFailed)
    ));
    let verified = hub_app::BACKUP_VERIFICATION_POSITIONS
        .map(|position| phrase[position].clone())
        .to_vec();
    let confirmed = reopened.confirm_account_backup(verified).await.unwrap();
    let AccountSnapshot::Ready(ready) = confirmed.account else {
        panic!("confirmed account should be ready");
    };
    assert!(!ready.backup_pending);
    assert!(matches!(
        reopened.resume_account_backup().await,
        Err(DesktopStateError::BackupNotPending)
    ));
}

#[cfg(windows)]
#[tokio::test]
async fn import_validates_seed_and_advances_revision() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state.import_account("not a seed phrase".to_owned()).await,
        Err(DesktopStateError::InvalidSeedPhrase)
    ));
    let imported = state.import_account(MNEMONIC.to_owned()).await.unwrap();
    assert_eq!(imported.revision, 1);
    assert!(matches!(
        imported.account,
        AccountSnapshot::RecoveryRequired {
            restore_status: Some(_),
            ..
        }
    ));
    assert!(state.app.store().local_identity().unwrap().is_none());
    assert!(state.app.account_restore_status().unwrap().is_some());
}

#[tokio::test]
async fn import_rejects_oversized_input_before_parsing() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state
            .import_account("x".repeat(MAX_SEED_INPUT_BYTES + 1))
            .await,
        Err(DesktopStateError::SeedInputTooLong)
    ));
}

#[tokio::test]
async fn contact_commands_reject_malformed_ids_before_unlock() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state
            .ignore_contact("a".repeat(1_000_000), "bad".to_owned())
            .await,
        Err(DesktopStateError::InvalidAccountId)
    ));
    assert!(matches!(
        state
            .ignore_contact("00".repeat(32), "a".repeat(1_000_000))
            .await,
        Err(DesktopStateError::InvalidRequestId)
    ));
    assert!(matches!(
        state.block_contact("bad".to_owned()).await,
        Err(DesktopStateError::InvalidAccountId)
    ));
    assert!(matches!(
        state.unblock_contact("bad".to_owned()).await,
        Err(DesktopStateError::InvalidAccountId)
    ));
}

#[tokio::test]
async fn packet_command_bounds_inputs_before_network_work() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let account_id = "00".repeat(32);

    assert!(matches!(
        state
            .send_packet("invalid".to_owned(), "text/plain".to_owned(), Vec::new())
            .await,
        Err(DesktopStateError::InvalidAccountId)
    ));
    assert!(matches!(
        state
            .send_packet(
                account_id.clone(),
                "x".repeat(hub_core::wire::ContentType::MAX_BYTES + 1),
                Vec::new(),
            )
            .await,
        Err(DesktopStateError::ContentTypeTooLong)
    ));
    assert!(matches!(
        state
            .send_packet(
                account_id,
                "text/plain".to_owned(),
                vec![0; hub_core::limits::INLINE_PLAINTEXT_PAYLOAD_BYTES + 1],
            )
            .await,
        Err(DesktopStateError::PacketPayloadTooLarge)
    ));
}

#[tokio::test]
async fn typed_packet_draft_rejects_oversize_before_network_work() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let draft = hub_app::DirectMessageDraft {
        content_type: hub_core::wire::ContentType::new("application/octet-stream".to_owned())
            .unwrap(),
        payload: vec![0; hub_core::limits::INLINE_PLAINTEXT_PAYLOAD_BYTES + 1],
    };
    let error = state
        .send_packet_for_request(hub_core::ids::AccountId::from_bytes([0; 32]), draft, None)
        .await
        .unwrap_err();
    assert!(
        matches!(error, DesktopStateError::PacketPayloadTooLarge),
        "{error:?}"
    );
}

#[tokio::test]
async fn delivery_actions_reject_malformed_ids_before_network_work() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let account_id = "00".repeat(32);

    assert!(matches!(
        state
            .retry_delivery("invalid".to_owned(), "00".repeat(16))
            .await,
        Err(DesktopStateError::InvalidAccountId)
    ));
    assert!(matches!(
        state
            .cancel_delivery(account_id, "invalid".to_owned())
            .await,
        Err(DesktopStateError::InvalidDeliveryId)
    ));
}

#[tokio::test]
async fn revoke_rejects_malformed_device_id_before_unlock() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state.revoke_device("invalid".to_owned(), 0, None).await,
        Err(DesktopStateError::InvalidDeviceId)
    ));
}

#[cfg(windows)]
#[tokio::test]
async fn revoke_rejects_the_running_local_device() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let snapshot = state
        .create_seeded_account_fixture(MNEMONIC.to_owned())
        .await
        .unwrap();
    let AccountSnapshot::Ready(ready) = snapshot.account else {
        panic!("imported account should be ready");
    };

    assert!(matches!(
        state
            .revoke_device(ready.device_id, ready.device_generation, None)
            .await,
        Err(DesktopStateError::CannotRevokeLocalDevice)
    ));
}

#[tokio::test]
async fn pairing_rejects_oversized_or_malformed_code_before_network_work() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state
            .approve_pairing("x".repeat(MAX_PAIRING_CODE_INPUT_BYTES + 1), None)
            .await,
        Err(DesktopStateError::PairingCodeTooLong)
    ));
    assert!(matches!(
        state
            .approve_pairing("not-a-pairing-code".to_owned(), None)
            .await,
        Err(DesktopStateError::InvalidPairingCode)
    ));
}

#[tokio::test]
async fn shutdown_timeout_reports_degraded_and_keeps_blob_store_owned() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.initialize_content_storage().await.unwrap();
    let content_operation = state.app.begin_content_operation().unwrap();

    let outcome = state
        .shutdown_network_with_content_deadline(std::time::Duration::from_millis(1))
        .await;
    assert!(!outcome.is_clean());
    assert!(!outcome.content_operations_drained());
    assert!(state.content_blobs.lock().await.is_some());
    assert!(state.content_storage_degraded.load(Ordering::Acquire));

    drop(content_operation);
    let recovered = state
        .shutdown_network_with_content_deadline(std::time::Duration::from_secs(1))
        .await;
    assert!(recovered.is_clean());
    assert!(state.content_blobs.lock().await.is_none());
    assert!(!state.content_storage_degraded.load(Ordering::Acquire));
}

#[test]
fn shutdown_outcome_consumer_preserves_recorded_failure_and_marks_missing_outcome() {
    let recorded_directory = tempfile::tempdir().unwrap();
    let recorded = DesktopState::open(Some(recorded_directory.path())).unwrap();
    recorded.set_network_error(DesktopNetworkFailure::NetworkShutdown);
    assert!(!recorded.consume_shutdown_outcome(Some(DesktopShutdownOutcome::for_test(false))));
    assert_eq!(recorded.network_failure_code(), Some("network_shutdown"));
    assert!(
        !recorded
            .snapshot()
            .unwrap()
            .backend
            .content_storage_degraded
    );
    assert!(matches!(
        recorded.snapshot().unwrap().backend.network,
        NetworkSnapshot::Error
    ));

    let timeout_directory = tempfile::tempdir().unwrap();
    let timeout = DesktopState::open(Some(timeout_directory.path())).unwrap();
    timeout.shutting_down.store(true, Ordering::Release);
    assert!(!timeout.consume_shutdown_outcome(None));
    timeout.set_runtime_network_status_for_generation(
        timeout.network_generation_value.load(Ordering::Acquire),
        true,
        true,
        None,
    );
    assert!(timeout.snapshot().unwrap().backend.content_storage_degraded);
    assert_eq!(timeout.network_failure_code(), Some("shutdown_interrupted"));
    assert!(matches!(
        timeout.snapshot().unwrap().backend.network,
        NetworkSnapshot::Error
    ));
}

#[tokio::test]
async fn terminal_shutdown_outcome_is_stable_across_repeated_calls() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let terminal = DesktopShutdownOutcome {
        revision: Some(41),
        clean: false,
        content_operations_drained: true,
    };
    state.cache_terminal_shutdown_outcome(terminal);

    assert_eq!(state.shutdown_network().await, terminal);
    assert_eq!(state.shutdown_network().await, terminal);
}

#[tokio::test]
async fn cancelled_shutdown_joiner_does_not_poison_active_owner() {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
    let content_operation = state.app.begin_content_operation().unwrap();
    let owner_state = Arc::clone(&state);
    let owner = tokio::spawn(async move {
        owner_state
            .shutdown_network_with_content_deadline(std::time::Duration::from_secs(2))
            .await
    });

    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if state.shutting_down.load(Ordering::Acquire)
                && state.lifecycle_serialization.try_lock().is_err()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let generation_before_joiner = state.network_generation_value.load(Ordering::Acquire);
    let joiner_state = Arc::clone(&state);
    let joiner = tokio::spawn(async move { joiner_state.shutdown_network().await });
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while state.network_generation_value.load(Ordering::Acquire) == generation_before_joiner {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    joiner.abort();
    assert!(joiner.await.unwrap_err().is_cancelled());
    assert_eq!(state.recorded_shutdown_failure(), None);

    drop(content_operation);
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), owner)
        .await
        .unwrap()
        .unwrap();
    assert!(outcome.is_clean());
    assert_eq!(state.recorded_shutdown_failure(), None);
}

#[tokio::test]
async fn interrupted_shutdown_can_resume_but_never_reports_clean() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let cancellation = ShutdownCancellationGuard {
        state: &state,
        armed: true,
    };
    drop(cancellation);

    assert!(state.terminal_shutdown_outcome.lock().unwrap().is_none());
    let outcome = state.shutdown_network().await;
    assert!(!outcome.is_clean());
    assert_eq!(state.network_failure_code(), Some("shutdown_interrupted"));
    assert_eq!(state.shutdown_network().await, outcome);
}

#[tokio::test]
async fn shutdown_closes_content_admission_before_waiting_for_lifecycle_owner() {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
    let lifecycle = state.lifecycle_serialization.lock().await;
    let shutdown_state = Arc::clone(&state);
    let shutdown = tokio::spawn(async move { shutdown_state.shutdown_network().await });

    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while !state.shutting_down.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(state.app.begin_content_operation().is_err());

    drop(lifecycle);
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), shutdown)
        .await
        .unwrap()
        .unwrap();
    assert!(outcome.is_clean());
}

#[test]
fn shutdown_interruption_does_not_mask_specific_failure() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.record_shutdown_failure(
        DesktopNetworkFailure::Supervisor(hub_app::AccountNetworkFailureClass::AuthorityUnstable),
        false,
    );
    state.record_shutdown_failure(DesktopNetworkFailure::ShutdownInterrupted, true);

    assert_eq!(state.network_failure_code(), Some("authority_unstable"));
    assert_eq!(
        state.recorded_shutdown_failure(),
        Some(DesktopNetworkFailure::Supervisor(
            hub_app::AccountNetworkFailureClass::AuthorityUnstable
        ))
    );
}

#[tokio::test]
async fn queued_joiner_pairing_cannot_start_after_shutdown_begins() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let operation = state.operations.write().await;
    let start = state.prepare_joiner_pairing();
    let shutdown = state.shutdown_network();
    tokio::pin!(start);
    tokio::pin!(shutdown);
    tokio::select! {
        biased;
        _ = &mut start => panic!("pairing started while operation lock held"),
        result = &mut shutdown => panic!("shutdown completed while operation lock held: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    drop(operation);

    // `prepare_joiner_pairing` now only holds `operations` for its brief
    // reservation step, not across the whole start; awaiting `start` first,
    // sequentially, would starve `shutdown` of any polls and let the
    // reservation win the race instead of observing the shutdown flag. Poll
    // both concurrently so shutdown's flag is set before the reservation's
    // final commit check, matching the "cannot start after shutdown begins"
    // contract.
    let (start_result, _shutdown_result) = tokio::join!(start, shutdown);
    assert!(matches!(start_result, Err(DesktopStateError::PairingStart)));
}

#[cfg(windows)]
#[tokio::test]
async fn cancelling_joiner_pairing_clears_waiting_code_and_returns_to_idle() {
    use std::sync::Arc;

    let account_directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        DesktopState::open_with_network(
            Some(account_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    let started = state.prepare_joiner_pairing().await.unwrap();
    let session_id = match &started.snapshot.account {
        AccountSnapshot::Uninitialized {
            pairing: Some(JoinerPairingSnapshot::Waiting { session_id, .. }),
        } => session_id.clone(),
        _ => panic!("expected waiting pairing"),
    };
    let attempt_id = started.attempt_id;
    let attempt = started.attempt;
    let cancel = started.cancel;
    let task_registration = started.task_registration;
    let task_state = Arc::clone(&state);
    let progress_state = Arc::clone(&state);
    let (done, completed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = attempt
            .complete(cancel, move |progress| {
                progress_state.update_joiner_pairing_progress(attempt_id, progress);
            })
            .await;
        task_state.finish_joiner_pairing(attempt_id, result).await;
        let _ = done.send(());
    });
    task_registration.send(completed).unwrap();

    let JoinerPairingAction::Snapshot {
        snapshot: cancelling,
        ..
    } = state.cancel_joiner_pairing(&session_id).await.unwrap()
    else {
        panic!("active cancellation reuses its owned task");
    };
    let cancelling = serde_json::to_value(cancelling).unwrap();
    assert_eq!(cancelling["account"]["pairing"]["state"], "cancelling");
    assert!(
        cancelling["account"]["pairing"]
            .get("pairing_code")
            .is_none()
    );
    state.shutdown_joiner_pairing().await;
    let idle = serde_json::to_value(state.snapshot().unwrap()).unwrap();
    assert_eq!(idle["account"]["state"], "uninitialized");
    assert_eq!(idle["account"]["pairing"], serde_json::Value::Null);
}

#[cfg(windows)]
#[tokio::test]
async fn shutdown_waits_for_pending_joiner_task_registration() {
    use std::sync::Arc;

    let account_directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        DesktopState::open_with_network(
            Some(account_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    let started = state.prepare_joiner_pairing().await.unwrap();
    let attempt_id = started.attempt_id;
    let attempt = started.attempt;
    let cancel = started.cancel;
    let task_registration = started.task_registration;
    let task_state = Arc::clone(&state);
    let (done, completed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = attempt.complete(cancel, |_| {}).await;
        task_state.finish_joiner_pairing(attempt_id, result).await;
        let _ = done.send(());
    });
    let shutdown = state.shutdown_network();
    tokio::pin!(shutdown);
    tokio::select! {
        result = &mut shutdown => panic!("shutdown skipped pending task registration: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    task_registration.send(completed).unwrap();
    assert!(shutdown.await.is_clean());
    assert!(matches!(
        state.snapshot().unwrap().account,
        AccountSnapshot::Uninitialized { pairing: None }
    ));
}

#[tokio::test]
async fn friend_commands_bound_code_and_display_name_before_network_work() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(matches!(
        state
            .request_friend(
                "x".repeat(MAX_FRIEND_INVITE_INPUT_BYTES + 1),
                "Account A".to_owned(),
            )
            .await,
        Err(DesktopStateError::FriendInviteTooLong)
    ));
    assert!(matches!(
        state
            .request_friend("not-a-code".to_owned(), "Account A".to_owned())
            .await,
        Err(DesktopStateError::InvalidFriendInvite)
    ));
    assert!(matches!(
        state
            .request_friend(
                "hub1-yret-nret-nret-nret-nret-nret-nre1-1da".to_owned(),
                "Account A".to_owned(),
            )
            .await,
        Err(DesktopStateError::InvalidFriendInvite)
    ));
    assert!(matches!(
        state
            .request_friend(
                "not-an-invite".to_owned(),
                "x".repeat(MAX_DISPLAY_NAME_INPUT_BYTES + 1),
            )
            .await,
        Err(DesktopStateError::DisplayNameTooLong)
    ));
}

#[test]
fn friend_invite_transport_whitespace_is_ignored() {
    let normalized = normalize_friend_invite_input("  hubfriend1:Abc_\r\n\t123  ");
    assert_eq!(&*normalized, "hubfriend1:Abc_123");
}

#[cfg(windows)]
#[tokio::test]
async fn unpublished_friend_invite_stays_hidden_when_network_is_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), None).unwrap();
    state
        .create_seeded_account_fixture(MNEMONIC.to_owned())
        .await
        .unwrap();

    assert!(matches!(
        state.prepare_friend_invite().await,
        Err(DesktopStateError::FriendNetworkUnavailable)
    ));
    let AccountSnapshot::Ready(account) = state.snapshot().unwrap().account else {
        panic!("account should be ready");
    };
    assert!(account.friend_invite.is_none());
}

#[cfg(windows)]
#[tokio::test]
async fn queued_pairing_cannot_restart_network_after_shutdown_begins() {
    use std::sync::Arc;

    use hub_app::{HubApp, PendingDevicePairing};
    use hub_net::EndpointMode;

    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(account_directory.path())).unwrap();
    state
        .create_seeded_account_fixture(MNEMONIC.to_owned())
        .await
        .unwrap();
    let joiner_directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
    let pending = PendingDevicePairing::start(
        joiner,
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    let pairing_code = pending
        .pairing_code()
        .expect("forward pairing code")
        .to_owned();

    let operation = state.operations.write().await;
    let approve = state.approve_pairing(pairing_code, None);
    tokio::pin!(approve);
    tokio::select! {
        result = &mut approve => panic!("pairing completed while operation lock held: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    let shutdown = state.shutdown_network();
    tokio::pin!(shutdown);
    tokio::select! {
        result = &mut shutdown => panic!("shutdown completed while operation lock held: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    drop(operation);

    // Approval releases `operations` between its phases, so the queued shutdown
    // can own the lock in between; both futures must be polled.
    let (approved, _) = tokio::join!(approve, shutdown);
    assert!(matches!(
        approved,
        Err(DesktopStateError::PairingUnavailable)
    ));
    assert!(!state.network.lock().await.is_running());
    drop(pending);
}

#[cfg(windows)]
#[tokio::test]
async fn serialized_create_response_contains_seed_but_not_debug_label() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let created = state.create_account().await.unwrap();
    let encoded = serde_json::to_string(&created).unwrap();

    assert!(encoded.contains("backupWords"));
    assert!(encoded.contains(created.backup_words.as_str()));
    assert!(!encoded.contains("[REDACTED]"));
}

#[tokio::test]
async fn event_binding_covers_pre_account_session_and_recovering_identity() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(state.event_session_id() > 0);
    assert_eq!(state.event_account_id(), None);

    let created = state.create_account().await.unwrap();
    let AccountSnapshot::Ready(account) = created.snapshot.account else {
        panic!("created account should be ready");
    };
    let identity = state.app.store().local_identity().unwrap().unwrap();
    *state.account.lock().unwrap() = StartupAccount::Recovering(identity);
    assert_eq!(
        state.event_account_id(),
        Some(parse_account_id(&account.account_id).unwrap())
    );
}

/// MC3 F1-b: a batch of Space scopes goes out while `operations` is held;
/// one the frontend answers with a snapshot still waits for it, and one of
/// another account goes nowhere.
#[tokio::test]
async fn scoped_invalidation_is_emitted_without_waiting_for_operations() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    let account_id = state.event_account_id().unwrap();

    let operation = state.operations.write().await;
    let before = state.revision();
    let scoped = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state.apply_state_invalidation(account_id, false),
    )
    .await
    .expect("a scoped batch must not wait for operations");
    assert_eq!(scoped, Some(before + 1));

    let serialized = state.apply_state_invalidation(account_id, true);
    tokio::pin!(serialized);
    tokio::select! {
        result = &mut serialized => panic!("an account batch went out: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    drop(operation);
    assert_eq!(serialized.await, Some(before + 2));

    let other = AccountId::from_bytes([7; AccountId::BYTE_LEN]);
    assert_eq!(state.apply_state_invalidation(other, false).await, None);
}

#[cfg(windows)]
#[tokio::test]
async fn account_network_starts_after_onboarding_and_stops_explicitly() {
    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(account_directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();

    let created = state.create_account().await.unwrap();
    assert!(matches!(
        created.snapshot.backend.network,
        NetworkSnapshot::WaitingForAccount
    ));
    mailbox.configure(&state).await;
    let started_revision = state.start_network().await.unwrap();
    let started = state.snapshot().unwrap();
    assert_eq!(started.revision, started_revision);
    assert!(matches!(started.backend.network, NetworkSnapshot::Ready));
    let AccountSnapshot::Ready(account) = started.account else {
        panic!("created account should be ready");
    };
    assert!(account.friend_invite.is_none());
    let published = state.prepare_friend_invite().await.unwrap();
    let AccountSnapshot::Ready(account) = published.account else {
        panic!("created account should be ready");
    };
    assert!(account.friend_invite.is_some());

    let account_id = state.event_account_id().unwrap();
    let revision_before_invalidation = state.revision();
    assert_eq!(
        state.refresh_network_after_invalidation(account_id).await,
        None
    );
    assert_eq!(state.revision(), revision_before_invalidation);
    let reconciled = state.snapshot().unwrap();
    assert_eq!(reconciled.revision, revision_before_invalidation);
    assert!(matches!(reconciled.backend.network, NetworkSnapshot::Ready));

    assert!(matches!(
        state.ignore_contact("22".repeat(32), "33".repeat(16)).await,
        Err(DesktopStateError::FriendDecision)
    ));
    // Plan slice S40b: an unblock of a contact that is not blocked is its own
    // typed refusal.
    assert!(matches!(
        state.unblock_contact("22".repeat(32)).await,
        Err(DesktopStateError::ContactNotBlocked)
    ));
    assert!(matches!(
        state.snapshot().unwrap().backend.network,
        NetworkSnapshot::Ready
    ));

    let transition = state.network_owner_transition.lock().await;
    let queued_change = state.refresh_network_after_invalidation(account_id);
    tokio::pin!(queued_change);
    tokio::select! {
        result = &mut queued_change => panic!("route refresh completed while transition held: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    assert!(
        state.operations.try_write().is_ok(),
        "route refresh held operation ownership while waiting"
    );

    let shutdown = state.shutdown_network();
    tokio::pin!(shutdown);
    tokio::select! {
        result = &mut queued_change => panic!("queued change completed early: {result:?}"),
        result = &mut shutdown => panic!("shutdown completed while transition held: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    assert!(state.shutting_down.load(Ordering::Acquire));
    drop(transition);

    assert_eq!(queued_change.await, None);
    let shutdown = shutdown.await;
    assert!(shutdown.is_clean());
    let stopped_revision = shutdown.revision().unwrap();
    let stopped = state.snapshot().unwrap();
    assert_eq!(stopped.revision, stopped_revision);
    assert!(matches!(stopped.backend.network, NetworkSnapshot::Stopped));
    mailbox.shutdown().await;
}

#[test]
fn a_stopped_network_shows_starting_while_it_refreshes() {
    let network = DesktopNetwork::new(None, 0);
    assert_eq!(
        NetworkCondition::while_refreshing(&network),
        Some(NetworkCondition::healthy(NetworkStatus::Starting))
    );
}

/// Reconciling a network that runs (a contact decision, a device revoke, a
/// route change) is not a start: its status stays Ready and no revision is
/// published for it, so the top-right pill does not flicker.
#[cfg(windows)]
#[tokio::test]
async fn reconciling_a_running_network_never_shows_it_as_starting() {
    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(account_directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    state.create_account().await.unwrap();
    state.start_network().await.unwrap();
    state.prepare_friend_invite().await.unwrap();
    state
        .refresh_network_after_invalidation(state.event_account_id().unwrap())
        .await;
    let ready = NetworkCondition::healthy(NetworkStatus::Ready);
    assert_eq!(state.network_condition(), ready);
    {
        let network = state.network.lock().await;
        assert!(network.is_running());
        assert_eq!(NetworkCondition::while_refreshing(&network), None);
    }

    let generation = state.network_generation_value.load(Ordering::Acquire);
    let revision_before = state.revision();
    assert_eq!(
        state
            .refresh_network_after_mutation_for_generation(generation)
            .await,
        None
    );
    assert_eq!(state.revision(), revision_before);
    assert_eq!(state.network_condition(), ready);

    // A refresh after an invalidation whose route report did not change
    // publishes no revision (87a4ac22a) and never shows the network starting.
    let account_id = state.event_account_id().unwrap();
    assert_eq!(
        state.refresh_network_after_invalidation(account_id).await,
        None
    );
    assert_eq!(state.revision(), revision_before);
    assert_eq!(state.network_condition(), ready);

    state.shutdown_network().await;
}

#[cfg(windows)]
#[tokio::test]
async fn prepared_live_card_survives_desktop_restart() {
    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    use hub_net::EndpointMode;

    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(account_directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    state.create_account().await.unwrap();
    let node = state
        .app
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let original = node.prepare_local_hub_card(&state.app, now_ms()).unwrap();
    assert_eq!(original.card().unsigned.rotation_epoch, 1);
    let original_route_generation = original
        .card()
        .unsigned
        .route
        .as_ref()
        .expect("original Hub Card should retain route")
        .unsigned
        .route_generation;
    node.shutdown().await;
    drop(state);

    let reopened = DesktopState::open_with_network(
        Some(account_directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    mailbox.configure(&reopened).await;
    reopened.start_network().await.unwrap();
    let preserved = reopened
        .app
        .prepared_local_hub_card(now_ms())
        .unwrap()
        .unwrap();

    assert_eq!(
        preserved
            .card()
            .unsigned
            .route
            .as_ref()
            .expect("preserved Hub Card should retain route")
            .unsigned
            .route_generation,
        original_route_generation
    );
    assert_eq!(preserved.card(), original.card());
    let republished = reopened.prepare_friend_invite().await.unwrap();
    let AccountSnapshot::Ready(account) = republished.account else {
        panic!("reopened account should remain ready");
    };
    assert!(account.friend_invite.is_some());

    assert!(reopened.shutdown_network().await.is_clean());
    mailbox.shutdown().await;
}

#[cfg(windows)]
#[tokio::test]
async fn created_account_can_publish_local_hub_card_after_backup_confirmation() {
    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(account_directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    let created = state.create_account().await.unwrap();
    let phrase = created
        .backup_words
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let verification = hub_app::BACKUP_VERIFICATION_POSITIONS
        .map(|position| phrase[position].clone())
        .to_vec();
    state.confirm_account_backup(verification).await.unwrap();
    mailbox.configure(&state).await;
    state.start_network().await.unwrap();

    let published = state.prepare_friend_invite().await.unwrap();
    let AccountSnapshot::Ready(account) = published.account else {
        panic!("created account should remain ready");
    };
    assert!(account.friend_invite.is_some());

    assert!(state.shutdown_network().await.is_clean());
    mailbox.shutdown().await;
}

#[cfg(windows)]
#[tokio::test]
async fn created_account_can_approve_real_local_pairing() {
    use std::sync::Arc;

    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let owner_directory = tempfile::tempdir().unwrap();
        let owner = Arc::new(
            DesktopState::open_with_network(
                Some(owner_directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        let created = owner.create_account().await.unwrap();
        let phrase = created
            .backup_words
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let verification = hub_app::BACKUP_VERIFICATION_POSITIONS
            .map(|position| phrase[position].clone())
            .to_vec();
        owner.confirm_account_backup(verification).await.unwrap();
        owner.start_network().await.unwrap();

        let joiner_directory = tempfile::tempdir().unwrap();
        let joiner = Arc::new(
            DesktopState::open_with_network(
                Some(joiner_directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        let started = joiner.prepare_joiner_pairing().await.unwrap();
        let AccountSnapshot::Uninitialized {
            pairing: Some(JoinerPairingSnapshot::Waiting { pairing_code, .. }),
        } = &started.snapshot.account
        else {
            panic!("joiner should expose pairing code");
        };
        let pairing_code = pairing_code.to_string();
        let attempt_id = started.attempt_id;
        let task_joiner = Arc::clone(&joiner);
        let progress_joiner = Arc::clone(&joiner);
        let (done, completed) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let result = started
                .attempt
                .complete(started.cancel, move |progress| {
                    // T49: the words are shown before any identity is staged, so the account
                    // binding exists only from the authorization stage on.
                    let before_staging = matches!(
                        progress,
                        hub_app::DevicePairingProgress::ComparingWords(_)
                            | hub_app::DevicePairingProgress::WordsConfirmed
                    );
                    progress_joiner.update_joiner_pairing_progress(attempt_id, progress);
                    assert!(
                        before_staging || progress_joiner.event_account_id().is_some(),
                        "pairing progress must expose its staged account binding"
                    );
                })
                .await;
            task_joiner.finish_joiner_pairing(attempt_id, result).await;
            let _ = done.send(());
        });
        started.task_registration.send(completed).unwrap();

        let approved = approve_pairing_on_both(&owner, &joiner, pairing_code)
            .await
            .unwrap();
        let joined = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let snapshot = joiner.snapshot().unwrap();
                if let AccountSnapshot::Ready(account) = snapshot.account {
                    break account;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(approved.paired_device_id, joined.device_id);
        assert_eq!(approved.paired_device_generation, joined.device_generation);

        // Each device reports its own machine and dates itself, and the approver dated the
        // device it approved and saw it live (test round #34: last seen of other own devices).
        // Name and platform arrive with that device's own signed declaration, which may or may
        // not have synced yet here.
        let approved_view = serde_json::to_value(&approved.snapshot).unwrap();
        let owner_devices = approved_view["account"]["devices"]["items"]
            .as_array()
            .unwrap();
        let created = owner_devices
            .iter()
            .find(|device| device["isLocal"] == true)
            .unwrap();
        assert_eq!(created["platform"], std::env::consts::OS);
        assert!(created["addedAtMs"].as_u64().is_some());
        assert!(created["lastActiveAtMs"].as_u64().is_some());
        let paired = owner_devices
            .iter()
            .find(|device| device["deviceId"] == approved.paired_device_id.as_str())
            .unwrap();
        assert!(paired["addedAtMs"].as_u64().is_some());
        assert!(paired["lastActiveAtMs"].as_u64().is_some());
        for label in ["name", "platform"] {
            assert!(
                paired[label].is_null() || paired[label].is_string(),
                "{label}"
            );
        }
        let joined_view = serde_json::to_value(&joined).unwrap();
        let joined_local = joined_view["devices"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|device| device["isLocal"] == true)
            .unwrap();
        assert_eq!(joined_local["platform"], std::env::consts::OS);
        assert!(joined_local["addedAtMs"].as_u64().is_some());

        joiner.shutdown_network().await;
        assert!(owner.shutdown_network().await.is_clean());
    })
    .await
    .expect("created-account pairing must not hang");
}

#[cfg(windows)]
struct PairedLifecycleApproverPhase {
    mailbox: super::mailbox_test_support::Mailbox,
    _approver_directory: tempfile::TempDir,
    approver: Arc<DesktopState>,
}

#[cfg(windows)]
struct PairedLifecyclePeerPhase {
    approver: Box<PairedLifecycleApproverPhase>,
    _peer_directory: tempfile::TempDir,
    peer: Arc<DesktopState>,
    friend_invite: String,
    peer_account_id: hub_core::ids::AccountId,
}

#[cfg(windows)]
struct PairedLifecycleSetupPhase {
    mailbox: super::mailbox_test_support::Mailbox,
    _approver_directory: tempfile::TempDir,
    approver: Arc<DesktopState>,
    peer_account_id: hub_core::ids::AccountId,
}

#[cfg(windows)]
struct PairedLifecyclePairingPhase {
    setup: Box<PairedLifecycleSetupPhase>,
    _joiner_directory: tempfile::TempDir,
    joiner: Arc<DesktopState>,
    owner_card: Box<PairedLifecycleOwnerCardBaseline>,
    paired_device_id: String,
    paired_device_generation: u32,
}

#[cfg(windows)]
struct PairedLifecycleOwnerCardBaseline {
    account_id: hub_core::ids::AccountId,
    rotation_epoch: u32,
    manifest_generation: u32,
}

#[cfg(windows)]
type PairedLifecyclePhaseOutput = Box<dyn std::any::Any + Send + 'static>;

#[cfg(windows)]
type PairedLifecyclePhaseFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = PairedLifecyclePhaseOutput> + Send + 'static>,
>;

#[cfg(windows)]
type PairedLifecyclePhaseCommand = Box<dyn FnOnce() -> PairedLifecyclePhaseFuture + Send + 'static>;

#[cfg(windows)]
#[derive(Debug, Default)]
struct PairedLifecycleFailureEvidence {
    network_snapshot: Option<&'static str>,
    network_failure_code: Option<&'static str>,
    supervisor_failure_class: Option<&'static str>,
    network_owner: Option<&'static str>,
    network_generation: Option<u64>,
    full_owner_generation: Option<u64>,
    lifecycle_event_sequence: Option<u64>,
    lifecycle_operation: Option<&'static str>,
    lifecycle_primary_outcome: Option<&'static str>,
    lifecycle_cleanup_disposition: Option<&'static str>,
    lifecycle_cleanup_writer: Option<&'static str>,
    lifecycle_child_runtime: Option<&'static str>,
    lifecycle_join_outcome: Option<&'static str>,
    lifecycle_caller_cancelled: bool,
    lifecycle_owner_after: Option<&'static str>,
    lifecycle_first_ambiguous: bool,
    lifecycle_dropped: u64,
    registered_child_domain_result: Option<&'static str>,
    registered_child_abort_requested: bool,
    registered_child_join_result: Option<&'static str>,
    wrapper_phase: Option<&'static str>,
    wrapper_abort_requested: bool,
    wrapper_join_result: Option<&'static str>,
    body_result: Option<&'static str>,
    cleanup_result: Option<&'static str>,
}

#[cfg(windows)]
struct PairedLifecycleDropSignal(Arc<std::sync::atomic::AtomicBool>);

#[cfg(windows)]
impl Drop for PairedLifecycleDropSignal {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[cfg(windows)]
struct PairedLifecycleLateChildOnDrop {
    lifecycle: Arc<std::sync::Mutex<PairedLifecycleGroupLifecycle>>,
    registered: Arc<PairedLifecycleRegisteredTaskOwner>,
    registration: Arc<std::sync::Mutex<Option<PairedLifecycleTaskRegistration>>>,
}

#[cfg(windows)]
impl Drop for PairedLifecycleLateChildOnDrop {
    fn drop(&mut self) {
        let child = tokio::spawn(std::future::pending::<()>());
        let outcome = paired_lifecycle_transfer_registered_task(
            self.lifecycle.as_ref(),
            self.registered.as_ref(),
            child,
        );
        *self
            .registration
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(outcome);
    }
}

#[cfg(windows)]
struct PairedLifecycleAbortOnDropTask<T> {
    task: Option<tokio::task::JoinHandle<T>>,
}

#[cfg(windows)]
impl<T> PairedLifecycleAbortOnDropTask<T> {
    fn new(task: tokio::task::JoinHandle<T>) -> Self {
        Self { task: Some(task) }
    }

    fn abort(&self) {
        if let Some(task) = self.task.as_ref() {
            task.abort();
        }
    }

    fn poll(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<T, tokio::task::JoinError>> {
        let poll = std::future::Future::poll(
            std::pin::Pin::new(
                self.task
                    .as_mut()
                    .expect("owned task should exist while polling"),
            ),
            context,
        );
        if poll.is_ready() {
            self.task.take();
        }
        poll
    }
}

#[cfg(windows)]
impl<T> Drop for PairedLifecycleAbortOnDropTask<T> {
    fn drop(&mut self) {
        self.abort();
    }
}

#[cfg(windows)]
struct PairedLifecycleTaskOwner<T> {
    tasks: std::sync::Mutex<Vec<PairedLifecycleAbortOnDropTask<T>>>,
}

#[cfg(windows)]
impl<T> Default for PairedLifecycleTaskOwner<T> {
    fn default() -> Self {
        Self {
            tasks: std::sync::Mutex::new(Vec::new()),
        }
    }
}

#[cfg(windows)]
impl<T> PairedLifecycleTaskOwner<T> {
    fn register(&self, task: tokio::task::JoinHandle<T>) -> bool {
        let mut tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let unique = tasks.is_empty();
        tasks.push(PairedLifecycleAbortOnDropTask::new(task));
        unique
    }

    fn abort_all(&self) -> usize {
        let tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for task in tasks.iter() {
            task.abort();
        }
        tasks.len()
    }

    async fn join_all(&self) -> Vec<Result<T, tokio::task::JoinError>> {
        let mut outcomes = Vec::new();
        std::future::poll_fn(|context| {
            let mut tasks = self
                .tasks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut index = 0;
            while index < tasks.len() {
                match tasks[index].poll(context) {
                    std::task::Poll::Ready(outcome) => {
                        tasks.swap_remove(index);
                        outcomes.push(outcome);
                    }
                    std::task::Poll::Pending => index += 1,
                }
            }
            if tasks.is_empty() {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
        outcomes
    }

    fn is_empty(&self) -> bool {
        self.tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    }
}

#[cfg(windows)]
type PairedLifecycleRegisteredTaskOwner = PairedLifecycleTaskOwner<()>;

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairedLifecycleGroupLifecycle {
    Open,
    Closing,
    Drained,
}

#[cfg(windows)]
struct PairedLifecycleTaskGroup {
    lifecycle: Arc<std::sync::Mutex<PairedLifecycleGroupLifecycle>>,
    wrappers: PairedLifecycleTaskOwner<PairedLifecyclePhaseOutput>,
    registered: Arc<PairedLifecycleRegisteredTaskOwner>,
    evidence: Arc<std::sync::Mutex<PairedLifecycleFailureEvidence>>,
}

#[cfg(windows)]
impl Default for PairedLifecycleTaskGroup {
    fn default() -> Self {
        Self {
            lifecycle: Arc::new(std::sync::Mutex::new(PairedLifecycleGroupLifecycle::Open)),
            wrappers: PairedLifecycleTaskOwner::default(),
            registered: Arc::new(PairedLifecycleRegisteredTaskOwner::default()),
            evidence: Arc::new(std::sync::Mutex::new(
                PairedLifecycleFailureEvidence::default(),
            )),
        }
    }
}

#[cfg(windows)]
enum PairedLifecycleWrapperFailure {
    Closed {
        phase: &'static str,
    },
    Cancelled {
        phase: &'static str,
    },
    Panicked {
        phase: &'static str,
        payload: Box<dyn std::any::Any + Send + 'static>,
    },
    JoinFailed {
        phase: &'static str,
        error: String,
    },
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairedLifecycleTaskRegistration {
    Accepted,
    Overlapping,
    RejectedClosed,
}

#[cfg(windows)]
enum PairedLifecycleTerminalTaskOutcome {
    Absent,
    Completed,
    CompletedAfterAbort,
    Cancelled,
    Panicked(Box<dyn std::any::Any + Send + 'static>),
    JoinFailed(String),
}

#[cfg(windows)]
struct PairedLifecycleDrainOutcome {
    wrapper: PairedLifecycleTerminalTaskOutcome,
    registered_child: PairedLifecycleTerminalTaskOutcome,
}

#[cfg(windows)]
enum PairedLifecycleBodyOutcome {
    Completed,
    TimedOut,
    WrapperFailed(PairedLifecycleWrapperFailure),
}

#[cfg(windows)]
enum PairedLifecyclePhaseFailure {
    TimedOut,
    WrapperFailed(PairedLifecycleWrapperFailure),
    UnexpectedPanic(Box<dyn std::any::Any + Send + 'static>),
}

#[cfg(windows)]
impl PairedLifecyclePhaseFailure {
    fn into_body_result(
        self,
    ) -> Result<PairedLifecycleBodyOutcome, Box<dyn std::any::Any + Send + 'static>> {
        match self {
            Self::TimedOut => Ok(PairedLifecycleBodyOutcome::TimedOut),
            Self::WrapperFailed(failure) => Ok(PairedLifecycleBodyOutcome::WrapperFailed(failure)),
            Self::UnexpectedPanic(payload) => Err(payload),
        }
    }
}

#[cfg(windows)]
impl PairedLifecycleBodyOutcome {
    const fn label(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::TimedOut => "timeout",
            Self::WrapperFailed(PairedLifecycleWrapperFailure::Closed { .. }) => {
                "wrapper_rejected_closed"
            }
            Self::WrapperFailed(PairedLifecycleWrapperFailure::Cancelled { .. }) => {
                "wrapper_cancelled"
            }
            Self::WrapperFailed(PairedLifecycleWrapperFailure::Panicked { .. }) => {
                "wrapper_panicked"
            }
            Self::WrapperFailed(PairedLifecycleWrapperFailure::JoinFailed { .. }) => {
                "wrapper_join_error"
            }
        }
    }
}

#[cfg(windows)]
enum PairedLifecycleCleanupFailure {
    Panicked {
        task: &'static str,
        payload: Box<dyn std::any::Any + Send + 'static>,
    },
    JoinFailed {
        task: &'static str,
        error: String,
    },
}

#[cfg(windows)]
impl PairedLifecycleTerminalTaskOutcome {
    fn from_join_results<T>(
        mut results: Vec<Result<T, tokio::task::JoinError>>,
        abort_requested: bool,
        task: &'static str,
    ) -> Self {
        if results.is_empty() {
            return Self::Absent;
        }
        if results.len() != 1 {
            return Self::JoinFailed(format!(
                "{task} owner observed {} terminal results",
                results.len()
            ));
        }
        match results.pop().expect("one terminal result was retained") {
            Ok(_) if abort_requested => Self::CompletedAfterAbort,
            Ok(_) => Self::Completed,
            Err(error) if error.is_cancelled() => Self::Cancelled,
            Err(error) if error.is_panic() => Self::Panicked(error.into_panic()),
            Err(error) => Self::JoinFailed(error.to_string()),
        }
    }

    const fn label(&self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Completed => "completed",
            Self::CompletedAfterAbort => "completed_after_abort",
            Self::Cancelled => "cancelled",
            Self::Panicked(_) => "panicked",
            Self::JoinFailed(_) => "join_error",
        }
    }

    fn into_cleanup_failure(self, task: &'static str) -> Result<(), PairedLifecycleCleanupFailure> {
        match self {
            Self::Panicked(payload) => {
                Err(PairedLifecycleCleanupFailure::Panicked { task, payload })
            }
            Self::JoinFailed(error) => {
                Err(PairedLifecycleCleanupFailure::JoinFailed { task, error })
            }
            Self::Absent | Self::Completed | Self::CompletedAfterAbort | Self::Cancelled => Ok(()),
        }
    }

    const fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }
}

#[cfg(windows)]
impl PairedLifecycleDrainOutcome {
    fn into_cleanup_result(self) -> Result<(), PairedLifecycleCleanupFailure> {
        let PairedLifecycleDrainOutcome {
            wrapper,
            registered_child,
        } = self;
        wrapper.into_cleanup_failure("wrapper")?;
        registered_child.into_cleanup_failure("registered_child")
    }

    fn is_empty(&self) -> bool {
        self.wrapper.is_absent() && self.registered_child.is_absent()
    }
}

#[cfg(windows)]
impl PairedLifecycleTaskGroup {
    fn spawn_phase(
        &self,
        runtime: &tokio::runtime::Runtime,
        phase: &'static str,
        command: PairedLifecyclePhaseCommand,
    ) -> Result<(), PairedLifecycleWrapperFailure> {
        let lifecycle = self
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *lifecycle != PairedLifecycleGroupLifecycle::Open {
            self.with_evidence(|evidence| {
                evidence.wrapper_phase = Some(phase);
                evidence.wrapper_join_result = Some("rejected_closed");
            });
            return Err(PairedLifecycleWrapperFailure::Closed { phase });
        }
        self.with_evidence(|evidence| {
            evidence.wrapper_phase = Some(phase);
            evidence.wrapper_abort_requested = false;
            evidence.wrapper_join_result = Some("running");
        });
        let task = runtime.spawn(async move { command().await });
        if !self.wrappers.register(task) {
            return Err(PairedLifecycleWrapperFailure::JoinFailed {
                phase,
                error: "task group accepted overlapping phase wrappers".to_owned(),
            });
        }
        drop(lifecycle);
        Ok(())
    }

    async fn wait_active_wrapper<T: Send + 'static>(
        &self,
        phase: &'static str,
    ) -> Result<T, PairedLifecycleWrapperFailure> {
        let mut results = self.wrappers.join_all().await;
        if results.len() != 1 {
            self.with_evidence(|evidence| {
                evidence.wrapper_join_result = Some("join_error");
            });
            return Err(PairedLifecycleWrapperFailure::JoinFailed {
                phase,
                error: format!("wrapper owner observed {} terminal results", results.len()),
            });
        }
        let result = results.pop().expect("one wrapper result was retained");
        match result {
            Ok(output) => {
                self.with_evidence(|evidence| {
                    evidence.wrapper_join_result = Some("completed");
                });
                output.downcast::<T>().map(|output| *output).map_err(|_| {
                    PairedLifecycleWrapperFailure::JoinFailed {
                        phase,
                        error: "wrapper output type mismatch".to_owned(),
                    }
                })
            }
            Err(error) if error.is_cancelled() => {
                self.with_evidence(|evidence| {
                    evidence.wrapper_join_result = Some("cancelled");
                });
                Err(PairedLifecycleWrapperFailure::Cancelled { phase })
            }
            Err(error) if error.is_panic() => {
                self.with_evidence(|evidence| {
                    evidence.wrapper_join_result = Some("panicked");
                });
                Err(PairedLifecycleWrapperFailure::Panicked {
                    phase,
                    payload: error.into_panic(),
                })
            }
            Err(error) => {
                self.with_evidence(|evidence| {
                    evidence.wrapper_join_result = Some("join_error");
                });
                Err(PairedLifecycleWrapperFailure::JoinFailed {
                    phase,
                    error: error.to_string(),
                })
            }
        }
    }

    async fn abort_and_join_active(&self) -> PairedLifecycleDrainOutcome {
        let (wrapper_abort_count, mut registered_abort_count) = {
            let mut lifecycle = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *lifecycle == PairedLifecycleGroupLifecycle::Open {
                *lifecycle = PairedLifecycleGroupLifecycle::Closing;
            }
            (self.wrappers.abort_all(), self.registered.abort_all())
        };
        self.with_evidence(|evidence| {
            evidence.wrapper_abort_requested = wrapper_abort_count > 0;
            evidence.registered_child_abort_requested = registered_abort_count > 0;
        });

        let wrapper_results = self.wrappers.join_all().await;
        registered_abort_count += {
            let _lifecycle = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.registered.abort_all()
        };
        if registered_abort_count > 0 {
            self.with_evidence(|evidence| {
                evidence.registered_child_abort_requested = true;
            });
        }
        let registered_results = self.registered.join_all().await;
        let wrapper = PairedLifecycleTerminalTaskOutcome::from_join_results(
            wrapper_results,
            wrapper_abort_count > 0,
            "wrapper",
        );
        let registered_child = PairedLifecycleTerminalTaskOutcome::from_join_results(
            registered_results,
            registered_abort_count > 0,
            "registered child",
        );
        self.with_evidence(|evidence| {
            if !wrapper.is_absent() || evidence.wrapper_join_result.is_none() {
                evidence.wrapper_join_result = Some(wrapper.label());
            }
            if !registered_child.is_absent() || evidence.registered_child_join_result.is_none() {
                evidence.registered_child_join_result = Some(registered_child.label());
            }
        });
        {
            let mut lifecycle = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *lifecycle = PairedLifecycleGroupLifecycle::Drained;
        }
        PairedLifecycleDrainOutcome {
            wrapper,
            registered_child,
        }
    }

    fn is_accepting(&self) -> bool {
        *self
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            == PairedLifecycleGroupLifecycle::Open
    }

    fn is_empty(&self) -> bool {
        self.wrappers.is_empty() && self.registered.is_empty()
    }

    fn with_evidence(&self, update: impl FnOnce(&mut PairedLifecycleFailureEvidence)) {
        let mut evidence = self
            .evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        update(&mut evidence);
    }

    fn emit_evidence(&self) {
        let evidence = self
            .evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        eprintln!("paired lifecycle bounded evidence: {evidence:?}");
    }
}

#[cfg(windows)]
async fn paired_lifecycle_mailbox_approver_phase(
    mailbox: super::mailbox_test_support::Mailbox,
) -> Box<PairedLifecycleApproverPhase> {
    let approver_directory = tempfile::tempdir().unwrap();
    let approver = Arc::new(
        DesktopState::open_with_network(
            Some(approver_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    approver
        .create_seeded_account_fixture(MNEMONIC.to_owned())
        .await
        .unwrap();
    mailbox.configure(&approver).await;
    approver.start_network().await.unwrap();

    Box::new(PairedLifecycleApproverPhase {
        mailbox,
        _approver_directory: approver_directory,
        approver,
    })
}

#[cfg(windows)]
async fn paired_lifecycle_peer_init_phase(
    approver_phase: Box<PairedLifecycleApproverPhase>,
) -> Box<PairedLifecyclePeerPhase> {
    let peer_directory = tempfile::tempdir().unwrap();
    let peer = Arc::new(
        DesktopState::open_with_network(
            Some(peer_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    peer.create_seeded_account_fixture(
        "legal winner thank year wave sausage worth useful legal winner thank yellow".to_owned(),
    )
    .await
    .unwrap();
    approver_phase.mailbox.configure(&peer).await;
    peer.start_network().await.unwrap();
    let published = peer.prepare_friend_invite().await.unwrap();
    let AccountSnapshot::Ready(peer_account) = published.account else {
        panic!("peer account should be ready");
    };
    let peer_account_id = peer
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();

    Box::new(PairedLifecyclePeerPhase {
        approver: approver_phase,
        _peer_directory: peer_directory,
        peer,
        friend_invite: peer_account.friend_invite.unwrap(),
        peer_account_id,
    })
}

#[cfg(windows)]
async fn paired_lifecycle_relationship_phase(
    peer_phase: Box<PairedLifecyclePeerPhase>,
) -> Box<PairedLifecycleSetupPhase> {
    let PairedLifecyclePeerPhase {
        approver,
        _peer_directory,
        peer,
        friend_invite,
        peer_account_id,
    } = *peer_phase;
    // Tray/focus loss keeps desktop request completion running.
    peer.foreground_changed(false);
    let requested = approver
        .approver
        .request_friend(friend_invite, "Owner account".to_owned())
        .await
        .unwrap();
    assert_eq!(
        super::mailbox_test_support::wait_pending_request(&peer).await,
        requested.request_id
    );
    peer.accept_contact(requested.request_id).await.unwrap();
    super::mailbox_test_support::wait_accepted(&approver.approver).await;
    let AccountSnapshot::Ready(owner_account) = approver.approver.snapshot().unwrap().account
    else {
        panic!("owner account should remain ready");
    };
    assert_eq!(
        serde_json::to_value(owner_account).unwrap()["contacts"][0]["state"],
        "accepted"
    );
    assert!(peer.shutdown_network().await.is_clean());
    drop(peer);
    drop(_peer_directory);
    let PairedLifecycleApproverPhase {
        mailbox,
        _approver_directory,
        approver,
    } = *approver;

    Box::new(PairedLifecycleSetupPhase {
        mailbox,
        _approver_directory,
        approver,
        peer_account_id,
    })
}

#[cfg(windows)]
fn paired_lifecycle_transfer_registered_task(
    lifecycle: &std::sync::Mutex<PairedLifecycleGroupLifecycle>,
    owner: &PairedLifecycleRegisteredTaskOwner,
    task: tokio::task::JoinHandle<()>,
) -> PairedLifecycleTaskRegistration {
    let lifecycle = lifecycle
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let open = *lifecycle == PairedLifecycleGroupLifecycle::Open;
    if !open {
        task.abort();
    }
    let unique = owner.register(task);
    drop(lifecycle);
    if !open {
        PairedLifecycleTaskRegistration::RejectedClosed
    } else if unique {
        PairedLifecycleTaskRegistration::Accepted
    } else {
        PairedLifecycleTaskRegistration::Overlapping
    }
}

#[cfg(windows)]
fn paired_lifecycle_claim_registered_pairing_task(
    joiner: &DesktopState,
    lifecycle: &std::sync::Mutex<PairedLifecycleGroupLifecycle>,
    owner: &PairedLifecycleRegisteredTaskOwner,
) -> PairedLifecycleTaskRegistration {
    let slot = joiner
        .joiner_pairing_task
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
        .expect("pairing task registration should remain pending until claimed");
    let done = match slot {
        super::joiner_pairing::JoinerPairingTaskSlot::Pending(mut receiver) => receiver
            .try_recv()
            .expect("sent pairing task should be immediately claimable"),
        super::joiner_pairing::JoinerPairingTaskSlot::Running(done) => done,
    };
    let task = tokio::spawn(async move {
        let _ = done.await;
    });
    paired_lifecycle_transfer_registered_task(lifecycle, owner, task)
}

#[cfg(windows)]
async fn paired_lifecycle_registered_pairing_task(
    owner: &PairedLifecycleRegisteredTaskOwner,
    evidence: &std::sync::Mutex<PairedLifecycleFailureEvidence>,
    abort: bool,
) -> PairedLifecycleTerminalTaskOutcome {
    let abort_count = if abort { owner.abort_all() } else { 0 };
    let results = owner.join_all().await;
    let outcome = PairedLifecycleTerminalTaskOutcome::from_join_results(
        results,
        abort_count > 0,
        "registered child",
    );
    let mut evidence = evidence
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if abort_count > 0 {
        evidence.registered_child_abort_requested = true;
    }
    evidence.registered_child_join_result = Some(outcome.label());
    outcome
}

#[cfg(windows)]
async fn paired_lifecycle_pairing_phase(
    setup: Box<PairedLifecycleSetupPhase>,
    lifecycle: Arc<std::sync::Mutex<PairedLifecycleGroupLifecycle>>,
    registered: Arc<PairedLifecycleRegisteredTaskOwner>,
    evidence: Arc<std::sync::Mutex<PairedLifecycleFailureEvidence>>,
) -> Box<PairedLifecyclePairingPhase> {
    let joiner_directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(
        DesktopState::open_with_network(
            Some(joiner_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    setup.mailbox.configure(&joiner).await;
    let started = joiner.prepare_joiner_pairing().await.unwrap();
    let AccountSnapshot::Uninitialized {
        pairing:
            Some(JoinerPairingSnapshot::Waiting {
                pairing_code,
                expires_at_ms,
                ..
            }),
    } = &started.snapshot.account
    else {
        panic!("joiner should expose a waiting pairing code");
    };
    assert!(*expires_at_ms > 0);
    let pairing_code = pairing_code.to_string();
    assert!(matches!(
        joiner.prepare_joiner_pairing().await,
        Err(DesktopStateError::PairingInProgress)
    ));
    assert!(matches!(
        joiner.create_account().await,
        Err(DesktopStateError::PairingInProgress)
    ));

    let attempt_id = started.attempt_id;
    let attempt = started.attempt;
    let cancel = started.cancel;
    let task_registration = started.task_registration;
    let task_joiner = Arc::clone(&joiner);
    let progress_joiner = Arc::clone(&joiner);
    let task_evidence = Arc::clone(&evidence);
    let (done, completed) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let result = attempt
            .complete(cancel, move |progress| {
                progress_joiner.update_joiner_pairing_progress(attempt_id, progress);
            })
            .await;
        task_evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .registered_child_domain_result = Some(match &result {
            Ok(_) => "completed",
            Err(super::joiner_pairing::JoinerPairingAttemptError::Fresh(_)) => "fresh_domain_error",
            Err(super::joiner_pairing::JoinerPairingAttemptError::Recovery(_)) => {
                "recovery_domain_error"
            }
            Err(super::joiner_pairing::JoinerPairingAttemptError::TaskFailed) => {
                "task_domain_error"
            }
            Err(super::joiner_pairing::JoinerPairingAttemptError::Discarded) => "discarded",
        });
        task_joiner.finish_joiner_pairing(attempt_id, result).await;
        let _ = done.send(());
    });
    let registration = match task_registration.send(completed) {
        Ok(()) => {
            drop(task);
            paired_lifecycle_claim_registered_pairing_task(&joiner, lifecycle.as_ref(), &registered)
        }
        Err(_completed) => {
            let registration =
                paired_lifecycle_transfer_registered_task(lifecycle.as_ref(), &registered, task);
            evidence
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .registered_child_domain_result = Some("registration_error");
            assert!(
                matches!(registration, PairedLifecycleTaskRegistration::Accepted),
                "pairing task registration failure overlapped an owned child"
            );
            panic!("pairing task registration channel closed before ownership transfer")
        }
    };
    assert_eq!(
        registration,
        PairedLifecycleTaskRegistration::Accepted,
        "registered task owner cannot hold overlapping pairing tasks"
    );

    let approved = approve_pairing_on_both(&setup.approver, &joiner, pairing_code)
        .await
        .unwrap();
    let owner_card = setup
        .approver
        .app
        .prepared_local_hub_card(now_ms())
        .unwrap()
        .unwrap()
        .card()
        .clone();
    let owner_card = Box::new(PairedLifecycleOwnerCardBaseline {
        account_id: owner_card.unsigned.account_id,
        rotation_epoch: owner_card.unsigned.rotation_epoch,
        manifest_generation: owner_card.unsigned.manifest_generation,
    });
    let joined = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let snapshot = joiner.snapshot().unwrap();
            if let AccountSnapshot::Ready(account) = snapshot.account {
                break account;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "joiner should become ready: {}",
            serde_json::to_string(&joiner.snapshot().unwrap()).unwrap()
        )
    });
    assert_eq!(approved.paired_device_id, joined.device_id);
    assert_eq!(approved.paired_device_generation, joined.device_generation);
    assert!(matches!(
        approved.snapshot.backend.network,
        NetworkSnapshot::Ready
    ));
    match paired_lifecycle_registered_pairing_task(&registered, &evidence, false).await {
        PairedLifecycleTerminalTaskOutcome::Completed => {}
        PairedLifecycleTerminalTaskOutcome::Absent => {
            panic!("registered pairing task was absent before normal join")
        }
        PairedLifecycleTerminalTaskOutcome::CompletedAfterAbort => {
            panic!("registered pairing task completed after an unexpected abort")
        }
        PairedLifecycleTerminalTaskOutcome::Cancelled => {
            panic!("registered pairing task was unexpectedly cancelled")
        }
        PairedLifecycleTerminalTaskOutcome::Panicked(payload) => std::panic::resume_unwind(payload),
        PairedLifecycleTerminalTaskOutcome::JoinFailed(error) => {
            panic!("registered pairing task join failed: {error}")
        }
    }

    Box::new(PairedLifecyclePairingPhase {
        setup,
        _joiner_directory: joiner_directory,
        joiner,
        owner_card,
        paired_device_id: approved.paired_device_id,
        paired_device_generation: approved.paired_device_generation,
    })
}

#[cfg(windows)]
async fn paired_lifecycle_post_pair_phase(
    phase: Box<PairedLifecyclePairingPhase>,
    evidence: Arc<std::sync::Mutex<PairedLifecycleFailureEvidence>>,
) -> Box<PairedLifecyclePairingPhase> {
    phase
        .setup
        .approver
        .network
        .lock()
        .await
        .shutdown()
        .await
        .unwrap();
    phase.joiner.start_network().await.unwrap();
    let snapshot = phase.joiner.snapshot().unwrap();
    let condition = phase.joiner.network_condition();
    let (network_owner, full_owner_generation, lifecycle) = {
        let network = phase
            .joiner
            .network
            .try_lock()
            .expect("network owner should be unlocked after restart");
        let diagnostic = network.diagnostic_snapshot();
        (
            diagnostic.network_owner,
            network.full_owner_generation(),
            diagnostic.lifecycle,
        )
    };
    {
        let mut evidence = evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        evidence.network_snapshot = Some(match &snapshot.backend.network {
            NetworkSnapshot::Unconfigured => "unconfigured",
            NetworkSnapshot::WaitingForAccount => "waiting_for_account",
            NetworkSnapshot::Starting => "starting",
            NetworkSnapshot::Ready => "ready",
            NetworkSnapshot::Error => "error",
            NetworkSnapshot::Stopped => "stopped",
        });
        evidence.network_failure_code = condition.failure.map(DesktopNetworkFailure::as_code);
        evidence.supervisor_failure_class = match condition.failure {
            Some(DesktopNetworkFailure::Supervisor(failure)) => Some(failure.as_code()),
            _ => None,
        };
        evidence.network_owner = Some(network_owner);
        evidence.network_generation = Some(
            phase
                .joiner
                .network_generation_value
                .load(Ordering::Acquire),
        );
        evidence.full_owner_generation = full_owner_generation;
        evidence.lifecycle_dropped = lifecycle.dropped;
        if let Some(event) = lifecycle
            .first_ambiguous
            .as_ref()
            .or_else(|| lifecycle.events.last())
        {
            evidence.lifecycle_event_sequence = Some(event.event_sequence);
            evidence.lifecycle_operation = Some(event.operation);
            evidence.lifecycle_primary_outcome = Some(event.primary_outcome);
            evidence.lifecycle_cleanup_disposition = Some(event.cleanup_disposition);
            evidence.lifecycle_cleanup_writer = Some(event.cleanup_writer);
            evidence.lifecycle_child_runtime = event.child_runtime;
            evidence.lifecycle_join_outcome = Some(event.join_outcome);
            evidence.lifecycle_caller_cancelled = event.caller_cancelled;
            evidence.lifecycle_owner_after = Some(event.owner_after);
            evidence.lifecycle_first_ambiguous = event.first_ambiguous;
        }
    }
    assert!(
        matches!(snapshot.backend.network, NetworkSnapshot::Ready),
        "paired joiner network restart should reach ready"
    );
    let inherited_peer = phase
        .joiner
        .app
        .store()
        .hub_cards()
        .current(phase.setup.peer_account_id)
        .unwrap()
        .expect("paired device should inherit accepted peer route");
    assert_eq!(inherited_peer.account_id(), phase.setup.peer_account_id);
    let routes = phase
        .joiner
        .network
        .lock()
        .await
        .route_report()
        .expect("paired account network should be running");
    assert_eq!(routes.delivery_routes, 1);
    assert_eq!(routes.unresolved_delivery_peers, 0);
    let joiner_friend_invite = phase
        .joiner
        .network
        .lock()
        .await
        .prepare_friend_invite(Arc::clone(&phase.joiner.app), now_ms())
        .await;
    assert!(
        joiner_friend_invite.is_ok(),
        "paired device should publish its friend code: {joiner_friend_invite:?}"
    );
    let joiner_card = phase
        .joiner
        .app
        .prepared_local_hub_card(now_ms())
        .unwrap()
        .unwrap()
        .card()
        .clone();
    assert_eq!(joiner_card.unsigned.account_id, phase.owner_card.account_id);
    assert_eq!(
        joiner_card.unsigned.rotation_epoch,
        phase.owner_card.rotation_epoch
    );
    assert_eq!(
        joiner_card.unsigned.manifest_generation,
        phase.owner_card.manifest_generation
    );
    assert!(
        !phase
            .joiner
            .app
            .has_local_root(
                phase
                    .joiner
                    .app
                    .store()
                    .local_identity()
                    .unwrap()
                    .unwrap()
                    .account_id(),
            )
            .unwrap()
    );
    assert!(matches!(
        phase
            .joiner
            .enable_device_admin(
                "legal winner thank year wave sausage worth useful legal winner thank yellow"
                    .to_owned(),
                None,
            )
            .await,
        Err(DesktopStateError::RootSeedMismatch)
    ));
    let elevated = phase
        .joiner
        .enable_device_admin(MNEMONIC.to_owned(), None)
        .await
        .unwrap();
    let AccountSnapshot::Ready(elevated) = elevated.account else {
        panic!("paired account should remain ready");
    };
    assert!(elevated.is_admin);
    phase.joiner.app.unlock_local_root_windows().unwrap().lock();
    phase
}

#[cfg(windows)]
async fn paired_lifecycle_revoke_cleanup_phase(phase: Box<PairedLifecyclePairingPhase>) {
    let PairedLifecyclePairingPhase {
        setup,
        _joiner_directory,
        joiner,
        owner_card: _,
        paired_device_id,
        paired_device_generation,
    } = *phase;
    assert!(joiner.shutdown_network().await.is_clean());
    drop(joiner);

    let PairedLifecycleSetupPhase {
        mailbox,
        _approver_directory,
        approver,
        peer_account_id: _,
    } = *setup;
    approver.start_network().await.unwrap();
    approver.prepare_friend_invite().await.unwrap();
    let before_revoke = approver
        .network
        .lock()
        .await
        .authority_checkpoint()
        .unwrap();

    let revoked = approver
        .revoke_device(paired_device_id.clone(), paired_device_generation, None)
        .await
        .unwrap();
    let revoked = serde_json::to_value(revoked).unwrap();
    assert_eq!(revoked["deviceId"], paired_device_id);
    assert_eq!(revoked["viewRefreshDegraded"], false);
    assert_eq!(revoked["snapshotRefreshFailed"], false);
    assert_eq!(revoked["networkRefreshFailed"], false);
    let after_revoke = approver
        .network
        .lock()
        .await
        .authority_checkpoint()
        .unwrap();
    assert_eq!(
        data_encoding::HEXLOWER.encode(after_revoke.0.as_bytes()),
        revoked["manifestId"].as_str().unwrap()
    );
    // A sibling's revoke is applied in place (R-PAIR-4): the runtime keeps running.
    assert_eq!(after_revoke.1, before_revoke.1);
    assert!(
        revoked["snapshot"]["account"]["devices"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|device| {
                device["deviceId"] == paired_device_id && device["status"] == "revoked"
            })
    );

    assert!(approver.shutdown_network().await.is_clean());
    mailbox.shutdown().await;
}

#[cfg(windows)]
fn paired_lifecycle_phase_command<T, F, Factory>(factory: Factory) -> PairedLifecyclePhaseCommand
where
    T: Send + 'static,
    F: std::future::Future<Output = T> + Send + 'static,
    Factory: FnOnce() -> F + Send + 'static,
{
    Box::new(move || {
        let future = factory();
        Box::pin(async move { Box::new(future.await) as PairedLifecyclePhaseOutput })
    })
}

#[cfg(windows)]
fn paired_lifecycle_block_on_phase<T>(
    runtime: &tokio::runtime::Runtime,
    group: &Arc<PairedLifecycleTaskGroup>,
    deadline: tokio::time::Instant,
    phase: &'static str,
    command: PairedLifecyclePhaseCommand,
) -> Result<T, PairedLifecyclePhaseFailure>
where
    T: Send + 'static,
{
    let body_group = Arc::clone(group);
    let body = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Err(failure) = body_group.spawn_phase(runtime, phase, command) {
            return Ok(Err(failure));
        }
        let body = async move {
            tokio::time::timeout_at(deadline, body_group.wait_active_wrapper::<T>(phase)).await
        };
        tokio::pin!(body);
        let body: std::pin::Pin<
            &mut dyn std::future::Future<
                Output = Result<
                    Result<T, PairedLifecycleWrapperFailure>,
                    tokio::time::error::Elapsed,
                >,
            >,
        > = body;
        runtime.block_on(body)
    }));
    match body {
        Ok(Ok(Ok(output))) => Ok(output),
        Ok(Ok(Err(failure))) => Err(PairedLifecyclePhaseFailure::WrapperFailed(failure)),
        Ok(Err(_)) => Err(PairedLifecyclePhaseFailure::TimedOut),
        Err(payload) => Err(PairedLifecyclePhaseFailure::UnexpectedPanic(payload)),
    }
}

#[cfg(windows)]
fn paired_lifecycle_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("paired lifecycle test runtime should build")
}

#[cfg(windows)]
fn paired_lifecycle_finish_test(
    group: &PairedLifecycleTaskGroup,
    body: Result<PairedLifecycleBodyOutcome, Box<dyn std::any::Any + Send + 'static>>,
    cleanup: Result<PairedLifecycleDrainOutcome, Box<dyn std::any::Any + Send + 'static>>,
) {
    group.with_evidence(|evidence| {
        evidence.body_result = Some(match &body {
            Ok(outcome) => outcome.label(),
            Err(_) => "unexpected_panic",
        });
    });
    let drain = match cleanup {
        Ok(drain) => drain,
        Err(payload) => {
            group.with_evidence(|evidence| {
                evidence.cleanup_result = Some("cleanup_panicked");
            });
            group.emit_evidence();
            std::panic::resume_unwind(payload)
        }
    };
    let empty = drain.is_empty();
    if let Err(failure) = drain.into_cleanup_result() {
        group.with_evidence(|evidence| {
            evidence.cleanup_result = Some(match &failure {
                PairedLifecycleCleanupFailure::Panicked { .. } => "task_panicked",
                PairedLifecycleCleanupFailure::JoinFailed { .. } => "task_join_error",
            });
        });
        group.emit_evidence();
        match failure {
            PairedLifecycleCleanupFailure::Panicked { task, payload } => {
                eprintln!("{task} task panicked during terminal drain");
                std::panic::resume_unwind(payload)
            }
            PairedLifecycleCleanupFailure::JoinFailed { task, error } => {
                panic!("{task} terminal drain join failed: {error}")
            }
        }
    }
    group.with_evidence(|evidence| {
        evidence.cleanup_result = Some("completed");
    });

    match body {
        Ok(PairedLifecycleBodyOutcome::Completed) => {
            assert!(
                empty,
                "completed paired lifecycle retained a task for terminal drain"
            );
        }
        Ok(PairedLifecycleBodyOutcome::TimedOut) => {
            group.emit_evidence();
            panic!("desktop pairing timed out after task cancellation and join")
        }
        Ok(PairedLifecycleBodyOutcome::WrapperFailed(failure)) => {
            group.emit_evidence();
            match failure {
                PairedLifecycleWrapperFailure::Closed { phase } => {
                    panic!("{phase} phase task was rejected after task-group closure")
                }
                PairedLifecycleWrapperFailure::Cancelled { phase } => {
                    panic!("{phase} phase task was unexpectedly cancelled")
                }
                PairedLifecycleWrapperFailure::Panicked { phase, payload } => {
                    eprintln!("{phase} phase task panicked");
                    std::panic::resume_unwind(payload)
                }
                PairedLifecycleWrapperFailure::JoinFailed { phase, error } => {
                    panic!("{phase} phase task join failed: {error}")
                }
            }
        }
        Err(payload) => {
            group.emit_evidence();
            std::panic::resume_unwind(payload)
        }
    }
}

#[cfg(windows)]
fn paired_lifecycle_abort_after_phase_failure(
    runtime: &tokio::runtime::Runtime,
    group: &PairedLifecycleTaskGroup,
    failure: PairedLifecyclePhaseFailure,
) -> ! {
    let cleanup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(group.abort_and_join_active())
    }));
    paired_lifecycle_finish_test(group, failure.into_body_result(), cleanup);
    unreachable!("failed paired lifecycle phase should propagate after terminal drain")
}

#[cfg(windows)]
fn paired_lifecycle_start_pending_wrapper(
    runtime: &tokio::runtime::Runtime,
    group: &PairedLifecycleTaskGroup,
    phase: &'static str,
    dropped: Arc<std::sync::atomic::AtomicBool>,
) -> tokio::sync::oneshot::Receiver<()> {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let command = paired_lifecycle_phase_command(move || async move {
        let _drop_signal = PairedLifecycleDropSignal(dropped);
        let _ = started_tx.send(());
        std::future::pending::<()>().await;
    });
    assert!(group.spawn_phase(runtime, phase, command).is_ok());
    started_rx
}

#[cfg(windows)]
fn paired_lifecycle_start_pending_child(
    runtime: &tokio::runtime::Runtime,
    group: &PairedLifecycleTaskGroup,
    dropped: Arc<std::sync::atomic::AtomicBool>,
) -> tokio::sync::oneshot::Receiver<()> {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let child = runtime.spawn(async move {
        let _drop_signal = PairedLifecycleDropSignal(dropped);
        let _ = started_tx.send(());
        std::future::pending::<()>().await;
    });
    assert_eq!(
        paired_lifecycle_transfer_registered_task(
            group.lifecycle.as_ref(),
            &group.registered,
            child,
        ),
        PairedLifecycleTaskRegistration::Accepted
    );
    started_rx
}

#[cfg(windows)]
fn paired_lifecycle_wait_started(
    runtime: &tokio::runtime::Runtime,
    started: tokio::sync::oneshot::Receiver<()>,
) {
    runtime
        .block_on(started)
        .expect("synthetic task should report startup");
}

#[cfg(windows)]
fn paired_lifecycle_test_drain(
    runtime: &tokio::runtime::Runtime,
    group: &PairedLifecycleTaskGroup,
) -> PairedLifecycleDrainOutcome {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(group.abort_and_join_active())
    }))
    .expect("synthetic terminal drain should not panic")
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_phase_task_normal_completion_terminal_join() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let output: usize = paired_lifecycle_block_on_phase(
        &runtime,
        &group,
        tokio::time::Instant::now() + std::time::Duration::from_secs(90),
        "synthetic-complete",
        paired_lifecycle_phase_command(|| async { 7usize }),
    )
    .unwrap_or_else(|_| panic!("synthetic phase should complete"));
    assert_eq!(output, 7);
    let drain = paired_lifecycle_test_drain(&runtime, &group);
    assert!(drain.is_empty());
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_timeout_aborts_and_joins_wrapper() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started = paired_lifecycle_start_pending_wrapper(
        &runtime,
        &group,
        "synthetic-timeout-wrapper",
        Arc::clone(&dropped),
    );
    paired_lifecycle_wait_started(&runtime, started);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        paired_lifecycle_abort_after_phase_failure(
            &runtime,
            &group,
            PairedLifecyclePhaseFailure::TimedOut,
        )
    }));
    assert!(failure.is_err());
    assert!(dropped.load(Ordering::Acquire));
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_timeout_aborts_and_joins_registered_child() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started = paired_lifecycle_start_pending_child(&runtime, &group, Arc::clone(&dropped));
    paired_lifecycle_wait_started(&runtime, started);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        paired_lifecycle_abort_after_phase_failure(
            &runtime,
            &group,
            PairedLifecyclePhaseFailure::TimedOut,
        )
    }));
    assert!(failure.is_err());
    assert!(dropped.load(Ordering::Acquire));
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_registration_error_transfers_child_before_return() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let (sender, receiver) = tokio::sync::oneshot::channel();
    drop(receiver);
    let child = runtime.spawn(std::future::pending::<()>());
    let child = sender
        .send(child)
        .expect_err("closed registration should return the child handle");
    assert_eq!(
        paired_lifecycle_transfer_registered_task(
            group.lifecycle.as_ref(),
            &group.registered,
            child,
        ),
        PairedLifecycleTaskRegistration::Accepted
    );
    let drain = paired_lifecycle_test_drain(&runtime, &group);
    assert!(matches!(
        drain.registered_child,
        PairedLifecycleTerminalTaskOutcome::Cancelled
    ));
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_panic_drains_all_tasks_before_rethrow() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let child_dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started =
        paired_lifecycle_start_pending_child(&runtime, &group, Arc::clone(&child_dropped));
    paired_lifecycle_wait_started(&runtime, started);
    let failure: Result<(), _> = paired_lifecycle_block_on_phase(
        &runtime,
        &group,
        tokio::time::Instant::now() + std::time::Duration::from_secs(90),
        "synthetic-panic",
        paired_lifecycle_phase_command(|| async move {
            panic!("synthetic wrapper panic");
        }),
    );
    let failure = failure.expect_err("synthetic wrapper should fail");
    let propagated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        paired_lifecycle_abort_after_phase_failure(&runtime, &group, failure)
    }));
    assert!(propagated.is_err());
    assert!(child_dropped.load(Ordering::Acquire));
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_phase_error_leaves_zero_tasks() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started = paired_lifecycle_start_pending_wrapper(
        &runtime,
        &group,
        "synthetic-cancelled",
        Arc::clone(&dropped),
    );
    paired_lifecycle_wait_started(&runtime, started);
    assert_eq!(group.wrappers.abort_all(), 1);
    let failure = runtime
        .block_on(group.wait_active_wrapper::<()>("synthetic-cancelled"))
        .expect_err("aborted wrapper should return cancellation");
    let propagated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        paired_lifecycle_abort_after_phase_failure(
            &runtime,
            &group,
            PairedLifecyclePhaseFailure::WrapperFailed(failure),
        )
    }));
    assert!(propagated.is_err());
    assert!(dropped.load(Ordering::Acquire));
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_closed_group_rejects_late_registration() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let registration = Arc::new(std::sync::Mutex::new(None));
    let registration_result = Arc::clone(&registration);
    let lifecycle = Arc::clone(&group.lifecycle);
    let registered = Arc::clone(&group.registered);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let command = paired_lifecycle_phase_command(move || async move {
        let _late_child = PairedLifecycleLateChildOnDrop {
            lifecycle,
            registered,
            registration: registration_result,
        };
        let _ = started_tx.send(());
        std::future::pending::<()>().await;
    });
    assert!(
        group
            .spawn_phase(&runtime, "synthetic-closing-registration", command)
            .is_ok()
    );
    paired_lifecycle_wait_started(&runtime, started_rx);
    let drain = paired_lifecycle_test_drain(&runtime, &group);
    assert!(matches!(
        drain.wrapper,
        PairedLifecycleTerminalTaskOutcome::Cancelled
    ));
    assert!(matches!(
        drain.registered_child,
        PairedLifecycleTerminalTaskOutcome::Cancelled
    ));
    assert_eq!(
        *registration
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        Some(PairedLifecycleTaskRegistration::RejectedClosed)
    );
    assert!(!group.is_accepting());

    let factory_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let factory_signal = Arc::clone(&factory_called);
    let late_phase: Result<(), _> = paired_lifecycle_block_on_phase(
        &runtime,
        &group,
        tokio::time::Instant::now() + std::time::Duration::from_secs(90),
        "synthetic-late",
        paired_lifecycle_phase_command(move || {
            factory_signal.store(true, Ordering::Release);
            async {}
        }),
    );
    assert!(matches!(
        late_phase,
        Err(PairedLifecyclePhaseFailure::WrapperFailed(
            PairedLifecycleWrapperFailure::Closed { .. }
        ))
    ));
    assert!(!factory_called.load(Ordering::Acquire));
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_runtime_drops_after_terminal_drain() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let wrapper_dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let child_dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wrapper_started = paired_lifecycle_start_pending_wrapper(
        &runtime,
        &group,
        "synthetic-runtime-wrapper",
        Arc::clone(&wrapper_dropped),
    );
    let child_started =
        paired_lifecycle_start_pending_child(&runtime, &group, Arc::clone(&child_dropped));
    paired_lifecycle_wait_started(&runtime, wrapper_started);
    paired_lifecycle_wait_started(&runtime, child_started);
    let drain = paired_lifecycle_test_drain(&runtime, &group);
    assert!(matches!(
        drain.wrapper,
        PairedLifecycleTerminalTaskOutcome::Cancelled
    ));
    assert!(matches!(
        drain.registered_child,
        PairedLifecycleTerminalTaskOutcome::Cancelled
    ));
    assert!(wrapper_dropped.load(Ordering::Acquire));
    assert!(child_dropped.load(Ordering::Acquire));
    assert!(group.is_empty());
    drop(runtime);
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_no_detached_wrapper() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started = paired_lifecycle_start_pending_wrapper(
        &runtime,
        &group,
        "synthetic-owned-wrapper",
        Arc::clone(&dropped),
    );
    paired_lifecycle_wait_started(&runtime, started);
    let drain = paired_lifecycle_test_drain(&runtime, &group);
    assert!(matches!(
        drain.wrapper,
        PairedLifecycleTerminalTaskOutcome::Cancelled
    ));
    assert!(dropped.load(Ordering::Acquire));
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn paired_lifecycle_no_detached_registered_child() {
    let runtime = paired_lifecycle_runtime();
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started = paired_lifecycle_start_pending_child(&runtime, &group, Arc::clone(&dropped));
    paired_lifecycle_wait_started(&runtime, started);
    let drain = paired_lifecycle_test_drain(&runtime, &group);
    assert!(matches!(
        drain.registered_child,
        PairedLifecycleTerminalTaskOutcome::Cancelled
    ));
    assert!(dropped.load(Ordering::Acquire));
    assert!(group.is_empty());
}

#[cfg(windows)]
#[test]
fn desktop_pairing_reuses_account_network_and_returns_real_device() {
    let runtime = paired_lifecycle_runtime();
    // Shared fixture admission is test scheduling; the lifecycle deadline starts afterward.
    let mailbox = runtime.block_on(super::mailbox_test_support::Mailbox::new());
    let group = Arc::new(PairedLifecycleTaskGroup::default());
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
    let approver = paired_lifecycle_block_on_phase(
        &runtime,
        &group,
        deadline,
        "mailbox/approver-init",
        paired_lifecycle_phase_command(move || paired_lifecycle_mailbox_approver_phase(mailbox)),
    )
    .unwrap_or_else(|failure| {
        paired_lifecycle_abort_after_phase_failure(&runtime, &group, failure)
    });
    let peer = paired_lifecycle_block_on_phase(
        &runtime,
        &group,
        deadline,
        "peer-init",
        paired_lifecycle_phase_command(move || paired_lifecycle_peer_init_phase(approver)),
    )
    .unwrap_or_else(|failure| {
        paired_lifecycle_abort_after_phase_failure(&runtime, &group, failure)
    });
    let setup = paired_lifecycle_block_on_phase(
        &runtime,
        &group,
        deadline,
        "relationship-establishment",
        paired_lifecycle_phase_command(move || paired_lifecycle_relationship_phase(peer)),
    )
    .unwrap_or_else(|failure| {
        paired_lifecycle_abort_after_phase_failure(&runtime, &group, failure)
    });
    let pairing = paired_lifecycle_block_on_phase(
        &runtime,
        &group,
        deadline,
        "pairing",
        paired_lifecycle_phase_command({
            let lifecycle = Arc::clone(&group.lifecycle);
            let registered = Arc::clone(&group.registered);
            let evidence = Arc::clone(&group.evidence);
            move || paired_lifecycle_pairing_phase(setup, lifecycle, registered, evidence)
        }),
    )
    .unwrap_or_else(|failure| {
        paired_lifecycle_abort_after_phase_failure(&runtime, &group, failure)
    });
    let post_pair = paired_lifecycle_block_on_phase(
        &runtime,
        &group,
        deadline,
        "post-pair",
        paired_lifecycle_phase_command({
            let evidence = Arc::clone(&group.evidence);
            move || paired_lifecycle_post_pair_phase(pairing, evidence)
        }),
    )
    .unwrap_or_else(|failure| {
        paired_lifecycle_abort_after_phase_failure(&runtime, &group, failure)
    });
    paired_lifecycle_block_on_phase::<()>(
        &runtime,
        &group,
        deadline,
        "revoke/cleanup",
        paired_lifecycle_phase_command(move || paired_lifecycle_revoke_cleanup_phase(post_pair)),
    )
    .unwrap_or_else(|failure| {
        paired_lifecycle_abort_after_phase_failure(&runtime, &group, failure)
    });
    let cleanup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(group.abort_and_join_active())
    }));
    paired_lifecycle_finish_test(&group, Ok(PairedLifecycleBodyOutcome::Completed), cleanup);
}

#[cfg(windows)]
#[tokio::test]
async fn desktop_friend_invite_request_and_accept_use_real_account_networks() {
    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    use hub_net::EndpointMode;

    fn assert_message_body_redacted(value: &serde_json::Value, body: &str) {
        assert_ne!(value.as_str(), Some(body));
        match value {
            serde_json::Value::Array(values) => {
                for value in values {
                    assert_message_body_redacted(value, body);
                }
            }
            serde_json::Value::Object(fields) => {
                assert!(!fields.contains_key("text"));
                assert!(!fields.contains_key("body"));
                for value in fields.values() {
                    assert_message_body_redacted(value, body);
                }
            }
            _ => {}
        }
    }

    const ACCOUNT_B_MNEMONIC: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let state_a = DesktopState::open_runtime_with_options(
            Some(directory_a.path()),
            false,
            EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .unwrap();
        let state_b = DesktopState::open_runtime_with_options(
            Some(directory_b.path()),
            false,
            EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .unwrap();
        let imported_a = state_a
            .create_seeded_account_fixture(MNEMONIC.to_owned())
            .await
            .unwrap();
        let AccountSnapshot::Ready(account_a) = imported_a.account else {
            panic!("account A should be ready");
        };
        let account_a_id = account_a.account_id;
        state_b
            .create_seeded_account_fixture(ACCOUNT_B_MNEMONIC.to_owned())
            .await
            .unwrap();
        mailbox.configure(&state_a).await;
        state_a.start_network().await.unwrap();
        mailbox.configure(&state_b).await;
        state_b.start_network().await.unwrap();

        let published_b = state_b.prepare_friend_invite().await.unwrap();
        let AccountSnapshot::Ready(account_b) = published_b.account else {
            panic!("account B should be ready");
        };
        let account_b_id = account_b.account_id.clone();
        let friend_invite = account_b.friend_invite.unwrap();
        let requested = state_a
            .request_friend(friend_invite, "Account A".to_owned())
            .await
            .unwrap();
        // Test 0.0.1 #52: a live request ends as DirectDelivered once B's device stored it;
        // only a request that reached neither B nor a mailbox stays queued here.
        assert!(matches!(
            requested.delivery_path,
            FriendDeliveryPathSnapshot::DirectDelivered
                | FriendDeliveryPathSnapshot::MailboxSubmitted
                | FriendDeliveryPathSnapshot::Deferred
                | FriendDeliveryPathSnapshot::DirectOnly
        ));
        assert!(!requested.receipt_verified);
        assert_eq!(
            requested.outbox_pending,
            matches!(
                requested.delivery_path,
                FriendDeliveryPathSnapshot::Deferred | FriendDeliveryPathSnapshot::DirectOnly
            )
        );
        assert!(requested.delivery_id.is_none());
        assert!(requested.packet_id.is_none());

        assert_eq!(
            super::mailbox_test_support::wait_pending_request(&state_b).await,
            requested.request_id
        );
        let pending_b = state_b.snapshot().unwrap();
        let AccountSnapshot::Ready(pending_b) = pending_b.account else {
            panic!("account B should be ready");
        };
        assert_eq!(pending_b.contacts.len(), 1);
        let pending_b = serde_json::to_value(pending_b).unwrap();
        assert_eq!(pending_b["contacts"][0]["state"], "pending");
        let accepted = state_b
            .accept_contact(requested.request_id.clone())
            .await
            .unwrap();
        assert!(matches!(
            accepted.delivery_path,
            FriendDeliveryPathSnapshot::DirectReceipt
        ));
        assert!(accepted.receipt_verified);
        assert!(!accepted.outbox_pending);

        super::mailbox_test_support::wait_accepted(&state_a).await;
        let accepted_a = state_a.snapshot().unwrap();
        let AccountSnapshot::Ready(accepted_a) = accepted_a.account else {
            panic!("account A should be ready");
        };
        let accepted_a = serde_json::to_value(accepted_a).unwrap();
        assert_eq!(accepted_a["contacts"][0]["state"], "accepted");
        assert!(matches!(
            accepted.snapshot.backend.network,
            NetworkSnapshot::Ready
        ));

        let mut delivery_invalidations = state_a.subscribe_state_invalidations();
        let parked_network = state_a.network.lock().await;
        let packet = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            state_a.send_packet(
                account_b_id.clone(),
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                hub_core::direct_message::DirectMessage::encode_text(
                    "hello from desktop A",
                    None,
                    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                )
                .unwrap(),
            ),
        )
        .await
        .expect("durable packet enqueue must not wait for desktop network custody")
        .unwrap();
        assert!(matches!(
            packet.delivery_path,
            FriendDeliveryPathSnapshot::Deferred
        ));
        assert_eq!(packet.account_id, account_a_id);
        assert_eq!(packet.peer_account_id, account_b_id);
        assert!(!packet.receipt_verified);
        assert!(packet.outbox_pending);
        assert!(!packet.delivery_state_degraded);
        let sender_page_while_network_is_parked = serde_json::to_value(
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                state_a.conversation_page(account_b_id.clone(), None),
            )
            .await
            .expect("conversation query must progress while desktop network is parked")
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            sender_page_while_network_is_parked["messages"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        drop(parked_network);
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let invalidation = delivery_invalidations.recv().await.unwrap();
                if invalidation.scopes.as_slice().iter().any(|scope| {
                    matches!(
                        scope,
                        hub_app::StateInvalidationScope::Delivery { delivery_id, .. }
                            if encode_id(delivery_id.as_bytes()) == packet.delivery_id
                    )
                }) {
                    break;
                }
            }
        })
        .await
        .expect("background delivery runtime must settle the queued packet");
        let recent = serde_json::to_value(state_a.recent_activity().await.unwrap()).unwrap();
        let sent = recent["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["deliveryId"] == packet.delivery_id)
            .unwrap();
        assert_eq!(sent["direction"], "outgoing");
        assert_eq!(sent["state"], "received");
        assert_eq!(
            sent["contentType"],
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE
        );
        assert!(sent.get("payload").is_none());
        assert!(sent.get("ciphertext").is_none());

        let sender_page = sender_page_while_network_is_parked;
        assert_eq!(sender_page["messages"].as_array().unwrap().len(), 1);
        assert_eq!(sender_page["messages"][0]["direction"], "outgoing");
        assert_eq!(sender_page["messages"][0]["peerAccountId"], account_b_id);
        assert_eq!(sender_page["messages"][0]["text"], "hello from desktop A");
        assert!(sender_page["messages"][0]["archiveSeq"].is_string());

        let receiver_page = serde_json::to_value(
            state_b
                .conversation_page(account_a_id.clone(), None)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(receiver_page["messages"].as_array().unwrap().len(), 1);
        assert_eq!(receiver_page["messages"][0]["direction"], "incoming");
        assert_eq!(receiver_page["messages"][0]["peerAccountId"], account_a_id);
        assert_eq!(receiver_page["messages"][0]["text"], "hello from desktop A");
        let receiver_archive_seq = receiver_page["messages"][0]["archiveSeq"]
            .as_str()
            .unwrap()
            .to_owned();
        let marked = serde_json::to_value(
            state_b
                .mark_conversation_read(account_a_id.clone(), receiver_archive_seq.clone())
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(marked["readThroughSeq"], receiver_archive_seq);
        let receiver_page = serde_json::to_value(
            state_b
                .conversation_page(account_a_id.clone(), None)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(receiver_page["readThroughSeq"], receiver_archive_seq);

        let sender_snapshot = serde_json::to_value(state_a.snapshot().unwrap()).unwrap();
        let receiver_snapshot = serde_json::to_value(state_b.snapshot().unwrap()).unwrap();
        assert_message_body_redacted(&sender_snapshot, "hello from desktop A");
        assert_message_body_redacted(&receiver_snapshot, "hello from desktop A");
        assert_message_body_redacted(&recent, "hello from desktop A");
        let receiver_activity =
            serde_json::to_value(state_b.recent_activity().await.unwrap()).unwrap();
        assert_message_body_redacted(&receiver_activity, "hello from desktop A");

        let cleared = serde_json::to_value(
            state_b
                .clear_conversation_history(account_a_id.clone())
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(cleared["removed"], 1);
        let cleared_receiver =
            serde_json::to_value(state_b.conversation_page(account_a_id, None).await.unwrap())
                .unwrap();
        assert!(cleared_receiver["messages"].as_array().unwrap().is_empty());
        assert!(cleared_receiver["readThroughSeq"].is_null());
        let retained_sender =
            serde_json::to_value(state_a.conversation_page(account_b_id, None).await.unwrap())
                .unwrap();
        assert_eq!(retained_sender["messages"].as_array().unwrap().len(), 1);
        assert_eq!(
            retained_sender["messages"][0]["text"],
            "hello from desktop A"
        );

        assert!(state_a.shutdown_network().await.is_clean());
        assert!(state_b.shutdown_network().await.is_clean());
    })
    .await
    .expect("desktop friendship flow must not hang");
    mailbox.shutdown().await;
}

#[test]
fn recovery_snapshot_serializes_frontend_contract() {
    let snapshot = AccountSnapshot::RecoveryRequired {
        account_id: Some("1".repeat(64)),
        device_id: Some("2".repeat(64)),
        device_generation: Some(1),
        backup_pending: false,
        restore_status: Some(AccountRestoreStatusSnapshot {
            phase: "pending",
            reason: Some("mailbox_unavailable"),
            retrying: false,
            start_empty: true,
            binding: AccountRestoreBindingSnapshot {
                account_id: "1".repeat(64),
                local_device_id: "2".repeat(64),
                local_device_generation: 1,
                session_id: "fixture-session".into(),
                network_generation: "1".into(),
                attempt_generation: "1".into(),
            },
        }),
    };
    let value = serde_json::to_value(snapshot).unwrap();
    let keys = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        keys,
        std::collections::BTreeSet::from([
            "state",
            "accountId",
            "deviceId",
            "deviceGeneration",
            "backupPending",
            "restoreStatus",
        ])
    );
    assert_eq!(value["state"], "recovery_required");
    assert_eq!(value["restoreStatus"]["phase"], "pending");
    assert_eq!(value["restoreStatus"]["reason"], "mailbox_unavailable");
    assert_eq!(value["restoreStatus"]["retrying"], false);
    assert_eq!(value["restoreStatus"]["startEmpty"], true);
    assert_eq!(
        value["restoreStatus"]["binding"]["accountId"],
        "1".repeat(64)
    );
    assert_eq!(
        value["restoreStatus"]["binding"]["localDeviceId"],
        "2".repeat(64)
    );
    assert_eq!(
        value["restoreStatus"]["binding"]["localDeviceGeneration"],
        1
    );
}

#[cfg(all(windows, feature = "swarm-hooks"))]
#[tokio::test]
async fn swarm_start_owner_retries_a_settings_failure_without_another_action() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let mailbox = super::mailbox_test_support::Mailbox::new().await;
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(
            DesktopState::open_with_network(
                Some(directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        state.create_account().await.unwrap();
        mailbox.configure(&state).await;
        state.start_network().await;
        assert_eq!(state.network_condition().status, NetworkStatus::Ready);
        let before = state.network_generation_value.load(Ordering::Acquire);
        crate::swarm_hooks::spawn_network_start(Arc::clone(&state));
        while state.network_generation_value.load(Ordering::Acquire) == before
            || state.network_condition().status != NetworkStatus::Ready
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let generation = state.network_generation_value.load(Ordering::Acquire);
        crate::network::set_full_network_start_error(
            state.event_account_id().unwrap(),
            generation,
            hub_app::AccountNetworkSupervisorError::AuthorityUnstable,
        );
        {
            let _transition = state.network_owner_transition.lock().await;
            let mut network = state.network.lock().await;
            assert!(
                !state
                    .restart_network_for_settings(&mut network, generation)
                    .await
            );
        }
        let recovered = tokio::time::timeout(Duration::from_secs(15), async {
            while state.network_condition().status != NetworkStatus::Ready {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(state.shutdown_network().await.is_clean());
        mailbox.shutdown().await;
        recovered.expect("the swarm adapter retains the app's startup retry owner");
    })
    .await
    .expect("the settings restart is bounded");
}

/// S1: a keystore that refused three starts comes back as a persistent refusal on the fourth,
/// which offers Start fresh.
#[test]
fn the_fourth_keystore_refusal_offers_a_fresh_start() {
    let root = tempfile::tempdir().unwrap();
    for _ in 0..3 {
        assert_eq!(
            classify_keystore_refusal(root.path(), KeystoreCredential::DeviceVault),
            DesktopStartupFailure::KeystoreUnavailable
        );
    }
    let persistent = classify_keystore_refusal(root.path(), KeystoreCredential::DeviceVault);
    assert_eq!(
        persistent,
        DesktopStartupFailure::KeystoreUnavailablePersistent
    );
    assert_eq!(persistent.code(), "keystore_unavailable_persistent");
    assert!(persistent.allows_fresh_start());
}

/// Review (brick-start, claim 1): a data key the OS keystore will not open any more (a reset
/// keystore, a folder copied to another user) fails the start before the store opens. It is
/// retried first, as a device vault refusal is, and offers Start fresh once it refused
/// [`KEYSTORE_RETRY_LIMIT`] starts: the start never stays on Retry for ever.
#[cfg(windows)]
#[tokio::test]
async fn a_data_key_the_keystore_refuses_offers_a_fresh_start_after_the_retries() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("data");
    hub_store::data_key::unlock_or_create(&data).await.unwrap();
    // DPAPI blobs start with this header; the master key id 24 bytes in names a key this user
    // does not hold once one of its bytes changes, so DPAPI refuses the blob as it refuses one
    // sealed for another user.
    const DPAPI_HEADER: [u8; 20] = [
        0x01, 0x00, 0x00, 0x00, 0xd0, 0x8c, 0x9d, 0xdf, 0x01, 0x15, 0xd1, 0x11, 0x8c, 0x7a, 0x00,
        0xc0, 0x4f, 0xc2, 0x97, 0xeb,
    ];
    let path = data.join(hub_store::data_key::DATA_KEY_FILE);
    let sealed = std::fs::read(&path).unwrap();
    let mut bytes = sealed.clone();
    let blob = bytes
        .windows(DPAPI_HEADER.len())
        .position(|window| window == DPAPI_HEADER)
        .expect("the data key is sealed by DPAPI");
    bytes[blob + 24] ^= 0xff;
    std::fs::write(&path, &bytes).unwrap();
    for start in 1..=KEYSTORE_RETRY_LIMIT + 1 {
        let error = DesktopState::open_runtime_with_options(
            Some(&data),
            false,
            EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .err()
        .expect("the keystore refuses the data key");
        let failure = DesktopStartupFailure::from_open_error(&error);
        if start <= KEYSTORE_RETRY_LIMIT {
            assert_eq!(
                failure,
                DesktopStartupFailure::KeystoreUnavailable,
                "start {start}: {error:?}"
            );
            assert!(!failure.allows_fresh_start());
        } else {
            assert_eq!(
                failure,
                DesktopStartupFailure::KeystoreUnavailablePersistent,
                "start {start}: {error:?}"
            );
            assert!(failure.allows_fresh_start());
            assert!(crate::startup_recovery::fresh_start_allowed(
                false,
                Some(failure)
            ));
        }
    }
    assert_eq!(
        std::fs::read(&path).unwrap(),
        bytes,
        "a refused data key is never replaced"
    );
    assert_eq!(
        keystore_retry_count(&data, KeystoreCredential::DeviceVault),
        0,
        "the data key's refusals are its own"
    );
    // A keystore that opens the data key again clears its refusals.
    std::fs::write(&path, &sealed).unwrap();
    let state = DesktopState::open_runtime_with_options(
        Some(&data),
        false,
        EndpointMode::LocalOnly,
        Default::default(),
    )
    .await
    .expect("the keystore opens the data key again");
    assert_eq!(keystore_retry_count(&data, KeystoreCredential::DataKey), 0);
    drop(state);
}

/// S1: a keystore that opens the vault again clears the earlier refusals.
#[test]
fn a_successful_unlock_clears_the_keystore_refusals() {
    let root = tempfile::tempdir().unwrap();
    for _ in 0..4 {
        classify_keystore_refusal(root.path(), KeystoreCredential::DeviceVault);
    }
    clear_keystore_refusals(root.path(), KeystoreCredential::DeviceVault);
    assert_eq!(
        classify_keystore_refusal(root.path(), KeystoreCredential::DeviceVault),
        DesktopStartupFailure::KeystoreUnavailable
    );
}

/// S1: a protector mismatch cannot be retried away, so it is unreadable data.
#[test]
fn a_protector_mismatch_is_unreadable_data() {
    let error = hub_app::LocalDeviceUnlockError::Vault(hub_store::VaultAccessError::Vault(
        hub_crypto::VaultError::ProtectorMismatch,
    ));
    assert_eq!(
        device_vault_failure(&error),
        Some(DesktopStartupFailure::StoreCorrupt)
    );
}

/// FC-05: a vault whose version field this build does not read is good data from a newer app.
/// It asks for an update and never offers Start fresh, in any state.
#[test]
fn a_newer_vault_version_asks_for_an_update_and_never_offers_fresh_start() {
    let error = hub_app::LocalDeviceUnlockError::Vault(hub_store::VaultAccessError::Store(
        StoreError::NeedsNewerApp("a vault file"),
    ));
    let failure = device_vault_failure(&error).expect("a failure");
    assert_eq!(failure, DesktopStartupFailure::NewerAppRequired);
    assert!(!failure.allows_fresh_start());
    assert!(!failure.allows_managed_restart());
    assert!(!crate::startup_recovery::fresh_start_allowed(
        true,
        Some(failure)
    ));
    assert!(!crate::startup_recovery::fresh_start_allowed(
        false,
        Some(failure)
    ));
    assert!(!crate::startup_recovery::fresh_start_allowed(false, None));
}

/// S3/S1: a managed state accepts the marker-and-restart path only for a failure that holds
/// store handles; a keystore refusal still being retried does not offer it.
#[test]
fn a_managed_state_offers_a_fresh_start_only_for_vault_failures() {
    use crate::state::DesktopStartupFailure as Failure;
    for failure in [
        Failure::StoreCorrupt,
        Failure::KeystoreUnavailablePersistent,
    ] {
        assert!(crate::startup_recovery::fresh_start_allowed(
            true,
            Some(failure)
        ));
    }
    assert!(!crate::startup_recovery::fresh_start_allowed(
        true,
        Some(Failure::KeystoreUnavailable)
    ));
    assert!(!crate::startup_recovery::fresh_start_allowed(
        true,
        Some(Failure::StoreIo)
    ));
    assert!(!crate::startup_recovery::fresh_start_allowed(true, None));
    assert!(crate::startup_recovery::fresh_start_allowed(
        false,
        Some(Failure::StoreIo)
    ));
}

/// D4: one app run's content-store corruption waits; a different app run's failure moves it.
#[test]
fn content_store_corruption_waits_until_another_run_or_an_hour() {
    let root = tempfile::tempdir().unwrap();
    let start = 1_800_000_000_000;
    assert_eq!(
        record_content_store_corruption(root.path(), 1, start),
        ContentStoreCorruption::Wait
    );
    assert_eq!(
        record_content_store_corruption(root.path(), 1, start + 1),
        ContentStoreCorruption::Wait,
        "the same run's retries never move the store"
    );
    assert_eq!(
        record_content_store_corruption(root.path(), 2, start + 2),
        ContentStoreCorruption::MoveAside,
        "a second app run's failure moves it"
    );
}

/// D4: a content store that stays corrupt for an hour moves even within one app run.
#[test]
fn content_store_corruption_moves_after_an_hour_in_one_run() {
    let root = tempfile::tempdir().unwrap();
    let start = 1_800_000_000_000;
    assert_eq!(
        record_content_store_corruption(root.path(), 1, start),
        ContentStoreCorruption::Wait
    );
    assert_eq!(
        record_content_store_corruption(root.path(), 1, start + CONTENT_STORE_CORRUPTION_AGE_MS),
        ContentStoreCorruption::MoveAside
    );
}

#[tokio::test]
async fn show_pairing_code_needs_a_ready_unlocked_account() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(state.begin_pairing_invitation().await.is_err());
}

#[tokio::test]
async fn approve_pairing_given_a_join_code_is_pairing_code_for_new_device() {
    use hub_core::{
        bounded::BoundedString,
        ids::{IrohEndpointId, PairingSessionId},
        pairing::{
            PairingDirectAddresses, PairingInvitation, PairingRelayUrls, PairingSessionSecret,
        },
        wire::{PairingMode, WireVersion},
    };
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let invitation = PairingInvitation {
        version: WireVersion::new(),
        mode: PairingMode::INVITATION,
        session_id: PairingSessionId::from_bytes([1; 16]),
        expires_at_ms: 300_001,
        approver_endpoint_id: IrohEndpointId::from_bytes([2; 32]),
        direct_addresses: PairingDirectAddresses::new(vec![
            BoundedString::new("127.0.0.1:4047".to_owned()).unwrap(),
        ])
        .unwrap(),
        relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
        session_secret: PairingSessionSecret::from_bytes([3; 32]),
        ext: Default::default(),
    };
    let code = hub_core::pairing_code::encode_pairing_invitation(&invitation).unwrap();
    assert!(matches!(
        state.approve_pairing(code, None).await,
        Err(DesktopStateError::PairingCodeForNewDevice)
    ));
}

#[tokio::test]
async fn start_device_pairing_from_code_given_a_pair_code_is_pairing_code_for_existing_device() {
    use hub_core::{
        bounded::BoundedString,
        ids::{DeviceId, IrohEndpointId, PairingSessionId},
        pairing::{
            PairingDirectAddresses, PairingQrPayload, PairingRelayUrls, PairingSessionOffer,
            PairingSessionSecret,
        },
        wire::{Ed25519PublicKey, PairingMode, PairingNonce, WireVersion, X25519PublicKey},
    };
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let payload = PairingQrPayload {
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([1; 16]),
            expires_at_ms: 300_001,
            initiator_endpoint_id: IrohEndpointId::from_bytes([2; 32]),
            initiator_device_id: DeviceId::from_bytes([3; 32]),
            proposed_device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([4; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([5; 32]),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::new("127.0.0.1:4048".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([6; 32]),
        },
        session_secret: PairingSessionSecret::from_bytes([7; 32]),
        ext: Default::default(),
    };
    let code = hub_core::pairing_code::encode_pairing_qr(&payload).unwrap();
    assert!(matches!(
        state.start_device_pairing_from_code(code).await,
        Err(DesktopStateError::PairingCodeForExistingDevice)
    ));
}

/// D4: a store that opens clears the durable corruption record.
#[test]
fn a_good_content_store_clears_the_corruption_record() {
    let root = tempfile::tempdir().unwrap();
    record_content_store_corruption(root.path(), 1, 1_000);
    assert!(read_content_store_retry(root.path()).is_some());
    clear_content_store_retry(root.path());
    assert!(read_content_store_retry(root.path()).is_none());
}
