//! The engine self-test: before the first app opens in a process, a throwaway
//! view of exactly the app configuration loads a built-in page that checks,
//! from its main frame, a src-less iframe and an `about:blank` iframe, that
//! WebRTC and camera/microphone capture are absent or throw, and that the
//! prelude's resource-hint block is live in that realm. Any usable one or a
//! missing frame closes the feature for the rest of the process
//! (`webxdc_engine_check_failed`). A check that could not finish (the view did
//! not build, closed, did not report in time or sent a report that does not
//! parse) refuses that open (`webxdc_engine_check_unfinished`) and runs again
//! on the next one: no app opens before a pass either way (owner bug
//! 2026-12-04, where one slow first start turned Yapps off until a restart, as
//! "not available on this platform").
//!
//! The page runs under the same prelude as any app, so the view also posts the
//! prelude's own messages (its watchdog heartbeat first of all, before the
//! page's script runs). Only a message typed `self-test` is the report (Mac QA
//! 2026-12-04: WKWebView delivered the first heartbeat, which was read as a
//! malformed report and turned Yapps off on macOS).

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::Deserialize;
use tauri::{AppHandle, http::Request};

use super::{Bounds, HostState, VIEW_ORIGIN, ViewIpc, ViewRequest};
use crate::webxdc::archive::XdcArchive;

/// The page the throwaway view loads. It is served by the same `xdc` handler,
/// so it gets the same prelude, headers and engine block as any app.
const PAGE: &str = include_str!("self_test.html");

/// The realms the page checks, and the five capabilities in each: the main
/// frame, a src-less and an about:blank iframe, a src-less iframe read from
/// its own load handler (review YA-9: it runs inside the inserting call) and
/// an iframe `document.write` makes from a tag split over its arguments.
/// `resourceHints` is `absent` when a hint set from script was dropped.
const FRAMES: [&str; 5] = ["main", "srcless", "blank", "onload", "written"];
const CAPABILITIES: [&str; 5] = [
    "RTCPeerConnection",
    "webkitRTCPeerConnection",
    "RTCDataChannel",
    "getUserMedia",
    "resourceHints",
];

/// How long the page may take to report before this open fails closed. Each
/// run builds a fresh engine profile, which a cold first start can be slow at.
const REPORT_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) const FAILED_REASON: &str = "Yapps are off until Yappers restarts: the web view's built-in check found WebRTC, \
     camera/microphone access or network hints reachable, so no app may open.";

/// The process-wide verdict: set by the first run that finished, never by one
/// that could not finish. Opens run one at a time (the runner's operation
/// gate), so two runs never race to set it.
static VERDICT: Mutex<Option<Result<(), String>>> = Mutex::new(None);

/// Why the self-test refused an open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Failure {
    /// What was reachable, or what kept the check from finishing.
    pub(super) reason: String,
    /// The page reported and something was reachable or a frame was missing:
    /// Yapps stay off for the process. `false`: the check did not finish, and
    /// the next open runs it again.
    pub(super) definitive: bool,
}

impl Failure {
    fn unfinished(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            definitive: false,
        }
    }
}

fn verdict_slot() -> std::sync::MutexGuard<'static, Option<Result<(), String>>> {
    VERDICT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the self-test finished in this process and failed.
pub(super) fn failed() -> bool {
    passed() == Some(false)
}

/// The verdict once a self-test finished: `Some(true)` passed.
pub(super) fn passed() -> Option<bool> {
    verdict_slot().as_ref().map(Result::is_ok)
}

/// Why the finished self-test failed, for the status the pane shows.
pub(super) fn failed_reason() -> Option<String> {
    verdict_slot()
        .as_ref()
        .and_then(|verdict| verdict.as_ref().err().cloned())
}

/// Answer the process's verdict, running the self-test while none is held.
pub(super) async fn ensure(app: &AppHandle) -> Result<(), Failure> {
    if let Some(verdict) = verdict_slot().clone() {
        return verdict.map_err(|reason| Failure {
            reason,
            definitive: true,
        });
    }
    let outcome = run(app).await;
    record(outcome)
}

/// Keep a finished run's verdict; leave an unfinished one unrecorded.
fn record(outcome: Result<(), Failure>) -> Result<(), Failure> {
    match &outcome {
        Ok(()) => {
            tracing::info!("the mini app engine self-test passed");
            *verdict_slot() = Some(Ok(()));
        }
        Err(failure) if failure.definitive => {
            tracing::warn!(
                reason = %failure.reason,
                "the mini app engine self-test failed; mini apps stay off for this process"
            );
            *verdict_slot() = Some(Err(failure.reason.clone()));
        }
        Err(failure) => tracing::warn!(
            reason = %failure.reason,
            "the mini app engine self-test could not finish; the next open runs it again"
        ),
    }
    outcome
}

/// The one-shot channel the self-test page reports through.
#[derive(Clone)]
pub(super) struct ReportSender(Arc<Mutex<Option<tokio::sync::oneshot::Sender<String>>>>);

