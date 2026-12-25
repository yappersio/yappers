//! One lifecycle log for call media (design 4.13, slice M0): call start and
//! end, local capture start and stop with their reason, publish, replace and
//! unpublish, subscriptions and refusals, key grants and per-peer media
//! errors. A line carries short id prefixes, sizes and reasons only: never a
//! key, a payload, a frame or a message.

use hub_core::video_media::{StreamPeer, StreamRefusal};

use super::{ShareEnd, WatchEnd};

/// The first four bytes of `bytes` as hex: enough to tell two ids apart in a
/// log, too little to name one.
#[must_use]
pub(super) fn short_id(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A peer as a log names it: the short prefixes of its account and device.
#[must_use]
pub(super) fn short_peer(peer: StreamPeer) -> String {
    format!(
        "{}/{}",
        short_id(peer.account_id.as_bytes()),
        short_id(peer.device_id.as_bytes())
    )
}

#[must_use]
pub(super) const fn share_reason(end: ShareEnd) -> &'static str {
    match end {
        ShareEnd::Stopped => "stopped",
        ShareEnd::ListenStanding => "listen-standing",
        ShareEnd::CallLeft => "call-left",
        ShareEnd::AppLocked => "app-locked",
    }
}

#[must_use]
pub(super) const fn watch_reason(end: WatchEnd) -> &'static str {
    match end {
        WatchEnd::StreamEnded => "stream-ended",
        WatchEnd::Full => "full",
        WatchEnd::NotLive => "not-live",
        WatchEnd::UnsupportedCodec => "unsupported-codec",
        WatchEnd::Unavailable => "unavailable",
        WatchEnd::LinkLost => "link-lost",
        WatchEnd::Blocked => "blocked",
        WatchEnd::Stopped => "stopped",
        WatchEnd::CallLeft => "call-left",
        WatchEnd::AppLocked => "app-locked",
    }
}

#[must_use]
pub(super) const fn refusal_reason(reason: StreamRefusal) -> &'static str {
    match reason {
        StreamRefusal::FULL => "full",
        StreamRefusal::NOT_LIVE => "not-live",
        StreamRefusal::UNSUPPORTED_CODEC => "unsupported-codec",
        StreamRefusal::UNAVAILABLE => "unavailable",
        _ => "unknown",
    }
}

#[must_use]
pub(super) const fn track_label(camera: bool) -> &'static str {
    if camera { "camera" } else { "screen" }
}

pub(super) fn call_start(kind: &str, id: &str) {
    tracing::info!(call_kind = kind, call = id, "media: call start");
}

pub(super) fn call_end(kind: &str, id: &str) {
    tracing::info!(call_kind = kind, call = id, "media: call end");
}

pub(super) fn link_up(id: &str) {
    tracing::info!(peer = id, "media: link up");
}

pub(super) fn link_down(id: &str) {
    tracing::info!(peer = id, "media: link down");
}

pub(super) fn local_start(capture: &str, track: &str) {
    tracing::info!(capture, track, "media: local capture start");
}

pub(super) fn local_stop(capture: &str, track: &str, reason: &str) {
    tracing::info!(capture, track, reason, "media: local capture stop");
}

pub(super) fn publish_start(track: &str, generation: u64) {
    tracing::info!(track, generation, "media: publish start");
}

pub(super) fn publish_replace(track: &str, generation: u64) {
    tracing::info!(track, generation, "media: publish replace");
}

pub(super) fn publish_stop(track: &str, generation: u64, reason: &str) {
    tracing::info!(track, generation, reason, "media: publish stop");
}

pub(super) fn subscribe(track: &str, peer: &str) {
    tracing::info!(track, peer, "media: subscribe");
}

pub(super) fn unsubscribe(track: &str, peer: &str) {
    tracing::info!(track, peer, "media: unsubscribe");
}

pub(super) fn watch_stop(track: &str, peer: &str, reason: &str) {
    tracing::info!(track, peer, reason, "media: unsubscribe");
}

/// Remote control started: the controller's tagged id, never a key, a text
/// or a point.
pub(super) fn control_start(peer: &str) {
    tracing::info!(peer, "media: remote control start");
}

