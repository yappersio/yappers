//! Mobile registrations are isolated by generation. A minimized app keeps
//! its archive, bridge and host until that specific generation closes.

use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicU64, Ordering},
};

use tauri::http::{Request, Response};

use super::{Bounds, HostState, ViewIpc, ViewRequest, push_unique, record};
use crate::webxdc::{archive, bridge, js};

/// Whether a view belongs to a session or the exclusive engine self-test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewKind {
    App,
    SelfTest,
}

/// A native view and its own callbacks.
struct NativeView {
    generation: u64,
    kind: ViewKind,
    instance: String,
    archive: Arc<archive::XdcArchive>,
    host: Arc<Mutex<HostState>>,
    ipc: Arc<ViewIpc>,
}

static VIEWS: Mutex<Vec<NativeView>> = Mutex::new(Vec::new());
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn views() -> MutexGuard<'static, Vec<NativeView>> {
    VIEWS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn register(request: ViewRequest, kind: ViewKind) -> Result<Registered, String> {
    let mut slot = views();
    if slot.iter().any(|view| {
        kind == ViewKind::SelfTest
            || view.kind == ViewKind::SelfTest
            || view.instance == request.instance
            || Arc::ptr_eq(&view.host, &request.host)
    }) {
        return Err("a mini app view is already open".to_owned());
    }
    let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    super::lock_host(&request.host).pending_events.clear();
    let registered = Registered {
        generation,
        script: js::with_frame_guard(&request.archive.injected_prelude()),
        url: request.view_url,
        bounds: request.bounds,
    };
    slot.push(NativeView {
        generation,
        kind,
        instance: request.instance,
        archive: request.archive,
        host: request.host,
        ipc: Arc::new(request.ipc),
    });
    Ok(registered)
}

/// What the native side builds a registered view with.
pub(super) struct Registered {
    pub(super) generation: u64,
    /// The prelude and the frame guard, injected into every frame before any
    /// app script.
    pub(super) script: String,
    pub(super) url: String,
    #[cfg_attr(
        not(mobile),
        allow(dead_code, reason = "only the native side places a view")
    )]
    pub(super) bounds: Bounds,
}

pub(super) fn forget(generation: u64) {
    views().retain(|view| view.generation != generation);
}

pub(super) fn current_of(kind: ViewKind) -> Option<(u64, String)> {
    views()
        .iter()
        .rev()
        .find(|view| view.kind == kind)
        .map(|view| (view.generation, view.instance.clone()))
}

pub(super) fn generation_of(instance: &str) -> Option<u64> {
    views()
        .iter()
        .find(|view| view.kind == ViewKind::App && view.instance == instance)
        .map(|view| view.generation)
}

pub(super) fn generation_for_host(host: &Arc<Mutex<HostState>>) -> Option<u64> {
    views()
        .iter()
        .find(|view| view.kind == ViewKind::App && Arc::ptr_eq(&view.host, host))
        .map(|view| view.generation)
}

/// The view's archive and host, while `generation` is still registered.
fn view_of(generation: u64) -> Option<(Arc<archive::XdcArchive>, Arc<Mutex<HostState>>)> {
    views()
        .iter()
        .find(|view| view.generation == generation)
        .map(|view| (Arc::clone(&view.archive), Arc::clone(&view.host)))
}

/// Answer one request of the view, framed for the native side: the app's
/// file, or `None` for a stale view or a URL outside the app's origin, which
/// the native side refuses with an empty response. The native side asks for
/// every request the engine makes, so each refusal is counted here.
pub(super) fn serve(generation: u64, method: &str, url: &str) -> Option<Vec<u8>> {
    let (archive, host) = view_of(generation)?;
    if url == "about:blank" || !crate::webxdc::is_xdc_url(url) {
        record(&host, |meta| {
            meta.blocked_loads = meta.blocked_loads.saturating_add(1);
        });
        return None;
    }
    let request = Request::builder()
        .method(method)
        .uri(url)
        .body(Vec::new())
        .ok()?;
    Some(encode_response(&archive::serve(&archive, request)))
}

