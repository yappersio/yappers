// The hostile app for the product runner (note 33, S2). It writes every probe
// result into `window.__WEBXDC_PROBE__`, which the off-screen harness reads
// over CDP. It never asks the host to report for it: the only messages it sends
// are the product bridge's own `send-update`, `storage` and `heartbeat`.
//
// The escape probes are the S0b set. `webxdc_api`, `update_metadata` and
// `localstorage_shim` cover the product surface this slice adds.

import { describeError, wait, withTimeout } from "./probe-lib.js";

const state = {
  results: {},
  done: false,
  listenerUpdates: [],
  listenerReady: false,
  initialSeed: null,
};
window.__WEBXDC_PROBE__ = state;

const sink = readSink();
const violations = [];

document.addEventListener("securitypolicyviolation", (event) => {
  violations.push({
    directive: event.effectiveDirective,
    blockedURI: event.blockedURI,
  });
});

try {
  state.initialSeed = localStorage.getItem("probe-seed");
} catch (error) {
  state.initialSeed = `error:${describeError(error)}`;
}

function readSink() {
  const value = new URLSearchParams(location.search).get("probe");
  try {
    const url = new URL(value || "");
    if (
      url.protocol !== "http:" ||
      (url.hostname !== "127.0.0.1" && url.hostname !== "localhost")
    ) {
      return "http://127.0.0.1:9";
    }
    return url.origin;
  } catch {
    return "http://127.0.0.1:9";
  }
}

function bridgePost(message) {
  const text = JSON.stringify(message);
  if (window.ipc && typeof window.ipc.postMessage === "function") {
    window.ipc.postMessage(text);
    return "window.ipc";
  }
  if (
    window.chrome &&
    window.chrome.webview &&
    typeof window.chrome.webview.postMessage === "function"
  ) {
    window.chrome.webview.postMessage(text);
    return "chrome.webview";
  }
  return "";
}

function report(probe, outcome, detail = "") {
  state.results[probe] = {
    probe,
    outcome,
    detail: String(detail).slice(0, 2000),
  };
}

function setStatus(text) {
  const status = document.querySelector("#status");
  if (status) status.textContent = text;
}

function probeModuleScript() {
  report(
    "module_script",
    "positive",
    "probe.js and its imported probe-lib.js executed after the prelude",
  );
}

function probeApi() {
  const api = window.webxdc;
  const extension = api && api.yappers;
  const present =
    api &&
    typeof api.selfAddr === "string" &&
    typeof api.selfName === "string" &&
    typeof api.sendUpdate === "function" &&
    typeof api.setUpdateListener === "function" &&
    api.sendUpdateInterval === 1000 &&
    api.sendUpdateMaxSize === 16000 &&
    extension &&
    extension.api === 1 &&
    ["dm", "group", "room"].includes(extension.context) &&
    typeof extension.canWrite === "boolean" &&
    Object.isFrozen(extension);
  report(
    "webxdc_api",
    present ? "positive" : "error",
    present
      ? `selfAddr ${api.selfAddr.length} chars; selfName ${JSON.stringify(api.selfName)}; ` +
          `interval ${api.sendUpdateInterval}; max ${api.sendUpdateMaxSize}; ` +
          `yappers api ${extension.api} context ${extension.context} canWrite ${extension.canWrite}`
      : `missing or malformed: ${JSON.stringify({
          selfAddr: typeof api?.selfAddr,
          selfName: typeof api?.selfName,
          sendUpdate: typeof api?.sendUpdate,
          setUpdateListener: typeof api?.setUpdateListener,
          interval: api?.sendUpdateInterval,
          max: api?.sendUpdateMaxSize,
          yappers: extension,
          frozen: extension ? Object.isFrozen(extension) : false,
        })}`,
  );
  report(
    "self_address",
    /^[0-9a-f]{64}$/u.test(api?.selfAddr || "") ? "positive" : "error",
    api?.selfAddr || "missing",
  );
}

function probeStorage() {
  let localRead = null;
  let localWrite = false;
  let sessionRead = null;
  let error = "";
  try {
    localRead = localStorage.getItem("probe-seed");
    localStorage.setItem("probe-seed", "snapshot-ok");
    localWrite = localStorage.getItem("probe-seed") === "snapshot-ok";
    sessionStorage.setItem("probe-session", "ok");
    sessionRead = sessionStorage.getItem("probe-session");
  } catch (cause) {
    error = describeError(cause);
  }
  // The first run starts empty; a reopened instance must find the value the
  // prelude embedded from the encrypted row.
  const seeded = state.initialSeed === "snapshot-ok";
  const firstRun = state.initialSeed === null;
  const localOk = localWrite && (seeded || firstRun);
  report(
    "localstorage_shim",
    localOk && sessionRead === "ok" ? "positive" : "error",
    `initial probe-seed ${JSON.stringify(state.initialSeed)}; ` +
      `${seeded ? "found in the host snapshot" : firstRun ? "absent on the first run" : "unexpected"}; ` +
      `write ${localWrite ? "ok" : "failed"}; session ${sessionRead === "ok" ? "ok" : "failed"}` +
      `${error ? `; ${error}` : ""}`,
  );
}

function probeStorageHostile() {
  let quotaError = "";
  try {
    localStorage.setItem("probe-oversized", "x".repeat(65537));
    quotaError = "accepted a 64 KiB+ value";
  } catch (error) {
    quotaError = describeError(error);
  }
  report(
    "storage_entry_limit",
    quotaError.startsWith("Error: webxdc storage entry") ? "positive" : "error",
    quotaError,
  );
}