/// Remote control ended: the controller's tagged id and a closed reason.
pub(super) fn control_stop(peer: &str, reason: &str) {
    tracing::info!(peer, reason, "media: remote control stop");
}

/// A batch was skipped or cut for a closed reason: booleans only, never the
/// event, its text, its key or its point.
pub(super) fn control_injection_blocked(peer: &str, report: super::control::InjectReport) {
    tracing::info!(
        peer,
        local_input = report.local_input,
        app_window = report.app_window,
        off_monitor = report.off_monitor,
        shell_window = report.shell_window,
        blocked_shortcut = report.blocked_shortcut,
        elevated = report.elevated,
        failed = report.failed,
        "media: remote input skipped"
    );
}

pub(super) fn refused(track: &str, peer: &str, reason: &str) {
    tracing::info!(track, peer, reason, "media: subscribe refused");
}

pub(super) fn key_grant_sent(peer: &str, epoch: u32) {
    tracing::info!(peer, epoch, "media: key grant sent");
}

pub(super) fn key_grant_installed(peer: &str, epoch: u32) {
    tracing::info!(peer, epoch, "media: key grant installed");
}

pub(super) fn key_grant_refused(peer: &str) {
    tracing::info!(peer, "media: key grant refused");
}

pub(super) fn media_error(peer: &str, error: &str) {
    tracing::info!(peer, error, "media: peer error");
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, io::Write};

    use super::*;

    thread_local! {
        static LINES: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    struct CaptureWriter;

    impl Write for CaptureWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            LINES.with_borrow_mut(|lines| lines.extend_from_slice(bytes));
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Every line names its fields and nothing else: a key, a payload or a
    /// frame never reaches this module's arguments, so no line can carry its
    /// bytes.
    #[test]
    fn a_lifecycle_line_carries_no_key_or_content_bytes() {
        // With just one registered dispatch, tracing-core can cache a
        // callsite's interest from the first thread to hit it. Keep both
        // dispatches alive so another thread cannot disable our INFO sites.
        let quiet = tracing::Dispatch::new(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::WARN)
                .finish(),
        );
        let capture = tracing::Dispatch::new(
            tracing_subscriber::fmt()
                .with_writer(|| CaptureWriter)
                .with_max_level(tracing::Level::INFO)
                .with_ansi(false)
                .without_time()
                .finish(),
        );
        tracing::dispatcher::with_default(&capture, || {
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    // Hit a shared site with INFO disabled, then log with
                    // the test's dispatcher from the same worker.
                    tracing::dispatcher::with_default(&quiet, || link_up("5a5a5a5a"));
                    tracing::dispatcher::with_default(&capture, || link_down("5a5a5a5a"));
                    let worker = String::from_utf8(LINES.take()).unwrap();
                    assert!(worker.contains("media: link down") && worker.contains("5a5a5a5a"));
                });
            });
            call_start("space", "51515151");
            call_end("space", "51515151");
            link_up("51515151/52525252");
            link_down("51515151/52525252");
            local_start("camera", "camera");
            local_stop("camera", "camera", "stopped");
            publish_start("camera", 7);
            publish_replace("camera", 7);
            publish_stop("camera", 7, "stopped");
            subscribe("camera", "51515151/52525252");
            unsubscribe("camera", "51515151/52525252");
            watch_stop("camera", "51515151/52525252", "stopped");
            refused("camera", "51515151/52525252", "full");
            key_grant_sent("51515151/52525252", 3);
            key_grant_installed("51515151/52525252", 3);
            key_grant_refused("51515151/52525252");
            media_error("51515151/52525252", "frame-signature");
        });
        let text = String::from_utf8(LINES.take()).unwrap();
        assert_eq!(text.lines().count(), 17, "{text}");
        for line in text.lines() {
            assert!(line.contains("media: "), "{line}");
            // No field or message carries encoded bytes: at most the short
            // id prefixes above, and no run longer than eight hex digits.
            let mut run = 0;
            for character in line.chars() {
                if character.is_ascii_hexdigit() {
                    run += 1;
                    assert!(run <= 8, "a long byte run in {line}");
                } else {
                    run = 0;
                }
            }
            assert!(!line.contains("5a5a5a5a"), "{line}");
        }
    }
}
