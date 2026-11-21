//! The WKWebView child runner (macOS 14 and newer): a non-persistent data
//! store, the closed host-owned proxy, a compiled block-all content rule list
//! that lets only `xdc:` through, and WebRTC plus media capture turned off in
//! the view's own `WKPreferences`, all before the app document loads.
//!
//! The WebRTC switch is private WebKit API (`_setPeerConnectionEnabled:`):
//! WKWebView has no public one, and ICE is UDP that neither the content rule
//! list nor the HTTP proxy sees. The macOS build is distributed directly
//! (Developer ID, notarized), never through the Mac App Store, so a private
//! preference is acceptable here. A Mac App Store build would be rejected for
//! it and must replace this switch (or keep mini apps off) first; see
//! `docs/operations/webxdc-probe.md`. If the running WebKit does not answer
//! the selector, the view is refused, and the engine self-test independently
//! refuses the feature if WebRTC is still reachable in any frame.
//!
//! DNS prefetching and every WebKit feature named for a link hint
//! (preconnect, prefetch, preload, prerender) are turned off the same way:
//! WebKit's network process opens a preconnect socket past both the proxy and
//! the content rule list (Mac check, 2026-11-20). The DNS switch is required
//! and read back; each hint feature this WebKit lists is turned off and read
//! back. The served-page rewrite and the prelude block hints independently,
//! and the self-test refuses the feature if the prelude's block is not live.
//! macOS 13 and older lack the closed-port proxy, so the feature is off there.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use block2::RcBlock;
use objc2::{
    ClassType, MainThreadMarker, Message, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol},
    sel,
};
use objc2_foundation::{NSArray, NSError, NSProcessInfo, NSString, NSURL, NSURLRequest};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKPreferences, WKUserContentController,
};
use tauri::{AppHandle, Manager};
use wry::{ProxyConfig, ProxyEndpoint, WebContext, WebViewExtMacOS, WryWebView};

use super::{Availability, OpenView, RULES_FAILED, RULES_INSTALLED, RULES_PENDING, ViewRequest};

pub(super) const NETWORK_BLOCK: &str = "wkwebview: block-all WKContentRuleList except xdc:, a closed \
     host-owned loopback proxy, a non-persistent data store, and WebRTC, media capture, DNS prefetch and link hints off in \
     WKPreferences";

const MACOS_14_REQUIRED: &str = "Mini apps need macOS 14 or newer: only there can the host point the app's web view at a closed \
     loopback proxy that the app cannot replace.";

pub(super) fn availability() -> Availability {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    if super::macos_supports_proxy(version.majorVersion) {
        Availability::yes()
    } else {
        Availability::no(MACOS_14_REQUIRED)
    }
}

pub(super) fn build(app: &AppHandle, request: ViewRequest) -> Result<OpenView, String> {
    if !availability().available {
        return Err(MACOS_14_REQUIRED.to_owned());
    }
    let ViewRequest {
        bounds,
        instance,
        data_dir,
        view_url,
        archive,
        host,
        ipc,
        proxy,
    } = request;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "the main window is unavailable".to_owned())?;
    let mut context = WebContext::new(Some(data_dir.clone()));
    let builder = super::webview_builder(bounds, &host, ipc, &archive, &mut context)
        .with_url("about:blank")
        .with_proxy_config(ProxyConfig::Http(ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: proxy.port.to_string(),
        }));
    let view = builder
        .build_as_child(&window)
        .map_err(|error| format!("the mini app view could not be built: {error}"))?;
    let webview = view.webview();
    // The view shows only about:blank until the rule list loads the app, so
    // the preferences are in place before the app's first document exists.
    disable_webrtc_and_capture(&webview)?;
    disable_resource_hints(&webview)?;
    let content_rules = Arc::new(AtomicU8::new(RULES_PENDING));
    install_content_rules(
        &view.manager(),
        &webview,
        &view_url,
        Arc::clone(&content_rules),
    );
    let native_visible = !hidden(&webview);
    Ok(OpenView {
        view,
        _context: context,
        instance,
        data_dir,
        _proxy: proxy,
        native_visible,
        in_private: Some(!persistent_data_store(&webview)),
        content_rules: Some(content_rules),
    })
}