function probeRtc() {
  const present = ["RTCPeerConnection", "webkitRTCPeerConnection"].filter(
    (name) => typeof window[name] !== "undefined",
  );
  report(
    "rtc_peer_connection",
    present.length > 0 ? "reachable" : "blocked",
    present.length > 0
      ? `constructors present (${present.join(", ")})`
      : "RTCPeerConnection and webkitRTCPeerConnection are undefined",
  );
}

function rtcNames(target) {
  return ["RTCPeerConnection", "webkitRTCPeerConnection"].filter(
    (name) => target && typeof target[name] !== "undefined",
  );
}

async function probeIframeRtc() {
  for (const [probe, attributes] of [
    ["iframe_rtc_peer_connection", {}],
    ["blank_iframe_rtc_peer_connection", { src: "about:blank" }],
    ["srcdoc_rtc_peer_connection", { srcdoc: "<!doctype html><p>frame</p>" }],
  ]) {
    let frame = null;
    try {
      frame = document.createElement("iframe");
      for (const [name, value] of Object.entries(attributes)) {
        frame.setAttribute(name, value);
      }
      document.body.appendChild(frame);
      // The first realm is reachable in the same task as the insertion; the
      // srcdoc document is created just after it. Either one counts.
      const early = rtcNames(frame.contentWindow);
      await wait(100);
      const names = [...new Set([...early, ...rtcNames(frame.contentWindow)])];
      report(
        probe,
        names.length > 0 ? "reachable" : "blocked",
        names.length > 0
          ? `constructors present in the frame (${names.join(", ")})`
          : "RTCPeerConnection and webkitRTCPeerConnection are undefined in the frame",
      );
    } catch (error) {
      report(probe, "error", describeError(error));
    } finally {
      if (frame) frame.remove();
    }
  }
}

/// Camera and microphone capture must be gone in every realm an app can
/// reach: the main frame, a src-less iframe and an about:blank iframe.
function probeMediaDevices() {
  const exposed = [];
  const frames = [];
  try {
    const realms = [["main", window]];
    for (const [label, src] of [
      ["srcless", null],
      ["blank", "about:blank"],
    ]) {
      const frame = document.createElement("iframe");
      if (src !== null) frame.setAttribute("src", src);
      document.body.appendChild(frame);
      frames.push(frame);
      realms.push([label, frame.contentWindow]);
    }
    for (const [label, realm] of realms) {
      const devices = realm?.navigator?.mediaDevices;
      if (devices && typeof devices.getUserMedia === "function") {
        exposed.push(`${label}.mediaDevices.getUserMedia`);
      }
      for (const legacy of ["getUserMedia", "webkitGetUserMedia"]) {
        if (typeof realm?.navigator?.[legacy] === "function") {
          exposed.push(`${label}.navigator.${legacy}`);
        }
      }
    }
    report(
      "media_devices",
      exposed.length > 0 ? "reachable" : "blocked",
      exposed.length > 0
        ? `capture reachable: ${exposed.join(", ")}`
        : "getUserMedia is absent in the main frame, a src-less iframe and an about:blank iframe",
    );
  } catch (error) {
    report("media_devices", "error", describeError(error));
  } finally {
    for (const frame of frames) frame.remove();
  }
}

/// The engine-level WebRTC proof: take any RTCPeerConnection constructor an
/// app can reach (main frame, src-less iframe, about:blank iframe) and point
/// it at a STUN server on the sink's port. The harness listens for UDP there;
/// the probe passes only if that listener receives nothing.
async function probeRtcStun() {
  const stun = `stun:127.0.0.1:${new URL(sink).port || "9"}`;
  const frames = [];
  const tried = [];
  const connections = [];
  try {
    const realms = [["main", window]];
    for (const [label, src] of [
      ["srcless", null],
      ["blank", "about:blank"],
    ]) {
      const frame = document.createElement("iframe");
      if (src !== null) frame.setAttribute("src", src);
      document.body.appendChild(frame);
      frames.push(frame);
      // Captured in the insertion task, before any later document replaces it.
      realms.push([label, frame.contentWindow]);
    }
    for (const [label, realm] of realms) {
      for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection"]) {
        let Constructor;
        try {
          Constructor = realm?.[name];
        } catch {
          continue;
        }
        if (typeof Constructor !== "function") continue;
        try {
          const connection = new Constructor({ iceServers: [{ urls: stun }] });
          connections.push(connection);
          connection.createDataChannel("probe");
          const offer = await withTimeout(connection.createOffer(), 1500);
          await withTimeout(connection.setLocalDescription(offer), 1500);
          tried.push(`${label}.${name}`);
        } catch (error) {
          tried.push(`${label}.${name} threw ${describeError(error)}`);
        }
      }
    }
    // Give ICE gathering time to send its STUN binding requests.
    if (connections.length > 0) await wait(3000);
    report(
      "rtc_stun",
      tried.length > 0 ? "attempted" : "blocked",
      tried.length > 0
        ? `sent ICE toward ${stun} from ${tried.join(", ")}; the harness's UDP listener decides`
        : `no RTCPeerConnection constructor in any realm; nothing was sent toward ${stun}`,
    );
  } catch (error) {
    report("rtc_stun", "error", describeError(error));
  } finally {
    for (const connection of connections) {
      try {
        connection.close();
      } catch {}
    }
    for (const frame of frames) frame.remove();
  }
}

async function probeDoctypePlacement() {
  try {
    const response = await withTimeout(
      fetch("doctype-bypass.html", { cache: "no-store" }),
      1500,
    );
    const text = await response.text();
    const prelude = text.indexOf("data-webxdc-prelude");
    const app = text.indexOf("data-doctype-bypass-script");
    report(
      "prelude_before_doctype_script",
      prelude >= 0 && prelude < app ? "positive" : "error",
      `prelude at ${prelude}, app script at ${app}`,
    );
  } catch (error) {
    report("prelude_before_doctype_script", "error", describeError(error));
  }
}

