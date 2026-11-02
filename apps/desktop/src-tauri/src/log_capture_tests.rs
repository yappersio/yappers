//! Test round 1, T26: the log ring keeps the newest whole lines within its limit, cuts a very long
//! line, and holds what the installed subscriber's writer is given.

use super::*;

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
    assert!(logged.contains("marker-peer"));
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
fn files_rotate_at_the_limit_keep_three_and_survive_restart() {
    let root = tempfile::tempdir().unwrap();
    let mut logs = RotatingLogs::new(root.path(), 12).unwrap();
    for text in ["oldest\n", "second\n", "third!\n", "fourth\n"] {
        logs.append(text).unwrap();
    }
    // Reopen without truncation; another app start keeps the earlier runs.
    drop(logs);
    let mut reopened = RotatingLogs::new(root.path(), 12).unwrap();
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
    // The size recovered at reopen must trigger the next rotation too.
    reopened.append("next\n").unwrap();
    let continued = reopened.snapshot().unwrap();
    assert_eq!(continued.last().unwrap().1, "next\n");
    assert!(continued.iter().all(|(_, text)| text.len() <= 12));
}

#[test]
fn capture_redacts_before_persistence_and_before_cutting_a_long_line() {
    let root = tempfile::tempdir().unwrap();
    let mut logs = RotatingLogs::new(root.path(), LOG_CAPTURE_MAX_BYTES).unwrap();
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
    let limit = 32;
    let mut logs = RotatingLogs::new(root.path(), limit).unwrap();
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
        let kept_bytes = emitted.len().min(2 * limit + (index % 4 + 1) * text.len());
        assert_eq!(recent, emitted[emitted.len() - kept_bytes..]);
    }
}

#[test]
fn a_failed_handle_is_dropped_and_the_next_line_reopens_the_file() {
    let root = tempfile::tempdir().unwrap();
    let mut logs = RotatingLogs::new(root.path(), 32).unwrap();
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