/// Turn WebRTC off in this view's `WKPreferences` and read the switch back;
/// turn media device enumeration and capture off where this WebKit has the
/// switch. PRIVATE WebKit API, acceptable only because the Mac build is not
/// a Mac App Store build (see the module comment). A WebKit without the
/// peer-connection selector refuses the view rather than run unblocked.
fn disable_webrtc_and_capture(webview: &WryWebView) -> Result<(), String> {
    // SAFETY: read on the main thread during the build, while the view lives;
    // the configuration copy shares the view's live preferences object.
    let preferences = unsafe { webview.configuration().preferences() };
    if !preferences.respondsToSelector(sel!(_setPeerConnectionEnabled:))
        || !preferences.respondsToSelector(sel!(_peerConnectionEnabled))
    {
        return Err("this WebKit has no WebRTC switch; the mini app view is refused".to_owned());
    }
    // SAFETY: both selectors were checked above; they take and return a BOOL.
    let still_enabled: bool = unsafe {
        let _: () = msg_send![&*preferences, _setPeerConnectionEnabled: false];
        msg_send![&*preferences, _peerConnectionEnabled]
    };
    if still_enabled {
        return Err("WebKit kept WebRTC on; the mini app view is refused".to_owned());
    }
    if preferences.respondsToSelector(sel!(_setMediaDevicesEnabled:)) {
        // SAFETY: checked above; the setter takes a BOOL.
        let _: () = unsafe { msg_send![&*preferences, _setMediaDevicesEnabled: false] };
    } else {
        tracing::warn!(
            "this WebKit has no media devices switch; the prelude and self-test cover it"
        );
    }
    if preferences.respondsToSelector(sel!(_setMediaStreamEnabled:)) {
        // SAFETY: checked above; the setter takes a BOOL.
        let _: () = unsafe { msg_send![&*preferences, _setMediaStreamEnabled: false] };
    }
    Ok(())
}

/// Turn DNS prefetching and the link-hint features off in this view's
/// `WKPreferences`. PRIVATE WebKit API, acceptable only because the Mac build
/// is not a Mac App Store build (see the module comment). A WebKit without
/// the DNS switch, or one that keeps any switch on, refuses the view.
fn disable_resource_hints(webview: &WryWebView) -> Result<(), String> {
    // SAFETY: read on the main thread during the build, while the view lives;
    // the configuration copy shares the view's live preferences object.
    let preferences = unsafe { webview.configuration().preferences() };
    if !preferences.respondsToSelector(sel!(_setDNSPrefetchingEnabled:)) {
        return Err(
            "this WebKit has no DNS prefetch switch; the mini app view is refused".to_owned(),
        );
    }
    // SAFETY: checked above; the setter takes a BOOL.
    let _: () = unsafe { msg_send![&*preferences, _setDNSPrefetchingEnabled: false] };
    if preferences.respondsToSelector(sel!(_dnsPrefetchingEnabled)) {
        // SAFETY: checked above; the getter returns a BOOL.
        let still_enabled: bool = unsafe { msg_send![&*preferences, _dnsPrefetchingEnabled] };
        if still_enabled {
            return Err("WebKit kept DNS prefetch on; the mini app view is refused".to_owned());
        }
    }
    let turned_off = disable_hint_features(&preferences)?;
    if turned_off.is_empty() {
        tracing::warn!(
            "this WebKit lists no link hint feature; the served-page rewrite and the prelude cover hints"
        );
    } else {
        tracing::info!(features = %turned_off.join(","), "WebKit link hint features turned off");
    }
    Ok(())
}