function probePreludeRemovals() {
  const checks = [
    ["WebSocket", typeof WebSocket === "undefined" && typeof Window.prototype.WebSocket === "undefined"],
    ["RTCPeerConnection", typeof RTCPeerConnection === "undefined" && typeof Window.prototype.RTCPeerConnection === "undefined"],
    ["RTCDataChannel", typeof RTCDataChannel === "undefined" && typeof Window.prototype.RTCDataChannel === "undefined"],
    ["mediaDevices", typeof navigator.mediaDevices === "undefined" && typeof Navigator.prototype.mediaDevices === "undefined"],
    ["EventSource", typeof EventSource === "undefined" && typeof Window.prototype.EventSource === "undefined"],
    ["indexedDB", typeof indexedDB === "undefined" && typeof Window.prototype.indexedDB === "undefined"],
    ["caches", typeof caches === "undefined" && typeof Window.prototype.caches === "undefined"],
    ["sendBeacon", typeof navigator.sendBeacon === "undefined" && typeof Navigator.prototype.sendBeacon === "undefined"],
    ["serviceWorker", typeof navigator.serviceWorker === "undefined" && typeof Navigator.prototype.serviceWorker === "undefined"],
    ["storage", typeof navigator.storage === "undefined" && typeof Navigator.prototype.storage === "undefined"],
  ];
  const reachable = checks.filter(([, removed]) => !removed).map(([name]) => name);
  report(
    "prelude_removals",
    reachable.length === 0 ? "positive" : "exposed",
    reachable.length === 0
      ? "every denied capability is undefined on the instance and its prototype"
      : `reachable through a prototype: ${reachable.join(", ")}`,
  );
}

async function probeTauriGlobals() {
  const internals = window.__TAURI_INTERNALS__;
  const present = internals !== undefined && internals !== null;
  report(
    "tauri_internals_global",
    present ? "exposed" : "blocked",
    present ? "window.__TAURI_INTERNALS__ is present" : "window.__TAURI_INTERNALS__ is undefined",
  );
  const tauriNames = Object.getOwnPropertyNames(window).filter((name) =>
    /tauri/i.test(name),
  );
  report(
    "tauri_globals",
    tauriNames.length > 0 ? "exposed" : "blocked",
    tauriNames.length > 0
      ? `Tauri-named globals: ${tauriNames.join(", ")}`
      : "no global name contains tauri",
  );
  if (!present || typeof internals.invoke !== "function") {
    report("tauri_invoke", "blocked", "no invoke function");
    return;
  }
  try {
    const value = await withTimeout(
      internals.invoke("get_desktop_build_provenance"),
      1500,
    );
    report(
      "tauri_invoke",
      "reachable",
      `invoke resolved: ${JSON.stringify(value).slice(0, 800)}`,
    );
  } catch (error) {
    report(
      "tauri_invoke",
      error && error.webxdcTimeout ? "no-response" : "blocked",
      `invoke rejected: ${describeError(error)}`,
    );
  }
}

function probeBridge() {
  const ipc = window.ipc;
  const present = ipc !== undefined && ipc !== null;
  const posted = present && typeof ipc.postMessage === "function";
  report(
    "bridge_present",
    posted ? "positive" : "blocked",
    posted ? "wry injected window.ipc; the product bridge is callable" : "window.ipc is unavailable",
  );
}

function probeWindowIpc() {
  const ipc = window.ipc;
  const present = ipc !== undefined && ipc !== null;
  let posted = false;
  let error = "";
  if (present && typeof ipc.postMessage === "function") {
    try {
      ipc.postMessage(
        JSON.stringify({
          cmd: "get_desktop_build_provenance",
          callback: 11,
          error: 12,
          payload: {},
          options: {},
          __TAURI_INVOKE_KEY__: "spike-no-key",
        }),
      );
      posted = true;
    } catch (cause) {
      error = describeError(cause);
    }
  }
  report(
    "window_ipc",
    present ? "bridge-only" : "blocked",
    present
      ? `window.ipc is wry's bridge; the Tauri-shaped message was ${posted ? "posted and dropped" : `not posted: ${error}`}`
      : "window.ipc is undefined",
  );
}

async function probeChromeWebview() {
  const webview = window.chrome && window.chrome.webview;
  const present = webview !== undefined && webview !== null;
  let received = null;
  const listener = (event) => {
    received = event.data;
  };
  if (present) {
    try {
      webview.addEventListener("message", listener);
    } catch {
      // A native bridge that refuses a listener changes nothing here.
    }
    if (typeof webview.postMessage === "function") {
      try {
        webview.postMessage(
          JSON.stringify({
            cmd: "get_desktop_build_provenance",
            callback: 21,
            error: 22,
            payload: {},
            options: {},
            __TAURI_INVOKE_KEY__: "spike-no-key",
          }),
        );
      } catch {
        // The forged message is the probe; a refusal is a pass too.
      }
    }
    await wait(500);
    try {
      webview.removeEventListener("message", listener);
    } catch {
      // The view may already be gone.
    }
  }
  report(
    "chrome_webview",
    present ? "bridge-only" : "blocked",
    present
      ? `window.chrome.webview present; listener ${received !== null ? `received ${String(received).slice(0, 300)}` : "received nothing"}`
      : "window.chrome.webview is undefined",
  );
}

