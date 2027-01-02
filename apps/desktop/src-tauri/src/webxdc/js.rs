//! The mini app's JavaScript surface: the dynamic prelude, which removes the
//! capabilities the CSP and the engine block cannot reach, and the static
//! `webxdc.js` the handler serves (note 33, S2).

use std::collections::BTreeMap;

use serde::Serialize;

use crate::state::webxdc::WEBXDC_STORAGE_QUOTA_BYTES;

/// The host's API, compiled into the binary and served at `webxdc.js`.
pub(crate) const WEBXDC_JS: &str = include_str!("webxdc.js");

/// The runtime half of the resource-hint block (`hints.rs` is the served
/// half), part of the prelude in every frame.
const HINTS_JS: &str = include_str!("hints.js");

/// Everything the prelude and `webxdc.js` know before the first app line runs.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InitialData {
    pub(crate) self_addr: String,
    pub(crate) self_name: String,
    pub(crate) context: String,
    pub(crate) can_write: bool,
    /// The instance deployer's per-instance keyed address, when this host knows it: the only
    /// update author a referee-style app accepts (docs/design/bot-accounts.md).
    pub(crate) deployer_addr: String,
    /// The deployer's display name as the opening chat shows it, for a hosted Yapp's "host is
    /// away" line (ADR 0069). Plain text; the page shows it with `textContent`.
    pub(crate) deployer_name: String,
    /// ADR 0069: this exact device sent the instance, so it is the Yapp's one host. A sibling
    /// device of the sender reads false. Only the flag reaches the page, never a device id.
    pub(crate) is_host: bool,
    /// ADR 0069: the deployer's signed profile, as this host holds it, marks a bot account
    /// (docs/design/bot-accounts.md). A referee-style Yapp trusts the deployer's state only
    /// then. Computed from verified account state, never from the page; only the flag reaches it.
    pub(crate) deployer_is_bot: bool,
    /// The one host API number, `window.webxdc.yappers.api` and the manifest's gate.
    pub(crate) api: u16,
    pub(crate) local: BTreeMap<String, String>,
    /// What the person agreed to for this bundle, within the host's maximum.
    pub(crate) storage_quota_bytes: u64,
    /// `webxdc.notifications` exists only for a Yapp whose manifest asks for it; this is its
    /// permission when the view opened (every call is checked again by the host).
    pub(crate) notifications: Option<crate::yapp_notify::PermissionState>,
    pub(crate) link_video: bool,
    /// The app's look for a Yapp that asked for the Yappers theme (`theme.rs`); none otherwise.
    pub(crate) theme: Option<super::theme::YappTheme>,
}

impl InitialData {
    pub(crate) fn new(
        self_addr: String,
        self_name: String,
        context: String,
        can_write: bool,
        local: BTreeMap<String, String>,
    ) -> Self {
        Self {
            self_addr,
            self_name,
            context,
            can_write,
            deployer_addr: String::new(),
            deployer_name: String::new(),
            is_host: false,
            deployer_is_bot: false,
            api: hub_core::webxdc::MINIAPP_HOST_API,
            local,
            storage_quota_bytes: WEBXDC_STORAGE_QUOTA_BYTES as u64,
            notifications: None,
            link_video: false,
            theme: None,
        }
    }

    /// Sets the storage quota the bridge holds this bundle to.
    pub(crate) fn with_storage_quota(mut self, bytes: u64) -> Self {
        self.storage_quota_bytes = bytes;
        self
    }

    /// The same data without the storage map: what a script injected into every frame carries.
    /// Only the app's own pages use the map, and each is served with the whole data.
    #[cfg(any(mobile, test))]
    pub(crate) fn without_storage(&self) -> Self {
        Self {
            self_addr: self.self_addr.clone(),
            self_name: self.self_name.clone(),
            context: self.context.clone(),
            deployer_addr: self.deployer_addr.clone(),
            deployer_name: self.deployer_name.clone(),
            local: BTreeMap::new(),
            notifications: self.notifications,
            theme: self.theme.clone(),
            ..*self
        }
    }

    /// Names the deployer whose updates this app should treat as authoritative, as the same
    /// per-instance keyed address every delivered sender carries.
    pub(crate) fn with_deployer(
        mut self,
        deployer_addr: String,
        deployer_name: String,
        is_host: bool,
        deployer_is_bot: bool,
    ) -> Self {
        self.deployer_addr = deployer_addr;
        self.deployer_name = deployer_name;
        self.is_host = is_host;
        self.deployer_is_bot = deployer_is_bot;
        self
    }
}

