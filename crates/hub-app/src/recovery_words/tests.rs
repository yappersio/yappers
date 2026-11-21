use std::{
    io::Write,
    sync::{Arc, Mutex},
};

use tracing::instrument::WithSubscriber;

use super::*;
#[cfg(windows)]
use crate::InitialVaultProtector;

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PASSWORD: &str = "recovery reveal test password";

fn secret(value: &str) -> Option<Zeroizing<String>> {
    Some(Zeroizing::new(value.to_owned()))
}

/// A host with no prompt of its own: only the app password or a platform prompt opens.
async fn unavailable() -> HostConfirmation {
    HostConfirmation::Unavailable
}

/// A password reveal asks the host for nothing.
#[cfg(windows)]
async fn never() -> HostConfirmation {
    panic!("a password reveal asks the host for nothing")
}

fn account(words: &str) -> (tempfile::TempDir, HubApp) {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.create_seeded_password_account_fixture(words, &VaultPassword::new(PASSWORD));
    (directory, app)
}

#[tokio::test]
async fn admin_reveals_exact_original_words_in_order_for_both_lengths() {
    let long = format!("{}art", "abandon ".repeat(23));
    for words in [WORDS, long.as_str()] {
        let (_directory, app) = account(words);
        assert!(app.recovery_words_available());
        let revealed = app
            .reveal_recovery_words(
                secret(PASSWORD),
                1_000,
                "Show your account recovery words.",
                unavailable,
            )
            .await
            .unwrap();
        let response: Vec<String> =
            serde_json::from_value(serde_json::to_value(&revealed).unwrap()).unwrap();
        assert!(
            response
                .iter()
                .map(String::as_str)
                .eq(words.split_whitespace())
        );
        assert_eq!(format!("{revealed:?}"), "RecoveryWords([REDACTED])");
    }
}

#[tokio::test]
async fn wrong_or_missing_password_is_refused_even_with_an_open_cached_root() {
    let (_directory, app) = account(WORDS);
    assert!(!app.app_password_status().unwrap().keys_sealed());
    assert!(matches!(
        app.reveal_recovery_words(
            None,
            1_000,
            "Show your account recovery words.",
            unavailable
        )
        .await,
        Err(RecoveryWordsError::Password(
            AppPasswordError::CurrentRequired
        ))
    ));
    assert!(matches!(
        app.reveal_recovery_words(
            secret("wrong password"),
            1_000,
            "Show your account recovery words.",
            unavailable
        )
        .await,
        Err(RecoveryWordsError::Password(AppPasswordError::Wrong { .. }))
    ));
    assert!(matches!(
        app.reveal_recovery_words(
            secret(PASSWORD),
            1_001,
            "Show your account recovery words.",
            unavailable
        )
        .await,
        Err(RecoveryWordsError::Password(
            AppPasswordError::Throttled { .. }
        ))
    ));
}

#[tokio::test]
async fn corrupt_root_is_unavailable_and_metadata_query_does_not_unlock_it() {
    let (directory, app) = account(WORDS);
    let root = std::fs::read_dir(directory.path().join("vault"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(".root.vault"))
        .unwrap();
    std::fs::write(root, b"corrupt root").unwrap();
    assert!(!app.recovery_words_available());
    assert!(matches!(
        app.reveal_recovery_words(
            secret(PASSWORD),
            1_000,
            "Show your account recovery words.",
            unavailable
        )
        .await,
        Err(RecoveryWordsError::RootUnavailable)
    ));
}

/// M1: without an app password only the host's own confirmation opens the words: a declined
/// or missing host prompt refuses, whatever the webview sent. Once a password is set, the
/// password path opens them and no host prompt is asked for.
#[cfg(windows)]
#[tokio::test]
async fn platform_root_reveals_only_on_the_hosts_own_confirmation() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.create_seeded_account_fixture(WORDS, InitialVaultProtector::WindowsUser)
        .unwrap();
    assert!(app.recovery_words_available());
    assert!(matches!(
        app.reveal_recovery_words(None, 1_000, "Show your account recovery words.", || async {
            HostConfirmation::Declined
        })
        .await,
        Err(RecoveryWordsError::ConfirmationRequired)
    ));
    assert!(matches!(
        app.reveal_recovery_words(
            None,
            1_000,
            "Show your account recovery words.",
            unavailable
        )
        .await,
        Err(RecoveryWordsError::PasswordRequired)
    ));
    let revealed = app
        .reveal_recovery_words(None, 1_000, "Show your account recovery words.", || async {
            HostConfirmation::Confirmed
        })
        .await
        .unwrap();
    assert!(revealed.0.as_str() == WORDS);
    app.set_app_password(None, VaultPassword::new(PASSWORD), 2_000)
        .await
        .unwrap();
    assert!(matches!(
        app.reveal_recovery_words(
            secret("wrong"),
            3_000,
            "Show your account recovery words.",
            never
        )
        .await,
        Err(RecoveryWordsError::Password(AppPasswordError::Wrong { .. }))
    ));
    assert!(
        app.reveal_recovery_words(
            secret(PASSWORD),
            4_000,
            "Show your account recovery words.",
            never
        )
        .await
        .unwrap()
        .0
        .as_str()
            == WORDS
    );
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn recovery_words_never_appear_in_captured_tracing_even_when_debugged() {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    async {
        let (_directory, app) = account(WORDS);
        let words = app
            .reveal_recovery_words(
                secret(PASSWORD),
                1_000,
                "Show your account recovery words.",
                unavailable,
            )
            .await
            .unwrap();
        tracing::debug!(?words, "recovery response redaction check");
        let _ = app
            .reveal_recovery_words(
                secret("wrong"),
                2_000,
                "Show your account recovery words.",
                unavailable,
            )
            .await;
    }
    .with_subscriber(subscriber)
    .await;
    let logs = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("recovery response redaction check"));
    for word in WORDS.split_whitespace() {
        assert!(!logs.contains(word), "recovery word leaked into tracing");
    }
}

/// HUNT-recovery-2: recovery words typed on a Turkish keyboard. With Caps Lock on, the `i` key
/// types `İ` (U+0130), and a Turkish-locale lowercasing of `I` gives `ı` (U+0131). Every
/// BIP39 English word is ASCII, so both can only mean `i`; the import refuses them instead.
#[test]
#[ignore = "HUNT-recovery-2: recovery words with Turkish İ/ı are refused instead of read as i"]
fn hunt_recovery_2_turkish_keyboard_words_import_as_the_same_account() {
    const PHRASE: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";
    let expected = hub_crypto::AccountMnemonic::import(PHRASE)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id();
    let caps_lock_turkish = PHRASE.to_ascii_uppercase().replace('I', "\u{130}");
    let turkish_lowercase = PHRASE.replace('i', "\u{131}");
    for typed in [caps_lock_turkish, turkish_lowercase] {
        let imported = hub_crypto::AccountMnemonic::import(&typed)
            .unwrap_or_else(|error| panic!("{typed:?} was refused: {error:?}"));
        assert_eq!(
            imported.derive_root_signing_key().unwrap().account_id(),
            expected
        );
    }
}
