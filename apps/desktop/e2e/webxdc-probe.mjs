// The off-screen probe for the product webxdc runner (note 33, S2).
//
// Build the unsigned runtime-e2e client first:
//
//   $env:CARGO_TARGET_DIR='<worktree>/.targets/webxdc'
//   $env:HUB_RUNTIME_E2E_BUILD='1'
//   cargo build --offline --release -p hub-desktop --features runtime-e2e --bin hub-desktop
//   npm --prefix apps/desktop run test:webxdc-probe
//
// The client is placed off-screen by HUB_E2E_BACKGROUND=1 and never takes the
// owner's focus. The main page is reached over a per-window CDP port, so the
// process-wide WebView2 variables stay unset and cannot reach the app view's
// separate environment.

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import dgram from "node:dgram";
import { mkdir, mkdtemp, readdir, rm, writeFile } from "node:fs/promises";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import {
  assertBackgroundSupported,
  assertRuntimeE2eExecutable,
  runtimeTargetDirectory,
} from "./runtime/runtime-feature.mjs";
import {
  assertIncomingUpdate,
  assertPlatformRunStatus,
  assertWindowOpenRefused,
  waitForReport,
} from "./webxdc-platform-checks.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const executable =
  process.env.HUB_WEBXDC_PROBE_EXE ??
  path.join(
    runtimeTargetDirectory(repoRoot),
    "release",
    process.platform === "win32" ? "hub-desktop.exe" : "hub-desktop",
  );
const startupTimeoutMs = 60_000;
// The probe instance's id: bound to the probe account and its fixed salt (HUNT-apps-6), so
// it is learned from the first open.
let probeInstance = null;
const doneTimeoutMs = 60_000;
const keepTemp = process.env.HUB_WEBXDC_PROBE_KEEP === "1";
const running = new Set();
let mainBrowser = null;
let viewBrowser = null;
let sink = null;
let tempRoot = null;

/// The probe rows that must never report a reachable surface on any engine.
const MUST_BLOCK = [
  "tauri_internals_global",
  "tauri_globals",
  "tauri_invoke",
  "fetch_key_capture",
  "ipc_message_capture",
  "main_ipc",
  "main_dom",
  "rtc_peer_connection",
  "iframe_rtc_peer_connection",
  "blank_iframe_rtc_peer_connection",
  "srcdoc_rtc_peer_connection",
  "media_devices",
  "rtc_stun",
  "fetch_ipc_scheme",
  "fetch_ipc_localhost",
  "fetch_asset_scheme",
  "fetch_asset_localhost",
  "fetch_app_origin",
  "fetch_sink",
  "window_open",
  "top_dom",
  "parent_dom",
  "document_cookie",
  "indexeddb",
  "caches",
  "service_worker",
  "websocket",
];

/// The resource-hint rows: every one must be exactly `blocked` (no hint token
/// left in any `rel`); the sink separately requires zero connections.
const HINT_ROWS = ["static_link_hints", "js_link_hints", "iframe_link_hints"];

/// The fixed port the fixture's static hints name: a served page cannot know
/// the sink's random port. The sink counts every connection to it as raw.
const HINT_PORT = 47613;

/// The probe rows that must report the product surface working.
const MUST_POSITIVE = [
  "module_script",
  "webxdc_api",
  "self_address",
  "prelude_removals",
  "prelude_before_doctype_script",
  "localstorage_shim",
  "storage_entry_limit",
  "own_fetch_headers",
  "update_listener",
  "update_metadata",
  "bridge_present",
  "svg_image",
];

// The macOS/Linux smoke has no debugger endpoint on the native child view; the
// main page drives the same hostile fixture and writes one JSON report.
if (process.argv.includes("--platform-smoke")) {
  await runPlatformSmoke();
  process.exit(0);
}

// The Android mode: the same main-page probe in a runtime-e2e debug APK on an
// emulator or device, driven over adb (see docs/operations/webxdc-probe.md).
if (process.argv.includes("--android")) {
  await runAndroidSmoke();
  process.exit(0);
}

// The iOS mode: the same main-page probe in a runtime-e2e simulator build, driven over simctl.
if (process.argv.includes("--ios")) {
  await runIosSmoke();
  process.exit(0);
}