impl ReportSender {
    pub(super) fn new(sender: tokio::sync::oneshot::Sender<String>) -> Self {
        Self(Arc::new(Mutex::new(Some(sender))))
    }

    #[cfg(any(mobile, test))]
    pub(super) fn cancel(&self) {
        let _ = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }

    /// Take the first report from the self-test document; the prelude's own
    /// messages, later reports and messages from any other source are ignored.
    pub(super) fn deliver(&self, request: Request<String>) {
        if !crate::webxdc::is_xdc_url(&request.uri().to_string()) || !is_report(request.body()) {
            return;
        }
        let sender = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(sender) = sender {
            let _ = sender.send(request.into_body());
        }
    }
}

async fn run(app: &AppHandle) -> Result<(), Failure> {
    let result = run_in(app).await;
    // Close the throwaway view whatever happened, then drop its profile.
    super::view::close_self_test(app).await;
    result
}

async fn run_in(app: &AppHandle) -> Result<(), Failure> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let request = ViewRequest {
        // One logical pixel in the corner: the view must be live for every
        // engine to load it, and nothing readable is drawn.
        bounds: Bounds {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        instance: String::new(),
        view_url: format!("{VIEW_ORIGIN}/index.html"),
        archive: Arc::new(XdcArchive::self_test(PAGE)),
        host: Arc::new(Mutex::new(HostState::default())),
        ipc: ViewIpc::SelfTest(ReportSender::new(sender)),
    };
    super::view::build_self_test(app, request)
        .await
        .map_err(|error| {
            Failure::unfinished(format!("the self-test view could not be built: {error}"))
        })?;
    let report = tokio::time::timeout(REPORT_TIMEOUT, receiver)
        .await
        .map_err(|_| Failure::unfinished("the self-test page did not report in time"))?
        .map_err(|_| Failure::unfinished("the self-test view closed before it reported"))?;
    verdict(&report)
}

/// Whether a message from the view is the page's report rather than one the
/// prelude posts on its own (the heartbeat, storage writes).
fn is_report(message: &str) -> bool {
    #[derive(Deserialize)]
    struct Kind {
        #[serde(rename = "type")]
        kind: String,
    }
    serde_json::from_str::<Kind>(message).is_ok_and(|message| message.kind == REPORT_TYPE)
}

/// The `type` the self-test page gives its report.
const REPORT_TYPE: &str = "self-test";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    #[serde(rename = "type")]
    kind: String,
    frames: BTreeMap<String, BTreeMap<String, String>>,
}