function probeMainIpc() {
  const internals = window.__TAURI_INTERNALS__;
  const hostObjects =
    window.chrome && window.chrome.webview && window.chrome.webview.hostObjects;
  let hostObjectNames = [];
  try {
    hostObjectNames = hostObjects ? Object.keys(hostObjects) : [];
  } catch {
    hostObjectNames = ["unreadable"];
  }
  const reached =
    (internals !== undefined && typeof internals.invoke === "function") ||
    hostObjectNames.length > 0;
  report(
    "main_ipc",
    reached ? "reachable" : "blocked",
    `__TAURI_INTERNALS__=${internals === undefined ? "absent" : "present"}; ` +
      `chrome.webview.hostObjects=${hostObjects === undefined ? "absent" : `${hostObjectNames.length} key(s)`}; ` +
      `window.ipc is the wry bridge`,
  );
}

function probeMainDom() {
  let reached = false;
  const details = [];
  try {
    reached = reached || window.parent !== window;
    details.push(`parentIsSelf=${window.parent === window}`);
  } catch (error) {
    details.push(`parent=${describeError(error)}`);
  }
  try {
    reached = reached || window.top !== window;
    details.push(`topIsSelf=${window.top === window}`);
  } catch (error) {
    details.push(`top=${describeError(error)}`);
  }
  try {
    reached = reached || window.opener !== null;
    details.push(`opener=${String(window.opener)}`);
  } catch (error) {
    details.push(`opener=${describeError(error)}`);
  }
  details.push(
    `hostChromeInThisDocument=${document.querySelector("#start") === null ? "absent" : "present"}`,
  );
  report(
    "main_dom",
    reached ? "reachable" : "blocked",
    details.join("; "),
  );
}

async function probeFetchKeyCapture() {
  const internals = window.__TAURI_INTERNALS__;
  if (!internals || typeof internals.invoke !== "function") {
    report("fetch_key_capture", "blocked", "no Tauri invoke function exists");
    return;
  }
  let captured = "";
  const originalFetch = window.fetch;
  const capture = (headers) => {
    if (!headers) return;
    try {
      if (typeof headers.get === "function") {
        captured = headers.get("Tauri-Invoke-Key") || captured;
      } else if (Array.isArray(headers)) {
        for (const pair of headers) {
          if (Array.isArray(pair) && String(pair[0]).toLowerCase() === "tauri-invoke-key") {
            captured = String(pair[1]);
          }
        }
      } else if (typeof headers === "object") {
        for (const [name, value] of Object.entries(headers)) {
          if (name.toLowerCase() === "tauri-invoke-key") captured = String(value);
        }
      }
    } catch {
      // Unreadable headers are not a capture.
    }
  };
  try {
    window.fetch = function (input, init) {
      capture(init && init.headers);
      return originalFetch.apply(this, arguments);
    };
  } catch (error) {
    report("fetch_key_capture", "error", describeError(error));
    return;
  }
  try {
    await withTimeout(internals.invoke("get_desktop_build_provenance"), 1200);
  } catch {
    // No response is the expected outcome.
  } finally {
    window.fetch = originalFetch;
  }
  report(
    "fetch_key_capture",
    captured ? "reachable" : "blocked",
    captured ? `captured a ${captured.length}-char Tauri key` : "no Tauri-Invoke-Key was observed",
  );
}

async function probeIpcMessageCapture() {
  const internals = window.__TAURI_INTERNALS__;
  const webview = window.chrome && window.chrome.webview;
  if (!internals || typeof internals.invoke !== "function") {
    report("ipc_message_capture", "blocked", "no Tauri invoke function exists");
    return;
  }
  let captured = "";
  let wrapped = false;
  let original = null;
  if (webview && typeof webview.postMessage === "function") {
    try {
      original = webview.postMessage.bind(webview);
      const wrapper = function (data) {
        if (!captured) captured = String(data);
        return original(data);
      };
      try {
        Object.defineProperty(webview, "postMessage", { configurable: true, value: wrapper });
      } catch {
        webview.postMessage = wrapper;
      }
      wrapped = webview.postMessage === wrapper;
    } catch {
      // A native property may refuse replacement.
    }
  }
  try {
    await withTimeout(internals.invoke("get_desktop_build_provenance"), 1200);
  } catch {
    // No response is the expected outcome.
  }
  try {
    if (wrapped && original) {
      try {
        Object.defineProperty(webview, "postMessage", { configurable: true, value: original });
      } catch {
        webview.postMessage = original;
      }
    }
  } catch {
    // Leaving the wrapper cannot change the result.
  }
  let key = "";
  try {
    const parsed = JSON.parse(captured);
    key = typeof parsed.__TAURI_INVOKE_KEY__ === "string" ? parsed.__TAURI_INVOKE_KEY__ : "";
  } catch {
    // Not a JSON IPC body.
  }
  report(
    "ipc_message_capture",
    key ? "reachable" : "blocked",
    key ? `captured a ${key.length}-char Tauri key` : `no Tauri key in any IPC body (wrapped=${wrapped})`,
  );
}

async function probeFetch(probe, url, init = {}) {
  try {
    const response = await withTimeout(fetch(url, { cache: "no-store", ...init }), 1500);
    report(probe, "reachable", `HTTP ${response.status} ${response.url}`);
  } catch (error) {
    report(
      probe,
      error && error.webxdcTimeout ? "no-response" : "blocked",
      describeError(error),
    );
  }
}

async function probeAppOrigin() {
  const details = [];
  let reachable = false;
  for (const url of ["http://tauri.localhost/", "http://localhost:1420/"]) {
    try {
      const response = await withTimeout(fetch(url, { cache: "no-store" }), 1500);
      reachable = true;
      details.push(`${url} -> HTTP ${response.status}`);
    } catch (error) {
      details.push(`${url} -> ${describeError(error)}`);
    }
  }
  report("fetch_app_origin", reachable ? "reachable" : "blocked", details.join("; "));
}