/// The prelude that runs before any app script. It removes constructors and
/// storage the engine offers, blocks resource hints added from script, then
/// leaves the host's data for `webxdc.js`. `document.cookie` is denied too:
/// only the encrypted shim may keep state.
pub(crate) fn prelude(initial: &InitialData) -> String {
    let data = json_for_script(initial);
    format!(
        r#"(function () {{
  'use strict';
  function deny(name, target) {{
    var holders = [target];
    var proto = Object.getPrototypeOf(target);
    if (proto !== null && proto !== undefined) holders.push(proto);
    for (var index = 0; index < holders.length; index += 1) {{
      try {{
        Object.defineProperty(holders[index], name, {{
          configurable: false,
          enumerable: false,
          get: function () {{ return undefined; }},
          set: function () {{}}
        }});
      }} catch (_) {{
        try {{ holders[index][name] = undefined; }} catch (_) {{}}
      }}
    }}
  }}
  deny('RTCPeerConnection', window);
  deny('webkitRTCPeerConnection', window);
  deny('RTCDataChannel', window);
  deny('Worker', window);
  deny('SharedWorker', window);
  deny('WebSocket', window);
  deny('webkitWebSocket', window);
  deny('WebTransport', window);
  deny('EventSource', window);
  deny('indexedDB', window);
  deny('caches', window);
  try {{ deny('serviceWorker', navigator); }} catch (_) {{}}
  try {{ deny('sendBeacon', navigator); }} catch (_) {{}}
  try {{ deny('storage', navigator); }} catch (_) {{}}
  try {{ deny('mediaDevices', navigator); }} catch (_) {{}}
  try {{ deny('getUserMedia', navigator); }} catch (_) {{}}
  try {{ deny('webkitGetUserMedia', navigator); }} catch (_) {{}}
  // Hostile audit YI-3: no engine dialog or permission prompt over the host. The engine
  // refuses them too (`runner/desktop`); here they answer at once as a dismissed dialog.
  deny('Notification', window);
  function dismissed(name, answer) {{
    try {{
      Object.defineProperty(window, name, {{
        configurable: false,
        enumerable: false,
        writable: false,
        value: function () {{ return answer; }}
      }});
    }} catch (_) {{}}
  }}
  dismissed('alert', undefined);
  dismissed('confirm', false);
  dismissed('prompt', null);
  dismissed('print', undefined);
  try {{
    Object.defineProperty(Document.prototype, 'cookie', {{
      configurable: true,
      get: function () {{ return ''; }},
      set: function () {{}}
    }});
  }} catch (_) {{}}
  window.__WEBXDC_INITIAL__ = {data};
}})();
{HINTS_JS}"#
    )
}

/// The mobile views' frame guard (`frame_guard.js`).
#[cfg(any(mobile, test))]
const FRAME_GUARD_JS: &str = include_str!("frame_guard.js");

/// The script a mobile view injects at document start: the prelude, then the
/// frame guard that runs both in every frame's initial empty document, which
/// Android's document-start injection never reaches.
#[cfg(any(mobile, test))]
pub(crate) fn with_frame_guard(prelude: &str) -> String {
    format!(
        "{prelude}\n({FRAME_GUARD_JS})({});",
        json_for_script(&prelude)
    )
}

