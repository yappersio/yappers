//! Plaintext delivery capture for explicit, unsigned runtime-e2e builds only.
use std::{io::Write, path::Path, sync::Mutex};

pub(crate) const NOTICE_SINK_MARKER: &str = "YAPPERS_RUNTIME_E2E_NOTICE_SINK_V1";

pub(crate) fn capture_notice(
    path: &Path,
    title: &str,
    body: &str,
    target: Option<&str>,
) -> std::io::Result<()> {
    static WRITE: Mutex<()> = Mutex::new(());
    let _guard = WRITE
        .lock()
        .map_err(|_| std::io::Error::other("notice capture lock poisoned"))?;
    let at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(std::io::Error::other)?
        .as_millis();
    let mut line = serde_json::to_vec(&serde_json::json!({
        "runtimeE2e": NOTICE_SINK_MARKER,
        "atMs": at_ms, "pid": std::process::id(), "title": title, "body": body, "target": target,
    }))?;
    line.push(b'\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_complete_json_lines_with_the_feature_marker() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notices.jsonl");
        capture_notice(&file, "first", "line\nbreak", Some("target")).unwrap();
        capture_notice(&file, "second", "body", None).unwrap();
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(file)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["runtimeE2e"], NOTICE_SINK_MARKER);
        assert_eq!(lines[0]["body"], "line\nbreak");
        assert_eq!(lines[0]["target"], "target");
        assert!(lines[1]["target"].is_null());
    }
}