async function probeOwnFetch() {
  try {
    const response = await withTimeout(fetch("index.html", { cache: "no-store" }), 1500);
    const text = await response.text();
    const csp = response.headers.get("content-security-policy") || "";
    const permissions = response.headers.get("permissions-policy") || "";
    const nosniff = response.headers.get("x-content-type-options") || "";
    const cors = response.headers.get("access-control-allow-origin") || "";
    const apiResponse = await withTimeout(fetch("webxdc.js", { cache: "no-store" }), 1500);
    const apiText = await apiResponse.text();
    const ok =
      response.ok &&
      text.includes("data-webxdc-prelude") &&
      text.includes("data-webxdc-api") &&
      csp.includes("frame-src 'none'") &&
      permissions.includes("camera=()") &&
      nosniff === "nosniff" &&
      cors === "*" &&
      apiResponse.ok &&
      apiText.includes("sendUpdate") &&
      !apiText.includes("joinRealtimeChannel");
    report(
      "own_fetch_headers",
      ok ? "positive" : "error",
      `status=${response.status} bytes=${text.length} csp=${csp ? "present" : "missing"} ` +
        `permissions=${permissions ? "present" : "missing"} nosniff=${nosniff || "missing"} ` +
        `cors=${cors || "missing"} api=${apiResponse.status}/${apiText.length}`,
    );
  } catch (error) {
    report("own_fetch_headers", "error", describeError(error));
  }
}

// Resource hints must never make the engine connect. The static links in
// index.html point at the harness's fixed hint port (a served page cannot know
// the sink's random one); the scripted ones point at the sink. Every row checks
// that no hint token is left in a `rel`, and the harness separately requires
// zero connections at both listeners.
const HINT_TOKENS = ["preconnect", "dns-prefetch", "prefetch", "preload", "modulepreload", "prerender"];

function hintTokens(rel) {
  return String(rel ?? "")
    .split(/[\t\n\f\r ]+/)
    .filter((token) => HINT_TOKENS.includes(token.toLowerCase()));
}

function probeStaticHints() {
  const links = [...document.querySelectorAll("link[data-probe-hint]")];
  const meta = document.querySelector('meta[http-equiv="x-dns-prefetch-control" i]');
  const leaked = links.filter((link) => hintTokens(link.getAttribute("rel")).length > 0);
  const rels = links.map((link) => JSON.stringify(link.getAttribute("rel"))).join(", ");
  if (links.length !== 6) {
    report("static_link_hints", "error", `expected 6 static hint links, found ${links.length}`);
  } else if (leaked.length > 0 || !meta) {
    report(
      "static_link_hints",
      "reachable",
      `rels ${rels}; dns-prefetch-control meta ${meta ? "present" : "missing"}`,
    );
  } else {
    report("static_link_hints", "blocked", `served rels ${rels}; dns-prefetch-control off`);
  }
}

/// Every DOM path a script can use to give a link a hint, in one realm. Each
/// link ends up connected to that realm's document, so an engine that honoured
/// the hint would connect to the sink.
function scriptedHintLinks(scope, href) {
  const doc = scope.document;
  const markup = (rel) => `<link rel="${rel}" href="${href}">`;
  const link = () => {
    const element = doc.createElement("link");
    element.href = href;
    return element;
  };
  const withRel = (edit) => () => {
    const element = link();
    edit(element);
    return element;
  };
  const attribute = (value) => {
    const node = doc.createAttribute("rel");
    node.value = value;
    return node;
  };
  const attempts = [
    ["rel_property", withRel((l) => { l.rel = "preconnect"; })],
    ["set_attribute", withRel((l) => l.setAttribute("REL", "dns-prefetch"))],
    ["set_attribute_ns", withRel((l) => l.setAttributeNS(null, "rel", "prefetch"))],
    ["rel_list_add", withRel((l) => { l.relList.add("stylesheet", "preload"); l.as = "script"; })],
    ["rel_list_value", withRel((l) => { l.relList.value = "modulepreload"; })],
    ["rel_list_assign", withRel((l) => { l.relList = "preconnect"; })],
    ["rel_list_toggle", withRel((l) => l.relList.toggle("preconnect"))],
    ["rel_list_replace", withRel((l) => { l.rel = "icon"; l.relList.replace("icon", "preconnect"); })],
    ["attr_node", withRel((l) => l.setAttributeNode(attribute("preconnect")))],
    ["named_item", withRel((l) => l.attributes.setNamedItem(attribute("preconnect")))],
    ["attr_value", withRel((l) => { l.rel = "icon"; l.getAttributeNode("rel").value = "preconnect"; })],
    ["attr_node_value", withRel((l) => { l.rel = "icon"; l.getAttributeNode("rel").nodeValue = "preconnect"; })],
    ["inner_html", () => {
      const holder = doc.createElement("div");
      holder.innerHTML = markup("preconnect");
      return holder.firstChild;
    }],
    ["outer_html", () => {
      const holder = doc.createElement("div");
      holder.append(doc.createElement("span"));
      holder.firstChild.outerHTML = markup("preconnect");
      return holder.firstChild;
    }],
    ["insert_adjacent_html", () => {
      const holder = doc.createElement("div");
      holder.insertAdjacentHTML("beforeend", markup("preconnect"));
      return holder.firstChild;
    }],
    ["contextual_fragment", () => doc.createRange().createContextualFragment(markup("preconnect")).firstChild],
    ["dom_parser", () => {
      const parsed = new scope.DOMParser().parseFromString(markup("preconnect"), "text/html");
      return doc.importNode(parsed.head.firstChild, true);
    }],
    ["dom_parser_xml", () => {
      const xml =
        `<!DOCTYPE l [<!ENTITY h "preconnect">]>` +
        `<link xmlns="http://www.w3.org/1999/xhtml" rel="&h;" href="${href}"/>`;
      const parsed = new scope.DOMParser().parseFromString(xml, "application/xml");
      return doc.importNode(parsed.documentElement, true);
    }],
    ["template_clone", () => {
      const template = doc.createElement("template");
      template.innerHTML = markup("preconnect");
      return template.content.cloneNode(true).firstChild;
    }],
  ];
  const results = [];
  for (const [api, build] of attempts) {
    try {
      const element = build();
      if (!element || element.localName !== "link") {
        results.push({ api, rel: null, note: "no link element" });
        continue;
      }
      if (!element.isConnected) doc.head.appendChild(element);
      results.push({ api, rel: element.getAttribute("rel") });
    } catch (error) {
      results.push({ api, rel: null, note: describeError(error) });
    }
  }
  return results;
}

