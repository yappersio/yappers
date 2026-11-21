//! The main webview never shows a page that is not the app's own.
//!
//! Tauri hands IPC to an external page loaded in a Tauri webview (see `link_video_window.rs`), so a
//! remote page in the main window could call every command. Every navigation goes through
//! [`NavigationPolicy::decide`]:
//!
//! - the app's own origin (the bundled page, and the dev server in a dev build) loads;
//! - the embed players' origins (exactly the CSP `frame-src` list, read from the same config, so
//!   the two never drift) load only where the platform may be asking about a frame;
//! - anything else is refused. A top-level `http(s)` navigation goes to the page instead, which
//!   offers it through the confirmed link opener (`RefusedNavigationOwner.tsx`).
//!
//! What the platform tells the handler differs: WebView2 asks only about the top-level frame
//! (`NavigationStarting`), while WKWebView, WebKitGTK and Android's WebView also ask about frames
//! and give no way to tell the two apart, so there the embed origins must stay allowed.

use tauri::{Emitter, Runtime, Url, Webview, plugin::TauriPlugin};

/// The event the page hears for a refused top-level web address, with the address as payload.
pub(crate) const REFUSED_NAVIGATION_EVENT: &str = "navigation-refused";

/// Which frame a navigation is for, as far as the platform tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    /// Only the top-level frame reaches the handler (WebView2).
    Top,
    /// The handler hears frames too and cannot tell which this is.
    Unknown,
}

/// What happens to one navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Allow,
    Refuse,
    /// Refused here; the page offers the address in the system browser.
    OfferOutside,
}

/// The origins a navigation may reach.
#[derive(Clone, Debug)]
pub(crate) struct NavigationPolicy {
    app_origins: Vec<String>,
    frame_origins: Vec<String>,
}