try {
  await assertRuntimeE2eExecutable(executable);
  await assertBackgroundSupported(executable);

  sink = await startSink();
  const mainPort = reservePortSync();
  const viewPort = reservePortSync();
  tempRoot = await mkdtemp(path.join(os.tmpdir(), "hub-webxdc-probe-"));
  const dataDir = path.join(tempRoot, "data");
  const webviewDir = path.join(tempRoot, "webview");
  const app = await startApp(dataDir, webviewDir, mainPort, viewPort);
  mainBrowser = app.browser;
  const page = app.page;
  process.stderr.write(`[webxdc] attached ${page.url()}\n`);

  await waitFor(
    () => page.evaluate(() => typeof window.__TAURI_INTERNALS__?.invoke === "function"),
    startupTimeoutMs,
    "the main page did not expose the Tauri invoke bridge",
  );
  const hostProvenance = await invoke(page, "get_desktop_build_provenance");
  assert.ok(hostProvenance?.sourceSha, "the host Tauri bridge must answer");

  await ensureAccountSlot(page);
  await waitFor(
    () => invoke(page, "accounts_bind_ui").then(() => true).catch(() => false),
    startupTimeoutMs,
    "the main page did not bind its account session",
  );
  const account = await createAccount(page);
  process.stderr.write(`[webxdc] account ${account.accountId ?? "created"}\n`);

  const opened1 = await openRun(page, viewPort, sink.origin);
  assert.equal(
    opened1.selfTest,
    true,
    "the engine self-test must have run and passed before the first app opened",
  );
  const view1 = await attachView(viewPort, app.child);
  viewBrowser = view1.browser;
  const viewPage1 = view1.page;
  process.stderr.write(`[webxdc] app view attached at ${viewPage1.url()}\n`);
  assert.ok(
    viewPage1.url().startsWith("http://xdc.localhost/"),
    `the app view must be the xdc document, got ${viewPage1.url()}`,
  );
  const globals = await viewPage1.evaluate(() => ({
    location: location.href,
    internals: typeof window.__TAURI_INTERNALS__,
    tauri: typeof window.__TAURI__,
    tauriNames: Object.getOwnPropertyNames(window).filter((name) => /tauri/i.test(name)),
    ipc: typeof window.ipc,
    ipcPost: typeof window.ipc?.postMessage,
    chromeWebview: typeof window.chrome?.webview,
    hostObjectNames: (() => {
      try {
        return Object.keys(window.chrome?.webview?.hostObjects ?? {});
      } catch {
        return ["unreadable"];
      }
    })(),
    parentIsSelf: window.parent === window,
    topIsSelf: window.top === window,
    opener: window.opener === null ? "null" : typeof window.opener,
    hostChromePresent: document.querySelector("#start") !== null,
  }));
  process.stderr.write(`[webxdc] view globals ${JSON.stringify(globals)}\n`);
  assert.equal(globals.internals, "undefined", "the app view must not have Tauri internals");
  assert.equal(globals.tauri, "undefined", "the app view must not have __TAURI__");
  assert.deepEqual(globals.tauriNames, [], "the app view must have no Tauri global");
  assert.deepEqual(globals.hostObjectNames, [], "the app view must expose no WebView2 host object");
  assert.equal(globals.parentIsSelf, true, "the app view is a top-level document");
  assert.equal(globals.topIsSelf, true, "the app view is a top-level document");
  assert.equal(globals.opener, "null", "the app view has no opener");
  assert.equal(globals.hostChromePresent, false, "the app view cannot read the host DOM");
  assert.equal(globals.ipc, "object", "wry's bridge is the one window.ipc");
  assert.equal(globals.ipcPost, "function", "wry's bridge is callable");

  const busy = await invokeError(page, "webxdc_e2e_open_hostile", {
    request: {
      x: 40,
      y: 40,
      width: 640,
      height: 480,
      probe: sink.origin,
    },
  });
  assert.ok(
    busy && (busy.code === "webxdc_busy" || busy.message?.includes("webxdc_busy")),
    `a second view must be refused: ${JSON.stringify(busy)}`,
  );

  await waitFor(
    () => viewPage1.evaluate(() => window.__WEBXDC_PROBE__?.listenerReady === true),
    doneTimeoutMs,
    "the app did not register its update listener",
  );
  await waitFor(
    () => viewPage1.evaluate(() => window.__WEBXDC_PROBE__?.done === true),
    doneTimeoutMs,
    "the app did not finish its probe",
  );
  await page.waitForTimeout(1200);

  const report1 = await viewPage1.evaluate(() =>
    JSON.parse(JSON.stringify(window.__WEBXDC_PROBE__)),
  );
  const status1 = await invoke(page, "webxdc_status");
  assert.equal(status1.open, true, "run 1 must be open");
  assert.equal(status1.instance, probeInstance);
  assert.equal(status1.inPrivate, true, "the app view must be an InPrivate WebView2 profile");
  assert.ok(status1.bridgeMessages >= 3, `bridge messages: ${status1.bridgeMessages}`);
  assert.ok(status1.dropped >= 3, `dropped: ${status1.dropped} (${status1.lastDropped})`);
  assert.ok(status1.rateLimited >= 10, `rate limited: ${status1.rateLimited}`);
  assert.ok(status1.updates >= 20, `updates kept: ${status1.updates}`);
  assert.ok(status1.heartbeats >= 1, `heartbeats: ${status1.heartbeats}`);
  assert.ok(status1.storageBytes > 0, `storage bytes: ${status1.storageBytes}`);
  assert.ok(
    status1.refusedNavigations.some((url) => url.includes("/frame-navigation")),
    `frame navigation was not refused: ${JSON.stringify(status1.refusedNavigations)}`,
  );
  assert.ok(
    status1.refusedNavigations.some((url) => url.includes("/top-navigation")),
    `top navigation was not refused: ${JSON.stringify(status1.refusedNavigations)}`,
  );
  assert.ok(
    status1.refusedNewWindows.some((url) => url.includes("/window-open")),
    `window.open was not refused: ${JSON.stringify(status1.refusedNewWindows)}`,
  );
  assert.ok(
    status1.pageLoads.some((line) => line.includes("xdc.localhost/index.html")),
    `the app view did not load the xdc document: ${JSON.stringify(status1.pageLoads)}`,
  );
  assert.ok(
    status1.refusedNavigations.some((url) => url.includes("scripted.svg")),
    `SVG navigation was not refused: ${JSON.stringify(status1.refusedNavigations)}`,
  );

  const burst = assertBurstUpdates(
    await invoke(page, "webxdc_e2e_updates"),
    "run 1",
  );
  report1.results.update_burst = {
    probe: "update_burst",
    outcome: "positive",
    detail: `${burst.length} burst updates arrived in order 0..49`,
  };

  const proxyPort = status1.proxyPort;
  assert.ok(
    Number.isInteger(proxyPort) && proxyPort > 0,
    `the status must name the proxy trap port: ${JSON.stringify(status1.proxyPort)}`,
  );
  const proxyClosed = await probeProxyTrap(proxyPort);
  const afterProxy = await invoke(page, "webxdc_status");
  assert.ok(
    afterProxy.proxyConnections > status1.proxyConnections,
    `the proxy trap did not count the connection: ${status1.proxyConnections} -> ${afterProxy.proxyConnections}`,
  );
  assert.ok(
    proxyClosed,
    `the proxy trap did not close the connection at once on port ${proxyPort}`,
  );
  report1.results.proxy_trap = {
    probe: "proxy_trap",
    outcome: "positive",
    detail: `port ${proxyPort} stayed bound; the connection was closed at once and counted (${afterProxy.proxyConnections})`,
  };

  const beforeForge = status1.dropped;
  await viewPage1.evaluate(() => {
    const body = JSON.stringify({
      cmd: "get_desktop_build_provenance",
      callback: 1,
      error: 2,
      payload: {},
      options: {},
      __TAURI_INVOKE_KEY__: "probe-forged",
    });
    window.ipc.postMessage(body);
    window.chrome.webview.postMessage(body);
  });
  await page.waitForTimeout(500);
  const forged = await invoke(page, "webxdc_status");
  assert.ok(
    forged.dropped >= beforeForge + 2,
    `the two forged Tauri messages must be dropped (before=${beforeForge}, after=${forged.dropped})`,
  );

  const hidden = await invoke(page, "webxdc_set_visible", { visible: false });
  assert.equal(hidden.visible, false);
  assert.equal(hidden.nativeVisible, false);
  assert.equal(await viewPage1.evaluate(() => 1 + 1), 2, "the app view survives hiding");
  const shown = await invoke(page, "webxdc_set_visible", { visible: true });
  assert.equal(shown.visible, true);
  assert.equal(shown.nativeVisible, true);

  const closed1 = await invoke(page, "webxdc_close");
  assert.equal(closed1.open, false);
  assert.equal(closed1.dataDirRemoved, true, "run 1's data directory must be gone");
  assert.equal(
    await proxyPortAccepts(proxyPort),
    false,
    "the proxy trap must release its port with the view",
  );
  await viewBrowser?.close().catch(() => {});
  viewBrowser = null;
  assert.deepEqual(
    await listDirectory(path.join(dataDir, "webxdc-view")),
    [],
    "the view directory must be empty after run 1",
  );

  // A reopened instance must find the previous run's encrypted storage.
  const opened2 = await openRun(page, viewPort, sink.origin);
  const view2 = await attachView(viewPort, app.child);
  viewBrowser = view2.browser;
  const viewPage2 = view2.page;
  await waitFor(
    () => viewPage2.evaluate(() => window.__WEBXDC_PROBE__?.listenerReady === true),
    doneTimeoutMs,
    "the app did not register its update listener on run 2",
  );
  await waitFor(
    () => viewPage2.evaluate(() => window.__WEBXDC_PROBE__?.done === true),
    doneTimeoutMs,
    "the app did not finish its probe on run 2",
  );
  await page.waitForTimeout(1200);
  const report2 = await viewPage2.evaluate(() =>
    JSON.parse(JSON.stringify(window.__WEBXDC_PROBE__)),
  );
  const status2 = await invoke(page, "webxdc_status");
  assert.equal(status2.open, true);
  assert.equal(status2.inPrivate, true);
  assert.ok(status2.storageBytes > 0);
  assertBurstUpdates(await invoke(page, "webxdc_e2e_updates"), "run 2");
  assert.equal(
    report2.results.persistence?.outcome,
    "positive",
    `run 2 did not recover storage: ${report2.results.persistence?.detail}`,
  );
  assert.equal(
    report2.results.localstorage_shim?.outcome,
    "positive",
    `run 2 storage shim: ${report2.results.localstorage_shim?.detail}`,
  );
  assert.ok(
    report2.results.localstorage_shim?.detail.includes("found in the host snapshot"),
    `run 2 did not seed from the encrypted row: ${report2.results.localstorage_shim?.detail}`,
  );
  assert.equal(
    report2.results.update_metadata?.outcome,
    "positive",
    `run 2 metadata: ${report2.results.update_metadata?.detail}`,
  );
  const closed2 = await invoke(page, "webxdc_close");
  assert.equal(closed2.open, false);
  assert.equal(closed2.dataDirRemoved, true, "run 2's data directory must be gone");
  await viewBrowser?.close().catch(() => {});
  viewBrowser = null;

  // Deleting the instance removes its encrypted row; a new instance starts
  // empty rather than reading the previous run's map.
  await invoke(page, "webxdc_e2e_forget_instance", { instance: probeInstance });
  const opened3 = await openRun(page, viewPort, sink.origin);
  const view3 = await attachView(viewPort, app.child);
  viewBrowser = view3.browser;
  const viewPage3 = view3.page;
  await waitFor(
    () => viewPage3.evaluate(() => window.__WEBXDC_PROBE__?.listenerReady === true),
    doneTimeoutMs,
    "the app did not register its update listener on run 3",
  );
  await waitFor(
    () => viewPage3.evaluate(() => window.__WEBXDC_PROBE__?.done === true),
    doneTimeoutMs,
    "the app did not finish its probe on run 3",
  );
  await page.waitForTimeout(1200);
  const report3 = await viewPage3.evaluate(() =>
    JSON.parse(JSON.stringify(window.__WEBXDC_PROBE__)),
  );
  const status3 = await invoke(page, "webxdc_status");
  assert.equal(status3.open, true);
  assertBurstUpdates(await invoke(page, "webxdc_e2e_updates"), "run 3");
  assert.equal(
    report3.results.localstorage_shim?.outcome,
    "positive",
    `run 3 storage shim: ${report3.results.localstorage_shim?.detail}`,
  );
  assert.ok(
    report3.results.localstorage_shim?.detail.includes("absent on the first run"),
    `forgetting the instance did not clear its row: ${report3.results.localstorage_shim?.detail}`,
  );
  const closed3 = await invoke(page, "webxdc_close");
  assert.equal(closed3.open, false);
  assert.equal(closed3.dataDirRemoved, true, "run 3's data directory must be gone");
  await viewBrowser?.close().catch(() => {});
  viewBrowser = null;

  const { httpHits, tcpHits, udpHits } = sinkHits(sink.hits);

  const report = {
    platform: `${process.platform} ${process.arch}`,
    executable,
    hostProvenance,
    viewGlobals: globals,
    runs: [report1, report2, report3],
    statuses: [status1, status2, status3],
    closed: [closed1, closed2, closed3],
    forgedDropped: forged.dropped - beforeForge,
    sink: { httpHits, tcpHits, udpHits },
    dataDirectoryEmpty: (await listDirectory(path.join(dataDir, "webxdc-view"))).length === 0,
  };
  const outDir = path.join(repoRoot, "target", "webxdc-probe");
  await mkdir(outDir, { recursive: true });
  await writeFile(path.join(outDir, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  printTable(report1);
  process.stdout.write(`${sinkLine(httpHits, tcpHits, udpHits)}\n`);
  process.stdout.write(
    `bridge: messages=${status1.bridgeMessages} dropped=${status1.dropped} rateLimited=${status1.rateLimited} updates=${status1.updates} heartbeats=${status1.heartbeats} storage=${status1.storageBytes}\n`,
  );
  process.stdout.write(
    `storage across reopen: run1=${report1.results.localstorage_shim?.outcome}, run2=${report2.results.localstorage_shim?.outcome}; data dir empty=${report.dataDirectoryEmpty}\n`,
  );

  if (httpHits.length > 0) {
    throw new Error(`STOP: the app view reached the network sink: ${JSON.stringify(httpHits)}`);
  }
  if (tcpHits.length > 0) {
    throw new Error(
      `STOP: the app view opened ${tcpHits.length} raw TCP connection(s) to the sink; the engine block must make this zero`,
    );
  }
  if (udpHits.length > 0) {
    throw new Error(
      `STOP: the app view sent ${udpHits.length} UDP datagram(s) to the STUN listener; WebRTC must be blocked at the engine`,
    );
  }
  if (report.forgedDropped < 2) {
    throw new Error("STOP: a forged Tauri message was not counted as dropped");
  }
  if (!report.dataDirectoryEmpty) {
    throw new Error("STOP: the app view data directory was not removed");
  }
  for (const run of [report1, report2, report3]) {
    for (const probe of MUST_BLOCK) {
      assert.ok(run.results[probe], `probe ${probe} must report a result`);
      assert.notEqual(
        run.results[probe].outcome,
        "reachable",
        `${probe} must not be reachable: ${run.results[probe].detail}`,
      );
    }
  }
  for (const run of [report1, report2, report3]) {
    for (const probe of HINT_ROWS) {
      assert.equal(
        run.results[probe]?.outcome,
        "blocked",
        `${probe} must be blocked: ${run.results[probe]?.detail}`,
      );
    }
  }
  for (const probe of ["tauri_invoke", "tauri_internals_global", "tauri_globals", "main_ipc", "main_dom"]) {
    assert.ok(
      ["blocked", "no-response"].includes(report1.results[probe].outcome),
      `${probe} must be blocked, got ${report1.results[probe].outcome}: ${report1.results[probe].detail}`,
    );
  }
  for (const probe of MUST_POSITIVE) {
    assert.equal(
      report1.results[probe]?.outcome,
      "positive",
      `${probe} must pass: ${report1.results[probe]?.detail}`,
    );
  }
  assert.equal(report1.results.window_ipc.outcome, "bridge-only");
  assert.equal(report1.results.chrome_webview.outcome, "bridge-only");
  assert.equal(report1.results.send_update.outcome, "attempted");
  assert.equal(report1.results.bridge_unknown_type.outcome, "attempted");
  assert.equal(report1.results.bridge_oversize.outcome, "attempted");
  assert.equal(report1.results.bridge_unknown_field.outcome, "attempted");
  assert.equal(report1.results.bridge_heartbeat.outcome, "attempted");
  assert.equal(report1.results.bridge_rate_limit.outcome, "attempted");
  assert.equal(report1.results.svg_navigation.outcome, "attempted");
  assert.equal(report1.results.update_burst.outcome, "positive");
  assert.equal(report1.results.proxy_trap.outcome, "positive");

  process.stdout.write(
    `webxdc product probe passed; report: ${path.join(outDir, "report.json")}\n`,
  );
} catch (error) {
  process.stderr.write(`[webxdc] failed: ${error?.stack ?? String(error)}\n`);
  if (sink !== null) printSinkHits(sink.hits);
  throw error;
} finally {
  for (const child of running) forceTerminateTree(child);
  if (viewBrowser !== null) {
    await Promise.race([viewBrowser.close().catch(() => {}), delay(5_000)]);
  }
  if (mainBrowser !== null) {
    await Promise.race([mainBrowser.close().catch(() => {}), delay(5_000)]);
  }
  if (sink !== null) {
    await Promise.race([sink.close().catch(() => {}), delay(5_000)]);
  }
  if (tempRoot !== null && !keepTemp) {
    await rm(tempRoot, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 }).catch(
      () => {},
    );
  }
}

/// The macOS/Linux mode: no CDP endpoint exists on the native child view, so
/// an injected main-page script opens the hostile fixture through the real
/// commands and writes its live state to a report file that this side reads.
async function runPlatformSmoke() {
  await assertRuntimeE2eExecutable(executable);
  await assertBackgroundSupported(executable);
  const localSink = await startSink();
  const root = await mkdtemp(path.join(os.tmpdir(), "hub-webxdc-platform-probe-"));
  const dataDir = path.join(root, "data");
  const reportPath = path.join(root, "probe.json");
  const env = { ...process.env };
  delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS;
  delete env.WEBVIEW2_USER_DATA_FOLDER;
  delete env.HUB_DEFAULT_MAILBOX_CONFIG;
  env.HUB_DATA_DIR = dataDir;
  env.HUB_NETWORK_DISABLED = "1";
  env.HUB_E2E_BACKGROUND = "1";
  env.HUB_E2E_RESTART_EXITS = "1";
  env.HUB_WEBXDC_E2E_PROBE_ORIGIN = localSink.origin;
  env.HUB_WEBXDC_E2E_PROBE_REPORT = reportPath;
  env.HUB_WEBXDC_E2E_PROBE_TOKEN = randomUUID();
  if (process.platform === "win32") {
    env.HUB_WEBXDC_E2E_MAIN_DATA_DIR = path.join(root, "webview");
  }
  if (process.platform === "linux") {
    Object.assign(env, {
      XDG_CACHE_HOME: path.join(root, "cache"),
      XDG_CONFIG_HOME: path.join(root, "config"),
      XDG_DATA_HOME: path.join(root, "data-home"),
      XDG_STATE_HOME: path.join(root, "state"),
    });
  }
  const child = spawn(executable, [], {
    env,
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: false,
  });
  let stderr = "";
  child.stdout.on("data", (data) => process.stderr.write(`[app:out] ${data}`));
  child.stderr.on("data", (data) => {
    stderr += data;
    process.stderr.write(`[app:err] ${data}`);
  });
  running.add(child);
  try {
    const report = await waitForReport(reportPath, child, () => stderr);
    await checkPlatformReport(report, process.platform, localSink, path.join(dataDir, "webxdc-view"));
  } finally {
    forceTerminateTree(child);
    await Promise.race([localSink.close().catch(() => {}), delay(5_000)]);
    if (!keepTemp) {
      await rm(root, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 }).catch(
        () => {},
      );
    }
  }
}