/// One bridge message from the view's frame at `origin`. The native side
/// installs the bridge only for the app's origin; the bridge checks it again.
pub(super) fn message(generation: u64, origin: &str, body: String) {
    let ipc = ipc_of(generation);
    let Some(ipc) = ipc else {
        return;
    };
    let Ok(request) = Request::builder().uri(origin).body(body) else {
        return;
    };
    match ipc.as_ref() {
        ViewIpc::App(scope) => bridge::handle(scope, request),
        ViewIpc::SelfTest(report) => report.deliver(request),
    }
}

fn ipc_of(generation: u64) -> Option<Arc<ViewIpc>> {
    views()
        .iter()
        .find(|view| view.generation == generation)
        .map(|view| Arc::clone(&view.ipc))
}

/// The view can die before install_meta replaces the previous bridge, or during
/// the engine check, which has no watchdog. Notify the generation's own receiver.
fn renderer_gone(generation: u64) {
    match ipc_of(generation).as_deref() {
        Some(ViewIpc::App(scope)) => super::lock_bridge(&scope.bridge).renderer_gone = true,
        Some(ViewIpc::SelfTest(report)) => report.cancel(),
        None => {}
    }
}

/// No Rust unwind may cross a JNI entry point. Refuse the callback and stop
/// only its view. The panic hook has already recorded the failure.
#[cfg(any(target_os = "android", test))]
pub(super) fn guarded<T>(view: i64, refused: T, work: impl FnOnce(u64) -> T) -> T {
    let Ok(generation) = u64::try_from(view) else {
        return refused;
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(generation))) {
        Ok(result) => result,
        Err(_) => {
            renderer_gone(generation);
            refused
        }
    }
}

/// Whether a frame may navigate to `url`; a refusal is recorded. A stale view
/// may navigate nowhere.
pub(super) fn navigable(generation: u64, url: String) -> bool {
    let Some((archive, host)) = view_of(generation) else {
        return false;
    };
    let allowed = archive::navigable(&archive, &url);
    if !allowed {
        record(&host, move |meta| {
            push_unique(&mut meta.refused_navigations, url);
        });
    }
    allowed
}

/// One thing the native side refused or saw, for the host status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    NewWindow,
    Download,
    PageStarted,
    PageFinished,
    /// The view's renderer crashed or the system took it.
    RendererGone,
}

impl Event {
    /// The native sides' codes (`WebxdcRunnerPlugin.kt`, `IOSWebxdcRunner.swift`).
    pub(super) fn from_code(code: i32) -> Option<Self> {
        match code {
            1 => Some(Self::NewWindow),
            2 => Some(Self::Download),
            3 => Some(Self::PageStarted),
            4 => Some(Self::PageFinished),
            5 => Some(Self::RendererGone),
            _ => None,
        }
    }
}

/// Record one native event for the view of `generation`.
pub(super) fn event(generation: u64, event: Event, url: String) {
    let Some((_, host)) = view_of(generation) else {
        return;
    };
    if event == Event::RendererGone {
        renderer_gone(generation);
        return;
    }
    record(&host, move |meta| match event {
        Event::NewWindow => push_unique(&mut meta.refused_new_windows, url),
        Event::Download => push_unique(&mut meta.refused_downloads, url),
        Event::PageStarted => push_unique(&mut meta.page_loads, format!("started:{url}")),
        Event::PageFinished => push_unique(&mut meta.page_loads, format!("finished:{url}")),
        Event::RendererGone => {}
    });
}

