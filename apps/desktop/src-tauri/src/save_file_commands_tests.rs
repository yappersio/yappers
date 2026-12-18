//! Test round 1, T26 and J: the files "Save logs" and the recovery words' "Save" write -- what
//! they hold, that secrets are cut out of the logs, that a file is written whole or not at all, and
//! that one save dialog is open at a time. The dialog itself is the operating system's and is not
//! driven here. The phrase below is the public BIP-39 test vector, not an account's.

use std::collections::HashSet;

use super::*;

const PHRASE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const DIAGNOSTICS: &str =
    "Yappers diagnostics\nRead at 2026-09-30T12:34:56.000Z\n\nApp\n  version: 0.1.0\n";

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const LOGS: &str = "2026-09-30T10:00:00Z  WARN hub_app: relay lost\n\
                    2026-09-30T10:00:05Z  INFO hub_app: relay back\n";

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// 2026-09-21T14:13:20Z.
const SAVED_AT: u64 = 1_790_000_000;

// -- Time --

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn utc_time_is_read_from_a_unix_time() {
    for (seconds, iso) in [
        (0, "1970-01-01T00:00:00Z"),
        (951_868_800, "2000-03-01T00:00:00Z"),
        (1_709_164_800, "2024-02-29T00:00:00Z"),
        (SAVED_AT, "2026-09-21T14:13:20Z"),
        (4_102_444_799, "2099-12-31T23:59:59Z"),
    ] {
        assert_eq!(Utc::of(seconds).iso(), iso);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn a_logs_file_is_named_by_the_moment_it_is_saved() {
    assert_eq!(Utc::of(SAVED_AT).file_stamp(), "20260921-141320");
    assert_eq!(logs_file_name(SAVED_AT), "yappers-logs-20260921-141320.txt");
}

// -- The logs file --

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn the_logs_file_holds_the_diagnostics_first_and_the_log_after() {
    let logs = [("app.log".to_owned(), LOGS.to_owned())];
    let file = compose_logs_file(DIAGNOSTICS, &logs, SAVED_AT);
    assert!(file.starts_with(DIAGNOSTICS.trim_end()));
    let log_heading = file.find("\nLog\n").expect("the log has a heading");
    assert!(log_heading > DIAGNOSTICS.trim_end().len() - 1);
    assert!(file.find("relay lost").expect("the log is there") > log_heading);
    assert!(file.contains("--- app.log (2026-09-30T10:00:00Z .. 2026-09-30T10:00:05Z) ---"));
    assert!(file.contains("saved at 2026-09-21T14:13:20Z"));
    assert!(file.ends_with(LOGS));
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn an_empty_log_says_nothing_was_logged() {
    let file = compose_logs_file(DIAGNOSTICS, &[], SAVED_AT);
    assert!(file.contains("(nothing was logged)"));
    assert!(file.starts_with(DIAGNOSTICS.trim_end()));
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn the_headings_of_the_logs_file_survive_the_redaction() {
    let file = compose_logs_file(DIAGNOSTICS, &[], SAVED_AT);
    for kept in [
        "kept: warnings from every part of Yappers and notes from Yappers's own code, newest last, at most 6 MiB across this and the previous log files",
        "cut out: keys, tokens, passwords and links are removed from this file; message text and \
         recovery words are never logged",
    ] {
        assert!(file.contains(kept), "a heading was changed: {kept}");
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn keys_and_tokens_are_cut_out_of_the_diagnostics_and_of_the_log() {
    let key = "3f2a91bc".repeat(8);
    let diagnostics = format!("{DIAGNOSTICS}  relay: https://deniz:s3cret@relay.example.org/\n");
    let logs = [(
        "app.log".to_owned(),
        format!("2026-09-30T10:00:00Z  WARN hub_app: peer {key} lost token=abc123\n"),
    )];
    let file = compose_logs_file(&diagnostics, &logs, SAVED_AT);
    assert!(!file.contains(&key));
    assert!(!file.contains("s3cret"));
    assert!(!file.contains("abc123"));
    assert!(file.contains("peer 3f2a91bc...[redacted] lost token=[redacted]"));
    assert!(file.contains(
        "relay: https://[redacted]
"
    ));
    assert!(!file.contains("relay.example.org"));
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn write_sealed_log(path: &Path, key: &hub_crypto::DataAtRestKey, lines: &[&str]) {
    let sealer = key.sealed_files(hub_crypto::DataPurpose::Logs);
    let mut bytes = Vec::new();
    for line in lines {
        let sealed = sealer
            .seal("app-log", line.as_bytes(), &mut hub_crypto::OsEntropy)
            .expect("seal a log line");
        bytes.extend_from_slice(&(sealed.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&sealed);
    }
    std::fs::create_dir_all(path.parent().expect("the log folder")).expect("create the log folder");
    std::fs::write(path, bytes).expect("write the log file");
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn save_logs_includes_the_current_and_rotated_log_files_in_order() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let key = hub_crypto::DataAtRestKey::generate(&mut hub_crypto::OsEntropy).expect("a test key");
    let folder = dir.path().join("logs");
    write_sealed_log(
        &folder.join("app.2.log"),
        &key,
        &["2026-09-30T08:00:00.000000Z  WARN hub_app: oldest session\n"],
    );
    write_sealed_log(
        &folder.join("app.1.log"),
        &key,
        &[
            "2026-09-30T09:00:00.000000Z  WARN hub_app: previous session\n",
            "2026-09-30T09:30:00.000000Z  INFO hub_app: previous end\n",
        ],
    );
    write_sealed_log(
        &folder.join("app.log"),
        &key,
        &["2026-09-30T10:00:00.000000Z  INFO hub_app: current session\n"],
    );
    let logs = log_capture::snapshot_log_dir(dir.path(), &key, LOG_FILES_MAX_BYTES)
        .expect("the fake log dir decrypts");
    assert_eq!(
        logs.iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["app.2.log", "app.1.log", "app.log"]
    );
    let file = compose_logs_file(DIAGNOSTICS, &logs, SAVED_AT);
    let oldest = file
        .find("--- app.2.log (")
        .expect("the oldest file has a header");
    let previous = file
        .find("--- app.1.log (")
        .expect("the previous file has a header");
    let current = file
        .find("--- app.log (")
        .expect("the current file has a header");
    assert!(oldest < previous && previous < current);
    assert!(file.contains(
        "--- app.2.log (2026-09-30T08:00:00.000000Z .. 2026-09-30T08:00:00.000000Z) ---"
    ));
    assert!(file.contains(
        "--- app.1.log (2026-09-30T09:00:00.000000Z .. 2026-09-30T09:30:00.000000Z) ---"
    ));
    assert!(
        file.contains(
            "--- app.log (2026-09-30T10:00:00.000000Z .. 2026-09-30T10:00:00.000000Z) ---"
        )
    );
    let oldest_at = file.find("oldest session").expect("oldest line kept");
    let previous_at = file.find("previous session").expect("previous line kept");
    let current_at = file.find("current session").expect("current line kept");
    assert!(oldest_at < previous_at && previous_at < current_at);
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn the_diagnostics_report_is_bounded_before_it_is_used() {
    assert_eq!(check_diagnostics(""), Ok(()));
    assert_eq!(
        check_diagnostics(&"x".repeat(MAX_DIAGNOSTICS_BYTES)),
        Ok(())
    );
    assert_eq!(
        check_diagnostics(&"x".repeat(MAX_DIAGNOSTICS_BYTES + 1)),
        Err(SaveFileError::DiagnosticsTooLarge)
    );
}

// -- The recovery words file --

#[test]
fn the_words_file_holds_the_warning_and_the_numbered_words() {
    let file = recovery_words_file("Keep this file safe. Never share it.", PHRASE)
        .expect("a valid phrase is saved");
    let text: &str = &file;
    assert!(text.starts_with("Keep this file safe. Never share it.\n\n"));
    let numbered: Vec<&str> = text.lines().skip(2).collect();
    assert!(numbered.len() == 12, "twelve numbered lines");
    assert!(numbered[0] == " 1. abandon", "the first line is numbered 1");
    assert!(numbered[11] == "12. about", "the last line is numbered 12");
    assert!(text.ends_with('\n'));
    assert!(
        !text.contains(PHRASE),
        "the words are numbered, not run together"
    );
}

#[test]
fn blanks_and_lines_between_the_words_make_no_difference() {
    let spread = PHRASE.replace(' ', "\n\t  ");
    let one = recovery_words_file("Header", PHRASE).expect("a valid phrase");
    let other = recovery_words_file("Header", &format!("  {spread}\n")).expect("the same phrase");
    assert!(
        one.as_str() == other.as_str(),
        "the same phrase makes the same file"
    );
}

#[test]
fn a_header_the_caller_did_not_send_is_replaced_by_the_default() {
    for header in ["", "   \n"] {
        let file = recovery_words_file(header, PHRASE).expect("a valid phrase");
        assert!(file.starts_with(DEFAULT_HEADER));
    }
}

#[test]
fn something_that_is_not_a_recovery_phrase_is_refused() {
    let eleven = PHRASE.rsplit_once(' ').expect("the phrase has words").0;
    let thirteen = format!("{PHRASE} about");
    let unlisted = PHRASE.replace("about", "hubcap");
    // Twelve words of the list whose last word does not close the phrase (its checksum).
    let unchecked = PHRASE.replace("about", "abandon");
    let candidates: [&str; 7] = [
        "", "   ", eleven, &thirteen, &unlisted, &unchecked, "abandon",
    ];
    for candidate in candidates {
        let refused = recovery_words_file("Header", candidate);
        assert!(
            matches!(refused, Err(SaveFileError::InvalidRecoveryWords)),
            "a phrase of {} words was accepted",
            candidate.split_whitespace().count()
        );
    }
}

#[test]
fn a_header_or_a_phrase_past_its_bound_is_refused() {
    let long_header = "h".repeat(MAX_HEADER_BYTES + 1);
    assert!(matches!(
        recovery_words_file(&long_header, PHRASE),
        Err(SaveFileError::InvalidRecoveryWords)
    ));
    let long_phrase = format!("{PHRASE}{}", " abandon".repeat(MAX_WORDS_BYTES / 8));
    assert!(matches!(
        recovery_words_file("Header", &long_phrase),
        Err(SaveFileError::InvalidRecoveryWords)
    ));
    let widest = "h".repeat(MAX_HEADER_BYTES);
    assert!(recovery_words_file(&widest, PHRASE).is_ok());
}

// -- Account backup files --

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// The export suggests a Yappers name, and the backup dialogs offer its extension alone.
#[test]
fn backup_dialogs_say_yappers() {
    assert_eq!(ACCOUNT_BACKUP_FILE_NAME, "yappers-account-backup.yabk");
    assert!(ACCOUNT_BACKUP_FILE_NAME.ends_with(&format!(".{ACCOUNT_BACKUP_EXTENSION}")));
    assert!(!ACCOUNT_BACKUP_FILE_NAME.contains("hub"));
}

// -- Writing --

#[test]
fn a_file_is_written_whole_and_replaces_what_was_there() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("out.txt");
    write_private_file(&path, "first, and longer").expect("a new file");
    assert_eq!(
        std::fs::read_to_string(&path).expect("the file"),
        "first, and longer"
    );
    write_private_file(&path, "second").expect("the file replaced");
    assert_eq!(std::fs::read_to_string(&path).expect("the file"), "second");
}

#[test]
fn a_file_in_a_folder_that_is_not_there_fails_and_leaves_nothing() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("missing").join("out.txt");
    assert_eq!(
        write_private_file(&path, "x"),
        Err(SaveFileError::WriteFailed)
    );
    assert!(!path.exists());
    assert!(!dir.path().join("missing").exists());
}

#[test]
fn a_folder_is_not_a_file_to_write() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    assert_eq!(
        write_private_file(dir.path(), "x"),
        Err(SaveFileError::WriteFailed)
    );
    assert!(dir.path().is_dir());
}

#[cfg(unix)]
#[test]
fn a_new_file_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("out.txt");
    write_private_file(&path, "x").expect("a new file");
    let mode = std::fs::metadata(&path)
        .expect("the file")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(unix)]
#[test]
fn replacing_a_public_file_makes_it_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.txt");
    std::fs::write(&path, "old export").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    write_private_file(&path, "private export").unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "private export");
}

#[test]
fn a_partial_write_keeps_the_previous_export_and_removes_staging() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.txt");
    std::fs::write(&path, "previous export").unwrap();
    let result = write_private_file_with(&path, |file| {
        file.write_all(b"partial secret")?;
        Err(std::io::Error::other("injected write failure"))
    });
    assert_eq!(result, Err(SaveFileError::WriteFailed));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "previous export");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_failed_sync_keeps_the_previous_export_and_removes_staging() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.txt");
    std::fs::write(&path, "previous export").unwrap();
    let result = write_private_file_with(&path, |file| {
        file.write_all(b"complete new export")?;
        Err(std::io::Error::other("injected sync failure"))
    });
    assert_eq!(result, Err(SaveFileError::WriteFailed));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "previous export");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_failed_replace_removes_staging_and_keeps_the_destination() {
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("destination");
    std::fs::create_dir(&destination).unwrap();
    std::fs::write(destination.join("old.txt"), "old export").unwrap();
    assert_eq!(
        write_private_file(&destination, "new"),
        Err(SaveFileError::WriteFailed)
    );
    assert_eq!(
        std::fs::read_to_string(destination.join("old.txt")).unwrap(),
        "old export"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_saved_recovery_file_reads_back_as_written() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join(RECOVERY_FILE_NAME);
    let file = recovery_words_file("Header", PHRASE).expect("a valid phrase");
    write_private_file(&path, &file).expect("the file is written");
    let read = std::fs::read_to_string(&path).expect("the file");
    assert!(read == file.as_str(), "the file holds what was composed");
}

// -- One dialog at a time --

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn a_second_dialog_is_refused_until_the_first_is_closed() {
    let first = DialogGuard::take().expect("the first dialog");
    assert_eq!(DialogGuard::take().err(), Some(SaveFileError::Busy));
    drop(first);
    let again = DialogGuard::take().expect("a dialog after the first one closed");
    drop(again);
}

// -- What the webview sees --

#[test]
fn the_error_codes_are_distinct_snake_case_words() {
    let codes = [
        SaveFileError::Unavailable,
        SaveFileError::Busy,
        SaveFileError::DiagnosticsTooLarge,
        SaveFileError::InvalidRecoveryWords,
        SaveFileError::WriteFailed,
    ]
    .map(SaveFileError::code);
    for code in codes {
        assert!(
            code.bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
        );
    }
    assert_eq!(codes.iter().collect::<HashSet<_>>().len(), codes.len());
}

#[test]
fn an_error_and_a_saved_file_are_shaped_as_the_bridge_reads_them() {
    let error = SaveFileCommandError::from(SaveFileError::Busy);
    assert_eq!(
        serde_json::to_string(&error).expect("an error serializes"),
        r#"{"code":"save_file_busy"}"#
    );
    let saved = SavedFile::at(Path::new("out.txt"));
    assert_eq!(
        serde_json::to_string(&saved).expect("a saved file serializes"),
        r#"{"destination":"out.txt"}"#
    );
}

// -- The registration --