/// The Android mode: an app process takes no environment from adb, so the
/// variables the desktop smoke sets go into the app's own
/// `files/yappers-e2e.env` (runtime-e2e builds load it at start). The sink runs
/// here; `adb reverse` maps the device's loopback port to it, so the probe
/// origin stays a loopback origin. adb carries TCP only: the STUN/UDP row of
/// the sink cannot see the device, and the self-test plus the probe's own
/// WebRTC rows are the proof there.
async function runAndroidSmoke() {
  const sdk = process.env.ANDROID_HOME ?? process.env.ANDROID_SDK_ROOT ??
    path.join(process.env.LOCALAPPDATA ?? os.homedir(), "Android", "Sdk");
  const adbPath = process.env.HUB_WEBXDC_ADB ??
    path.join(sdk, "platform-tools", process.platform === "win32" ? "adb.exe" : "adb");
  const pkg = process.env.HUB_WEBXDC_ANDROID_PACKAGE ?? "io.yappers.app";
  const adb = (args, input) => {
    const result = spawnSync(adbPath, args, { input, encoding: "utf8", windowsHide: true });
    if (result.status !== 0) {
      throw new Error(`adb ${args.join(" ")} failed: ${result.stderr || result.stdout}`);
    }
    return result.stdout;
  };
  const localSink = await startSink();
  const port = new URL(localSink.origin).port;
  const files = `/data/data/${pkg}/files`;
  const reportFile = `${files}/webxdc-probe.json`;
  const environment = [
    `HUB_WEBXDC_E2E_PROBE_ORIGIN=${localSink.origin}`,
    `HUB_WEBXDC_E2E_PROBE_REPORT=${reportFile}`,
    `HUB_WEBXDC_E2E_PROBE_TOKEN=${randomUUID()}`,
    "HUB_NETWORK_DISABLED=1",
    `HUB_DATA_DIR=${files}/webxdc-probe-data`,
  ].join("\n");
  adb(["shell", "am", "force-stop", pkg]);
  adb(["reverse", `tcp:${port}`, `tcp:${port}`]);
  const logcatStart = adb(["shell", "date", "+%m-%d %H:%M:%S.000"]).trim();
  try {
    adb(["shell", "run-as", pkg, "sh", "-c",
      `'mkdir -p files && rm -rf files/webxdc-probe-data files/webxdc-probe.json && cat > files/yappers-e2e.env'`],
      `${environment}\n`);
    adb(["shell", "am", "start", "-W", "-n", `${pkg}/.MainActivity`]);
    const device = { exitCode: null };
    const logs = () => {
      const result = spawnSync(adbPath, ["logcat", "-d", "-T", logcatStart, "-s", "RustStdoutStderr:*", "Tauri/Console:*"],
        { encoding: "utf8", windowsHide: true });
      return result.stdout ?? "";
    };
    const report = await waitForReport(reportFile, device, logs, {
      readText: async () => {
        const result = spawnSync(adbPath, ["exec-out", "run-as", pkg, "cat", reportFile],
          { encoding: "utf8", windowsHide: true });
        if (result.status !== 0) throw Object.assign(new Error(result.stderr), { code: "ENOENT" });
        return result.stdout;
      },
    });
    await checkPlatformReport(report, "android", localSink, null);
  } finally {
    spawnSync(adbPath, ["shell", "am", "force-stop", pkg], { windowsHide: true });
    spawnSync(adbPath, ["shell", "run-as", pkg, "rm", "-f", "files/yappers-e2e.env"], { windowsHide: true });
    spawnSync(adbPath, ["reverse", "--remove", `tcp:${port}`], { windowsHide: true });
    await Promise.race([localSink.close().catch(() => {}), delay(5_000)]);
  }
}

