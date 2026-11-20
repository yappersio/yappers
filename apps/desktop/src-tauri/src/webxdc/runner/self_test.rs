//! The engine self-test: before the first app opens in a process, a throwaway
//! view of exactly the app configuration loads a built-in page that checks,
//! from its main frame, a src-less iframe and an `about:blank` iframe, that
//! WebRTC and camera/microphone capture are absent or throw, and that the
//! prelude's resource-hint block is live in that realm. Any usable one,
//! a missing frame, a malformed report or a timeout closes the feature for
//! the rest of the process (`webxdc_unavailable`).

use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::Deserialize;
use tauri::AppHandle;
use wry::{
    Rect,
    dpi::{LogicalPosition, LogicalSize},
    http::Request,
};

use super::{HostState, OpenView, ProxyTrap, VIEW_ORIGIN, ViewIpc, ViewRequest};
use crate::webxdc::archive::XdcArchive;

/// The page the throwaway view loads. It is served by the same `xdc` handler,
/// so it gets the same prelude, headers and engine block as any app.
const PAGE: &str = include_str!("self_test.html");

/// The three realms the page checks, and the five capabilities in each.
/// `resourceHints` is `absent` when a hint set from script was dropped.
const FRAMES: [&str; 3] = ["main", "srcless", "blank"];
const CAPABILITIES: [&str; 5] = [
    "RTCPeerConnection",
    "webkitRTCPeerConnection",
    "RTCDataChannel",
    "getUserMedia",
    "resourceHints",
];

/// How long the page may take to report before the test fails closed.
const REPORT_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) const FAILED_REASON: &str = "Mini apps are off until Yappers restarts: the web view's built-in check found WebRTC, \
     camera/microphone access or network hints reachable (or could not finish), so no app may open.";

/// The process-wide verdict: set once, by the first open.
static VERDICT: tokio::sync::OnceCell<Result<(), String>> = tokio::sync::OnceCell::const_new();

thread_local! {
    static SELF_TEST_VIEW: RefCell<Option<OpenView>> = const { RefCell::new(None) };
}

/// Whether the self-test ran in this process and failed.
pub(super) fn failed() -> bool {
    passed() == Some(false)
}

/// The verdict once the self-test ran: `Some(true)` passed.
pub(super) fn passed() -> Option<bool> {
    VERDICT.get().map(Result::is_ok)
}

/// Run the self-test once per process and answer its verdict.
pub(super) async fn ensure(app: &AppHandle) -> Result<(), String> {
    VERDICT
        .get_or_init(|| async {
            let verdict = run(app).await;
            match &verdict {
                Ok(()) => tracing::info!("the mini app engine self-test passed"),
                Err(reason) => tracing::warn!(
                    %reason,
                    "the mini app engine self-test failed; mini apps stay off for this process"
                ),
            }
            verdict
        })
        .await
        .clone()
}

/// The one-shot channel the self-test page reports through.
#[derive(Clone)]
pub(super) struct ReportSender(Arc<Mutex<Option<tokio::sync::oneshot::Sender<String>>>>);