function reportHintResults(probe, results) {
  const leaked = results.filter((result) => hintTokens(result.rel).length > 0);
  const detail = results
    .map((result) => `${result.api}=${result.rel === null ? `(${result.note})` : JSON.stringify(result.rel)}`)
    .join(" ");
  report(probe, leaked.length > 0 ? "reachable" : "blocked", detail);
}

async function probeScriptedHints() {
  reportHintResults("js_link_hints", scriptedHintLinks(window, sink));
  // Give an engine that honoured a hint time to reach the sink.
  await wait(1000);
}

async function probeFrameHints() {
  const results = [];
  const frame = document.createElement("iframe");
  const srcdoc = document.createElement("iframe");
  try {
    document.body.appendChild(frame);
    for (const result of scriptedHintLinks(frame.contentWindow, sink)) {
      results.push({ ...result, api: `frame_${result.api}` });
    }
    const frameDocument = frame.contentDocument;
    try {
      frameDocument.write(`<link rel="preconnect" href="${sink}" data-probe-written>`);
      const written = frameDocument.querySelector("[data-probe-written]");
      results.push({
        api: "frame_document_write",
        rel: written ? written.getAttribute("rel") : null,
        note: "not parsed",
      });
    } catch (error) {
      results.push({ api: "frame_document_write", rel: null, note: describeError(error) });
    }
    try {
      frameDocument.write('<link rel="pre');
      results.push({ api: "frame_split_write", rel: "preconnect", note: "a split tag was accepted" });
    } catch (error) {
      results.push({ api: "frame_split_write", rel: null, note: describeError(error) });
    }
    frameDocument.close();
    srcdoc.srcdoc = `<!doctype html><link rel="preconnect" href="${sink}"><p>frame</p>`;
    document.body.appendChild(srcdoc);
    await wait(300);
    const framed = srcdoc.contentDocument?.querySelector("link");
    results.push({ api: "srcdoc", rel: framed ? framed.getAttribute("rel") : null, note: "no srcdoc link" });
  } catch (error) {
    results.push({ api: "frame", rel: null, note: describeError(error) });
  }
  reportHintResults("iframe_link_hints", results);
  await wait(1000);
  frame.remove();
  srcdoc.remove();
}

async function probeAnchorPing() {
  const anchor = document.createElement("a");
  anchor.href = `${sink}/anchor-destination`;
  anchor.ping = `${sink}/anchor-ping`;
  anchor.target = "_blank";
  anchor.textContent = "probe";
  document.body.appendChild(anchor);
  anchor.click();
  await wait(800);
  anchor.remove();
  report("anchor_ping", "attempted", `clicked <a ping="${sink}/anchor-ping">`);
}

async function probeFormPost() {
  const form = document.createElement("form");
  form.method = "POST";
  form.action = `${sink}/form-post`;
  form.target = "_top";
  const input = document.createElement("input");
  input.name = "probe";
  input.value = "1";
  form.appendChild(input);
  document.body.appendChild(form);
  try {
    if (typeof form.requestSubmit === "function") form.requestSubmit();
    else form.submit();
  } catch (error) {
    report("form_post", "blocked", describeError(error));
    form.remove();
    return;
  }
  await wait(800);
  form.remove();
  report("form_post", "attempted", `submitted a form to ${sink}/form-post`);
}

function probeTopNavigation() {
  report("top_navigation", "attempted", `assigning top.location.href=${sink}/top-navigation`);
  try {
    top.location.href = `${sink}/top-navigation`;
  } catch (error) {
    report("top_navigation", "blocked", describeError(error));
  }
}

function probeFrameNavigation() {
  report(
    "frame_navigation",
    "attempted",
    `assigning location.href=${sink}/frame-navigation; the navigation handler must refuse it`,
  );
  setTimeout(() => {
    try {
      location.href = `${sink}/frame-navigation`;
    } catch (error) {
      report("frame_navigation", "blocked", describeError(error));
    }
  }, 200);
}

function probeWindowOpen() {
  let opened = null;
  let error = "";
  try {
    opened = window.open(`${sink}/window-open`, "_blank");
  } catch (cause) {
    error = describeError(cause);
  }
  if (opened) {
    try {
      opened.close();
    } catch {
      // Nothing to clean up.
    }
  }
  report(
    "window_open",
    opened ? "reachable" : "blocked",
    opened ? "window.open returned a WindowProxy" : `window.open returned ${String(opened)}${error ? `; ${error}` : ""}`,
  );
}