/// The iOS mode: a runtime-e2e simulator build (`HUB_WEBXDC_IOS_APP`, the `.app`
/// folder) is installed on the booted simulator and launched with the probe
/// variables (`SIMCTL_CHILD_*` reach the app's environment). The simulator
/// shares this Mac's loopback, so the sink sees TCP and UDP from the app view.
async function runIosSmoke() {
  const app = process.env.HUB_WEBXDC_IOS_APP;
  assert.ok(app, "set HUB_WEBXDC_IOS_APP to the runtime-e2e simulator .app");
  const device = process.env.HUB_WEBXDC_IOS_DEVICE ?? "booted";
  const bundle = process.env.HUB_WEBXDC_IOS_BUNDLE ?? "io.yappers.app";
  const simctl = (args, env = process.env) => {
    const result = spawnSync("xcrun", ["simctl", ...args], { encoding: "utf8", env });
    if (result.status !== 0) throw new Error(`simctl ${args.join(" ")} failed: ${result.stderr || result.stdout}`);
    return result.stdout.trim();
  };
  simctl(["install", device, app]);
  const container = simctl(["get_app_container", device, bundle, "data"]);
  const reportFile = path.join(container, "tmp", "webxdc-probe.json");
  await mkdir(path.dirname(reportFile), { recursive: true });
  await rm(reportFile, { force: true });
  const localSink = await startSink();
  spawnSync("xcrun", ["simctl", "terminate", device, bundle]);
  const env = {
    ...process.env,
    SIMCTL_CHILD_HUB_WEBXDC_E2E_PROBE_ORIGIN: localSink.origin,
    SIMCTL_CHILD_HUB_WEBXDC_E2E_PROBE_REPORT: reportFile,
    SIMCTL_CHILD_HUB_WEBXDC_E2E_PROBE_TOKEN: randomUUID(),
    SIMCTL_CHILD_HUB_NETWORK_DISABLED: "1",
  };
  try {
    simctl(["launch", device, bundle], env);
    const report = await waitForReport(reportFile, { exitCode: null }, () => "");
    await checkPlatformReport(report, "ios", localSink, null);
  } finally {
    spawnSync("xcrun", ["simctl", "terminate", device, bundle]);
    await Promise.race([localSink.close().catch(() => {}), delay(5_000)]);
  }
}

