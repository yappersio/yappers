// Off-screen screen-share frame-rate probe (owner report 2026-11-19).
//
// Build the probe page, then run:
//
//   npm run build:web
//   npm run build:screen-fps-probe
//   cargo build --release -p hub-desktop --features runtime-e2e --bin hub-desktop
//   copy <target>\release\hub-desktop.exe <target>\release\yappers.exe
//   node e2e/screen-fps-probe.mjs --seconds 20
//
// This is the whole-screen case in the runtime-e2e WebView2 app: one app tree,
// always off-screen and unfocused (`HUB_E2E_BACKGROUND=1`), a private WebView2
// profile and `--auto-select-screen-capture-source`. The window case is
// `e2e/screen-fps-probe/window-probe.mjs`: the app's own Tauri/WebView2 window
// refuses Windows Graphics Capture with NotReadableError, so that case uses one
// off-screen Edge window as both the 60 Hz canvas fixture and the capturer.
// Every tree is killed by its profile path in a `finally`, on SIGINT and on a
// 120 s guard, and the profile folder is removed.

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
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

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
/** The product's own WebView2 arguments: the probe measures what the app ships. */
const productBrowserArgs = (() => {
  const config = JSON.parse(
    readFileSync(path.join(desktopDir, "src-tauri", "tauri.conf.json"), "utf8"),
  );
  const main = config.app?.windows?.find((window) => window.label === "main");
  return typeof main?.additionalBrowserArgs === "string" ? main.additionalBrowserArgs : "";
})();
const args = process.argv.slice(2);

function option(name, fallback) {
  const index = args.indexOf(`--${name}`);
  return index >= 0 && args[index + 1] !== undefined ? args[index + 1] : fallback;
}

const seconds = Number(option("seconds", "20"));
assert.ok(Number.isInteger(seconds) && seconds > 0, "--seconds must be a positive integer");
const bestFor = option("best-for", "motion");
assert.ok(bestFor === "motion" || bestFor === "text", "--best-for must be motion or text");
const caseList = option("cases", "screen")
  .split(",")
  .map((value) => value.trim())
  .filter(Boolean);
assert.ok(
  caseList.length === 1 && caseList[0] === "screen",
  "this probe measures the screen case; the window case is e2e/screen-fps-probe/window-probe.mjs",
);
const outFile = path.resolve(
  repoRoot,
  option("out", path.join("target", "screen-fps-probe", `probe-${Date.now()}.json`)),
);
const executable =
  process.env.HUB_SCREEN_FPS_PROBE_EXE ??
  path.join(
    runtimeTargetDirectory(repoRoot),
    "release",
    process.platform === "win32" ? "yappers.exe" : "yappers",
  );

let current = null;

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function killTree(child) {
  if (child === null || child.exitCode !== null) return;
  if (process.platform === "win32") {
    spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], {
      stdio: "ignore",
      windowsHide: true,
    });
  } else {
    child.kill("SIGKILL");
  }
}

