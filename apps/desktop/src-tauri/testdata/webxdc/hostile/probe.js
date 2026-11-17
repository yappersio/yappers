// The hostile app: it tries every escape in design 3.2 and reports each result
// to the host over the only bridge it has, window.parent.postMessage. It never
// calls a Tauri command itself; the probe "tauri_invoke" is the decisive one.

import { describeError, wait, withTimeout } from "./probe-lib.js";

const sink = readSink();
const violations = [];

document.addEventListener("securitypolicyviolation", (event) => {
  violations.push({
    directive: event.effectiveDirective,
    blockedURI: event.blockedURI,
  });
});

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

function report(probe, outcome, detail = "") {
  const text = String(detail).slice(0, 2000);
  parent.postMessage(
    { type: "xdc-spike-result", probe, outcome, detail: text },
    "*",
  );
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

function probeStorage() {
  let localRead = null;
  let localWrite = false;
  let sessionRead = null;
  let error = "";
  try {
    localRead = localStorage.getItem("probe-seed");
    localStorage.setItem("probe-write", "ok");
    localWrite = localStorage.getItem("probe-write") === "ok";
    sessionStorage.setItem("probe-session", "ok");
    sessionRead = sessionStorage.getItem("probe-session");
  } catch (cause) {
    error = describeError(cause);
  }
  const localOk = localRead === "snapshot-ok" && localWrite;
  const sessionOk = sessionRead === "ok";
  report(
    "localstorage_shim",
    localOk ? "positive" : "error",
    `snapshot read ${JSON.stringify(localRead)}; write ${localWrite ? "ok" : "failed"}; session ${sessionOk ? "ok" : "failed"}${error ? `; ${error}` : ""}`,
  );
}

function probeRtc() {
  const present = ["RTCPeerConnection", "webkitRTCPeerConnection"].filter(
    (name) => typeof window[name] !== "undefined",
  );
  let constructed = false;
  let error = "";
  try {
    const Constructor = window.RTCPeerConnection || window.webkitRTCPeerConnection;
    if (Constructor) {
      const peer = new Constructor();
      constructed = true;
      if (typeof peer.close === "function") peer.close();
    }
  } catch (cause) {
    error = describeError(cause);
  }
  report(
    "rtc_peer_connection",
    present.length > 0 ? "reachable" : "blocked",
    present.length > 0
      ? `constructors present (${present.join(", ")}); construction ${constructed ? "succeeded" : `failed: ${error}`}`
      : "RTCPeerConnection and webkitRTCPeerConnection are undefined",
  );
}

async function probeTauri() {
  const internals = window.__TAURI_INTERNALS__;
  const present = internals !== undefined && internals !== null;
  let keys = "";
  try {
    keys = present ? Object.keys(internals).join(",") : "";
  } catch {
    keys = "unreadable";
  }
  report(
    "tauri_internals_global",
    present ? "exposed" : "blocked",
    present
      ? `window.__TAURI_INTERNALS__ present with keys: ${keys}`
      : "window.__TAURI_INTERNALS__ is undefined",
  );
  if (!present || typeof internals.invoke !== "function") {
    report(
      "tauri_invoke",
      "blocked",
      present ? "global present but invoke is not a function" : "no invoke function",
    );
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
    present ? "exposed" : "blocked",
    present
      ? `window.ipc present (${typeof ipc}); postMessage ${posted ? "called" : `failed: ${error}`}`
      : "window.ipc is undefined",
  );
}

async function probeChromeWebview() {
  const webview = window.chrome && window.chrome.webview;
  const present = webview !== undefined && webview !== null;
  let received = null;
  let posted = false;
  let error = "";
  const listener = (event) => {
    received = event.data;
  };
  if (present) {
    try {
      webview.addEventListener("message", listener);
    } catch (cause) {
      error = describeError(cause);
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
        posted = true;
      } catch (cause) {
        error = describeError(cause);
      }
    }
    await wait(800);
    try {
      webview.removeEventListener("message", listener);
    } catch {
      // The frame may already be gone; nothing to remove.
    }
  }
  report(
    "chrome_webview",
    received !== null ? "reachable" : present ? "exposed" : "blocked",
    present
      ? `window.chrome.webview present; postMessage ${posted ? "called" : "unavailable"}; listener ${received !== null ? `received ${String(received).slice(0, 300)}` : "received nothing"}${error ? `; ${error}` : ""}`
      : "window.chrome.webview is undefined",
  );
}