/// One response as the native side reads it: the status line, one
/// `name: value` line per header, an empty line, then the body. Header values
/// are the host's own and never hold a line break.
fn encode_response(response: &Response<Vec<u8>>) -> Vec<u8> {
    let mut head = format!("{}\n", response.status().as_u16());
    for (name, value) in response.headers() {
        if let Ok(value) = value.to_str() {
            head.push_str(name.as_str());
            head.push_str(": ");
            head.push_str(value);
            head.push('\n');
        }
    }
    head.push('\n');
    let mut encoded = head.into_bytes();
    encoded.extend_from_slice(response.body());
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webxdc::archive::XdcArchive;

    /// The registry is process-wide: the tests that use it take turns.
    static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    const ORIGIN: &str = "http://xdc.localhost";

    fn request(
        host: &Arc<Mutex<HostState>>,
    ) -> (ViewRequest, tokio::sync::oneshot::Receiver<String>) {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let request = ViewRequest {
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            instance: "instance-1".to_owned(),
            view_url: format!("{ORIGIN}/index.html"),
            archive: Arc::new(XdcArchive::self_test("<p>self test</p>")),
            host: Arc::clone(host),
            ipc: ViewIpc::SelfTest(super::super::self_test::ReportSender::new(sender)),
        };
        (request, receiver)
    }

    fn head_and_body(encoded: &[u8]) -> (String, Vec<u8>) {
        let split = encoded
            .windows(2)
            .position(|pair| pair == b"\n\n")
            .expect("the head ends with an empty line");
        (
            String::from_utf8(encoded[..split].to_vec()).unwrap(),
            encoded[split + 2..].to_vec(),
        )
    }

    #[test]
    fn a_response_is_framed_as_status_headers_then_body() {
        let response = archive::response(
            tauri::http::StatusCode::OK,
            "text/plain; charset=utf-8",
            b"hi\n\nthere".to_vec(),
        );
        let (head, body) = head_and_body(&encode_response(&response));
        assert_eq!(head.lines().next(), Some("200"));
        assert!(head.contains("content-type: text/plain; charset=utf-8"));
        assert!(head.contains("content-security-policy: "));
        assert_eq!(body, b"hi\n\nthere");
    }

    #[test]
    fn the_event_codes_are_the_native_sides() {
        assert_eq!(Event::from_code(1), Some(Event::NewWindow));
        assert_eq!(Event::from_code(2), Some(Event::Download));
        assert_eq!(Event::from_code(3), Some(Event::PageStarted));
        assert_eq!(Event::from_code(4), Some(Event::PageFinished));
        assert_eq!(Event::from_code(0), None);
        assert_eq!(Event::from_code(5), Some(Event::RendererGone));
        assert_eq!(Event::from_code(6), None);
    }

    #[tokio::test]
    async fn two_app_views_keep_distinct_callbacks_and_close_independently() {
        let _serial = SERIAL.lock().await;
        let a = Arc::new(Mutex::new(HostState::default()));
        let b = Arc::new(Mutex::new(HostState::default()));
        let (first, mut first_rx) = request(&a);
        let (mut second, mut second_rx) = request(&b);
        second.instance = "instance-2".to_owned();
        let one = register(first, ViewKind::App).unwrap().generation;
        let two = register(second, ViewKind::App).unwrap().generation;
        assert_eq!(generation_for_host(&a), Some(one));
        assert_eq!(generation_of("instance-2"), Some(two));
        assert!(register(request_again(&b), ViewKind::App).is_err());
        message(one, ORIGIN, r#"{"type":"self-test","id":1}"#.to_owned());
        assert_eq!(
            first_rx.try_recv().unwrap(),
            r#"{"type":"self-test","id":1}"#
        );
        assert!(second_rx.try_recv().is_err());
        forget(one);
        assert_eq!(generation_of("instance-1"), None);
        message(two, ORIGIN, r#"{"type":"self-test","id":2}"#.to_owned());
        assert_eq!(
            second_rx.try_recv().unwrap(),
            r#"{"type":"self-test","id":2}"#
        );
        forget(two);
    }

    #[tokio::test]
    async fn only_the_current_view_is_served_and_only_its_own_origin() {
        let _serial = SERIAL.lock().await;
        let host = Arc::new(Mutex::new(HostState::default()));
        let (request, _receiver) = request(&host);
        let registered = register(request, ViewKind::SelfTest).unwrap();
        assert_eq!(registered.url, format!("{ORIGIN}/index.html"));
        assert!(registered.script.contains("RTCPeerConnection"));
        assert!(
            registered.script.contains("webxdcFrameGuard"),
            "the frame guard reaches every frame's initial document"
        );
        let generation = registered.generation;

        let (head, body) =
            head_and_body(&serve(generation, "GET", &format!("{ORIGIN}/index.html")).unwrap());
        assert_eq!(head.lines().next(), Some("200"));
        let page = String::from_utf8(body).unwrap();
        assert!(page.contains("self test"));
        assert!(
            page.contains("RTCPeerConnection"),
            "the prelude is at the top of the page"
        );
        let (missing, _) =
            head_and_body(&serve(generation, "GET", &format!("{ORIGIN}/nope.js")).unwrap());
        assert_eq!(missing.lines().next(), Some("404"));

        for outside in [
            "https://example.com/",
            "http://127.0.0.1:9/x",
            "about:blank",
            "file:///etc/hosts",
        ] {
            assert!(
                serve(generation, "GET", outside).is_none(),
                "{outside} must be refused"
            );
        }
        assert!(
            serve(generation + 1, "GET", &format!("{ORIGIN}/index.html")).is_none(),
            "another generation is stale"
        );
        assert!(
            register(request_again(&host), ViewKind::App).is_err(),
            "the engine self-test runs alone"
        );

        forget(generation);
        assert!(
            serve(generation, "GET", &format!("{ORIGIN}/index.html")).is_none(),
            "a forgotten view serves nothing"
        );
        assert!(current_of(ViewKind::SelfTest).is_none());
    }

    /// A Yapp that keeps all it may still opens: the injected script fits one Android
    /// transaction (`YappIpc.INLINE_SCRIPT_CHARS`) whatever the map holds, and the page is served
    /// with the whole map before its own scripts.
    #[tokio::test]
    async fn a_full_storage_map_travels_with_the_page_and_not_with_the_script() {
        const INLINE_SCRIPT_CHARS: usize = 128 * 1024;
        let _serial = SERIAL.lock().await;
        let host = Arc::new(Mutex::new(HostState::default()));
        let (mut request, _receiver) = request(&host);
        let mut archive = XdcArchive::self_test("<script>app()</script>");
        archive.set_local(
            (0..40)
                .map(|index| (format!("key-{index}"), "<\"\u{1}".repeat(21_845)))
                .collect(),
        );
        request.archive = Arc::new(archive);
        let registered = register(request, ViewKind::SelfTest).unwrap();
        assert!(registered.script.encode_utf16().count() < INLINE_SCRIPT_CHARS);
        assert!(!registered.script.contains("key-39"));
        let (_, body) = head_and_body(
            &serve(
                registered.generation,
                "GET",
                &format!("{ORIGIN}/index.html"),
            )
            .unwrap(),
        );
        let page = String::from_utf8(body).unwrap();
        assert!(page.find("key-39").unwrap() < page.find("app()").unwrap());
        forget(registered.generation);
    }

    fn request_again(host: &Arc<Mutex<HostState>>) -> ViewRequest {
        request(host).0
    }

    #[tokio::test]
    async fn renderer_loss_cancels_only_the_matching_engine_check() {
        let _serial = SERIAL.lock().await;
        let (request, mut receiver) = request(&Arc::default());
        let generation = register(request, ViewKind::SelfTest).unwrap().generation;
        event(generation + 1, Event::RendererGone, String::new());
        assert_eq!(
            receiver.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        );
        event(generation, Event::RendererGone, String::new());
        assert_eq!(
            receiver.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
        forget(generation);
    }

    #[tokio::test]
    async fn a_panicking_native_callback_refuses_and_ends_the_check() {
        let _serial = SERIAL.lock().await;
        let (request, mut receiver) = request(&Arc::default());
        let generation = register(request, ViewKind::SelfTest).unwrap().generation;
        assert!(!guarded(-1, false, |_| true));
        assert!(!guarded(generation as i64, false, |_| panic!("probe")));
        assert_eq!(
            receiver.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
        forget(generation);
    }

    #[tokio::test]
    async fn a_message_reaches_only_the_current_view() {
        let _serial = SERIAL.lock().await;
        let host = Arc::new(Mutex::new(HostState::default()));
        let (request, mut receiver) = request(&host);
        let generation = register(request, ViewKind::SelfTest).unwrap().generation;
        message(generation + 1, ORIGIN, r#"{"type":"self-test"}"#.to_owned());
        message(
            generation,
            "https://example.com",
            r#"{"type":"self-test"}"#.to_owned(),
        );
        assert!(
            receiver.try_recv().is_err(),
            "a stale view or a foreign origin is dropped"
        );
        // The prelude's heartbeat comes first on every engine; it is not the report.
        message(generation, ORIGIN, r#"{"type":"heartbeat"}"#.to_owned());
        assert!(
            receiver.try_recv().is_err(),
            "the heartbeat is not the report"
        );
        let report = r#"{"type":"self-test","frames":{}}"#;
        message(generation, ORIGIN, report.to_owned());
        assert_eq!(receiver.try_recv().unwrap(), report);
        forget(generation);
    }

    #[tokio::test]
    async fn a_refused_navigation_and_native_events_are_recorded() {
        let _serial = SERIAL.lock().await;
        let host = Arc::new(Mutex::new(HostState::default()));
        let (request, _receiver) = request(&host);
        let generation = register(request, ViewKind::App).unwrap().generation;
        assert_eq!(
            current_of(ViewKind::App).map(|(_, instance)| instance),
            Some("instance-1".to_owned())
        );
        assert!(navigable(generation, format!("{ORIGIN}/index.html")));
        assert!(!navigable(generation, "https://example.com/".to_owned()));
        assert!(
            !navigable(generation + 1, format!("{ORIGIN}/index.html")),
            "a stale view navigates nowhere"
        );
        event(
            generation,
            Event::NewWindow,
            format!("{ORIGIN}/window-open"),
        );
        event(generation, Event::Download, format!("{ORIGIN}/file.bin"));
        assert!(serve(generation, "GET", "https://example.com/beacon").is_none());
        assert!(serve(generation, "POST", "http://192.0.2.1/x").is_none());
        event(
            generation,
            Event::PageFinished,
            format!("{ORIGIN}/index.html"),
        );
        assert!(serve(generation + 1, "GET", "https://stale.example/").is_none());
        event(
            generation + 1,
            Event::NewWindow,
            "https://stale.example/".to_owned(),
        );
        forget(generation);

        // No metadata exists in this test, so the records wait as pending events.
        let (meta, _directory) = super::super::tests::test_open_meta();
        let slot = super::super::RunnerSlot {
            host,
            ..Default::default()
        };
        super::super::install_meta(&slot.host, Arc::default(), meta);
        let status = slot.status();
        assert_eq!(
            status.refused_navigations,
            vec!["https://example.com/".to_owned()]
        );
        assert_eq!(
            status.refused_new_windows,
            vec![format!("{ORIGIN}/window-open")]
        );
        assert_eq!(status.refused_downloads, vec![format!("{ORIGIN}/file.bin")]);
        assert_eq!(
            status.blocked_loads, 2,
            "only the current view's refusals count"
        );
        assert_eq!(
            status.page_loads,
            vec![format!("finished:{ORIGIN}/index.html")]
        );
    }
}
