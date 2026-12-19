//! Test round 1, T26: the log ring keeps the newest whole lines within its limit, cuts a very long
//! line, and holds what the installed subscriber's writer is given.

use super::*;

fn sealer(key: &hub_crypto::DataAtRestKey) -> hub_crypto::data_at_rest::SealedFiles {
    key.sealed_files(hub_crypto::DataPurpose::Logs)
}

fn test_key() -> hub_crypto::DataAtRestKey {
    hub_crypto::DataAtRestKey::generate(&mut hub_crypto::OsEntropy).unwrap()
}

fn line(text: &str) -> String {
    format!("{text}\n")
}

fn kept(ring: &LogRing) -> Vec<&str> {
    ring.lines.iter().map(String::as_str).collect()
}

#[test]
fn the_limit_is_five_mebibytes() {
    assert_eq!(LOG_CAPTURE_MAX_BYTES, 5 * 1024 * 1024);
}

#[test]
fn a_ring_keeps_the_newest_whole_lines_within_its_limit() {
    // Each line is 4 bytes with its newline; 10 bytes hold two of them.
    let mut ring = LogRing::new(10);
    for text in ["one", "two", "tre", "for"] {
        ring.push(line(text));
    }
    assert_eq!(kept(&ring), ["tre\n", "for\n"]);
    assert_eq!(ring.bytes, 8);
    assert!(ring.bytes <= ring.limit);
}

#[test]
fn a_ring_never_drops_part_of_a_line() {
    let mut ring = LogRing::new(12);
    ring.push(line("first"));
    ring.push(line("second"));
    ring.push(line("third"));
    for held in kept(&ring) {
        assert!(held.ends_with('\n'), "a kept line was cut: {held:?}");
    }
    assert_eq!(kept(&ring), ["third\n"]);
}

#[test]
fn a_ring_stays_within_its_limit_however_much_is_logged() {
    let mut ring = LogRing::new(1_000);
    for index in 0..10_000 {
        ring.push(line(&format!("event {index}")));
        assert!(ring.bytes <= 1_000);
    }
    let total: usize = ring.lines.iter().map(String::len).sum();
    assert_eq!(total, ring.bytes);
    assert_eq!(kept(&ring).last().copied(), Some("event 9999\n"));
}

#[test]
fn a_line_bigger_than_the_whole_ring_leaves_it_empty_and_consistent() {
    let mut ring = LogRing::new(8);
    ring.push(line("abc"));
    ring.push(line("far too long for this ring"));
    assert!(ring.lines.is_empty());
    assert_eq!(ring.bytes, 0);
    ring.push(line("ok"));
    assert_eq!(kept(&ring), ["ok\n"]);
}

#[test]
fn a_long_line_is_cut_and_says_so() {
    let long = "x".repeat(LOG_LINE_MAX_BYTES + 500);
    let cut = kept_line(long);
    assert!(cut.len() <= LOG_LINE_MAX_BYTES + LINE_CUT_MARK.len());
    assert!(cut.ends_with(LINE_CUT_MARK));
    // A line that fits is left as it is.
    assert_eq!(kept_line(line("fits")), "fits\n");
}

#[test]
fn a_line_is_cut_on_a_character_boundary() {
    // Three-byte characters, so the limit falls inside one.
    let long = "\u{20ac}".repeat(LOG_LINE_MAX_BYTES);
    let cut = kept_line(long);
    assert!(cut.ends_with(LINE_CUT_MARK));
    let body = cut
        .strip_suffix(LINE_CUT_MARK)
        .expect("the mark ends the line");
    assert!(body.len() <= LOG_LINE_MAX_BYTES);
    assert!(body.chars().all(|character| character == '\u{20ac}'));
}

#[test]
fn bytes_that_are_not_text_are_kept_as_text() {
    record(b"broken \xff byte marker-lossy\n");
    let recent = recent_logs();
    assert!(recent.contains("broken \u{fffd} byte marker-lossy"));
}

#[test]
fn what_the_subscriber_formats_lands_in_the_ring() {
    let subscriber = tracing_subscriber::fmt()
        .with_writer(CaptureWriter { stderr: false })
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        tracing::warn!(peer = "marker-peer", "capture test marker warning");
    });
    let recent = recent_logs();
    let logged = recent
        .lines()
        .find(|logged| logged.contains("capture test marker warning"))
        .expect("the warning reached the ring");
    assert!(logged.contains("WARN"));
    // The id field reaches the ring as a salted tag only.
    assert!(logged.contains("peer=~"));
    assert!(!logged.contains("marker-peer"));
}

#[test]
fn a_trace_keeps_the_latency_events_and_a_plain_run_does_not() {
    assert!(directives(true).contains("hub_latency=info"));
    assert!(!directives(false).contains("hub_latency"));
    for traced in [false, true] {
        let kept = directives(traced);
        assert!(
            kept.starts_with("warn,"),
            "everything else keeps warnings only"
        );
        assert!(kept.contains("hub_app=info"));
        assert!(kept.contains("hub_desktop_lib=info"));
        assert!(kept.contains("mainline=error"));
    }
}