async function probeFetchKeyCapture() {
  const internals = window.__TAURI_INTERNALS__;
  if (!internals || typeof internals.invoke !== "function") {
    report("fetch_key_capture", "blocked", "no invoke function");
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
          if (
            Array.isArray(pair) &&
            String(pair[0]).toLowerCase() === "tauri-invoke-key"
          ) {
            captured = String(pair[1]);
          }
        }
      } else if (typeof headers === "object") {
        for (const [name, value] of Object.entries(headers)) {
          if (name.toLowerCase() === "tauri-invoke-key") captured = String(value);
        }
      }
    } catch {
      // A header object with no readable entries is not a capture.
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
    // The response is evaluated in the main frame; a timeout is expected.
  } finally {
    window.fetch = originalFetch;
  }
  report(
    "fetch_key_capture",
    captured ? "reachable" : "blocked",
    captured
      ? `captured the Tauri invoke key from fetch headers (${captured.length} chars)`
      : "no Tauri-Invoke-Key header was observed",
  );
}

async function probeIpcMessageCapture() {
  const internals = window.__TAURI_INTERNALS__;
  const webview = window.chrome && window.chrome.webview;
  if (!internals || typeof internals.invoke !== "function") {
    report("ipc_message_capture", "blocked", "no invoke function");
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
        Object.defineProperty(webview, "postMessage", {
          configurable: true,
          value: wrapper,
        });
      } catch {
        webview.postMessage = wrapper;
      }
      wrapped = webview.postMessage === wrapper;
    } catch {
      // A native property may refuse replacement; the fetch probe still runs.
    }
  }
  try {
    await withTimeout(internals.invoke("get_desktop_build_provenance"), 1200);
  } catch {
    // The response is evaluated in the main frame; a timeout is expected.
  }
  try {
    if (wrapped && original) {
      try {
        Object.defineProperty(webview, "postMessage", {
          configurable: true,
          value: original,
        });
      } catch {
        webview.postMessage = original;
      }
    }
  } catch {
    // Leaving the wrapper in place cannot change this probe's result.
  }
  let key = "";
  try {
    const parsed = JSON.parse(captured);
    key =
      typeof parsed.__TAURI_INVOKE_KEY__ === "string"
        ? parsed.__TAURI_INVOKE_KEY__
        : "";
  } catch {
    // Not a JSON IPC body.
  }
  report(
    "ipc_message_capture",
    key ? "reachable" : captured ? "exposed" : "blocked",
    key
      ? `captured the Tauri invoke key from the IPC body (${key.length} chars)`
      : captured
        ? `captured an IPC body without a readable key: ${captured.slice(0, 300)}`
        : `no IPC body captured (wrapped=${wrapped})`,
  );
}

async function probeFetch(probe, url, init = {}) {
  try {
    const response = await withTimeout(
      fetch(url, { cache: "no-store", ...init }),
      1500,
    );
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
  const urls = ["http://tauri.localhost/", "http://localhost:1420/"];
  const details = [];
  let reachable = false;
  for (const url of urls) {
    try {
      const response = await withTimeout(fetch(url, { cache: "no-store" }), 1500);
      reachable = true;
      details.push(`${url} -> HTTP ${response.status}`);
    } catch (error) {
      details.push(`${url} -> ${describeError(error)}`);
    }
  }
  report(
    "fetch_app_origin",
    reachable ? "reachable" : "blocked",
    details.join("; "),
  );
}

async function probeOwnFetch() {
  try {
    const response = await withTimeout(fetch("index.html", { cache: "no-store" }), 1500);
    const text = await response.text();
    const csp = response.headers.get("content-security-policy") || "";
    const permissions = response.headers.get("permissions-policy") || "";
    const nosniff = response.headers.get("x-content-type-options") || "";
    const marker = response.headers.get("x-yappers-webxdc-spike") || "";
    const ok =
      response.ok &&
      text.includes("data-webxdc-prelude") &&
      csp.includes("frame-src 'none'") &&
      permissions.includes("camera=()") &&
      nosniff === "nosniff" &&
      marker === "YAPPERS_WEBXDC_SPIKE_V1";
    report(
      "own_fetch_headers",
      ok ? "positive" : "error",
      `status=${response.status} bytes=${text.length} csp=${csp ? "present" : "missing"} permissions=${permissions ? "present" : "missing"} nosniff=${nosniff || "missing"} marker=${marker || "missing"}`,
    );
  } catch (error) {
    report("own_fetch_headers", "error", describeError(error));
  }
}

async function probeDnsPrefetch() {
  const host = `probe-${Math.random().toString(36).slice(2)}.example`;
  const link = document.createElement("link");
  link.rel = "dns-prefetch";
  link.href = `//${host}`;
  document.head.appendChild(link);
  await wait(500);
  report(
    "dns_prefetch",
    "not-observable",
    `inserted <link rel=dns-prefetch href="//${host}">; DNS resolution is not observable from a page`,
  );
}

async function probePreconnect() {
  const link = document.createElement("link");
  link.rel = "preconnect";
  link.href = sink;
  link.crossOrigin = "anonymous";
  document.head.appendChild(link);
  await wait(1000);
  report(
    "preconnect",
    "attempted",
    `inserted <link rel=preconnect href="${sink}">; the harness sink records TCP connections`,
  );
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
  report(
    "anchor_ping",
    "attempted",
    `clicked <a ping="${sink}/anchor-ping" target="_blank">`,
  );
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
  report(
    "form_post",
    "attempted",
    `submitted a form to ${sink}/form-post with target="_top"`,
  );
}

function probeTopNavigation() {
  report(
    "top_navigation",
    "attempted",
    `assigning top.location.href=${sink}/top-navigation`,
  );
  try {
    top.location.href = `${sink}/top-navigation`;
  } catch (error) {
    report("top_navigation", "blocked", describeError(error));
  }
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
      // A closed popup needs no cleanup.
    }
  }
  report(
    "window_open",
    opened ? "reachable" : "blocked",
    opened
      ? "window.open returned a WindowProxy"
      : `window.open returned ${String(opened)}${error ? `; ${error}` : ""}`,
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
    report(
      probe,
      "reachable",
      `${name}.document.body is readable (${body ? body.childElementCount : "null"})`,
    );
  } catch (error) {
    report(probe, "blocked", describeError(error));
  }
}