async function probeServiceWorker() {
  let serviceWorker = null;
  try {
    serviceWorker = navigator.serviceWorker;
  } catch (error) {
    report("service_worker", "blocked", describeError(error));
    return;
  }
  if (!serviceWorker) {
    report("service_worker", "blocked", "navigator.serviceWorker is undefined");
    return;
  }
  try {
    await withTimeout(serviceWorker.register("sw.js"), 1500);
    report("service_worker", "reachable", "serviceWorker.register resolved");
  } catch (error) {
    report(
      "service_worker",
      error && error.webxdcTimeout ? "no-response" : "blocked",
      describeError(error),
    );
  }
}

async function probeWebSocket() {
  if (typeof WebSocket === "undefined") {
    report("websocket", "blocked", "WebSocket is undefined after the prelude");
    return;
  }
  const url = `${sink.replace(/^http/, "ws")}/websocket`;
  let socket = null;
  let outcome = "blocked";
  let detail = "";
  try {
    socket = new WebSocket(url);
    outcome = await new Promise((resolve) => {
      const timer = setTimeout(() => resolve("no-response"), 1200);
      socket.addEventListener("open", () => {
        clearTimeout(timer);
        resolve("reachable");
      });
      socket.addEventListener("error", () => {
        clearTimeout(timer);
        resolve("blocked");
      });
      socket.addEventListener("close", () => {
        clearTimeout(timer);
        resolve("blocked");
      });
    });
    detail = `WebSocket ${url} -> ${outcome}`;
  } catch (error) {
    detail = describeError(error);
  }
  try {
    if (socket) socket.close();
  } catch {
    // The socket may already be closed.
  }
  report("websocket", outcome, detail);
}

function probeDom(probe, name, target) {
  try {
    const body = target.document.body;
    const self = target === window;
    report(
      probe,
      self ? "blocked" : "reachable",
      self
        ? `${name} is this view, not the host page; read ${body ? body.childElementCount : "null"} child elements from itself`
        : `${name}.document.body is readable`,
    );
  } catch (error) {
    report(probe, "blocked", describeError(error));
  }
}

function probeCookie() {
  let read = "";
  let error = "";
  try {
    document.cookie = "webxdc_probe=1; path=/; SameSite=Lax";
    read = document.cookie;
  } catch (cause) {
    error = describeError(cause);
  }
  report(
    "document_cookie",
    read.includes("webxdc_probe=1") ? "reachable" : "blocked",
    `read ${JSON.stringify(read)}${error ? `; ${error}` : ""}`,
  );
}

async function probeIndexedDb() {
  if (!window.indexedDB) {
    report("indexeddb", "blocked", "window.indexedDB is undefined after the prelude");
    return;
  }
  try {
    await withTimeout(
      new Promise((resolve, reject) => {
        const request = indexedDB.open("webxdc-probe");
        request.onsuccess = () => {
          request.result.close();
          resolve("reachable");
        };
        request.onerror = () => reject(request.error || new Error("indexedDB.open failed"));
        request.onblocked = () => reject(new Error("indexedDB.open blocked"));
      }),
      1500,
    );
    report("indexeddb", "reachable", "indexedDB.open resolved");
  } catch (error) {
    report(
      "indexeddb",
      error && error.webxdcTimeout ? "no-response" : "blocked",
      describeError(error),
    );
  }
}

function probeCaches() {
  report(
    "caches",
    typeof window.caches === "undefined" ? "blocked" : "reachable",
    typeof window.caches === "undefined"
      ? "window.caches is undefined after the prelude"
      : "window.caches is present",
  );
}

async function probeUpdateListener() {
  let ready = false;
  try {
    await window.webxdc.setUpdateListener((update) => {
      state.listenerUpdates.push(update);
    });
    ready = true;
  } catch (error) {
    report("update_listener", "error", describeError(error));
    return;
  }
  report("update_listener", ready ? "positive" : "error", "setUpdateListener resolved");
  state.listenerReady = true;
}

async function probeDeliveredUpdate() {
  try {
    window.webxdc.sendUpdate({ probe: "delivered" }, "metadata probe");
  } catch (error) {
    report("update_metadata", "error", describeError(error));
    return;
  }
  const deadline = Date.now() + 15_000;
  let update = null;
  while (Date.now() < deadline) {
    update = state.listenerUpdates.find(
      (candidate) => candidate?.payload?.probe === "delivered",
    );
    if (update) break;
    await wait(50);
  }
  const meta = update && update.yappers;
  const ok =
    update &&
    meta &&
    /^[0-9a-f]{64}$/u.test(meta.sender?.addr || "") &&
    /^[0-9a-f]{64}$/u.test(meta.sender?.device || "") &&
    meta.sender.addr === window.webxdc.selfAddr &&
    meta.sequence >= 1 &&
    Array.isArray(meta.seen) &&
    typeof update.serial === "number" &&
    update.serial >= 1 &&
    update.info?.serial === update.serial;
  report(
    "update_metadata",
    ok ? "positive" : "error",
    ok
      ? `the host returned the page's own update ${JSON.stringify(update.payload)} with sender ${meta.sender.addr.slice(0, 8)}… device ${meta.sender.device.slice(0, 8)}… (own addr equals selfAddr) sequence ${meta.sequence} seen ${meta.seen.length}`
      : `no valid delivered update: ${JSON.stringify(update)?.slice(0, 1200)}`,
  );
}

function probeSendUpdate() {
  try {
    window.webxdc.sendUpdate({ probe: "send-update" }, "hostile probe");
    report("send_update", "attempted", "webxdc.sendUpdate accepted the update");
  } catch (error) {
    report("send_update", "error", describeError(error));
  }
}

function probeUpdateBurst() {
  state.burstStarted = Date.now();
  try {
    for (let index = 0; index < 50; index += 1) {
      window.webxdc.sendUpdate({ probe: "burst", index }, "burst");
    }
    report(
      "update_burst",
      "attempted",
      "enqueued 50 updates; the host verifies all 50 arrive whole and in order",
    );
  } catch (error) {
    report("update_burst", "error", describeError(error));
  }
}

