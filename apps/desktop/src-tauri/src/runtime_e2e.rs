//! Plaintext delivery capture and off-screen clients for explicit, unsigned runtime-e2e builds.
use std::{
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock},
};
use tauri::utils::config::WindowConfig;

pub(crate) const NOTICE_SINK_MARKER: &str = "YAPPERS_RUNTIME_E2E_NOTICE_SINK_V1";
/// Set to `1` by the runtime harness; it also checks that a binary holds this name.
const BACKGROUND_ENV: &str = "HUB_E2E_BACKGROUND";
const OFFSCREEN: f64 = -32_000.0;

/// A harness client that stays off every screen and never takes the owner's focus.
pub(crate) fn background() -> bool {
    static BACKGROUND: OnceLock<bool> = OnceLock::new();
    *BACKGROUND.get_or_init(|| std::env::var_os(BACKGROUND_ENV).is_some_and(|value| value == "1"))
}

/// Opens a window unfocused, unfocusable, outside the taskbar and off every screen. Its first
/// show then does not activate it, and it stays shown: WebView2 can stop producing frames for a
/// hidden or minimised window.
pub(crate) fn place_in_background(window: &mut WindowConfig) {
    window.focus = false;
    window.focusable = false;
    window.skip_taskbar = true;
    window.center = false;
    window.x = Some(OFFSCREEN);
    window.y = Some(OFFSCREEN);
}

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

    #[test]
    fn a_background_window_is_off_screen_unfocused_and_out_of_the_taskbar() {
        let mut window = WindowConfig {
            focus: true,
            focusable: true,
            center: true,
            ..Default::default()
        };
        place_in_background(&mut window);
        assert!(!window.focus && !window.focusable && !window.center && window.skip_taskbar);
        assert_eq!((window.x, window.y), (Some(OFFSCREEN), Some(OFFSCREEN)));
    }
}