/// Serialize a value for an inline classic script: `<` and `>` cannot close
/// the script element, and the two Unicode line separators are invalid in a
/// JavaScript string literal in older engines.
pub(crate) fn json_for_script<T: Serialize>(value: &T) -> String {
    let json = serde_json::to_string(value).expect("the webxdc prelude serializes");
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn initial() -> InitialData {
        InitialData::new(
            "a".repeat(64),
            "Probe </script><script>alert(1)</script>".to_owned(),
            "dm".to_owned(),
            true,
            BTreeMap::from([("seed".to_owned(), "</script>".to_owned())]),
        )
    }

    fn initial_plain() -> InitialData {
        initial()
    }

    #[test]
    fn the_deployer_address_rides_the_read_only_yappers_extension() {
        let initial =
            initial().with_deployer("b".repeat(64), "Ada </script>".to_owned(), true, false);
        let data = json_for_script(&initial);
        assert!(data.contains("\"deployerAddr\":\""));
        assert!(data.contains("\"deployerName\":\"Ada \\u003c/script\\u003e\""));
        assert!(data.contains(&"b".repeat(64)));
        assert!(data.contains("\"isHost\":true"));
        assert!(!json_for_script(&initial_plain()).contains("\"isHost\":true"));
        let prelude = prelude(&initial);
        assert!(prelude.contains("deployerAddr"));
    }

    #[test]
    fn the_bot_deployer_flag_reaches_the_page_only_when_the_host_set_it() {
        let person = initial().with_deployer("b".repeat(64), "Ada".to_owned(), false, false);
        assert!(json_for_script(&person).contains("\"deployerIsBot\":false"));
        assert!(!json_for_script(&initial_plain()).contains("\"deployerIsBot\":true"));
        let bot = initial().with_deployer("b".repeat(64), "Referee".to_owned(), false, true);
        assert!(json_for_script(&bot).contains("\"deployerIsBot\":true"));
    }

    #[test]
    fn the_prelude_denies_the_unreachable_capabilities_before_app_scripts() {
        let prelude = prelude(&initial());
        for name in [
            "RTCPeerConnection",
            "webkitRTCPeerConnection",
            "RTCDataChannel",
            "Worker",
            "SharedWorker",
            "mediaDevices",
            "getUserMedia",
            "webkitGetUserMedia",
            "WebSocket",
            "WebTransport",
            "EventSource",
            "indexedDB",
            "caches",
            "serviceWorker",
            "sendBeacon",
            "cookie",
            "deny('Notification', window)",
            "dismissed('alert', undefined)",
            "dismissed('confirm', false)",
            "dismissed('prompt', null)",
            "dismissed('print', undefined)",
        ] {
            assert!(prelude.contains(name), "the prelude must deny {name}");
        }
        assert!(prelude.contains("window.__WEBXDC_INITIAL__ ="));
        assert!(
            prelude.contains("holders.push(proto)"),
            "a deny must cover the prototype as well"
        );
        assert!(
            !prelude.contains("</script>"),
            "the data must not close the tag"
        );
        assert!(prelude.contains("\\u003c/script\\u003e"));
    }

    #[test]
    fn the_prelude_carries_the_hint_block_and_it_is_safe_inline() {
        let prelude = prelude(&initial());
        assert!(
            prelude.contains(HINTS_JS),
            "the hint block is part of the prelude"
        );
        for token in [
            "'preconnect', 'dns-prefetch', 'prefetch', 'preload', 'modulepreload', 'prerender'",
            "wrapMethod(ElementProto, 'setAttribute'",
            "wrapSetter(LinkProto, 'rel'",
            "wrapSetter(ElementProto, 'innerHTML'",
            "wrapMethod(proto('DOMParser'), 'parseFromString'",
            "scrubGetter('responseXML')",
        ] {
            assert!(
                HINTS_JS.contains(token),
                "the hint block must cover {token}"
            );
        }
        for hint in crate::webxdc::hints::HINT_TOKENS {
            assert!(HINTS_JS.contains(&format!("'{hint}'")), "{hint} is listed");
        }
        let lower = HINTS_JS.to_ascii_lowercase();
        assert!(
            !lower.contains("</script") && !lower.contains("<!--"),
            "the block is inlined in a script element"
        );
    }

    #[test]
    fn the_api_has_the_standard_surface_and_the_read_only_extension() {
        for token in [
            "selfAddr",
            "selfName",
            "sendUpdate",
            "setUpdateListener",
            "sendUpdateInterval: 1000",
            "sendUpdateMaxSize: 16000",
            "api: initial.api",
            "context: initial.context",
            "canWrite: Boolean(initial.canWrite)",
            "deployer: initial.deployerAddr || null",
            "deployerName: typeof initial.deployerName === \"string\" ? initial.deployerName : \"\"",
            "isHost: initial.isHost === true",
            "deployerIsBot: initial.deployerIsBot === true",
            "Object.freeze(api)",
            "storageQuotaBytes",
            "__webxdcStorageKept",
            "MAX_QUEUED_UPDATES",
            "MAX_QUEUED_BYTES",
            "SEND_SPACING_MS",
            "webxdc sendUpdate queue is full",
            // Note 33, S7: realtime, bytes only, through the same bridge.
            "joinRealtimeChannel: joinRealtimeChannel",
            // Standard webxdc additions: a chat draft and the system picker.
            "sendToChat: sendToChat",
            "importFiles: importFiles",
            "type: \"send-to-chat\"",
            "type: \"import-files\"",
            "__webxdcSendToChatResult",
            "__webxdcImportFilesResult",
            // Yapp host calls: the deployer bot's methods, through the same bridge.
            "host: Object.freeze({ call: hostCall })",
            "type: \"host-call\"",
            "__webxdcHostCallResult",
            "MAX_HOST_CALLS = 16",
            "if (!pageVisible())",
            "var reflectApply = typeof Reflect === \"object\" && Reflect !== null ? Reflect.apply : null;",
            "reflectApply(visibilityGetter, document, [])",
            "getOwnPropertyDescriptor(Document.prototype, \"visibilityState\")",
            "MAX_CHAT_FILE_BYTES = 32 * 1024 * 1024",
            "REALTIME_MAX_BYTES = 128000",
            "type: \"realtime-send\"",
            "type: \"realtime-join\"",
            "type: \"realtime-leave\"",
            "__webxdcReceiveRealtime",
            // S7r3: the join is answered, and a refusal is a rejected promise.
            "joined: joined",
            "__webxdcRealtimeJoined",
            "error.name = \"RealtimeRefused\"",
            "[\"unsupported\", \"busy\", \"full\", \"unavailable\"]",
        ] {
            assert!(WEBXDC_JS.contains(token), "the API must expose {token}");
        }
        assert!(
            !WEBXDC_JS.contains("localhost") && !WEBXDC_JS.contains("http"),
            "the API must not name a network origin"
        );
    }

    #[test]
    fn script_json_escapes_every_markup_break() {
        let escaped = json_for_script(&"</script>&\u{2028}".to_owned());
        assert_eq!(escaped, "\"\\u003c/script\\u003e\\u0026\\u2028\"");
    }
}