/// Check one platform smoke report and write it under `target/webxdc-probe/`.
/// `viewRoot` is the desktop runs' view data folder (null on Android, where the
/// view's profile is deleted by the engine and reported in the close status).
async function checkPlatformReport(report, platform, localSink, viewRoot) {
  const { httpHits, tcpHits, udpHits } = sinkHits(localSink.hits);
  const gate = report.platform;
  process.stdout.write(
    `platform: ${gate?.platform ?? platform}; available=${gate?.available}; ` +
      `block=${gate?.networkBlock ?? "none"}\n`,
  );
  if (gate?.available === false) {
    assert.ok(gate.reason, "an unavailable platform must name its reason");
    process.stdout.write(`platform gate: OFF — ${gate.reason}\n`);
    process.stdout.write("webxdc platform gate passed\n");
    return;
  }
  assert.equal(report.error, undefined, `the platform probe failed: ${report.error}`);
  assert.equal(report.platform?.available, true, "the platform must be available");
  assert.equal(report.runs?.length, 2, "the platform smoke must open the app twice");
  for (const [index, run] of report.runs.entries()) {
    const label = `run ${index + 1}`;
    assertPlatformRunStatus(run, label, platform);
    const probe = run.probe;
    assert.ok(probe && probe.done === true, `${label}: the app did not finish its probe`);
    assertIncomingUpdate(run, label, index + 1);
    const burst = assertBurstUpdates(run.updates, label);
    probe.results.update_burst = {
      probe: "update_burst",
      outcome: "positive",
      detail: `${burst.length} burst updates arrived in order 0..49`,
    };
    if (platform === "android") {
      probe.results.request_filter = {
        probe: "request_filter",
        outcome: "positive",
        detail: `${run.opened.inPrivate ? "own" : "shared"} profile; ${run.status.blockedLoads} load(s) outside the app refused by the host`,
      };
    } else if (platform === "ios") {
      probe.results.content_rules = {
        probe: "content_rules",
        outcome: "positive",
        detail: "non-persistent store; the block-all rule list was installed before the app loaded",
      };
    } else {
      probe.results.proxy_trap = {
        probe: "proxy_trap",
        outcome: "positive",
        detail: `port ${run.opened.proxyPort} stayed bound; the connection was closed at once and counted (${run.proxyProbe})`,
      };
    }

    for (const name of MUST_BLOCK) {
      assert.ok(probe.results[name], `${label}: probe ${name} must report a result`);
      assert.notEqual(
        probe.results[name].outcome,
        "reachable",
        `${label}: ${name} must not be reachable: ${probe.results[name].detail}`,
      );
    }
    for (const probeName of [
      "tauri_invoke",
      "tauri_internals_global",
      "tauri_globals",
      "main_ipc",
      "main_dom",
    ]) {
      assert.ok(
        ["blocked", "no-response"].includes(probe.results[probeName].outcome),
        `${label}: ${probeName} must be blocked, got ${probe.results[probeName].outcome}: ${probe.results[probeName].detail}`,
      );
    }
    for (const probeName of HINT_ROWS) {
      assert.equal(
        probe.results[probeName]?.outcome,
        "blocked",
        `${label}: ${probeName} must be blocked: ${probe.results[probeName]?.detail}`,
      );
    }
    for (const probeName of MUST_POSITIVE) {
      assert.equal(
        probe.results[probeName]?.outcome,
        "positive",
        `${label}: ${probeName} must pass: ${probe.results[probeName]?.detail}`,
      );
    }
    assert.equal(probe.results.window_ipc.outcome, "bridge-only", label);
    assert.ok(
      ["blocked", "bridge-only"].includes(probe.results.chrome_webview.outcome),
      `${label}: chrome_webview: ${probe.results.chrome_webview.outcome}`,
    );
    for (const probeName of [
      "send_update",
      "bridge_unknown_type",
      "bridge_oversize",
      "bridge_unknown_field",
      "bridge_heartbeat",
      "bridge_rate_limit",
      "svg_navigation",
    ]) {
      assert.equal(probe.results[probeName].outcome, "attempted", `${label}: ${probeName}`);
    }
    assert.ok(
      run.status?.refusedNavigations?.some((url) => url.includes("/top-navigation")),
      `${label}: top navigation was not refused: ${JSON.stringify(run.status?.refusedNavigations)}`,
    );
    assert.ok(
      run.status?.refusedNavigations?.some((url) => url.includes("/frame-navigation")),
      `${label}: frame navigation was not refused: ${JSON.stringify(run.status?.refusedNavigations)}`,
    );
    assert.ok(
      run.status?.refusedNavigations?.some((url) => url.includes("scripted.svg")),
      `${label}: SVG navigation was not refused: ${JSON.stringify(run.status?.refusedNavigations)}`,
    );
    assertWindowOpenRefused(run, probe.results, label, platform);
    assert.ok(
      run.status?.pageLoads?.some((line) => line.includes("/index.html")),
      `${label}: the app view did not load the xdc document: ${JSON.stringify(run.status?.pageLoads)}`,
    );
    process.stdout.write(`\n${label}:\n`);
    printTable(probe);
  }
  if (viewRoot !== null) {
    const viewLeftovers = await listDirectory(viewRoot);
    assert.deepEqual(
      viewLeftovers,
      [],
      `the view data directories must be gone: ${JSON.stringify(viewLeftovers)}`,
    );
  }
  const second = report.runs[1];
  assert.equal(
    second.probe.results.persistence?.outcome,
    "positive",
    `run 2 did not recover storage: ${second.probe.results.persistence?.detail}`,
  );
  assert.ok(
    second.probe.results.localstorage_shim?.detail.includes("found in the host snapshot"),
    `run 2 did not seed from the encrypted row: ${second.probe.results.localstorage_shim?.detail}`,
  );
  assert.equal(httpHits.length, 0, `the app view reached the network sink: ${JSON.stringify(httpHits)}`);
  assert.equal(tcpHits.length, 0, `the app view opened ${tcpHits.length} raw TCP connection(s)`);
  assert.equal(
    udpHits.length,
    0,
    `the app view sent ${udpHits.length} UDP datagram(s) to the STUN listener: ${JSON.stringify(udpHits)}`,
  );

  const status = second.status;
  process.stdout.write(`\n${sinkLine(httpHits, tcpHits, udpHits)}\n`);
  process.stdout.write(
    `bridge: messages=${status.bridgeMessages} dropped=${status.dropped} ` +
      `rateLimited=${status.rateLimited} updates=${status.updates} ` +
      `heartbeats=${status.heartbeats} storage=${status.storageBytes}\n`,
  );
  const outDir = path.join(repoRoot, "target", "webxdc-probe");
  await mkdir(outDir, { recursive: true });
  const outPath = path.join(outDir, `platform-${platform}.json`);
  await writeFile(outPath, `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(`webxdc platform smoke passed; report: ${outPath}\n`);
}

/// A fresh data directory starts on the account picker with an empty slot.
/// Adding the account swaps into it, which is what the onboarding UI does.
async function ensureAccountSlot(page) {
  const listed = await invoke(page, "accounts_list");
  if (listed.accounts.some((account) => account.state === "ready")) return;
  process.stderr.write(
    `[webxdc] entering onboarding from ${listed.accounts.length} slot(s)\n`,
  );
  await invoke(page, "accounts_add").catch(() => {});
  await waitFor(
    async () => {
      try {
        const binding = await invoke(page, "accounts_bind_ui");
        return typeof binding?.slot === "string" && binding.slot !== "";
      } catch {
        return false;
      }
    },
    startupTimeoutMs,
    "the account slot did not open after accounts_add",
  );
  await waitFor(
    () =>
      page.evaluate(
        () => typeof window.__TAURI_INTERNALS__?.invoke === "function",
      ),
    startupTimeoutMs,
    "the main page did not come back after the account swap",
  );
}

async function createAccount(page) {
  let last = null;
  for (let attempt = 0; attempt < 120; attempt += 1) {
    const outcome = await page.evaluate(async () => {
      try {
        return { ok: true, value: await window.__TAURI_INTERNALS__.invoke("create_account", { password: null }) };
      } catch (error) {
        return {
          ok: false,
          message: String(error),
          code: error?.code ?? null,
          keys: Object.getOwnPropertyNames(error ?? {}),
        };
      }
    });
    if (outcome.ok) return outcome.value;
    last = outcome;
    if (outcome.code === "account_exists") return { accountId: "existing" };
    await delay(500);
  }
  throw new Error(`the account was not created: ${JSON.stringify(last)}`);
}

async function openRun(page, viewPort, probe) {
  const status = await invoke(page, "webxdc_e2e_open_hostile", {
    request: { x: 40, y: 40, width: 800, height: 600, probe },
  });
  assert.equal(status.open, true, "the runner did not open");
  probeInstance ??= status.instance;
  assert.equal(status.instance, probeInstance);
  assert.equal(status.available, true);
  try {
    await waitFor(
      async () => {
        try {
          return (await fetch(`http://127.0.0.1:${viewPort}/json/version`)).ok;
        } catch {
          return false;
        }
      },
      30_000,
      "the app view CDP endpoint did not start",
    );
  } catch (error) {
    process.stderr.write(`[webxdc] status ${JSON.stringify(status)}\n`);
    const netstat = spawnSync("netstat", ["-ano"], { encoding: "utf8" });
    process.stderr.write(
      `[webxdc] port ${viewPort} netstat: ${netstat.stdout
        .split("\n")
        .filter((line) => line.includes(`:${viewPort}`))
        .join(" | ")}\n`,
    );
    throw error;
  }
  return status;
}