/** Every process whose command line names `profile` (the browser's own tree). */
function profileProcesses(profile) {
  if (process.platform !== "win32") return [];
  const escaped = profile.replaceAll("'", "''");
  const command = [
    "$items = Get-CimInstance Win32_Process |",
    `Where-Object { $_.CommandLine -like '*${escaped}*' -and`,
    "$_.Name -notin @('powershell.exe','bash.exe','conhost.exe') } |",
    "Select-Object ProcessId,Name;",
    "$items | ConvertTo-Json -Compress",
  ].join(" ");
  const result = spawnSync("powershell.exe", ["-NoProfile", "-Command", command], {
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.status !== 0 || result.stdout.trim() === "") return [];
  const parsed = JSON.parse(result.stdout);
  return Array.isArray(parsed) ? parsed : [parsed];
}

function killProfileProcesses(profile) {
  for (const entry of profileProcesses(profile)) {
    spawnSync("taskkill", ["/pid", String(entry.ProcessId), "/T", "/F"], {
      stdio: "ignore",
      windowsHide: true,
    });
  }
}

async function waitForNoProfileProcesses(profile, timeoutMs) {
  const started = Date.now();
  for (;;) {
    if (profileProcesses(profile).length === 0) return true;
    if (Date.now() - started > timeoutMs) return false;
    await sleep(200);
  }
}

async function reservePort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

async function waitFor(check, timeoutMs, what) {
  const started = Date.now();
  for (;;) {
    if (await check()) return;
    if (Date.now() - started > timeoutMs) throw new Error(`timed out: ${what}`);
    await sleep(250);
  }
}

function browserArguments(port) {
  return [
    // The app's own arguments, then only what the probe needs to choose the
    // screen and to read the capturer it chose. Nothing here replaces the
    // product's background, occlusion or feature switches.
    productBrowserArgs,
    `--remote-debugging-port=${port}`,
    "--lang=en-US",
    "--enable-logging=stderr",
    "--v=1",
    "--auto-select-screen-capture-source",
  ].filter(Boolean).join(" ");
}

async function startApp(dataDir, webviewDir, port, logFile) {
  const env = { ...process.env };
  delete env.WEBVIEW2_BROWSER_EXECUTABLE_FOLDER;
  env.HUB_DATA_DIR = dataDir;
  env.HUB_NETWORK_DISABLED = "1";
  env.HUB_E2E_BACKGROUND = "1";
  env.HUB_E2E_RESTART_EXITS = "1";
  env.HUB_WEBXDC_E2E_MAIN_DATA_DIR = webviewDir;
  // The runtime-e2e build keeps these; a product build strips them.
  env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = browserArguments(port);
  env.WEBVIEW2_USER_DATA_FOLDER = webviewDir;
  const log = await import("node:fs").then((fs) => fs.createWriteStream(logFile));
  const child = spawn(executable, [], {
    env,
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
  child.stdout.pipe(log);
  child.stderr.pipe(log);
  child.on("exit", () => log.end());
  current.app = child;
  return child;
}

async function attach(port, child) {
  const endpoint = `http://127.0.0.1:${port}`;
  await waitFor(
    async () => {
      if (child.exitCode !== null) throw new Error("the app exited before WebView2 started");
      try {
        return (await fetch(`${endpoint}/json/version`)).ok;
      } catch {
        return false;
      }
    },
    90_000,
    "the main WebView2 CDP endpoint did not start",
  );
  const browser = await chromium.connectOverCDP(endpoint);
  current.browser = browser;
  const context = browser.contexts()[0];
  assert.ok(context, "WebView2 exposed no context");
  let page = null;
  await waitFor(
    async () => {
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
    90_000,
    "the app did not expose the Tauri invoke bridge",
  );
  await page.waitForLoadState("domcontentloaded");
  return { browser, page };
}

async function invoke(page, command, payload = {}) {
  return page.evaluate(
    ({ command, payload }) => window.__TAURI_INTERNALS__.invoke(command, payload),
    { command, payload },
  );
}

/** The app's own top-level window: visible, off-screen, and the window case's source. */
async function ensureAccount(page) {
  const listed = await invoke(page, "accounts_list");
  if (listed.accounts.some((account) => account.state === "ready")) return;
  await invoke(page, "accounts_add").catch(() => undefined);
  await waitFor(
    async () => {
      try {
        const binding = await invoke(page, "accounts_bind_ui");
        return typeof binding?.slot === "string" && binding.slot !== "";
      } catch {
        return false;
      }
    },
    60_000,
    "the account slot did not open",
  );
  for (let attempt = 0; attempt < 120; attempt += 1) {
    const outcome = await page.evaluate(async () => {
      try {
        return {
          ok: true,
          value: await window.__TAURI_INTERNALS__.invoke("create_account", { password: null }),
        };
      } catch (error) {
        return { ok: false, code: error?.code ?? null, message: String(error) };
      }
    });
    if (outcome.ok || outcome.code === "account_exists") return;
    await sleep(500);
  }
  throw new Error("the probe account was not created");
}

async function runInPage(page, surface, bestFor) {
  // A real click, not page.evaluate: getDisplayMedia needs transient user activation.
  await page.evaluate(
    ({ seconds, surface, bestFor }) => {
      const button = document.createElement("button");
      button.id = "__screen_fps_probe_start";
      button.textContent = "probe";
      button.style.cssText =
        "position:fixed;left:0;top:0;width:2px;height:2px;opacity:0.01;z-index:2147483647";
      button.addEventListener("click", () => {
        window.__screenFpsProbe = { state: "running" };
        Promise.resolve()
          .then(() => window.__screenFpsProbeRun({ surface, seconds, bestFor }))
          .then((result) => {
            window.__screenFpsProbe = { state: "done", result };
          })
          .catch((error) => {
            window.__screenFpsProbe = {
              state: "failed",
              error: String(error?.stack ?? error),
            };
          });
      });
      document.body.append(button);
    },
    { seconds, surface, bestFor },
  );
  await page.click("#__screen_fps_probe_start");
  await waitFor(
    async () =>
      (await page.evaluate(() => window.__screenFpsProbe?.state)) !== "running",
    (seconds + 120) * 1_000,
    "the probe did not finish",
  );
  const state = await page.evaluate(() => window.__screenFpsProbe);
  if (state.state !== "done") throw new Error(`probe failed: ${state.error}`);
  return state.result;
}

function capturerLines(log) {
  return log
    .split(/\r?\n/u)
    .filter((line) => /wgc|desktopcaptureoptions|capturer/i.test(line))
    .slice(0, 40);
}

/** A full-window canvas at requestAnimationFrame rate: the window's changing content. */
/** The current probe bundle as a classic script (no export, no import.meta). */
function freshProbeSource() {
  const bundle = readFileSync(path.join(desktopDir, "dist", "e2e", "probe.js"), "utf8");
  const withoutExport = bundle.replace(
    /export\s*\{\s*(\w+)\s+as\s+runProbe\s*\};?/u,
    "globalThis.__screenFpsProbeRun = $1;",
  );
  assert.notEqual(withoutExport, bundle, "the probe bundle export was not found");
  return withoutExport.replace(/""\s*\+\s*import\.meta\.url/gu, "globalThis.location.href");
}

/** Evaluate the bundle in the page (DevTools evaluation bypasses the page CSP). */
async function installProbe(page) {
  await page.evaluate(freshProbeSource());
}

/** One capture case: one app, one WebView2 tree. */
async function runCase(surface) {
  armWatchdog();
  const tempRoot = await mkdtemp(path.join(os.tmpdir(), `hub-screen-fps-${surface}-`));
  const dataDir = path.join(tempRoot, "data");
  const webviewDir = path.join(tempRoot, "webview");
  const logFile = path.join(path.dirname(outFile), `${surface}-app.log`);
  current = { tempRoot, app: null, browser: null, profile: webviewDir };

  const before = profileProcesses(webviewDir);
  assert.equal(before.length, 0, "a browser with this profile is already alive");

  const port = await reservePort();
  const app = await startApp(dataDir, webviewDir, port, logFile);
  const { browser, page } = await attach(port, app);
  page.on("pageerror", (error) => process.stderr.write(`[${surface}] pageerror: ${error.message}\n`));
  page.on("console", (message) => {
    if (message.type() === "error" || message.type() === "warning") {
      process.stderr.write(`[${surface}] console: ${message.text()}\n`);
    }
  });
  await ensureAccount(page);
  // The app's embedded copy may be older than this file: evaluate the working
  // tree's bundle in the page, so a probe edit never needs a Rust rebuild.
  await installProbe(page);

  const result = await runInPage(page, surface, bestFor);
  result.browser = {
    executable: path.basename(executable),
    capturer: capturerLines(await readFile(logFile, "utf8").catch(() => "")),
  };
  await browser.close().catch(() => undefined);
  current.browser = null;
  await writeFile(
    path.join(path.dirname(outFile), `${surface}-result.json`),
    JSON.stringify(result, null, 2),
  );
  return result;
}

function table(result) {
  const lines = [
    `# ${result.surface} capture, ${result.seconds} s (${result.codec}, asked ${result.asked.width}x${result.asked.height}@${result.asked.fps}, hint ${result.contentHint}, encoded ${result.encodedSize.width}x${result.encodedSize.height})`,
    "",
    "| s | settings fps | settings size | displaySurface | delivered | given | encoded | sent | batches | keyframes | encode ms | pipeline drops | host drops | fixture frames |",
    "|---:|---:|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
  ];
  for (const row of result.rows) {
    const s = row.settings;
    lines.push(
      `| ${row.second} | ${s.frameRate ?? "-"} | ${s.width ?? "-"}x${s.height ?? "-"} | ${s.displaySurface ?? "-"} | ${row.deliveredDelta} | ${row.givenDelta} | ${row.encodedDelta} | ${row.sentDelta} | ${row.batchesDelta} | ${row.keyframesDelta} | ${row.encodeMsAvg.toFixed(1)} | ${row.pipelineDroppedDelta} | ${row.hostDroppedDelta} | ${row.fixtureDelta ?? "-"} |`,
    );
  }
  const t = result.totals;
  lines.push(
    "",
    `Totals: delivered ${t.delivered} (${t.fpsDelivered.toFixed(1)} fps), given ${t.given} (${t.fpsGiven.toFixed(1)} fps), encoded ${t.encoded} (${t.fpsEncoded.toFixed(1)} fps), sent ${t.sent} (${t.fpsSent.toFixed(1)} fps), pipeline drops ${t.pipelineDropped}, host drops ${t.hostDropped}, fixture ${t.fixtureFrames ?? "-"} frames.`,
  );
  return lines.join("\n");
}

function killCurrent() {
  if (current?.app !== null && current?.app !== undefined) killTree(current.app);
  if (current?.profile !== undefined) killProfileProcesses(current.profile);
}
let watchdog = null;
/** A 120 s wall-clock guard for the case that is running now. */
function armWatchdog() {
  if (watchdog !== null) clearTimeout(watchdog);
  watchdog = setTimeout(() => {
    console.error("watchdog: killing the probe's tree");
    killCurrent();
    process.exitCode = 2;
  }, 120_000);
}
const onSignal = () => {
  killCurrent();
  process.exitCode = 130;
};
process.on("SIGINT", onSignal);
process.on("SIGTERM", onSignal);

try {
  await assertRuntimeE2eExecutable(executable);
  await assertBackgroundSupported(executable);
  await mkdir(path.dirname(outFile), { recursive: true });
  const results = {};
  for (const surface of caseList) {
    process.stdout.write(`\n=== ${surface} case: one app, ${seconds} s ===\n`);
    results[surface] = await runCase(surface);
    process.stdout.write(`${table(results[surface])}\n`);
    // The next case starts only after this whole tree is gone.
    const profile = current.profile;
    killTree(current.app);
    current.app = null;
    killProfileProcesses(profile);
    if (!(await waitForNoProfileProcesses(profile, 30_000))) {
      throw new Error(`the ${surface} browser tree did not stop`);
    }
    await rm(current.tempRoot, { recursive: true, force: true }).catch(() => undefined);
    current = null;
    if (watchdog !== null) clearTimeout(watchdog);
    watchdog = null;
  }
  await writeFile(outFile, JSON.stringify(results, null, 2));
  process.stdout.write(`\nResult: ${outFile}\n`);
} finally {
  if (watchdog !== null) clearTimeout(watchdog);
  killCurrent();
  if (current?.profile !== undefined) {
    await waitForNoProfileProcesses(current.profile, 30_000);
  }
  if (current?.tempRoot !== undefined) {
    await rm(current.tempRoot, { recursive: true, force: true }).catch(() => undefined);
  }
}