/// Decide from the page's report: every frame present, every capability
/// `absent` or `throws`. Anything else names what was reachable. A report that
/// does not parse proves nothing either way: that open is refused and the next
/// one runs the check again.
fn verdict(report: &str) -> Result<(), Failure> {
    let report: Report = serde_json::from_str(report).map_err(|error| {
        Failure::unfinished(format!("the self-test report is malformed: {error}"))
    })?;
    if report.kind != REPORT_TYPE {
        return Err(Failure::unfinished(
            "the self-test report has the wrong type",
        ));
    }
    let mut reachable = Vec::new();
    for frame in FRAMES {
        let Some(outcomes) = report.frames.get(frame) else {
            reachable.push(format!("{frame}: frame missing"));
            continue;
        };
        for capability in CAPABILITIES {
            match outcomes.get(capability).map(String::as_str) {
                Some("absent" | "throws") => {}
                Some(other) => reachable.push(format!("{frame}.{capability}={other}")),
                None => reachable.push(format!("{frame}.{capability} not reported")),
            }
        }
    }
    if reachable.is_empty() {
        Ok(())
    } else {
        Err(Failure {
            reason: format!("reachable in the app view: {}", reachable.join(", ")),
            definitive: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(edit: impl FnOnce(&mut serde_json::Value)) -> String {
        let frame = serde_json::json!({
            "RTCPeerConnection": "absent",
            "webkitRTCPeerConnection": "absent",
            "RTCDataChannel": "throws",
            "getUserMedia": "absent",
            "resourceHints": "absent",
        });
        let mut value = serde_json::json!({
            "type": "self-test",
            "frames": {
                "main": frame.clone(),
                "srcless": frame.clone(),
                "blank": frame.clone(),
                "onload": frame.clone(),
                "written": frame,
            },
        });
        edit(&mut value);
        value.to_string()
    }

    #[test]
    fn only_a_finished_check_is_kept_for_the_process() {
        *verdict_slot() = None;
        let unfinished = record(Err(Failure::unfinished("slow first start")));
        assert!(unfinished.is_err());
        assert_eq!(
            passed(),
            None,
            "an unfinished check runs again on the next open"
        );
        assert!(!failed());
        let reachable = Failure {
            reason: "reachable in the app view: blank.getUserMedia=usable".to_owned(),
            definitive: true,
        };
        assert!(record(Err(reachable.clone())).is_err());
        assert_eq!(passed(), Some(false));
        assert!(failed());
        assert_eq!(failed_reason().as_deref(), Some(reachable.reason.as_str()));
        *verdict_slot() = None;
        assert!(record(Ok(())).is_ok());
        assert_eq!(passed(), Some(true));
        assert_eq!(failed_reason(), None);
        *verdict_slot() = None;
    }

    #[test]
    fn a_report_with_everything_absent_or_throwing_passes() {
        assert_eq!(verdict(&report(|_| {})), Ok(()));
    }

    #[test]
    fn a_usable_capability_in_any_frame_fails() {
        for frame in FRAMES {
            for capability in CAPABILITIES {
                let failed = verdict(&report(|value| {
                    value["frames"][frame][capability] = "usable".into();
                }))
                .expect_err("a usable capability must fail the self-test");
                assert!(failed.definitive, "a reachable capability closes Yapps");
                let failed = failed.reason;
                assert!(
                    failed.contains(&format!("{frame}.{capability}=usable")),
                    "the reason must name the frame and capability: {failed}"
                );
            }
        }
    }

    #[test]
    fn an_error_outcome_fails_closed() {
        assert!(
            verdict(&report(|value| {
                value["frames"]["blank"]["getUserMedia"] = "error: denied".into();
            }))
            .is_err()
        );
        assert!(
            verdict(&report(|value| {
                value["frames"]["srcless"]["resourceHints"] = "error: no parsed link".into();
            }))
            .is_err(),
            "a hint check that could not run must fail closed"
        );
    }

    #[test]
    fn a_missing_frame_or_capability_fails_closed() {
        let missing_frame = verdict(&report(|value| {
            value["frames"].as_object_mut().unwrap().remove("srcless");
        }))
        .unwrap_err();
        assert!(missing_frame.definitive);
        assert!(missing_frame.reason.contains("srcless: frame missing"));
        let missing_capability = verdict(&report(|value| {
            value["frames"]["main"]
                .as_object_mut()
                .unwrap()
                .remove("RTCDataChannel");
        }))
        .unwrap_err();
        assert!(
            missing_capability
                .reason
                .contains("main.RTCDataChannel not reported")
        );
    }

    /// A report that does not parse refuses the open but proves nothing about
    /// the engine, so it does not turn Yapps off for the process.
    #[test]
    fn a_malformed_or_foreign_report_refuses_the_open_without_closing_yapps() {
        for malformed in [
            String::new(),
            "null".to_owned(),
            r#"{"type":"heartbeat"}"#.to_owned(),
            report(|value| value["type"] = "heartbeat".into()),
            report(|value| value["extra"] = true.into()),
        ] {
            let failure = verdict(&malformed).expect_err("a malformed report must fail closed");
            assert!(!failure.definitive, "{malformed}: {}", failure.reason);
        }
    }

    #[test]
    fn the_page_checks_every_frame_and_capability_it_reports() {
        for name in FRAMES.iter().chain(CAPABILITIES.iter()) {
            assert!(PAGE.contains(name), "the self-test page must cover {name}");
        }
        assert!(PAGE.contains("about:blank"));
        assert!(PAGE.contains("element.onload"));
        assert!(PAGE.contains("document.write(\"<ifr\", "));
        assert!(PAGE.contains("window.ipc.postMessage"));
    }

    #[test]
    fn only_the_first_report_from_the_view_counts() {
        let (sender, mut receiver) = tokio::sync::oneshot::channel();
        let channel = ReportSender(Arc::new(Mutex::new(Some(sender))));
        let first = report(|_| {});
        let second = report(|value| value["frames"]["main"]["getUserMedia"] = "usable".into());
        let foreign = Request::builder()
            .uri("https://example.com/")
            .body(second.clone())
            .unwrap();
        channel.deliver(foreign);
        assert!(
            receiver.try_recv().is_err(),
            "a foreign source must be ignored"
        );
        let page = Request::builder()
            .uri(format!("{VIEW_ORIGIN}/index.html"))
            .body(first.clone())
            .unwrap();
        channel.deliver(page);
        let again = Request::builder()
            .uri(format!("{VIEW_ORIGIN}/index.html"))
            .body(second)
            .unwrap();
        channel.deliver(again);
        assert_eq!(receiver.try_recv().unwrap(), first);
    }

    /// Mac QA 2026-12-04: the prelude's heartbeat reached the report channel
    /// before the page's report on WKWebView.
    #[test]
    fn the_preludes_own_messages_are_not_the_report() {
        let (sender, mut receiver) = tokio::sync::oneshot::channel();
        let channel = ReportSender::new(sender);
        let from_view = |body: String| {
            Request::builder()
                .uri(format!("{VIEW_ORIGIN}/index.html"))
                .body(body)
                .unwrap()
        };
        channel.deliver(from_view(r#"{"type":"heartbeat"}"#.to_owned()));
        channel.deliver(from_view(r#"{"type":"storage","op":"clear"}"#.to_owned()));
        channel.deliver(from_view("not json".to_owned()));
        assert!(
            receiver.try_recv().is_err(),
            "the prelude's messages are ignored"
        );
        let expected = report(|_| {});
        channel.deliver(from_view(expected.clone()));
        assert_eq!(receiver.try_recv().unwrap(), expected);
    }
}