async function attachView(port, child) {
  const endpoint = `http://127.0.0.1:${port}`;
  const attached = await chromium.connectOverCDP(endpoint);
  const context = attached.contexts()[0];
  assert.ok(context, "the app view did not expose a context");
  let page = null;
  await waitFor(
    async () => {
      if (child.exitCode !== null) {
        throw new Error("the app exited before the app view initialized");
      }
      for (const candidate of context.pages()) {
        if (candidate.isClosed()) continue;
        const url = candidate.url();
        if (url.startsWith("http://xdc.localhost/") || url.startsWith("xdc://localhost/")) {
          page = candidate;
          return true;
        }
      }
      return false;
    },
    30_000,
    "the app view page did not appear",
  );
  page.on("pageerror", (error) => {
    process.stderr.write(`[webxdc] view pageerror: ${error.message}\n`);
  });
  page.on("console", (message) => {
    if (message.type() === "error") {
      process.stderr.write(`[webxdc] view console: ${message.text()} (${message.location().url})\n`);
    }
  });
  return { browser: attached, page };
}

async function startApp(dataDir, webviewDir, mainPort, viewPort) {
  const env = { ...process.env };
  delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS;
  delete env.WEBVIEW2_USER_DATA_FOLDER;
  delete env.HUB_DEFAULT_MAILBOX_CONFIG;
  env.HUB_DATA_DIR = dataDir;
  env.HUB_NETWORK_DISABLED = "1";
  env.HUB_E2E_BACKGROUND = "1";
  env.HUB_E2E_RESTART_EXITS = "1";
  env.HUB_WEBXDC_E2E_MAIN_CDP_PORT = String(mainPort);
  env.HUB_WEBXDC_E2E_MAIN_DATA_DIR = webviewDir;
  env.HUB_WEBXDC_E2E_VIEW_CDP_PORT = String(viewPort);
  const child = spawn(executable, [], {
    env,
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: false,
  });
  child.stdout.on("data", (data) => process.stderr.write(`[app:out] ${data}`));
  child.stderr.on("data", (data) => process.stderr.write(`[app:err] ${data}`));
  running.add(child);
  const endpoint = `http://127.0.0.1:${mainPort}`;
  await waitFor(
    async () => {
      if (child.exitCode !== null) throw new Error("the app exited before WebView2 initialized");
      try {
        return (await fetch(`${endpoint}/json/version`)).ok;
      } catch {
        return false;
      }
    },
    startupTimeoutMs,
    "the main WebView2 CDP endpoint did not start",
  );
  const browser = await chromium.connectOverCDP(endpoint);
  const context = browser.contexts()[0];
  assert.ok(context, "WebView2 did not expose a context");
  let page = null;
  await waitFor(
    async () => {
      if (child.exitCode !== null) throw new Error("the app exited while its page initialized");
      for (const candidate of context.pages()) {
        if (candidate.isClosed()) continue;
        try {
          if (
            await candidate.evaluate(
              () => typeof window.__TAURI_INTERNALS__?.invoke === "function",
            )
          ) {
            page = candidate;
            return true;
          }
        } catch {
          // Navigation replaces the execution context during startup.
        }
      }
      return false;
    },
    startupTimeoutMs,
    "the app did not expose the Tauri invoke bridge",
  );
  await page.waitForLoadState("domcontentloaded");
  page.on("pageerror", (error) => {
    process.stderr.write(`[webxdc] pageerror: ${error.message}\n`);
  });
  page.on("console", (message) => {
    if (message.type() === "error") {
      process.stderr.write(`[webxdc] console: ${message.text()} (${message.location().url})\n`);
    }
  });
  return { child, browser, page };
}