/// The app's own origins on every platform: `tauri://localhost` (macOS, iOS, Linux) and
/// `http(s)://tauri.localhost` (Windows, Android).
const APP_ORIGINS: [&str; 3] = [
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

impl NavigationPolicy {
    /// The policy for `frame_src` (the CSP's `frame-src` sources) and, in a dev build, the dev
    /// server at `dev_url`.
    pub(crate) fn new(frame_src: &[String], dev_url: Option<&Url>) -> Self {
        let mut app_origins: Vec<String> = APP_ORIGINS.iter().map(|o| (*o).to_owned()).collect();
        if let Some(origin) = dev_url.and_then(origin_of) {
            app_origins.push(origin);
        }
        let frame_origins = frame_src
            .iter()
            .filter_map(|source| Url::parse(source).ok())
            .filter(|url| url.scheme() == "https")
            .filter_map(|url| origin_of(&url))
            .collect();
        Self {
            app_origins,
            frame_origins,
        }
    }

    /// The decision for a navigation to `url` in a frame the platform describes as `frame`.
    pub(crate) fn decide(&self, url: &Url, frame: Frame) -> Decision {
        if let Some(origin) = origin_of(url)
            && self.app_origins.contains(&origin)
        {
            return Decision::Allow;
        }
        if frame == Frame::Unknown && self.is_frame_target(url) {
            return Decision::Allow;
        }
        match (frame, url.scheme()) {
            (Frame::Top, "http" | "https") => Decision::OfferOutside,
            _ => Decision::Refuse,
        }
    }

    fn is_frame_target(&self, url: &Url) -> bool {
        // An embed player creates blank frames of its own.
        if url.scheme() == "about" {
            return matches!(url.path(), "blank" | "srcdoc");
        }
        origin_of(url).is_some_and(|origin| self.frame_origins.contains(&origin))
    }
}

/// `scheme://host[:port]` of `url`, lower case; `None` without a host. A user name or password
/// never counts as part of an origin, so it cannot pass for one.
fn origin_of(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    Some(match url.port() {
        Some(port) => format!("{}://{}:{port}", url.scheme(), host.to_ascii_lowercase()),
        None => format!("{}://{}", url.scheme(), host.to_ascii_lowercase()),
    })
}

/// The `frame-src` sources of a CSP policy text.
pub(crate) fn frame_src(policy: &str) -> Vec<String> {
    policy
        .split(';')
        .map(str::trim)
        .find_map(|directive| directive.strip_prefix("frame-src "))
        .map(|sources| sources.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// How this platform's handler sees frames.
const fn platform_frame() -> Frame {
    if cfg!(windows) {
        Frame::Top
    } else {
        Frame::Unknown
    }
}

/// Whether the guard decides for the Tauri webview labelled `label`: only the main app view.
/// The mini-app runner and its self-test are raw wry views on the `xdc` scheme with their own
/// navigation and popup refusal (`webxdc/runner`); Tauri's plugin hooks never see them, and any
/// other labelled webview keeps its own handler.
pub(crate) fn guards(label: &str) -> bool {
    label == crate::window_lifecycle::MAIN_WINDOW_LABEL
}

/// The guard as a plugin, scoped to the main app webview ([`guards`]).
pub(crate) fn plugin<R: Runtime>(policy: NavigationPolicy) -> TauriPlugin<R> {
    tauri::plugin::Builder::<R>::new("navigation-guard")
        .on_navigation(move |webview: &Webview<R>, url: &Url| {
            if !guards(webview.label()) {
                return true;
            }
            match policy.decide(url, platform_frame()) {
                Decision::Allow => true,
                Decision::Refuse => {
                    tracing::warn!(scheme = url.scheme(), "a navigation was refused");
                    false
                }
                Decision::OfferOutside => {
                    tracing::warn!("a top-level web navigation was refused and offered outside");
                    let _ =
                        webview.emit_to(webview.label(), REFUSED_NAVIGATION_EVENT, url.as_str());
                    false
                }
            }
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = include_str!("../tauri.conf.json");

    fn csp(key: &str) -> String {
        let config: serde_json::Value = serde_json::from_str(CONFIG).expect("config parses");
        config["app"]["security"][key]
            .as_str()
            .expect("a CSP string")
            .to_owned()
    }

    fn policy() -> NavigationPolicy {
        NavigationPolicy::new(&frame_src(&csp("csp")), None)
    }

    fn url(text: &str) -> Url {
        Url::parse(text).expect("a test URL")
    }

    #[test]
    fn the_guard_decides_only_for_the_main_app_webview() {
        assert!(guards(crate::window_lifecycle::MAIN_WINDOW_LABEL));
        for label in [
            "webxdc",
            "xdc",
            "webxdc-self-test",
            "link-video",
            "panic",
            "",
        ] {
            assert!(!guards(label), "{label}");
        }
        // The runner is not a Tauri webview at all: on desktop it is built with wry directly,
        // and on phones it is a native platform view.
        let desktop = include_str!("webxdc/runner/desktop.rs");
        assert!(desktop.contains("WebViewBuilder"));
        for source in [
            include_str!("webxdc/runner/mod.rs"),
            desktop,
            include_str!("webxdc/runner/mobile.rs"),
        ] {
            assert!(!source.contains("WebviewWindowBuilder"));
            assert!(!source.contains("tauri::WebviewBuilder"));
        }
    }

    #[test]
    fn the_app_origin_loads_in_any_frame() {
        let policy = policy();
        for page in [
            "tauri://localhost/",
            "tauri://localhost/index.html#/messages",
            "http://tauri.localhost/",
            "https://tauri.localhost/settings",
        ] {
            assert_eq!(
                policy.decide(&url(page), Frame::Top),
                Decision::Allow,
                "{page}"
            );
            assert_eq!(
                policy.decide(&url(page), Frame::Unknown),
                Decision::Allow,
                "{page}"
            );
        }
    }

    #[test]
    fn the_dev_server_loads_only_when_it_is_the_dev_url() {
        let dev = url("http://localhost:1420");
        let with_dev = NavigationPolicy::new(&[], Some(&dev));
        assert_eq!(
            with_dev.decide(&url("http://localhost:1420/x"), Frame::Top),
            Decision::Allow
        );
        assert_eq!(
            with_dev.decide(&url("http://localhost:1421/x"), Frame::Top),
            Decision::OfferOutside
        );
        assert_eq!(
            policy().decide(&url("http://localhost:1420/"), Frame::Top),
            Decision::OfferOutside,
            "a release build has no dev server"
        );
    }

    #[test]
    fn the_embed_origins_load_only_where_a_frame_may_be_asking() {
        let policy = policy();
        for player in [
            "https://www.youtube-nocookie.com/embed/abc?autoplay=1",
            "https://player.vimeo.com/video/1",
            "https://open.spotify.com/embed/track/1",
            "about:blank",
        ] {
            assert_eq!(
                policy.decide(&url(player), Frame::Unknown),
                Decision::Allow,
                "{player}"
            );
            assert_ne!(
                policy.decide(&url(player), Frame::Top),
                Decision::Allow,
                "{player}"
            );
        }
    }

    #[test]
    fn the_embed_origins_are_exactly_the_csp_frame_sources() {
        let sources = frame_src(&csp("csp"));
        assert!(
            sources.len() >= 8,
            "the frame-src list was read: {sources:?}"
        );
        assert_eq!(sources, frame_src(&csp("devCsp")));
        assert_eq!(policy().frame_origins, sources);
    }

    #[test]
    fn everything_else_is_refused_and_a_top_level_web_address_offered_outside() {
        let policy = policy();
        for (address, top) in [
            ("https://evil.example/", Decision::OfferOutside),
            ("http://evil.example/", Decision::OfferOutside),
            (
                "https://www.youtube.com/watch?v=abc",
                Decision::OfferOutside,
            ),
            (
                "https://tauri.localhost.evil.example/",
                Decision::OfferOutside,
            ),
            ("https://user@tauri.localhost/", Decision::OfferOutside),
            ("tauri://evil/", Decision::Refuse),
            ("file:///C:/Windows/win.ini", Decision::Refuse),
            ("javascript:alert(1)", Decision::Refuse),
            ("data:text/html,<script>1</script>", Decision::Refuse),
            ("blob:http://tauri.localhost/0000", Decision::Refuse),
            ("about:blank", Decision::Refuse),
            ("asset://localhost/C:/x", Decision::Refuse),
        ] {
            assert_eq!(policy.decide(&url(address), Frame::Top), top, "{address}");
            if !matches!(address, "about:blank") {
                assert_eq!(
                    policy.decide(&url(address), Frame::Unknown),
                    Decision::Refuse,
                    "{address}"
                );
            }
        }
    }
}