impl ReportSender {
    /// Take the first report from the self-test document; later messages and
    /// messages from any other source are ignored.
    pub(super) fn deliver(&self, request: Request<String>) {
        if !crate::webxdc::is_xdc_url(&request.uri().to_string()) {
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

async fn run(app: &AppHandle) -> Result<(), String> {
    let data_dir = super::view_data_directory(app);
    std::fs::create_dir_all(&data_dir)
        .map_err(|error| format!("the self-test data directory could not be created: {error}"))?;
    let result = run_in(app, data_dir.clone()).await;
    // Close the throwaway view whatever happened, then drop its profile.
    let _ = super::on_ui_thread(app, || {
        SELF_TEST_VIEW.with(|slot| {
            slot.borrow_mut().take();
            Ok(())
        })
    })
    .await;
    if !super::remove_data_directory(&data_dir).await {
        tracing::warn!("the mini app self-test data directory could not be removed");
    }
    result
}

async fn run_in(app: &AppHandle, data_dir: std::path::PathBuf) -> Result<(), String> {
    let proxy = ProxyTrap::bind()
        .map_err(|error| format!("the self-test proxy port could not be reserved: {error}"))?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let request = ViewRequest {
        // One logical pixel in the corner: the view must be live for every
        // engine to load it, and nothing readable is drawn.
        bounds: Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(1.0, 1.0).into(),
        },
        instance: String::new(),
        data_dir,
        view_url: format!("{VIEW_ORIGIN}/index.html"),
        archive: Arc::new(XdcArchive::self_test(PAGE)),
        host: Arc::new(Mutex::new(HostState::default())),
        ipc: ViewIpc::SelfTest(ReportSender(Arc::new(Mutex::new(Some(sender))))),
        proxy,
    };
    let ui_app = app.clone();
    super::on_ui_thread(app, move || {
        SELF_TEST_VIEW.with(|slot| {
            let open = super::platform::build(&ui_app, request)?;
            *slot.borrow_mut() = Some(open);
            Ok(())
        })
    })
    .await?;
    let report = tokio::time::timeout(REPORT_TIMEOUT, receiver)
        .await
        .map_err(|_| "the self-test page did not report in time".to_owned())?
        .map_err(|_| "the self-test view closed before it reported".to_owned())?;
    verdict(&report)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    #[serde(rename = "type")]
    kind: String,
    frames: BTreeMap<String, BTreeMap<String, String>>,
}

/// Decide from the page's report: every frame present, every capability
/// `absent` or `throws`. Anything else names what was reachable.
fn verdict(report: &str) -> Result<(), String> {
    let report: Report = serde_json::from_str(report)
        .map_err(|error| format!("the self-test report is malformed: {error}"))?;
    if report.kind != "self-test" {
        return Err("the self-test report has the wrong type".to_owned());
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
        Err(format!(
            "reachable in the app view: {}",
            reachable.join(", ")
        ))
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
            "frames": { "main": frame.clone(), "srcless": frame.clone(), "blank": frame },
        });
        edit(&mut value);
        value.to_string()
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
        assert!(missing_frame.contains("srcless: frame missing"));
        let missing_capability = verdict(&report(|value| {
            value["frames"]["main"]
                .as_object_mut()
                .unwrap()
                .remove("RTCDataChannel");
        }))
        .unwrap_err();
        assert!(missing_capability.contains("main.RTCDataChannel not reported"));
    }

    #[test]
    fn a_malformed_or_foreign_report_fails_closed() {
        assert!(verdict("").is_err());
        assert!(verdict("null").is_err());
        assert!(verdict(&report(|value| value["type"] = "heartbeat".into())).is_err());
        assert!(verdict(&report(|value| value["extra"] = true.into())).is_err());
    }

    #[test]
    fn the_page_checks_every_frame_and_capability_it_reports() {
        for name in FRAMES.iter().chain(CAPABILITIES.iter()) {
            assert!(PAGE.contains(name), "the self-test page must cover {name}");
        }
        assert!(PAGE.contains("about:blank"));
        assert!(PAGE.contains("window.ipc.postMessage"));
    }

    #[test]
    fn only_the_first_report_from_the_view_counts() {
        let (sender, mut receiver) = tokio::sync::oneshot::channel();
        let report = ReportSender(Arc::new(Mutex::new(Some(sender))));
        let foreign = Request::builder()
            .uri("https://example.com/")
            .body("foreign".to_owned())
            .unwrap();
        report.deliver(foreign);
        assert!(
            receiver.try_recv().is_err(),
            "a foreign source must be ignored"
        );
        let page = Request::builder()
            .uri(format!("{VIEW_ORIGIN}/index.html"))
            .body("first".to_owned())
            .unwrap();
        report.deliver(page);
        let again = Request::builder()
            .uri(format!("{VIEW_ORIGIN}/index.html"))
            .body("second".to_owned())
            .unwrap();
        report.deliver(again);
        assert_eq!(receiver.try_recv().unwrap(), "first");
    }
}