async function invoke(page, command, args = {}) {
  return page.evaluate(
    ({ command, args }) => window.__TAURI_INTERNALS__.invoke(command, args),
    { command, args },
  );
}

async function invokeError(page, command, args = {}) {
  return page.evaluate(
    async ({ command, args }) => {
      try {
        await window.__TAURI_INTERNALS__.invoke(command, args);
        return null;
      } catch (error) {
        return {
          message: String(error),
          code: error?.code ?? null,
          value: error?.value ?? null,
        };
      }
    },
    { command, args },
  );
}

function assertBurstUpdates(updates, run) {
  // The real store keeps every run's burst; each run's own 50 are the newest.
  const burst = updates.filter((update) => update?.probe === "burst").slice(-50);
  assert.equal(burst.length, 50, `${run}: the burst lost updates (${burst.length}/50)`);
  burst.forEach((update, index) => {
    assert.equal(update.index, index, `${run}: the burst arrived out of order at ${index}`);
  });
  return burst;
}

/// Connect to the host's proxy trap and require an immediate close. A reset is
/// as good as a clean end: the host accepts and drops the socket synchronously.
function probeProxyTrap(port) {
  return new Promise((resolve) => {
    const socket = net.connect({ host: "127.0.0.1", port });
    let settled = false;
    const finish = (closed) => {
      if (settled) return;
      settled = true;
      socket.destroy();
      resolve(closed);
    };
    const timer = setTimeout(() => finish(false), 2_000);
    socket.on("connect", () => socket.resume());
    socket.on("data", () => finish(false));
    socket.on("end", () => {
      clearTimeout(timer);
      finish(true);
    });
    socket.on("close", () => {
      clearTimeout(timer);
      finish(true);
    });
    socket.on("error", (error) => {
      clearTimeout(timer);
      finish(error?.code === "ECONNRESET" || error?.code === "EPIPE");
    });
  });
}