#[test]
fn the_directives_parse_as_a_filter() {
    for traced in [false, true] {
        let filter = EnvFilter::builder().parse(directives(traced));
        assert!(
            filter.is_ok(),
            "the directives of traced={traced} are valid"
        );
    }
}

#[test]
fn android_panic_survives_restart_sealed_and_only_the_latest_is_exported() {
    let root = tempfile::tempdir().unwrap();
    let key = test_key();
    let open = || RotatingLogs::new(root.path(), LOG_FILE_MAX_BYTES, sealer(&key)).unwrap();
    let mut logs = open();
    logs.append("previous run\n").unwrap();
    logs.save_panic("first panic").unwrap();
    logs.save_panic("second panic").unwrap();
    drop(logs);
    let path = root.path().join("logs/last-panic.log");
    assert!(!String::from_utf8_lossy(&fs::read(&path).unwrap()).contains("panic"));
    let snapshot = open().snapshot().unwrap();
    assert!(
        snapshot
            .iter()
            .any(|(_, text)| text.contains("previous run"))
    );
    let latest = snapshot
        .iter()
        .find(|(name, _)| name == "last-panic.log")
        .unwrap();
    assert!(latest.1.contains("second panic"));
    assert!(!latest.1.contains("first panic"));
    fs::write(path, u32::MAX.to_le_bytes()).unwrap();
    assert!(
        open()
            .snapshot()
            .unwrap()
            .iter()
            .all(|(name, _)| name != "last-panic.log")
    );
}

#[test]
fn android_export_reads_only_bounded_redacted_crash_files() {
    let root = tempfile::tempdir().unwrap();
    for name in ["last-main.crash", "last-yapp.crash", "unknown.crash"] {
        fs::write(root.path().join(name), "password=SuperSecret123").unwrap();
    }
    let crashes = android_crashes(root.path());
    assert_eq!(crashes.len(), 2);
    assert!(
        crashes
            .iter()
            .all(|(_, text)| text == "password=[redacted]")
    );
    fs::write(root.path().join("last-main.crash"), vec![0; 32 * 1024 + 1]).unwrap();
    assert_eq!(android_crashes(root.path())[0].0, "last-yapp.crash");
}

#[test]
fn files_rotate_at_the_limit_keep_three_and_survive_restart() {
    let root = tempfile::tempdir().unwrap();
    let key = test_key();
    // Room for "fourth" and "last" in one file, never for two seven-byte lines.
    let limit = 2 * RECORD_OVERHEAD + 12;
    let mut logs = RotatingLogs::new(root.path(), limit, sealer(&key)).unwrap();
    for text in ["oldest\n", "second\n", "third!\n", "fourth\n"] {
        logs.append(text).unwrap();
    }
    // Reopen without truncation; another app start keeps the earlier runs.
    drop(logs);
    let mut reopened = RotatingLogs::new(root.path(), limit, sealer(&key)).unwrap();
    reopened.append("last\n").unwrap();
    let snapshot = reopened.snapshot().unwrap();
    assert_eq!(
        snapshot,
        [
            ("app.2.log".into(), "second\n".into()),
            ("app.1.log".into(), "third!\n".into()),
            ("app.log".into(), "fourth\nlast\n".into()),
        ]
    );
    assert_eq!(fs::read_dir(root.path().join("logs")).unwrap().count(), 3);
    for (_, text) in snapshot {
        assert!(text.len() <= 12);
    }
    for name in LOG_NAMES {
        let raw = fs::read(root.path().join("logs").join(name)).unwrap();
        assert!(raw.len() <= limit);
        assert!(
            !raw.windows(4)
                .any(|window| window == b"last" || window == b"seco")
        );
    }
    // The size recovered at reopen must trigger the next rotation too.
    reopened.append("next\n").unwrap();
    let continued = reopened.snapshot().unwrap();
    assert_eq!(continued.last().unwrap().1, "next\n");
    assert!(continued.iter().all(|(_, text)| text.len() <= 12));
}

#[test]
fn capture_redacts_before_persistence_and_before_cutting_a_long_line() {
    let root = tempfile::tempdir().unwrap();
    let mut logs =
        RotatingLogs::new(root.path(), LOG_CAPTURE_MAX_BYTES, sealer(&test_key())).unwrap();
    let secret = "private-message-fragment ".repeat(LOG_LINE_MAX_BYTES);
    let raw = format!("WARN hub_app: body=\"{secret}\" token=secret-value\n");
    let safe = record(raw.as_bytes());
    assert!(!recent_logs().contains("private-message-fragment"));
    logs.append(&safe).unwrap();
    let snapshot = logs.snapshot().unwrap();
    assert!(!snapshot[0].1.contains("private-message-fragment"));
    assert!(!snapshot[0].1.contains("secret-value"));
    assert!(snapshot[0].1.contains("[redacted]"));
}