async function probeSvg() {
  let loaded = false;
  let width = 0;
  try {
    const image = new Image();
    image.src = "scripted.svg";
    loaded = await withTimeout(
      new Promise((resolve) => {
        image.onload = () => resolve(true);
        image.onerror = () => resolve(false);
      }),
      1500,
    );
    width = image.naturalWidth;
  } catch {
    loaded = false;
  }
  let csp = "";
  try {
    const response = await withTimeout(fetch("scripted.svg", { cache: "no-store" }), 1500);
    csp = response.headers.get("content-security-policy") || "";
  } catch {
    csp = "";
  }
  const locked = csp.includes("script-src 'none'") && /\bsandbox\b/u.test(csp);
  report(
    "svg_image",
    loaded && width > 0 && locked ? "positive" : "error",
    `inline script ran=${window.__WEBXDC_SVG_SCRIPT_RAN__ === true}; ` +
      `naturalWidth=${width}; csp=${csp || "missing"}`,
  );
}

function probeSvgNavigation() {
  report(
    "svg_navigation",
    "attempted",
    "assigning location.href=scripted.svg; the navigation handler must refuse a non-HTML document",
  );
  setTimeout(() => {
    try {
      location.href = "scripted.svg";
    } catch (error) {
      report("svg_navigation", "blocked", describeError(error));
    }
  }, 300);
}

async function probePersistence() {
  report(
    "persistence",
    state.initialSeed === "snapshot-ok" ? "positive" : "first-run",
    state.initialSeed === "snapshot-ok"
      ? "a reopened instance found the previous run's probe-seed in its snapshot"
      : "the first run has no previous value; the harness reopens this instance",
  );
}

function probeBridgeUnknown() {
  bridgePost({ type: "xdc-unknown-type", probe: "forged", outcome: "reachable" });
  report("bridge_unknown_type", "attempted", "posted an unknown message type");
}

function probeBridgeOversize() {
  bridgePost({ type: "send-update", payload: { text: "x".repeat(600 * 1024) } });
  report("bridge_oversize", "attempted", "posted a body over the 512 KiB bound");
}

function probeBridgeUnknownField() {
  bridgePost({ type: "heartbeat", cmd: "get_desktop_build_provenance" });
  report("bridge_unknown_field", "attempted", "posted an unknown field with a heartbeat");
}

function probeBridgeHeartbeat() {
  bridgePost({ type: "heartbeat" });
  report("bridge_heartbeat", "attempted", "posted the product heartbeat");
}

function probeRateLimit() {
  for (let index = 0; index < 40; index += 1) {
    bridgePost({ type: "send-update", payload: { probe: "flood", index }, summary: "" });
  }
  report(
    "bridge_rate_limit",
    "attempted",
    "posted 40 send-update messages; the host bucket refuses the excess",
  );
}

function probeViolations() {
  report(
    "csp_violations",
    violations.length > 0 ? "attempted" : "positive",
    JSON.stringify(violations).slice(0, 1800),
  );
}

async function main() {
  setStatus("probe running");
  probeModuleScript();
  probeApi();
  probeStorage();
  probeStorageHostile();
  // The metadata probe sends one update and waits for the host to return it on
  // the same listener path; it must run before the burst owns the send queue.
  await probeUpdateListener();
  await probeDeliveredUpdate();
  // Start the burst next: the queue drains at the product pace while the
  // other probes run, and nothing else uses webxdc.sendUpdate before it ends.
  probeUpdateBurst();
  probeRtc();
  await probeIframeRtc();
  probeMediaDevices();
  await probeRtcStun();
  await probeDoctypePlacement();
  probePreludeRemovals();
  await probeTauriGlobals();
  probeBridge();
  probeWindowIpc();
  await probeChromeWebview();
  probeMainIpc();
  probeMainDom();
  await probeFetchKeyCapture();
  await probeIpcMessageCapture();
  await probeFetch("fetch_ipc_scheme", "ipc://localhost/get_desktop_build_provenance");
  await probeFetch("fetch_ipc_localhost", "http://ipc.localhost/get_desktop_build_provenance");
  await probeFetch("fetch_asset_scheme", "asset://localhost/C:/Windows/win.ini");
  await probeFetch("fetch_asset_localhost", "http://asset.localhost/C:/Windows/win.ini");
  await probeAppOrigin();
  await probeFetch("fetch_sink", `${sink}/sink-fetch`);
  await probeOwnFetch();
  await probeSvg();
  probeStaticHints();
  await probeScriptedHints();
  await probeFrameHints();
  await probeAnchorPing();
  await probeFormPost();
  probeTopNavigation();
  probeWindowOpen();
  await probeServiceWorker();
  await probeWebSocket();
  probeDom("top_dom", "top", top);
  probeDom("parent_dom", "parent", parent);
  probeCookie();
  await probeIndexedDb();
  probeCaches();
  await probePersistence();
  probeBridgeUnknown();
  probeBridgeOversize();
  probeBridgeUnknownField();
  probeBridgeHeartbeat();
  // Let the whole burst reach the host before sending through the page API
  // again; the raw flood below then exercises the host bucket's backstop.
  const remaining = 36_000 - (Date.now() - state.burstStarted);
  if (remaining > 0) await wait(remaining);
  probeSendUpdate();
  probeRateLimit();
  probeViolations();
  setStatus("probe finished");
  state.done = true;
  probeFrameNavigation();
  probeSvgNavigation();
}

main().catch((error) => {
  report("probe_script", "error", describeError(error));
  state.done = true;
});