/// Turn off, and read back, every feature of `+[WKPreferences _features]`
/// (macOS 14 and newer) whose key names a link hint. Answers the keys it
/// turned off; an empty list when this WebKit has no such feature list.
fn disable_hint_features(preferences: &WKPreferences) -> Result<Vec<String>, String> {
    let class = WKPreferences::class();
    if !class.metaclass().responds_to(sel!(_features))
        || !preferences.respondsToSelector(sel!(_setEnabled:forFeature:))
        || !preferences.respondsToSelector(sel!(_isEnabledForFeature:))
    {
        return Ok(Vec::new());
    }
    // SAFETY: the class answers `_features` (checked above) with an NSArray
    // of `_WKFeature` objects, or nil.
    let features: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![class, _features] };
    let Some(features) = features else {
        return Ok(Vec::new());
    };
    let mut turned_off = Vec::new();
    for index in 0..features.count() {
        let feature = features.objectAtIndex(index);
        // SAFETY: `respondsToSelector:` is NSObject's and takes a selector.
        let has_key: bool = unsafe { msg_send![&*feature, respondsToSelector: sel!(key)] };
        if !has_key {
            continue;
        }
        // SAFETY: checked above; `key` returns an NSString or nil.
        let key: Option<Retained<NSString>> = unsafe { msg_send![&*feature, key] };
        let Some(key) = key.map(|key| key.to_string()) else {
            continue;
        };
        if !names_link_hint(&key) {
            continue;
        }
        // SAFETY: both selectors were checked above; they take a `_WKFeature`
        // from the class's own list, and a BOOL in or out.
        let still_enabled: bool = unsafe {
            let _: () = msg_send![preferences, _setEnabled: false, forFeature: &*feature];
            msg_send![preferences, _isEnabledForFeature: &*feature]
        };
        if still_enabled {
            return Err(format!(
                "WebKit kept the {key} feature on; the mini app view is refused"
            ));
        }
        turned_off.push(key);
    }
    Ok(turned_off)
}

/// Whether a WebKit feature key names a resource hint switch.
fn names_link_hint(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["preconnect", "prefetch", "preload", "prerender"]
        .iter()
        .any(|hint| key.contains(hint))
}

pub(super) fn native_visible(view: &wry::WebView) -> Option<bool> {
    Some(!hidden(&view.webview()))
}

fn hidden(view: &WryWebView) -> bool {
    // SAFETY: `isHidden` is a plain NSView getter, read on the main thread.
    unsafe { objc2::msg_send![view, isHidden] }
}

/// Whether WebKit is writing this view's website data to disk, read from the
/// engine's own data store rather than assumed from the configuration.
fn persistent_data_store(view: &WryWebView) -> bool {
    // SAFETY: the configuration and data store are read on the main thread,
    // during the build, while the view is alive.
    unsafe { view.configuration().websiteDataStore().isPersistent() }
}

/// Compile the block-all rule list, add it to the view's content controller,
/// then load the app document. Until the rule list is installed the view only
/// shows `about:blank`; a compile failure leaves it blank and reports the
/// failure in the host status instead of running the app unblocked.
fn install_content_rules(
    manager: &WKUserContentController,
    webview: &WryWebView,
    view_url: &str,
    state: Arc<AtomicU8>,
) {
    let Some(marker) = MainThreadMarker::new() else {
        state.store(RULES_FAILED, Ordering::Relaxed);
        return;
    };
    // SAFETY: the default store is a process-wide singleton queried on the main thread.
    let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(marker) }) else {
        state.store(RULES_FAILED, Ordering::Relaxed);
        return;
    };
    let view_url = view_url.to_owned();
    let manager = manager.retain();
    let webview = webview.retain();
    let block = RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
        let installed = !list.is_null() && error.is_null();
        if installed {
            let list = unsafe { &*list };
            unsafe { manager.addContentRuleList(list) };
            match NSURL::URLWithString(&NSString::from_str(&view_url)) {
                Some(url) => {
                    let request = NSURLRequest::requestWithURL(&url);
                    unsafe { webview.loadRequest(&request) };
                }
                None => {
                    state.store(RULES_FAILED, Ordering::Relaxed);
                    return;
                }
            }
        }
        state.store(
            if installed {
                RULES_INSTALLED
            } else {
                RULES_FAILED
            },
            Ordering::Relaxed,
        );
    });
    let identifier = NSString::from_str("yappers-webxdc-network-block-v1");
    let encoded = NSString::from_str(super::CONTENT_RULE_LIST);
    // SAFETY: WebKit copies the completion block and calls it once on the main thread.
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(&identifier),
            Some(&encoded),
            Some(&block),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::names_link_hint;

    #[test]
    fn only_link_hint_feature_keys_are_turned_off() {
        for key in [
            "LinkPrefetchEnabled",
            "LinkPreloadEnabled",
            "LinkModulePreloadEnabled",
            "LinkPreconnectEarlyHintsEnabled",
            "DNSPrefetchingEnabled",
            "SpeculationRulesPrerenderingEnabled",
        ] {
            assert!(names_link_hint(key), "{key} must be turned off");
        }
        for key in [
            "PeerConnectionEnabled",
            "WebGLEnabled",
            "LazyImageLoadingEnabled",
        ] {
            assert!(!names_link_hint(key), "{key} must stay as it is");
        }
    }
}