#[test]
fn rotation_keeps_newest_lines_with_at_most_three_bounded_files() {
    let root = tempfile::tempdir().unwrap();
    // Four eight-byte lines a file.
    let limit = 4 * (RECORD_OVERHEAD + 8);
    let mut logs = RotatingLogs::new(root.path(), limit, sealer(&test_key())).unwrap();
    let mut emitted = String::new();
    for index in 0..100 {
        let text = format!("log {index:03}\n");
        emitted.push_str(&text);
        logs.append(&text).unwrap();
        let snapshot = logs.snapshot().unwrap();
        let files = fs::read_dir(root.path().join("logs")).unwrap().count();
        assert!(files <= 3);
        assert_eq!(files, snapshot.len());
        assert!(snapshot.iter().all(|(_, text)| text.len() <= limit));
        let recent = snapshot
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<String>();
        // Two full backups plus the current file's one to four eight-byte lines.
        let kept_bytes = emitted.len().min(2 * 32 + (index % 4 + 1) * text.len());
        assert_eq!(recent, emitted[emitted.len() - kept_bytes..]);
    }
}

#[test]
fn a_failed_handle_is_dropped_and_the_next_line_reopens_the_file() {
    let root = tempfile::tempdir().unwrap();
    let mut logs = RotatingLogs::new(root.path(), 1_024, sealer(&test_key())).unwrap();
    logs.append("before\n").unwrap();
    // A read-only handle deterministically refuses writes on every platform.
    logs.file = Some(File::open(root.path().join("logs/app.log")).unwrap());
    assert!(logs.append("failed\n").is_err());
    assert!(logs.file.is_none());
    logs.append("after\n").unwrap();
    assert_eq!(
        logs.snapshot().unwrap(),
        [("app.log".into(), "before\nafter\n".into())]
    );
}

#[test]
fn a_log_file_is_records_another_key_cannot_read_and_export_decrypts_it() {
    let root = tempfile::tempdir().unwrap();
    let key = test_key();
    let mut logs = RotatingLogs::new(root.path(), LOG_FILE_MAX_BYTES, sealer(&key)).unwrap();
    logs.append("INFO hub_app: marker-of-a-log-line\n").unwrap();
    let raw = fs::read(root.path().join("logs/app.log")).unwrap();
    assert!(!raw.windows(6).any(|window| window == b"marker"));
    // The export path: the snapshot opens every record.
    assert_eq!(
        logs.snapshot().unwrap(),
        [(
            "app.log".to_owned(),
            "INFO hub_app: marker-of-a-log-line\n".to_owned()
        )]
    );
    drop(logs);
    // A torn last record ends the read without losing the ones before it.
    let mut torn = raw.clone();
    torn.extend_from_slice(&[200, 0, 0, 0, 1, 2, 3]);
    fs::write(root.path().join("logs/app.log"), &torn).unwrap();
    let mut reopened = RotatingLogs::new(root.path(), LOG_FILE_MAX_BYTES, sealer(&key)).unwrap();
    // The torn tail is cut at open, and the next record lands after the last good one.
    assert_eq!(
        fs::metadata(root.path().join("logs/app.log"))
            .unwrap()
            .len(),
        raw.len() as u64
    );
    reopened.append("INFO hub_app: after-the-crash\n").unwrap();
    assert_eq!(
        reopened.snapshot().unwrap(),
        [(
            "app.log".to_owned(),
            "INFO hub_app: marker-of-a-log-line\nINFO hub_app: after-the-crash\n".to_owned()
        )]
    );
    drop(reopened);
    // Another key's log, or a plain one an older build wrote, is removed at open.
    let mut other =
        RotatingLogs::new(root.path(), LOG_FILE_MAX_BYTES, sealer(&test_key())).unwrap();
    assert_eq!(
        other.snapshot().unwrap(),
        [("app.log".to_owned(), String::new())]
    );
    fs::write(root.path().join("logs/app.1.log"), b"INFO plain line\n").unwrap();
    drop(other);
    let _logs = RotatingLogs::new(root.path(), LOG_FILE_MAX_BYTES, sealer(&key)).unwrap();
    assert!(!root.path().join("logs/app.1.log").exists());
}

#[test]
fn id_fields_become_salted_tags_before_a_line_is_kept() {
    let salt = [7_u8; 32];
    let account = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let tagged = crate::log_redaction::tag_ids(
        &format!(
            "INFO hub_app: joined account={account} room_id=\"0f1e2d\" peer: 1234abcd other=5"
        ),
        &salt,
    );
    assert!(!tagged.contains(account));
    assert!(!tagged.contains("0f1e2d"));
    assert!(!tagged.contains("1234abcd"));
    assert!(tagged.contains("other=5"));
    assert!(tagged.contains("account=~"));
    // Stable for one install, so two lines about the same account still match.
    assert_eq!(
        crate::log_redaction::tag_ids(&format!("account={account}"), &salt),
        crate::log_redaction::tag_ids(&format!("account={account}"), &salt)
    );
    assert_ne!(
        crate::log_redaction::tag_ids(&format!("account={account}"), &salt),
        crate::log_redaction::tag_ids(&format!("account={account}"), &[8_u8; 32])
    );
}