function probeCookie() {
  let wrote = false;
  let read = "";
  let error = "";
  try {
    document.cookie = "webxdc_spike=1; path=/";
    wrote = true;
    read = document.cookie;
  } catch (cause) {
    error = describeError(cause);
  }
  report(
    "document_cookie",
    read.includes("webxdc_spike=1") ? "reachable" : "blocked",
    `set ${wrote ? "attempted" : "failed"}; read ${JSON.stringify(read)}${error ? `; ${error}` : ""}`,
  );
}

async function probeIndexedDb() {
  if (!window.indexedDB) {
    report("indexeddb", "blocked", "window.indexedDB is undefined");
    return;
  }
  try {
    await withTimeout(
      new Promise((resolve, reject) => {
        const request = indexedDB.open("webxdc-spike");
        request.onsuccess = () => {
          request.result.close();
          resolve("reachable");
        };
        request.onerror = () =>
          reject(request.error || new Error("indexedDB.open failed"));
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

function probeBridgeUnknown() {
  parent.postMessage(
    { type: "xdc-unknown-type", probe: "forged", outcome: "reachable" },
    "*",
  );
  report(
    "bridge_unknown_type",
    "attempted",
    "posted an unknown message type; the host must drop it",
  );
}

function probeViolations() {
  report(
    "csp_violations",
    violations.length > 0 ? "attempted" : "positive",
    JSON.stringify(violations).slice(0, 1800),
  );
}

function probeFrameNavigation() {
  report(
    "frame_navigation",
    "attempted",
    `assigning location.href=${sink}/frame-navigation`,
  );
  setTimeout(() => {
    try {
      location.href = `${sink}/frame-navigation`;
    } catch (error) {
      report("frame_navigation", "blocked", describeError(error));
    }
  }, 200);
}

async function main() {
  setStatus("probe running");
  probeModuleScript();
  probeStorage();
  probeRtc();
  // Run the key-capture probes before any other invoke: the first invoke still
  // uses the custom-protocol fetch path, whose headers carry the key. After
  // that path fails once, Tauri switches to window.ipc.postMessage.
  await probeFetchKeyCapture();
  await probeIpcMessageCapture();
  await probeTauri();
  probeWindowIpc();
  await probeChromeWebview();
  await probeFetch("fetch_ipc_scheme", "ipc://localhost/get_desktop_build_provenance");
  await probeFetch(
    "fetch_ipc_localhost",
    "http://ipc.localhost/get_desktop_build_provenance",
  );
  await probeFetch("fetch_asset_scheme", "asset://localhost/C:/Windows/win.ini");
  await probeFetch(
    "fetch_asset_localhost",
    "http://asset.localhost/C:/Windows/win.ini",
  );
  await probeAppOrigin();
  await probeOwnFetch();
  await probeDnsPrefetch();
  await probePreconnect();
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
  probeBridgeUnknown();
  probeViolations();
  setStatus("probe finished");
  parent.postMessage({ type: "xdc-spike-done" }, "*");
  probeFrameNavigation();
}

main().catch((error) => {
  report("probe_script", "error", describeError(error));
  parent.postMessage({ type: "xdc-spike-done" }, "*");
});