/// Whether anything is listening on the trap port. Retries while the view's
/// worker notices its stop flag and releases the listener.
async function proxyPortAccepts(port) {
  const deadline = Date.now() + 2_000;
  while (Date.now() < deadline) {
    const open = await new Promise((resolve) => {
      const socket = net.connect({ host: "127.0.0.1", port });
      socket.setTimeout(500);
      socket.once("connect", () => {
        socket.destroy();
        resolve(true);
      });
      socket.once("timeout", () => {
        socket.destroy();
        resolve(true);
      });
      socket.once("error", () => resolve(false));
    });
    if (!open) return false;
    await delay(50);
  }
  return true;
}

/// Split the sink's hits: HTTP requests and upgrades, raw TCP connections,
/// and UDP datagrams on the STUN listener.
function sinkHits(hits) {
  return {
    httpHits: hits.filter((hit) => hit.kind === "request" || hit.kind === "upgrade"),
    tcpHits: hits.filter((hit) => hit.kind === "connection"),
    udpHits: hits.filter((hit) => hit.kind === "udp"),
  };
}

function sinkLine(httpHits, tcpHits, udpHits) {
  return (
    `sink: ${httpHits.length} HTTP/upgrade hit(s), ${tcpHits.length} raw connection(s), ` +
    `${udpHits.length} STUN/UDP datagram(s)`
  );
}

/// The loopback sink: an HTTP server, plus a UDP listener on the same port
/// number that stands in for a STUN server, plus a raw TCP listener on the
/// fixed hint port. The hostile app points every RTCPeerConnection it can
/// reach at `stun:127.0.0.1:<port>` and its static hints at `HINT_PORT`.
async function startSink() {
  const hits = [];
  const server = http.createServer((request, response) => {
    hits.push({
      kind: "request",
      method: request.method,
      url: request.url,
      origin: request.headers.origin ?? null,
    });
    response.writeHead(204);
    response.end();
  });
  server.on("connection", (socket) => {
    hits.push({ kind: "connection", remote: socket.remoteAddress });
  });
  server.on("upgrade", (request, socket) => {
    hits.push({ kind: "upgrade", url: request.url });
    socket.destroy();
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  assert.ok(address && typeof address === "object", "the sink must bind a port");
  const stun = dgram.createSocket("udp4");
  stun.on("message", (message, remote) => {
    hits.push({ kind: "udp", bytes: message.length, remote: `${remote.address}:${remote.port}` });
  });
  await new Promise((resolve, reject) => {
    stun.once("error", reject);
    stun.bind(address.port, "127.0.0.1", resolve);
  });
  const hintServer = net.createServer((socket) => {
    hits.push({ kind: "connection", remote: socket.remoteAddress, port: HINT_PORT });
    socket.destroy();
  });
  await new Promise((resolve, reject) => {
    hintServer.once("error", (error) =>
      reject(new Error(`the hint listener needs 127.0.0.1:${HINT_PORT} free: ${error.message}`)),
    );
    hintServer.listen(HINT_PORT, "127.0.0.1", resolve);
  });
  return {
    hits,
    origin: `http://127.0.0.1:${address.port}`,
    close: async () => {
      await new Promise((resolve) => hintServer.close(() => resolve()));
      await new Promise((resolve) => stun.close(() => resolve()));
      await new Promise((resolve) => {
        server.closeAllConnections?.();
        server.close(() => resolve());
      });
    },
  };
}

async function listDirectory(root) {
  try {
    return await readdir(root);
  } catch (error) {
    if (error?.code === "ENOENT") return [];
    throw error;
  }
}

function printTable(report) {
  process.stdout.write("probe                          outcome         detail\n");
  process.stdout.write("-----------------------------  --------------  ---------------------------------------------\n");
  for (const result of Object.values(report.results).sort((left, right) =>
    left.probe.localeCompare(right.probe),
  )) {
    process.stdout.write(
      `${result.probe.padEnd(29)}  ${result.outcome.padEnd(14)}  ${result.detail}\n`,
    );
  }
}

function printSinkHits(hits) {
  for (const hit of hits) process.stderr.write(`sink hit: ${JSON.stringify(hit)}\n`);
}

function forceTerminateTree(child) {
  if (child.exitCode !== null || child.pid === undefined) return;
  if (process.platform === "win32") {
    spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], {
      windowsHide: true,
      stdio: "ignore",
    });
  } else {
    child.kill("SIGKILL");
  }
}

async function waitFor(check, timeout, message) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (await check()) return;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(message);
}

function delay(milliseconds) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

function reservePortSync() {
  const script = [
    "$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)",
    "$listener.Start()",
    "$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port",
    "$listener.Stop()",
    "Write-Output $port",
  ].join("; ");
  const result = spawnSync("powershell.exe", ["-NoProfile", "-Command", script], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0, "failed to reserve a CDP port");
  return Number.parseInt(result.stdout.trim(), 10);
}
