// Real-client camera and screen-share load test (lane media-load; ported to the
// native-capture app on 2026-11-23).
//
// Launches 2-10 off-screen runtime-e2e clients, each on its own data directory, as
// friends in one Space voice channel, then drives the app's own controls -- Join
// voice channel, Turn camera on/off, Share screen > Go live (the app's own picker),
// Watch on a screen card -- while a fixed-seed schedule turns cameras and screens on
// and off at random. A client can send a camera and a screen at the same time.
//
// Fake devices: `--use-fake-device-for-media-stream` gives every client a synthetic
// camera and microphone; `--use-fake-ui-for-media-stream` accepts the permission
// prompt. Screen capture is the built-in native capture (Windows): the Go Live
// modal lists the screens and windows and the script picks its animated test-pattern
// window (or screen 1 with `--no-pattern`). `--fake-screen` switches every client's
// native capture off (Settings > Voice) and gives the page-capture fallback an
// animated canvas for `getDisplayMedia`; the encoder and delivery path stay real.
// None of this reaches the owner's app: the harness builds a fresh environment for
// the clients it launches.
//
// What is measured, every five seconds on every client:
//   - which remote camera and screen tiles the call shows, its own live publications,
//     watched streams, announced streams, voice media state and per-peer link states;
//   - every frame that reaches a watch's decode worker (per decoder) and every picture
//     the worker reports drawn, counted by wrapping Worker postMessage and listening to
//     its replies (test instrumentation only: the app itself is untouched), and, for a
//     page capture, the batches the page pushes (`screen_share_push_frames`);
//   - console errors, page errors, visible warnings such as "Camera unavailable";
//   - CPU and RAM of every client's process tree, read with Get-Process.
//
// At the end it writes run.json and summary.md under apps/desktop/target/media-load/
// <timestamp>/, closes every client and the test pattern (whatever happened), and
// exits non-zero only for a harness/cleanup failure -- product findings are data.
//
// Usage:
//   node e2e/media-load-runtime-smoke.mjs --clients=5 --minutes=5 --seed=1
//   node e2e/media-load-runtime-smoke.mjs --clients=5 --no-limits
//   node e2e/media-load-runtime-smoke.mjs --clients=5 --no-worker-probe   (leave Worker untouched: proves the counters do not change what the app does)
//   node e2e/media-load-runtime-smoke.mjs --probe-devices        (one client, no run)
//
// Run it with HUB_E2E_NETWORK_MODE=local and the lane's runtime-e2e binary.

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import {
  createRuntimeRoot,
  launchDesktopClient,
  prepareRuntimeClients,
  removeRuntimeRoot,
  stopDesktopClient,
  stopRuntimeMailbox,
  withTimeout,
} from "./runtime/harness.mjs";
import {
  assertRuntimeE2eExecutable,
  runtimeExecutable,
} from "./runtime/runtime-feature.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repoRoot);
const artifactsRoot = path.join(desktopDir, "target", "media-load");

const DEFAULT_CLIENTS = 5;
const DEFAULT_MINUTES = 5;
const DEFAULT_SEED = "media-load-2026-11-15";
const DEFAULT_PORT_BASE = 9400;
const DEFAULT_MAX_CAMERAS = 4;
/** How long after a sharer's stop its viewers may still be told the stream ended. */
const STOP_NOTICE_MS = 20_000;
const DEFAULT_MAX_SCREENS = 2;
const SAMPLE_INTERVAL_MS = 5_000;
const ACTION_MIN_MS = 10_000;
const ACTION_MAX_MS = 20_000;
const PROCESS_SAMPLE_MS = 15_000;
const STARTUP_TIMEOUT_MS = 120_000;
const WORKFLOW_TIMEOUT_MS = 120_000;
const SPACE_NAME = "Media Load Space";
const CHANNEL_NAME = "voice";
const PATTERN_TITLE = "MediaLoadPattern";
const ACCOUNT_NAMES = Array.from({ length: 10 }, (_, index) =>
  `Media ${String(index + 1).padStart(2, "0")}`);

const options = parseArguments(process.argv.slice(2));
const runStartedAt = new Date();
const runStamp = stamp(runStartedAt);
const runDirectory = path.join(
  artifactsRoot,
  options.probeDevices ? `${runStamp}-probe` : runStamp,
);
const rng = mulberry32(xmur3(options.seed));
const evidence = {
  schemaVersion: 1,
  run: {
    startedAt: runStartedAt.toISOString(),
    finishedAt: null,
    failure: null,
    mode: options.probeDevices ? "probe-devices" : "load",
    clients: options.clients,
    minutes: options.minutes,
    seed: options.seed,
    maxCameras: options.noLimits ? null : options.maxCameras,
    maxScreens: options.noLimits ? null : options.maxScreens,
    noLimits: options.noLimits,
    cdpPortBase: options.portBase,
    browserFlags: browserArguments(options),
    executable,
    platform: process.platform,
    node: process.version,
  },
  accounts: [],
  setup: {},
  actions: [],
  samples: [],
  processSamples: [],
  streams: [],
  findings: [],
  cleanup: null,
};

let runtimeOwner = null;
let apps = [];
const pattern = { child: null, title: options.source };
const appLogs = new Map();
const liveSourceStates = new Map();
let activeSpace = null;
let runFailure = null;

await mkdir(runDirectory, { recursive: true });
await writeFile(path.join(runDirectory, "command.txt"), `${process.execPath} ${process.argv.join(" ")}\n`, "utf8");

try {
  await assertRuntimeE2eExecutable(executable);
  if (options.probeDevices) {
    await probeDevices();
  } else {
    await runLoadTest();
  }
} catch (error) {
  runFailure = exactError(error);
  evidence.run.failure = runFailure;
  process.stderr.write(`media-load failed: ${error?.stack ?? error}\n`);
} finally {
  const cleanup = await closeEverything();
  evidence.cleanup = cleanup;
  evidence.run.finishedAt = new Date().toISOString();
  await writeEvidence().catch((error) => {
    process.stderr.write(`media-load evidence write failed: ${error?.stack ?? error}\n`);
  });
  process.stdout.write(
    `media-load ${options.probeDevices ? "probe" : "run"} evidence: ` +
    `${path.join(runDirectory, "run.json")}\n`,
  );
  if (runFailure !== null) process.exitCode = 1;
  else if (cleanup.failed) process.exitCode = 1;
}

// -- The load scenario ------------------------------------------------------

async function runLoadTest() {
  assert.ok(options.clients >= 2 && options.clients <= 10, "--clients must be 2-10");
  assert.ok(options.minutes > 0, "--minutes must be positive");
  const ports = await freePorts(options.portBase, options.clients);
  evidence.run.cdpPorts = ports;

  if (options.fakeScreen) {
    evidence.run.captureSource = { kind: "canvas-captureStream", title: null };
  } else if (options.pattern) {
    await startPattern();
    evidence.run.captureSource = { kind: "test-pattern-window", title: PATTERN_TITLE };
  } else {
    evidence.run.captureSource = { kind: "auto-selected-source", title: options.source };
  }

  runtimeOwner = await createRuntimeRoot("hub-media-load-");
  const clientSpecs = await prepareRuntimeClients(
    runtimeOwner,
    ports.map((_, index) => `client-${String(index + 1).padStart(2, "0")}`),
    { minClients: 2, maxClients: 10 },
  );
  const launchStartedAt = Date.now();
  apps = await launchClients(clientSpecs, ports);
  evidence.setup.launchMs = Date.now() - launchStartedAt;
  for (const app of apps) {
    app.clientId = app.client.clientId;
    app.displayName = ACCOUNT_NAMES[apps.indexOf(app)];
    attachLogging(app);
    await installProbe(app, options);
  }

  process.stdout.write(`[${clock()}] launched ${apps.length} clients on CDP ${ports[0]}-${ports.at(-1)}\n`);

  const accountsStartedAt = Date.now();
  await Promise.all(apps.map((app) => createReadyAccount(app)));
  evidence.setup.accountsMs = Date.now() - accountsStartedAt;
  for (const app of apps) {
    const snapshot = await invoke(app, "get_app_snapshot");
    app.accountId = snapshot.account.accountId;
    app.deviceId = snapshot.account.deviceId;
    evidence.accounts.push({
      client: app.clientId,
      name: app.displayName,
      accountId: app.accountId,
      deviceId: app.deviceId,
      appPid: app.appPid,
      cdpPort: app.port,
    });
  }
  process.stdout.write(`[${clock()}] accounts ready\n`);

  // Which capture path the screen shares take: the built-in native capture with the
  // app's own picker (Windows default), or the page's getDisplayMedia fallback. With
  // --fake-screen the Settings > Voice switch of the native capture goes off first.
  evidence.setup.capture = [];
  for (const app of apps) {
    if (options.fakeScreen) await invoke(app, "screen_share_set_native_capture", { enabled: false });
    const settings = await invoke(app, "screen_share_settings");
    evidence.setup.capture.push({
      client: app.clientId,
      capture: settings.capture,
      ownPicker: settings.ownPicker,
      nativeCapture: settings.nativeCapture,
      privacyMode: settings.privacyMode,
      helpRelay: settings.helpRelay,
    });
  }
  const nativeClients = evidence.setup.capture.filter((entry) =>
    entry.nativeCapture === true && entry.ownPicker === true).length;
  evidence.run.capturePath = nativeClients === apps.length ? "native"
    : nativeClients === 0 ? "page" : "mixed";
  process.stdout.write(`[${clock()}] screen capture path: ${evidence.run.capturePath}\n`);

  const friendsStartedAt = Date.now();
  const friendFailures = await makeFriends(apps);
  evidence.setup.friends = {
    ms: Date.now() - friendsStartedAt,
    pairs: (apps.length * (apps.length - 1)) / 2,
    failures: friendFailures,
  };
  process.stdout.write(
    `[${clock()}] friendships: ${evidence.setup.friends.pairs - friendFailures.length}/` +
    `${evidence.setup.friends.pairs} pairs${friendFailures.length > 0 ? " (with failures)" : ""}\n`,
  );

  const spaceStartedAt = Date.now();
  const space = await createSpaceAndChannel(apps[0]);
  activeSpace = space;
  evidence.setup.space = { ...space, ms: Date.now() - spaceStartedAt };
  await joinSpace(apps, space);
  evidence.setup.joinMs = Date.now() - spaceStartedAt;
  process.stdout.write(`[${clock()}] all clients in ${SPACE_NAME}/${CHANNEL_NAME}\n`);

  await openVoiceStage(apps, space);
  await waitForVoiceMedia(apps, space);
  process.stdout.write(`[${clock()}] voice media active on every client\n`);

  // A deliberate minimum mix: three cameras and a screen, so the call has both
  // kinds live at once before the random walk starts.
  const initial = { coverage: null };
  for (const index of [0, 1, 2].slice(0, apps.length)) {
    await setCamera(apps[index], true);
  }
  if (apps.length > 3) {
    await setScreen(apps[3], true);
    await watchScreen(apps, 3, [apps.length - 1]);
  }
  initial.coverage = await coverageNow(apps);
  evidence.setup.initialCoverage = initial.coverage;

  if (options.noLimits) {
    // Push past both caps once: four screens, then five cameras, before the
    // random walk. Without limits the app must take them, not refuse.
    const pushStartedAt = Date.now();
    for (const index of [0, 1, 2]) {
      await setScreen(apps[index], true);
      await watchScreen(apps, index, [pickViewers([index], 1)[0]]);
    }
    evidence.setup.noLimitsPush = { screens: await coverageNow(apps) };
    for (let index = 0; index < apps.length; index += 1) {
      await setCamera(apps[index], true);
    }
    evidence.setup.noLimitsPush.cameras = await coverageNow(apps);
    evidence.setup.noLimitsPush.ms = Date.now() - pushStartedAt;
  }

  const loadStartedAt = Date.now();
  const loadEndsAt = loadStartedAt + options.minutes * 60_000;
  evidence.run.loadStartedAt = new Date(loadStartedAt).toISOString();
  evidence.run.loadEndsAt = new Date(loadEndsAt).toISOString();

  // Sampling is independent of the action loop: a slow screen start or a watch
  // retry must not stretch the 5 s sample interval.
  let sampleInFlight = false;
  let processInFlight = false;
  const sampleTimer = setInterval(() => {
    if (sampleInFlight || Date.now() >= loadEndsAt + 60_000) return;
    sampleInFlight = true;
    void takeSample(apps, space, Date.now()).finally(() => { sampleInFlight = false; });
  }, SAMPLE_INTERVAL_MS);
  const processTimer = setInterval(() => {
    if (processInFlight || Date.now() >= loadEndsAt + 60_000) return;
    processInFlight = true;
    void takeProcessSample(apps, Date.now()).finally(() => { processInFlight = false; });
  }, PROCESS_SAMPLE_MS);

  let nextActionAt = loadStartedAt;
  let actions = 0;
  try {
    while (Date.now() < loadEndsAt) {
      if (Date.now() >= nextActionAt) {
        const actionStartedAt = Date.now();
        try {
          await randomAction();
        } catch (error) {
          evidence.actions.push({
            at: new Date().toISOString(),
            atMs: actionStartedAt,
            client: "scheduler",
            name: "scheduler",
            kind: "action_error",
            ok: false,
            error: exactError(error),
          });
        }
        actions += 1;
        nextActionAt = actionStartedAt + randomBetween(ACTION_MIN_MS, ACTION_MAX_MS);
        if (actions % 6 === 0) {
          process.stdout.write(
            `[${clock()}] ${actions} actions, ${Math.round((loadEndsAt - Date.now()) / 1000)}s left\n`,
          );
        }
      }
      await delay(250);
    }
  } finally {
    clearInterval(sampleTimer);
    clearInterval(processTimer);
    while (sampleInFlight || processInFlight) await delay(100);
  }
  await takeSample(apps, space, Date.now());
  await takeProcessSample(apps, Date.now());
  evidence.run.actionCount = actions;
  evidence.setup.coverage = summarizeCoverage(evidence.samples);
  process.stdout.write(`[${clock()}] load finished: ${actions} actions\n`);
}

/** Launches every client with its own fixed CDP port; a partial batch stays owned for cleanup. */
async function launchClients(specs, ports) {
  const settled = await Promise.allSettled(specs.map((client, index) =>
    launchDesktopClient({
      client,
      executable,
      chromium,
      background: true,
      startupTimeoutMs: STARTUP_TIMEOUT_MS,
      extraBrowserArguments: browserArguments(options),
      cdpPort: ports[index],
    })));
  const launched = settled.flatMap((result) =>
    result.status === "fulfilled" ? [result.value] : []);
  apps.push(...launched);
  const failures = settled.flatMap((result) =>
    result.status === "rejected" ? [result.reason] : []);
  if (failures.length > 0) {
    throw new AggregateError(failures, "media-load client batch did not start");
  }
  return launched;
}

// -- Fake devices and the test pattern --------------------------------------

async function probeDevices() {
  assert.equal(options.clients, 1, "the device probe launches one client");
  const ports = await freePorts(options.portBase + 90, 1);
  evidence.run.cdpPorts = ports;
  if (options.fakeScreen) {
    evidence.run.captureSource = { kind: "canvas-captureStream", title: null };
  } else if (options.pattern) {
    await startPattern();
    evidence.run.captureSource = { kind: "test-pattern-window", title: PATTERN_TITLE };
  } else {
    evidence.run.captureSource = { kind: "auto-selected-source", title: options.source };
  }
  runtimeOwner = await createRuntimeRoot("hub-media-probe-");
  const clientSpecs = await prepareRuntimeClients(runtimeOwner, ["probe"], {
    minClients: 1,
    maxClients: 1,
  });
  apps = await launchClients(clientSpecs, ports);
  const app = apps[0];
  app.clientId = app.client.clientId;
  app.displayName = "Probe";
  attachLogging(app);
  await installProbe(app, options);
  const devices = await app.page.evaluate(async () => {
    const list = await navigator.mediaDevices.enumerateDevices();
    return list.map((device) => ({
      kind: device.kind,
      label: device.label,
      deviceId: device.deviceId === "" ? "" : "present",
    }));
  });
  const microphone = await measureUserMedia(app, { audio: true, video: true });
  const display = await measureDisplayMedia(app);
  evidence.probe = { devices, microphone, display };
  process.stdout.write(
    `probe: camera=${microphone.ok} screen=${display.ok} sources=${devices.filter((d) => d.kind === "videoinput").length}\n`,
  );
}

async function measureUserMedia(app, constraints) {
  return app.page.evaluate(async (constraints) => {
    try {
      const stream = await navigator.mediaDevices.getUserMedia(constraints);
      const track = stream.getVideoTracks()[0] ?? null;
      const frames = track === null ? null : await countTrackFrames(track, 3_000);
      const settings = track?.getSettings() ?? null;
      const result = {
        ok: true,
        label: track?.label ?? null,
        settings,
        frames,
        audioTracks: stream.getAudioTracks().map((audio) => audio.label),
      };
      for (const each of stream.getTracks()) each.stop();
      return result;
    } catch (error) {
      return { ok: false, error: `${error?.name ?? "Error"}: ${error?.message ?? error}` };
    }

    async function countTrackFrames(track, ms) {
      if (typeof MediaStreamTrackProcessor === "undefined") return null;
      const processor = new MediaStreamTrackProcessor({ track });
      const reader = processor.readable.getReader();
      let frames = 0;
      const until = performance.now() + ms;
      try {
        while (performance.now() < until) {
          const next = await Promise.race([
            reader.read(),
            new Promise((resolve) => setTimeout(() => resolve({ timeout: true }), 500)),
          ]);
          if (next.timeout) continue;
          if (next.done) break;
          frames += 1;
          next.value.close();
        }
      } catch {
        // A closed track ends the read.
      } finally {
        await reader.cancel().catch(() => undefined);
      }
      return frames;
    }
  }, constraints);
}

async function measureDisplayMedia(app) {
  const cdp = await app.page.context().newCDPSession(app.page);
  const started = await cdp.send("Runtime.evaluate", {
    expression: `(() => {
      window.__mediaLoadProbeDisplay = { done: false, error: null, result: null };
      (async () => {
        try {
          const stream = await navigator.mediaDevices.getDisplayMedia({ video: true, audio: false });
          const track = stream.getVideoTracks()[0] ?? null;
          const settings = track?.getSettings() ?? null;
          const processor = track && typeof MediaStreamTrackProcessor !== "undefined"
            ? new MediaStreamTrackProcessor({ track }) : null;
          const reader = processor?.readable.getReader() ?? null;
          const frames = [];
          if (reader) {
            const until = performance.now() + 3000;
            while (performance.now() < until) {
              const next = await Promise.race([
                reader.read(),
                new Promise((resolve) => setTimeout(() => resolve({ timeout: true }), 500)),
              ]);
              if (next.timeout) continue;
              if (next.done) break;
              frames.push(next.value.timestamp);
              next.value.close();
            }
            await reader.cancel().catch(() => undefined);
          }
          for (const each of stream.getTracks()) each.stop();
          window.__mediaLoadProbeDisplay.result = {
            label: track?.label ?? null,
            settings,
            frames: frames.length,
            firstFrameUs: frames[0] ?? null,
            distinctTimestamps: new Set(frames).size,
          };
        } catch (error) {
          window.__mediaLoadProbeDisplay.error = (error?.name ?? "Error") + ": " + (error?.message ?? String(error));
        } finally {
          window.__mediaLoadProbeDisplay.done = true;
        }
      })();
      return "started";
    })()`,
    awaitPromise: false,
    returnByValue: true,
    userGesture: true,
  });
  assert.equal(started.result?.value, "started");
  const deadline = Date.now() + 20_000;
  for (;;) {
    const state = await app.page.evaluate(() => window.__mediaLoadProbeDisplay ?? null);
    if (state?.done) return state.error === null ? { ok: true, ...state.result } : { ok: false, error: state.error };
    if (Date.now() >= deadline) return { ok: false, error: "Timed out waiting for the source picker" };
    await delay(250);
  }
}

/**
 * A small animated window the capture source switch can name. It is shown without
 * activation at the bottom of the primary screen, behind other windows, and killed
 * with the run. Window capture keeps working while it is occluded.
 */
async function startPattern() {
  const scriptPath = path.join(runDirectory, "pattern.ps1");
  await writeFile(scriptPath, patternScript(), "utf8");
  const child = spawn(
    "powershell.exe",
    ["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", scriptPath, "-Title", PATTERN_TITLE],
    { stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
  );
  pattern.child = child;
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", (chunk) => { stdout += chunk; });
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    if (stdout.includes("ready")) return;
    if (child.exitCode !== null) throw new Error(`test pattern exited: ${stderr.trim()}`);
    await delay(100);
  }
  throw new Error(`test pattern did not start: ${stderr.trim()}`);
}

function patternScript() {
  return `
param([string]$Title = "${PATTERN_TITLE}")
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class HubPatternForm : System.Windows.Forms.Form {
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
  protected override bool ShowWithoutActivation { get { return true; } }
  protected override void OnShown(EventArgs e) {
    base.OnShown(e);
    ShowWindow(Handle, 4);
    SetWindowPos(Handle, new IntPtr(1), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
  }
}
"@
$form = New-Object HubPatternForm
$form.Text = $Title
$form.FormBorderStyle = [System.Windows.Forms.FormBorderStyle]::FixedSingle
$form.MinimizeBox = $false
$form.MaximizeBox = $false
$form.StartPosition = [System.Windows.Forms.FormStartPosition]::Manual
$area = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
$form.Width = 480
$form.Height = 270
$form.Location = New-Object System.Drawing.Point(($area.Right - $form.Width - 16), ($area.Bottom - $form.Height - 16))
$script:frame = 0
$font = New-Object System.Drawing.Font("Segoe UI", 14)
$form.Add_Paint({
  param($sender, $event)
  $g = $event.Graphics
  $g.Clear([System.Drawing.Color]::FromArgb(18, 22, 30))
  $phase = ($script:frame % 120) / 120.0
  $x = [int](20 + $phase * ($sender.ClientSize.Width - 120))
  $g.FillRectangle([System.Drawing.Brushes]::DarkSlateGray, 0, 0, $sender.ClientSize.Width, $sender.ClientSize.Height)
  $g.FillEllipse([System.Drawing.Brushes]::OrangeRed, $x, 70, 90, 90)
  $g.FillRectangle([System.Drawing.Brushes]::DeepSkyBlue, 20, 190, ($sender.ClientSize.Width - 40), 18)
  $g.DrawString("Media load pattern  frame $($script:frame)", $font, [System.Drawing.Brushes]::White, 20, 20)
})
$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 40
$timer.Add_Tick({
  $script:frame++
  $form.Invalidate()
})
$form.Show()
$timer.Start()
[Console]::Out.WriteLine("ready")
[Console]::Out.Flush()
[System.Windows.Forms.Application]::Run($form)
`;
}

// -- Accounts, friends, Space ------------------------------------------------

async function createReadyAccount(app) {
  const page = app.page;
  const card = (step) =>
    page.locator(`[data-scope="onboarding-card"][data-step="${step}"]:not([inert])`);
  const primary = (step) =>
    card(step).locator('[data-part="actions"] button[data-variant="primary"]');
  // A fresh multi-account root opens on the account chooser with one unnamed slot.
  const chooser = page.getByRole("heading", { name: "Choose an account", exact: true });
  await Promise.race([
    chooser.waitFor({ timeout: WORKFLOW_TIMEOUT_MS }),
    card("experience").waitFor({ timeout: WORKFLOW_TIMEOUT_MS }),
  ]);
  if (await chooser.isVisible()) await page.getByText("Unnamed account", { exact: true }).click();
  for (const step of ["experience", "connection-privacy"]) {
    await card(step).waitFor({ timeout: WORKFLOW_TIMEOUT_MS });
    await primary(step).click();
  }
  await card("account").locator('[data-scope="onboarding"][data-kind="create"] button').click();
  await card("password").locator('[data-part="actions"] button:not([type="submit"])').click();
  const wordNodes = card("backup").locator('[data-scope="onboarding"][data-part="word"]');
  await wordNodes.first().waitFor({ timeout: WORKFLOW_TIMEOUT_MS });
  const words = await wordNodes.allTextContents();
  assert.ok(words.length >= 12, "backend omitted account mnemonic");
  const backup = await invoke(app, "resume_account_backup");
  backup.backupWords = "";
  await primary("backup").click();
  const inputs = card("backup").locator('[data-part="verify-grid"] input');
  await inputs.first().waitFor({ timeout: WORKFLOW_TIMEOUT_MS });
  assert.equal(await inputs.count(), 3);
  for (let index = 0; index < 3; index += 1) {
    await inputs.nth(index).fill(words[backup.verificationPositions[index]]);
  }
  await primary("backup").click();
  words.fill("");
  await card("profile").locator('input[autocomplete="name"]').fill(app.displayName);
  await primary("profile").click();
  await primary("ready").click({ timeout: WORKFLOW_TIMEOUT_MS });
  await page.getByRole("link", { name: "People", exact: true }).waitFor({
    timeout: WORKFLOW_TIMEOUT_MS,
  });
  await waitFor(
    async () => {
      const snapshot = await invoke(app, "get_app_snapshot");
      return snapshot.account.state === "ready" &&
        snapshot.account.profile?.displayName === app.displayName;
    },
    WORKFLOW_TIMEOUT_MS,
    `${app.displayName} profile did not commit`,
  );
  await waitFor(
    async () => (await invoke(app, "get_app_snapshot")).backend.network.state === "ready",
    WORKFLOW_TIMEOUT_MS,
    `${app.displayName} network did not become ready`,
  );
}

async function makeFriends(list) {
  // Each later account publishes one invite; every earlier account asks it. The
  // result is a complete friendship graph, not a star. A pair that fails is
  // recorded and the media run still starts: the Space invite is independent.
  const failures = [];
  const invites = new Map();
  for (let target = 1; target < list.length; target += 1) {
    try {
      invites.set(target, await friendInvite(list[target]));
    } catch (error) {
      failures.push({
        pair: [list[0].displayName, list[target].displayName],
        error: exactError(error),
      });
    }
  }
  for (let target = 1; target < list.length; target += 1) {
    if (!invites.has(target)) continue;
    for (let sender = 0; sender < target; sender += 1) {
      try {
        await invoke(list[sender], "request_friend", {
          friendInvite: invites.get(target),
          displayName: list[sender].displayName,
        });
        const requestId = await waitForContactRequest(list[target], list[sender].accountId);
        await invoke(list[target], "accept_contact", { requestId });
        await waitForContactState(list[sender], list[target].accountId, "accepted");
        await waitForContactState(list[target], list[sender].accountId, "accepted");
      } catch (error) {
        failures.push({
          pair: [list[sender].displayName, list[target].displayName],
          error: exactError(error),
        });
      }
    }
  }
  return failures;
}

async function friendInvite(app) {
  const deadline = Date.now() + WORKFLOW_TIMEOUT_MS;
  while (Date.now() < deadline) {
    const snapshot = await invoke(app, "get_app_snapshot");
    if (snapshot.account.friendInvite !== null) return snapshot.account.friendInvite;
    const prepared = await invoke(app, "prepare_friend_invite").catch(() => null);
    if (prepared?.account.friendInvite !== null && prepared?.account.friendInvite !== undefined) {
      return prepared.account.friendInvite;
    }
    await delay(2_000);
  }
  throw new Error(`${app.displayName} friend invite was not prepared`);
}

async function waitForContactRequest(app, accountId) {
  let requestId = null;
  await waitFor(async () => {
    const snapshot = await invoke(app, "get_app_snapshot");
    const contact = snapshot.account.contacts.find((candidate) => candidate.accountId === accountId);
    requestId = contact?.state === "pending" ? contact.requestId : null;
    return requestId !== null;
  }, WORKFLOW_TIMEOUT_MS, `${app.displayName} did not see the pending request from ${accountId}`);
  return requestId;
}

async function waitForContactState(app, accountId, state) {
  await waitFor(async () => {
    const snapshot = await invoke(app, "get_app_snapshot");
    return snapshot.account.contacts.find((candidate) => candidate.accountId === accountId)?.state ===
      state;
  }, WORKFLOW_TIMEOUT_MS, `${app.displayName} contact ${accountId} never became ${state}`);
}

async function createSpaceAndChannel(ownerApp) {
  const created = await invoke(ownerApp, "scoped_create_space", { name: SPACE_NAME, joinPolicy: "approval" });
  const channel = await invoke(ownerApp, "scoped_create_channel", {
    spaceId: created.spaceId,
    name: CHANNEL_NAME,
    access: { kind: "open" },
    channelType: "voice",
  });
  return {
    spaceId: created.spaceId,
    channelId: channel.channelId,
    spaceName: SPACE_NAME,
    channelName: CHANNEL_NAME,
  };
}

async function joinSpace(list, space) {
  for (const app of list.slice(1)) {
    const invite = await invoke(list[0], "scoped_create_invite_link", {
      spaceId: space.spaceId,
      targetAccountId: app.accountId,
    });
    await invoke(app, "scoped_redeem_invite_link", { linkText: invite.linkText });
    await waitFor(async () => {
      const listed = await invoke(app, "scoped_list_spaces");
      return listed.spaces.some(
        (candidate) => candidate.spaceId === space.spaceId && candidate.isMember,
      );
    }, WORKFLOW_TIMEOUT_MS, `${app.displayName} did not join the Space`);
  }
  await waitFor(async () => {
    const members = await invoke(list[0], "scoped_space_members_page", {
      spaceId: space.spaceId,
      after: null,
      limit: 500,
    });
    return members.members.length === list.length;
  }, WORKFLOW_TIMEOUT_MS, "the Space member list did not reach every client");
}

async function openVoiceStage(list, space) {
  for (const app of list) {
    const page = app.page;
    await page.getByRole("link", { name: "Spaces", exact: true }).first().click();
    const spaceLink = page
      .locator('[data-scope="spaces-dashboard-nav"][data-part="space-link"]')
      .filter({ hasText: SPACE_NAME })
      .first();
    await spaceLink.waitFor({ timeout: WORKFLOW_TIMEOUT_MS });
    await spaceLink.click();
    const joinRow = page.getByRole("button", {
      name: `Join voice channel ${CHANNEL_NAME}`,
      exact: true,
    });
    const connected = page.getByRole("button", {
      name: `Voice channel ${CHANNEL_NAME}, connected`,
      exact: true,
    }).first();
    await waitFor(
      async () => (await joinRow.count()) > 0 || (await connected.count()) > 0,
      WORKFLOW_TIMEOUT_MS,
      `${app.displayName} did not show the voice channel row`,
    );
    if (await joinRow.count() > 0) {
      await joinRow.first().click();
    } else {
      await connected.click();
    }
    try {
      await waitFor(async () => {
        const voice = await invoke(app, "scoped_voice_state");
        return voice.channel?.spaceId === space.spaceId &&
          voice.channel.channelId === space.channelId;
      }, WORKFLOW_TIMEOUT_MS, `${app.displayName} did not join the voice channel`);
    } catch (error) {
      const voice = await invoke(app, "scoped_voice_state").catch((e) => String(e));
      console.error(`voice state: ${JSON.stringify(voice).slice(0, 600)}`);
      const direct = await Promise.race([
        invoke(app, "scoped_voice_join", { spaceId: space.spaceId, channelId: space.channelId })
          .then((v) => `joined: ${JSON.stringify(v).slice(0, 400)}`, (e) => `join error: ${exactError(e)}`),
        delay(45_000).then(() => "join still pending after 45 s"),
      ]);
      console.error(`direct scoped_voice_join: ${direct}`);
      await page.screenshot({ path: path.join(runDirectory, `voice-fail-${app.displayName.replace(/\W/g, "")}.png`) }).catch(() => {});
      throw error;
    }
    await ensureCallExpanded(app);
  }
}

/** Leaves the voice stage and opens the same channel again: a person's way to refresh its badges. */
async function reopenVoiceStage(app) {
  const page = app.page;
  assert.ok(activeSpace !== null, "the active Space is unknown");
  await page.getByRole("link", { name: "People", exact: true }).first().click();
  await page.getByRole("link", { name: "Spaces", exact: true }).first().click();
  const spaceLink = page
    .locator('[data-scope="spaces-dashboard-nav"][data-part="space-link"]')
    .filter({ hasText: SPACE_NAME })
    .first();
  await spaceLink.waitFor({ timeout: WORKFLOW_TIMEOUT_MS });
  await spaceLink.click();
  const connected = page.getByRole("button", {
    name: `Voice channel ${CHANNEL_NAME}, connected`,
    exact: true,
  }).first();
  await connected.waitFor({ timeout: WORKFLOW_TIMEOUT_MS });
  await connected.click();
  await waitFor(async () => {
    const voice = await invoke(app, "scoped_voice_state");
    return voice.channel?.spaceId === activeSpace.spaceId &&
      voice.channel.channelId === activeSpace.channelId;
  }, WORKFLOW_TIMEOUT_MS, `${app.displayName} did not return to the voice channel`);
  await ensureCallExpanded(app);
}

async function ensureCallExpanded(app) {
  const summary = app.page.locator(".call-place-bar .call-strip-summary").first();
  await summary.waitFor({ timeout: WORKFLOW_TIMEOUT_MS });
  if ((await summary.getAttribute("aria-expanded")) === "false") {
    await summary.click();
  }
  await app.page.locator('[data-call-expansion][data-expanded="true"]').first().waitFor({
    timeout: WORKFLOW_TIMEOUT_MS,
  });
}

async function waitForVoiceMedia(list, space) {
  const deadline = Date.now() + 60_000;
  let states = [];
  do {
    states = await Promise.all(list.map((app) => invoke(app, "scoped_voice_state")));
    if (states.every((state) =>
      state.channel?.spaceId === space.spaceId &&
      state.channel.channelId === space.channelId &&
      state.mediaActive === true)) break;
    if (Date.now() >= deadline) break;
    await delay(1_000);
  } while (true);
  evidence.setup.voiceMedia = states.map((state, index) => ({
    client: list[index].clientId,
    mediaActive: state.mediaActive,
    mediaError: state.mediaError,
    deviceState: state.deviceState,
  }));
  const inactive = evidence.setup.voiceMedia.filter((state) => !state.mediaActive);
  if (inactive.length > 0) {
    process.stdout.write(
      `[${clock()}] voice media inactive on ${inactive.length} client(s): ` +
      `${inactive.map((state) => `${state.client}=${state.mediaError ?? state.deviceState}`).join(", ")}\n`,
    );
  }
  await waitFor(async () => {
    const participants = await invoke(list[0], "scoped_voice_participants", {
      spaceId: space.spaceId,
      channelId: space.channelId,
    });
    return participants.participants.length === list.length;
  }, WORKFLOW_TIMEOUT_MS, "the voice participant list did not reach every client");
}

// -- Media actions (the same controls a person clicks) ----------------------

async function randomAction() {
  const candidates = [];
  for (let index = 0; index < apps.length; index += 1) {
    const state = liveSourceStates.get(index) ?? { camera: false, screen: false };
    const app = apps[index];
    if (state.camera) candidates.push({ kind: "camera_off", index });
    else if (!app.brokenCamera && (options.noLimits || cameraCount() < options.maxCameras)) {
      candidates.push({ kind: "camera_on", index });
    }
    if (state.screen) candidates.push({ kind: "screen_stop", index });
    else if (!app.brokenScreen && (options.noLimits || screenCount() < options.maxScreens)) {
      candidates.push({ kind: "screen_start", index });
    }
    if (!state.camera && !state.screen && !app.brokenCamera && !app.brokenScreen &&
      (options.noLimits || (cameraCount() < options.maxCameras &&
        screenCount() < options.maxScreens))) {
      candidates.push({ kind: "both_on", index });
    }
  }
  if (candidates.length === 0) return;
  // Nudge toward the required mix when the random walk has not reached it.
  const coverage = coverageCounts();
  if (coverage.screens === 0 && apps.length > 3) {
    const idle = apps.findIndex((app, index) => !app.brokenScreen &&
      !liveSourceStates.get(index)?.camera && !liveSourceStates.get(index)?.screen);
    if (idle >= 0 && (options.noLimits || screenCount() < options.maxScreens)) {
      await setScreen(apps[idle], true);
      await watchScreen(apps, idle, pickViewers([idle], 2));
      return;
    }
  }
  if (coverage.cameras < 3) {
    const idle = apps.findIndex((app, index) => !app.brokenCamera &&
      !liveSourceStates.get(index)?.camera && !liveSourceStates.get(index)?.screen);
    if (idle >= 0 && (options.noLimits || cameraCount() < options.maxCameras)) {
      await setCamera(apps[idle], true);
      return;
    }
  }
  const action = candidates[Math.floor(rng() * candidates.length)];
  switch (action.kind) {
    case "camera_on":
      await setCamera(apps[action.index], true);
      return;
    case "camera_off":
      await setCamera(apps[action.index], false);
      return;
    case "screen_start": {
      const ok = await setScreen(apps[action.index], true);
      if (ok) await watchScreen(apps, action.index, pickViewers([action.index], 2));
      return;
    }
    case "screen_stop":
      await setScreen(apps[action.index], false);
      return;
    case "both_on": {
      // One client cannot send a camera and a screen at once: the share controller
      // is one. Drive both in the order a person would and record which one stays.
      const app = apps[action.index];
      await setScreen(app, true);
      await setCamera(app, true);
      return;
    }
  }
}

/** The stage bar sleeps after a few idle seconds; a pointer move wakes it like a person's would. */
async function wakeCallBar(app) {
  await app.page.mouse.move(2, 2).catch(() => undefined);
  const surface = app.page.locator(".call-surface").first();
  if (await surface.count() > 0) {
    await surface.hover({ timeout: 2_000 }).catch(() => undefined);
  }
}

async function setCamera(app, on) {
  const before = await shareState(app);
  await wakeCallBar(app);
  const action = beginAction(app, on ? "camera_on" : "camera_off", before);
  let sawButton = false;
  try {
    if (on && app.brokenCamera) throw new Error("the camera did not start earlier in this run");
    const button = app.page.locator(
      `button[aria-label="${on ? "Turn camera on" : "Turn camera off"}"]:visible`,
    ).first();
    await button.waitFor({ timeout: 20_000 });
    sawButton = true;
    await button.click();
    await waitFor(async () => {
      const state = await shareState(app);
      return on ? state.live.camera !== null : state.live.camera === null;
    }, on ? 30_000 : 20_000, `${app.displayName} camera did not turn ${on ? "on" : "off"}`);
    action.ok = true;
  } catch (error) {
    action.error = exactError(error);
    action.visible = await visibleFeedback(app);
    if (on && !sawButton) app.brokenCamera = true;
  } finally {
    await finishAction(app, action, before);
  }
  return action.ok;
}

async function setScreen(app, on) {
  const before = await shareState(app);
  await wakeCallBar(app);
  const action = beginAction(app, on ? "screen_start" : "screen_stop", before);
  try {
    if (on && app.brokenScreen) throw new Error("the screen picker did not answer earlier in this run");
    if (!on) {
      // The own-screen tile's Stop works with the camera on too; the stage button
      // is the fallback where the tile is not drawn.
      const tileStop = app.page.locator('button[data-call-part="stop-screen"]:visible').first();
      const stageShare = app.page.locator('button[data-share-part="stage-share"]:visible').first();
      await waitFor(async () => (await tileStop.count()) > 0 || (await stageShare.count()) > 0,
        20_000, `${app.displayName} had no control to stop the screen`);
      const stopper = (await tileStop.count()) > 0 ? tileStop : stageShare;
      action.stopControl = (await tileStop.count()) > 0 ? "own-screen-tile" : "stage-share";
      await stopper.click();
      await waitFor(async () => (await shareState(app)).live.screen === null, 20_000,
        `${app.displayName} screen did not stop`);
      action.ok = true;
      return true;
    }
    const share = app.page.locator('button[data-share-part="stage-share"]:visible').first();
    await share.waitFor({ timeout: 20_000 });
    action.shareButtonLabel = await share.getAttribute("aria-label");
    await share.click();
    const dialog = app.page.locator('[data-dialog="go-live"]').first();
    await dialog.waitFor({ timeout: 20_000 });
    const nativeSources = dialog.locator('[data-scope="native-sources"]');
    if (!options.fakeScreen) {
      // The app's own picker (Windows native capture): Window lists windows, Screen
      // lists screens. Take the test pattern window, or screen 1 without a pattern.
      const surface = options.pattern ? "Window" : "Screen";
      await dialog.getByRole("radio", { name: surface, exact: true }).check({ timeout: 10_000 });
      const wanted = options.pattern
        ? nativeSources.getByRole("radio", { name: new RegExp(PATTERN_TITLE, "u") })
        : nativeSources.getByRole("radio").first();
      await wanted.first().waitFor({ timeout: 20_000 });
      action.source = (await wanted.first().evaluate((node) =>
        node.closest("label")?.textContent?.trim().slice(0, 80) ?? null).catch(() => null));
      await wanted.first().check({ timeout: 10_000 });
    }
    // The test measures pictures; system sound capture is its own path and not
    // needed here. Turn it off where the host offers it.
    const sound = dialog.getByRole("switch", { name: "Include sound", exact: true });
    if (await sound.count() > 0 && await sound.isChecked().catch(() => false)) {
      await sound.click({ timeout: 5_000 }).catch(() => undefined);
    }
    const goLive = dialog.getByRole("button", { name: "Go live", exact: true });
    await waitFor(async () => !(await goLive.isDisabled()), 20_000,
      `${app.displayName} Go live never became available`);
    await goLive.click();
    await waitFor(async () => (await shareState(app)).live.screen !== null, 35_000,
      `${app.displayName} screen share did not go live`);
    action.ok = true;
    return true;
  } catch (error) {
    action.error = exactError(error);
    action.visible = await visibleFeedback(app);
    if (on) app.brokenScreen = true;
    // Leave the modal.
    await app.page.keyboard.press("Escape").catch(() => undefined);
    await delay(1_000);
    return false;
  } finally {
    await finishAction(app, action, before);
  }
}

async function watchScreen(list, sharerIndex, viewerIndexes) {
  const sharer = list[sharerIndex];
  for (const index of viewerIndexes) {
    if (index === sharerIndex) continue;
    const viewer = list[index];
    await wakeCallBar(viewer);
    const action = beginAction(viewer, "watch_screen", await shareState(viewer), {
      sharer: sharer.displayName,
    });
    try {
      // The sharer's screen tile carries Watch (or Switch while another screen is
      // watched). The tile follows the call's presence; a share that starts after
      // one has ended can stay without a card, which a person fixes by leaving and
      // reopening the channel, so do that once.
      const tile = () => viewer.page
        .locator('li.call-tile[data-kind="screen"]')
        .filter({ has: viewer.page.locator(".call-tile-name", { hasText: `${sharer.displayName}'s screen` }) })
        .first();
      const watchButton = () => tile().locator(
        'button[data-call-part="watch"], button[data-call-part="switch"]',
      ).first();
      const watchingNow = async () => (await shareState(viewer)).watching.some((watched) =>
        watched.track === "screen" &&
        watched.sharer.accountId === sharer.accountId &&
        watched.sharer.deviceId === sharer.deviceId);
      // The first screen of a call opens on its own (owner rule) and fills the stage, so its
      // tile has no Watch: a viewer already watching it is done, not a missing card.
      const ready = async () => (await watchButton().count()) > 0 &&
        await watchButton().isVisible().catch(() => false);
      const readyOrWatching = async () => await watchingNow() || await ready();
      try {
        await waitFor(readyOrWatching, 12_000, "no Watch card");
      } catch {
        action.reopenedChannel = true;
        await reopenVoiceStage(viewer);
        await waitFor(readyOrWatching, 12_000,
          `${viewer.displayName} had no Watch card for ${sharer.displayName}'s screen`);
      }
      action.badgeWaitMs = Date.now() - action.atMs;
      if (await watchingNow()) {
        action.autoOpened = true;
        action.ok = true;
        continue;
      }
      action.clickedAt = Date.now();
      await watchButton().click({ force: true });
      await waitFor(async () => {
        const state = await shareState(viewer);
        return state.watching.some((watched) => watched.track === "screen" &&
          watched.sharer.accountId === sharer.accountId &&
          watched.sharer.deviceId === sharer.deviceId);
      }, 40_000, `${viewer.displayName} did not start watching ${sharer.displayName}`);
      action.ok = true;
    } catch (error) {
      action.error = exactError(error);
      action.visible = await visibleFeedback(viewer);
    } finally {
      await finishAction(viewer, action, null);
    }
  }
}

function beginAction(app, kind, before, extra = {}) {
  const action = {
    at: new Date().toISOString(),
    atMs: Date.now(),
    client: app.clientId,
    name: app.displayName,
    kind,
    before: sourceOf(before),
    ...extra,
    ok: false,
  };
  evidence.actions.push(action);
  return action;
}

async function finishAction(app, action, before) {
  action.finishedAt = new Date().toISOString();
  action.durationMs = Date.now() - action.atMs;
  const after = await shareState(app).catch(() => null);
  action.after = sourceOf(after);
  action.state = after;
  updateLiveState(apps.indexOf(app), after);
  process.stdout.write(
    `[${clock()}] ${action.client} ${action.kind} ${action.ok ? "ok" : "failed"} ` +
    `camera=${action.after.camera !== null} screen=${action.after.screen !== null}${action.error ? ` (${action.error.message})` : ""}\n`,
  );
}

async function shareState(app) {
  const state = await invoke(app, "screen_share_state");
  const live = { camera: null, screen: null };
  for (const share of state.live) {
    live[share.track] = {
      generation: share.generation,
      width: share.stream.width,
      height: share.stream.height,
      fps: share.stream.fps,
      viewers: share.viewers.length,
    };
  }
  return {
    live,
    watching: state.watching,
    streams: state.streams.map((stream) => {
      const main = stream.info.encodings.find((encoding) => encoding.id === 0) ??
        stream.info.encodings[0];
      return {
        sharer: stream.sharer,
        track: stream.track,
        generation: stream.info.generation,
        width: main?.width ?? null,
        height: main?.height ?? null,
        fps: main?.fps ?? null,
      };
    }),
  };
}

/** The generations of the publications this client has live, by track. */
function sourceOf(state) {
  return {
    camera: state?.live?.camera?.generation ?? null,
    screen: state?.live?.screen?.generation ?? null,
  };
}

function updateLiveState(index, state) {
  liveSourceStates.set(index, {
    camera: (state?.live?.camera ?? null) !== null,
    screen: (state?.live?.screen ?? null) !== null,
  });
}

function cameraCount() {
  return [...liveSourceStates.values()].filter((state) => state.camera).length;
}

function screenCount() {
  return [...liveSourceStates.values()].filter((state) => state.screen).length;
}

function coverageCounts() {
  let cameras = 0;
  let screens = 0;
  let mixedClients = 0;
  for (const state of liveSourceStates.values()) {
    if (state.camera) cameras += 1;
    if (state.screen) screens += 1;
    if (state.camera || state.screen) mixedClients += 1;
  }
  return { cameras, screens, mixedClients };
}

async function coverageNow(list) {
  for (let index = 0; index < list.length; index += 1) {
    updateLiveState(index, await shareState(list[index]));
  }
  return coverageCounts();
}

function pickViewers(excluded, count) {
  const pool = apps.map((_, index) => index).filter((index) => !excluded.includes(index));
  const picked = [];
  while (picked.length < Math.min(count, pool.length)) {
    const index = pool.splice(Math.floor(rng() * pool.length), 1)[0];
    picked.push(index);
  }
  return picked;
}

// -- Sampling ----------------------------------------------------------------

async function takeSample(list, space, atMs) {
  const samples = await Promise.all(list.map(async (app, index) => {
    try {
      const state = await withTimeout(
        app.page.evaluate(observePage, {
          spaceId: space.spaceId,
          channelId: space.channelId,
          client: app.clientId,
        }),
        20_000,
        `${app.clientId} observation did not answer in 20 s`,
      );
      return {
        at: new Date(atMs).toISOString(),
        atMs,
        client: app.clientId,
        name: app.displayName,
        ...state,
      };
    } catch (error) {
      return {
        at: new Date(atMs).toISOString(),
        atMs,
        client: app.clientId,
        name: app.displayName,
        error: exactError(error),
      };
    }
  }));
  evidence.samples.push(...samples);
  for (let index = 0; index < samples.length; index += 1) {
    if (samples[index].share !== undefined) {
      updateLiveState(index, samples[index].share);
    }
  }
}

/**
 * Runs in the page. It reads only public app facts (commands and DOM) plus the
 * test's own Worker/invoke counters; it never calls into product modules.
 */
async function observePage({ spaceId, channelId, client }) {
  const call = async (command, args = {}) => {
    try {
      return { ok: true, value: await window.__TAURI_INTERNALS__.invoke(command, args) };
    } catch (error) {
      return {
        ok: false,
        error: {
          code: typeof error?.code === "string" ? error.code : null,
          message: String(error?.message ?? error),
        },
      };
    }
  };
  const [snapshot, voice, participants, share] = await Promise.all([
    call("get_app_snapshot"),
    call("scoped_voice_state"),
    call("scoped_voice_participants", { spaceId, channelId }),
    call("screen_share_state"),
  ]);
  const shareValue = share.ok ? share.value : null;
  const voiceValue = voice.ok ? voice.value : null;
  const probe = window.__mediaLoadProbe ?? null;
  const preview = document.querySelector('video[data-scope="share-preview"]');
  const cameraPreview = document.querySelector("video.hub-camera-self");
  const quality = (video) => {
    if (video === null) return null;
    try {
      const quality = video.getVideoPlaybackQuality?.() ?? null;
      return {
        totalVideoFrames: quality?.totalVideoFrames ?? null,
        droppedVideoFrames: quality?.droppedVideoFrames ?? null,
        currentTime: Number(video.currentTime.toFixed(3)),
        width: video.videoWidth,
        height: video.videoHeight,
        paused: video.paused,
      };
    } catch {
      return null;
    }
  };
  const tiles = [...document.querySelectorAll("li.call-tile[data-call-tile]")].map((tile) => {
    const canvas = tile.querySelector("canvas");
    return {
      key: tile.getAttribute("data-flip-key"),
      kind: tile.getAttribute("data-kind"),
      state: tile.getAttribute("data-state"),
      local: tile.hasAttribute("data-local"),
      offPage: tile.hasAttribute("data-offpage"),
      name: tile.querySelector(".call-tile-name")?.textContent?.trim() ?? null,
      canvases: tile.querySelectorAll("canvas").length,
      canvasWidth: canvas?.width ?? null,
      canvasHeight: canvas?.height ?? null,
      rect: (() => {
        const box = tile.getBoundingClientRect();
        return {
          width: Math.round(box.width),
          height: Math.round(box.height),
          top: Math.round(box.top),
          left: Math.round(box.left),
        };
      })(),
    };
  });
  const toasts = [...document.querySelectorAll('[data-scope="toast"]')].map((toast) => ({
    tone: toast.getAttribute("data-tone"),
    text: toast.textContent?.replace(/\s+/gu, " ").trim() ?? "",
  }));
  const text = document.body.innerText;
  const warnings = [
    "Camera unavailable",
    "The camera couldn't start",
    "Camera access denied",
    "Screen share stopped",
    "Reconnecting",
    "Catching up",
    "The stream ended",
    "This device can't play this video",
  ].filter((phrase) => text.includes(phrase));
  return {
    account: snapshot.ok ? {
      accountId: snapshot.value.account.accountId,
      deviceId: snapshot.value.account.deviceId,
      network: snapshot.value.backend.network.state,
      contacts: snapshot.value.account.contacts.length,
    } : { error: snapshot.error },
    voice: voiceValue === null ? { error: voice.error } : {
      channel: voiceValue.channel,
      mediaActive: voiceValue.mediaActive,
      mediaError: voiceValue.mediaError,
      deviceState: voiceValue.deviceState,
      inputDeviceId: voiceValue.inputDeviceId,
      outputDeviceId: voiceValue.outputDeviceId,
      call: voiceValue.call,
    },
    participants: participants.ok ? participants.value.participants.map((person) => ({
      accountId: person.accountId,
      displayName: person.displayName,
      deviceId: person.deviceId,
      isLocal: person.isLocal,
      video: person.video,
      muted: person.muted,
      deafened: person.deafened,
      blocked: person.blocked,
      link: person.link,
    })) : { error: participants.error },
    share: shareValue === null ? { error: share.error } : {
      live: shareValue.live.reduce((live, each) => ({
        ...live,
        [each.track]: {
          generation: each.generation,
          width: each.stream.width,
          height: each.stream.height,
          fps: each.stream.fps,
          audio: each.stream.audio,
          viewers: each.viewers.length,
        },
      }), { camera: null, screen: null }),
      watching: shareValue.watching,
      streams: shareValue.streams.map((stream) => {
        const main = stream.info.encodings.find((encoding) => encoding.id === 0) ??
          stream.info.encodings[0];
        return {
          sharer: stream.sharer,
          track: stream.track,
          generation: stream.info.generation,
          width: main?.width ?? null,
          height: main?.height ?? null,
          fps: main?.fps ?? null,
          sound: stream.info.sound,
        };
      }),
    },
    preview: quality(preview),
    cameraPreview: quality(cameraPreview),
    probe: probe === null ? null : {
      pushBatches: probe.pushBatches,
      pushBytes: probe.pushBytes,
      pushOutcomes: probe.pushOutcomes,
      decoders: Object.values(probe.decoders),
      invokes: probe.invokes,
      workerError: probe.workerError ?? null,
    },
    dom: {
      tiles,
      toasts,
      warnings,
      host: client,
      visibility: document.visibilityState,
      viewport: { width: window.innerWidth, height: window.innerHeight },
      expanded: document.querySelector('[data-call-expansion][data-expanded="true"]') !== null,
    },
  };
}

async function takeProcessSample(list, atMs) {
  const pids = list.map((app) => app.appPid);
  try {
    const rows = await processTree(pids);
    evidence.processSamples.push({ at: new Date(atMs).toISOString(), atMs, rows });
  } catch (error) {
    evidence.processSamples.push({
      at: new Date(atMs).toISOString(),
      atMs,
      error: exactError(error),
    });
  }
}

// -- Instrumentation ---------------------------------------------------------

/**
 * Counts frames the page hands a watch's decode worker (per decoder: the one worker
 * serves them all), the pictures that worker reports drawn, and the frame batches the
 * page's encoder pushes to the host (`screen_share_push_frames`; a native capture
 * pushes none, Rust sends its frames itself); test-only, no product change. With `fakeScreen`, `getDisplayMedia` returns an animated canvas capture
 * instead of opening the platform picker (used only when the picker cannot be
 * auto-selected; the encoding and delivery path stays the real one).
 */
async function installProbe(app, { fakeScreen, workerProbe }) {
  const install = ({ fakeScreen, workerProbe }) => {
    if (window.__mediaLoadProbe !== undefined) return;
    if (fakeScreen) {
      const original = navigator.mediaDevices.getDisplayMedia?.bind(navigator.mediaDevices);
      navigator.mediaDevices.getDisplayMedia = async (constraints) => {
        const canvas = document.createElement("canvas");
        canvas.width = 1280;
        canvas.height = 720;
        const context = canvas.getContext("2d", { alpha: false });
        let frame = 0;
        const draw = () => {
          if (context === null) return;
          frame += 1;
          context.fillStyle = "#101820";
          context.fillRect(0, 0, canvas.width, canvas.height);
          context.fillStyle = "#f2aa4c";
          context.fillRect((frame * 9) % canvas.width, 280, 180, 160);
          context.fillStyle = "#ffffff";
          context.font = "28px Segoe UI";
          context.fillText(`Media load ${frame}`, 24, 48);
        };
        draw();
        const timer = setInterval(draw, 33);
        const stream = canvas.captureStream(30);
        const track = stream.getVideoTracks()[0];
        track?.addEventListener("ended", () => clearInterval(timer), { once: true });
        if (track === undefined && original !== undefined) {
          clearInterval(timer);
          return original(constraints);
        }
        return stream;
      };
    }
    const probe = {
      installedAt: performance.now(),
      workerSequence: 0,
      // One decode worker serves many decoders; each is keyed by worker and decoder id.
      decoders: {},
      pushBatches: 0,
      pushBytes: 0,
      pushOutcomes: {},
      invokes: {},
    };
    window.__mediaLoadProbe = probe;
    const decoderOf = (workerId, decoder) => {
      const key = `${workerId}:${decoder}`;
      return probe.decoders[key] ??= {
        key,
        generation: null,
        configuredAtUnixMs: null,
        frames: 0,
        bytes: 0,
        drawn: 0,
        firstFrameAtUnixMs: null,
        lastFrameAtUnixMs: null,
        firstDrawnAtUnixMs: null,
        lastDrawnAtUnixMs: null,
        failed: null,
        width: null,
        height: null,
      };
    };
    const OriginalWorker = window.Worker;
    if (workerProbe && typeof OriginalWorker === "function") {
      try {
        window.Worker = class ProbeWorker extends OriginalWorker {
        constructor(...args) {
          super(...args);
          this.__mediaLoadWorkerId = ++probe.workerSequence;
          // The worker's own answers carry what it drew: count them next to the
          // app's handler without touching it.
          this.addEventListener("message", (event) => {
            try {
              const reply = event.data;
              if (reply === null || typeof reply !== "object" || typeof reply.decoder !== "number") {
                return;
              }
              const entry = decoderOf(this.__mediaLoadWorkerId, reply.decoder);
              const now = Date.now();
              if (reply.type === "queue" && typeof reply.drawn === "number") {
                if (reply.drawn > entry.drawn) {
                  entry.firstDrawnAtUnixMs ??= now;
                  entry.lastDrawnAtUnixMs = now;
                }
                entry.drawn = reply.drawn;
              } else if (reply.type === "size") {
                entry.width = reply.width;
                entry.height = reply.height;
              } else if (reply.type === "failed") {
                entry.failed = reply.reason;
              }
            } catch {
              // Counting must never break a worker call.
            }
          });
        }

        postMessage(message, transfer) {
          try {
            if (message !== null && typeof message === "object" &&
              typeof message.decoder === "number") {
              const entry = decoderOf(this.__mediaLoadWorkerId, message.decoder);
              const now = Date.now();
              if (message.type === "configure" && typeof message.generation === "string") {
                if (entry.generation !== message.generation) {
                  entry.generation = message.generation;
                  entry.configuredAtUnixMs = now;
                }
              } else if (message.type === "frame") {
                entry.frames += 1;
                entry.bytes += message.message?.byteLength ?? 0;
                entry.lastFrameAtUnixMs = now;
                entry.firstFrameAtUnixMs ??= now;
              }
            }
          } catch {
            // Counting must never break a worker call.
          }
          return super.postMessage(message, transfer);
        }
        };
      } catch (error) {
        probe.workerError = String(error);
      }
    }
    // Tauri's own script may define the bridge after this one: patch it as soon as it is there.
    const patchInvoke = () => {
      const internals = window.__TAURI_INTERNALS__;
      if (internals === undefined || typeof internals.invoke !== "function") return false;
      const original = internals.invoke;
      try {
        internals.invoke = function patchedInvoke(command, args, callOptions) {
          try {
            probe.invokes[command] = (probe.invokes[command] ?? 0) + 1;
            if (command === "screen_share_push_frames") {
              probe.pushBatches += 1;
              if (typeof args?.byteLength === "number") probe.pushBytes += args.byteLength;
              const outcomes = original.call(this, command, args, callOptions);
              Promise.resolve(outcomes).then((answer) => {
                if (!Array.isArray(answer)) return;
                for (const outcome of answer) {
                  probe.pushOutcomes[outcome] = (probe.pushOutcomes[outcome] ?? 0) + 1;
                }
              }, () => undefined);
              return outcomes;
            }
          } catch {
            // Counting must never break a command.
          }
          return original.call(this, command, args, callOptions);
        };
      } catch {
        // A hardened bridge keeps its own invoke: the run still measures frames.
      }
      return true;
    };
    if (!patchInvoke()) {
      const timer = setInterval(() => { if (patchInvoke()) clearInterval(timer); }, 20);
      setTimeout(() => clearInterval(timer), 15_000);
    }
  };
  // Every document the client loads (account setup can reload the page) gets the
  // probe before the app's own scripts run, so no decoder is created unseen.
  await app.page.context().addInitScript(install, { fakeScreen, workerProbe });
  await app.page.evaluate(install, { fakeScreen, workerProbe });
}

function attachLogging(app) {
  const log = { consoleErrors: [], consoleWarnings: [], pageErrors: [] };
  appLogs.set(app.clientId, log);
  app.page.on("console", (message) => {
    if (message.type() !== "error" && message.type() !== "warning") return;
    const location = message.location();
    const text = message.text().replace(/data:image\/png;base64,[A-Za-z0-9+/=]+/gu, "data:image/png;base64,...");
    if (text.includes("404 (Not Found)") && location.url.endsWith("/favicon.ico")) return;
    const entry = {
      at: new Date().toISOString(),
      type: message.type(),
      text,
      url: location.url,
      line: location.lineNumber,
    };
    if (message.type() === "error") log.consoleErrors.push(entry);
    else log.consoleWarnings.push(entry);
  });
  app.page.on("pageerror", (error) => {
    log.pageErrors.push({ at: new Date().toISOString(), message: String(error) });
  });
}

// -- Readings ----------------------------------------------------------------

async function invoke(app, command, args = {}) {
  const result = await withTimeout(
    app.page.evaluate(
      async ({ command, args }) => {
        try {
          return { ok: true, value: await window.__TAURI_INTERNALS__.invoke(command, args) };
        } catch (error) {
          return {
            ok: false,
            error:
              error !== null && typeof error === "object"
                ? JSON.parse(JSON.stringify(error))
                : { message: String(error) },
          };
        }
      },
      { command, args },
    ),
    30_000,
    `${app.clientId ?? app.label} ${command} did not answer in 30 s`,
  );
  if (result.ok) return result.value;
  const failure = new Error(
    `${command} failed with exact backend error ${JSON.stringify(result.error)}`,
    { cause: result.error },
  );
  failure.code = typeof result.error?.code === "string" ? result.error.code : null;
  throw failure;
}

async function visibleFeedback(app) {
  try {
    return await app.page.evaluate(() => {
      const toasts = [...document.querySelectorAll('[data-scope="toast"]')].map((toast) =>
        toast.textContent?.replace(/\s+/gu, " ").trim() ?? "");
      const alerts = [...document.querySelectorAll('[role="alert"]')].map((alert) =>
        alert.textContent?.replace(/\s+/gu, " ").trim() ?? "");
      return [...new Set([...toasts, ...alerts])].filter((text) => text.length > 0).slice(0, 6);
    });
  } catch {
    return [];
  }
}

async function processTree(rootPids) {
  const script = `
$roots = @(${rootPids.join(",")})
$all = Get-CimInstance Win32_Process
$byParent = @{}
$parentOf = @{}
foreach ($process in $all) {
  $parent = [int]$process.ParentProcessId
  $parentOf[[int]$process.ProcessId] = $parent
  if (-not $byParent.ContainsKey($parent)) { $byParent[$parent] = New-Object System.Collections.ArrayList }
  [void]$byParent[$parent].Add([int]$process.ProcessId)
}
$ids = New-Object System.Collections.Generic.HashSet[int]
$queue = New-Object System.Collections.Generic.Queue[int]
foreach ($root in $roots) { $queue.Enqueue($root) }
while ($queue.Count -gt 0) {
  $id = $queue.Dequeue()
  if (-not $ids.Add($id)) { continue }
  if ($byParent.ContainsKey($id)) { foreach ($child in $byParent[$id]) { $queue.Enqueue($child) } }
}
$rows = foreach ($id in $ids) {
  $process = Get-Process -Id $id -ErrorAction SilentlyContinue
  if ($null -ne $process) {
    [pscustomobject]@{
      Id = $process.Id
      ParentProcessId = $parentOf[$id]
      Name = $process.ProcessName
      CPU = [math]::Round($process.CPU, 3)
      WorkingSet = [long]$process.WorkingSet64
      Private = [long]$process.PrivateMemorySize64
      Threads = $process.Threads.Count
      Handles = $process.HandleCount
    }
  }
}
$rows | ConvertTo-Json -Compress
`;
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-Command", script],
    { encoding: "utf8", timeout: 30_000, windowsHide: true },
  );
  assert.equal(result.status, 0, `Get-Process failed: ${(result.stderr || "").trim()}`);
  const parsed = JSON.parse(result.stdout.trim() || "[]");
  return Array.isArray(parsed) ? parsed : [parsed];
}

// -- Coverage and summaries --------------------------------------------------

function summarizeCoverage(samples) {
  let maxCameras = 0;
  let maxScreens = 0;
  let maxMixed = 0;
  let bothKinds = 0;
  let sameClientBoth = 0;
  const byAt = new Map();
  for (const sample of samples) {
    if (sample.share === undefined || sample.share.live === undefined) continue;
    const entry = byAt.get(sample.atMs) ?? { cameras: 0, screens: 0, mixed: 0 };
    const camera = sample.share.live.camera !== null;
    const screen = sample.share.live.screen !== null;
    if (camera) entry.cameras += 1;
    if (screen) entry.screens += 1;
    if (camera || screen) entry.mixed += 1;
    if (camera && screen) sameClientBoth += 1;
    byAt.set(sample.atMs, entry);
  }
  for (const entry of byAt.values()) {
    maxCameras = Math.max(maxCameras, entry.cameras);
    maxScreens = Math.max(maxScreens, entry.screens);
    maxMixed = Math.max(maxMixed, entry.mixed);
    if (entry.cameras > 0 && entry.screens > 0) bothKinds += 1;
  }
  const pushed = evidence.setup.noLimitsPush;
  if (pushed !== undefined) {
    maxCameras = Math.max(maxCameras, pushed.cameras.cameras);
    maxScreens = Math.max(maxScreens, pushed.screens.screens);
    maxMixed = Math.max(maxMixed, pushed.cameras.mixedClients, pushed.screens.mixedClients);
  }
  return {
    maxCameras,
    maxScreens,
    maxMixedClients: maxMixed,
    sampleIntervalsWithBothKinds: bothKinds,
    atLeastThreeClientsSharingTogether: maxMixed >= Math.min(3, evidence.run.clients),
    clientSamplesWithCameraAndScreen: sameClientBoth,
    note:
      "Camera and screen are separate publications: one client can send both. " +
      "'Both kinds' counts 5 s rounds where the call carried a camera and a screen.",
  };
}

function analyzeStreams() {
  const streams = new Map();
  const samplesByTime = new Map();
  const nameByAccount = new Map(
    evidence.accounts.map((account) => [account.accountId, account.name]),
  );
  const watchActions = new Map();
  const shareStartedAt = new Map();
  for (const action of evidence.actions) {
    if (action.kind === "watch_screen" && action.ok === true) {
      const key = `${action.name}|${action.sharer}`;
      const list = watchActions.get(key) ?? [];
      list.push(action.clickedAt ?? action.atMs);
      watchActions.set(key, list);
    }
    if (["camera_on", "screen_start"].includes(action.kind) && action.ok === true) {
      const generation = action.kind === "camera_on" ? action.after?.camera : action.after?.screen;
      const key = `${action.name}|${generation}`;
      if (generation !== null && generation !== undefined && !shareStartedAt.has(key)) {
        shareStartedAt.set(key, action.atMs);
      }
    }
  }
  for (const sample of evidence.samples) {
    if (sample.share === undefined) continue;
    const bucket = samplesByTime.get(sample.atMs) ?? [];
    bucket.push(sample);
    samplesByTime.set(sample.atMs, bucket);
    const share = sample.share;
    const register = (sharer, generation, track, size) => {
      const key = `${sharer.accountId}:${sharer.deviceId}:${generation}`;
      let stream = streams.get(key);
      if (stream === undefined) {
        stream = {
          key,
          kind: track,
          sharer,
          sharerName: nameByAccount.get(sharer.accountId) ?? sample.name,
          generation,
          firstSeenAtMs: sample.atMs,
          lastSeenAtMs: sample.atMs,
          width: null,
          height: null,
          fps: null,
          viewers: new Map(),
        };
        streams.set(key, stream);
      }
      stream.lastSeenAtMs = Math.max(stream.lastSeenAtMs, sample.atMs);
      if (size?.width) {
        stream.width = size.width;
        stream.height = size.height;
        stream.fps = size.fps;
      }
    };
    for (const stream of share.streams ?? []) {
      register(stream.sharer, stream.generation, stream.track, stream);
    }
    if (share.live !== null && share.live !== undefined &&
      typeof sample.account?.accountId === "string" &&
      typeof sample.account?.deviceId === "string") {
      for (const track of ["camera", "screen"]) {
        const live = share.live[track];
        if (live === null || live === undefined) continue;
        register(
          { accountId: sample.account.accountId, deviceId: sample.account.deviceId },
          live.generation,
          track,
          live,
        );
      }
    }
  }
  const SHOWN_STATES = ["live", "paused", "reconnecting", "cannot-play", "screen-watched"];
  const orderedTimes = [...samplesByTime.keys()].sort((left, right) => left - right);
  for (const atMs of orderedTimes) {
    const bucket = samplesByTime.get(atMs);
    for (const stream of streams.values()) {
      if (stream.firstSeenAtMs > atMs || stream.lastSeenAtMs < atMs) continue;
      // The sharer's own state is the truth for "still live": a viewer's announced
      // list lags a stop, and a frame counter that stops with the source is no stall.
      const sharerSample = bucket.find((candidate) =>
        candidate.account?.accountId === stream.sharer.accountId &&
        candidate.account?.deviceId === stream.sharer.deviceId);
      if (sharerSample?.share?.live?.[stream.kind]?.generation !== stream.generation) continue;
      for (const viewer of bucket) {
        if (viewer.account?.accountId === stream.sharer.accountId) continue;
        const watching = viewer.share?.watching ?? [];
        const expectedScreen = stream.kind === "screen" && watching.some((watched) =>
          watched.track === "screen" &&
          watched.sharer.accountId === stream.sharer.accountId &&
          watched.sharer.deviceId === stream.sharer.deviceId);
        const tile = (viewer.dom?.tiles ?? []).find((candidate) =>
          !candidate.local && candidate.kind === stream.kind &&
          candidate.name === stream.sharerName);
        const expectedCamera = stream.kind === "camera" && tile !== undefined &&
          SHOWN_STATES.includes(tile.state);
        const expected = expectedScreen || expectedCamera;
        const streamStartedAt = shareStartedAt.get(`${stream.sharerName}|${stream.generation}`) ??
          stream.firstSeenAtMs;
        const existing = stream.viewers.get(viewer.client);
        if (!expected) {
          // A viewer that watched it and still has it announced, but watches no other
          // screen (so it did not switch), lost it.
          const announced = (viewer.share?.streams ?? []).some((each) =>
            each.generation === stream.generation);
          const switched = stream.kind === "screen" &&
            watching.some((watched) => watched.track === "screen");
          if (existing?.wasExpected && announced && !switched) {
            existing.lost = true;
            existing.endReason ??= tile?.state ?? "not watching";
          }
          continue;
        }
        const entry = existing ?? {
          viewer: viewer.client,
          viewerName: viewer.name,
          startedAtMs: streamStartedAt,
          expectedAtMs: atMs,
          lastExpectedAtMs: atMs,
          firstFrameAtMs: null,
          lastFrameAtMs: null,
          firstDrawnAtMs: null,
          lastDrawnAtMs: null,
          frames: 0,
          drawn: 0,
          stalls: [],
          frozen: false,
          lost: false,
          neverShown: false,
          reconnects: 0,
          errors: [],
          endReason: null,
          wasExpected: false,
          lastState: null,
          tileSize: null,
          decoderFailed: null,
          pausedRounds: 0,
          cannotPlayRounds: 0,
          rounds: 0,
        };
        stream.viewers.set(viewer.client, entry);
        entry.wasExpected = true;
        entry.lastExpectedAtMs = atMs;
        entry.rounds += 1;
        if (tile?.state === "paused") entry.pausedRounds += 1;
        if (tile?.state === "cannot-play") entry.cannotPlayRounds += 1;
        // The app pausing a picture ("paused") or failing to play it is its own
        // answer, counted apart; a stall is frames stopping while it claims to play.
        const holding = tile?.state === "paused" || tile?.state === "cannot-play";
        const actions = watchActions.get(`${viewer.name}|${stream.sharerName}`) ?? [];
        const watchAt = [...actions].reverse().find((value) => value <= atMs);
        if (watchAt !== undefined) entry.startedAtMs = Math.max(watchAt, streamStartedAt);
        const decoders = (viewer.probe?.decoders ?? []).filter((decoder) =>
          decoder.generation === stream.generation && decoder.frames > 0);
        const frames = decoders.reduce((total, decoder) => total + decoder.frames, 0);
        const drawn = decoders.reduce((total, decoder) => total + decoder.drawn, 0);
        const firstFrameUnix = decoders.reduce((first, decoder) =>
          first === null || decoder.firstFrameAtUnixMs < first ? decoder.firstFrameAtUnixMs : first,
        null);
        const lastFrameUnix = decoders.reduce((last, decoder) =>
          last === null || decoder.lastFrameAtUnixMs > last ? decoder.lastFrameAtUnixMs : last,
        null);
        const firstDrawnUnix = decoders.reduce((first, decoder) =>
          decoder.firstDrawnAtUnixMs !== null && (first === null || decoder.firstDrawnAtUnixMs < first)
            ? decoder.firstDrawnAtUnixMs : first,
        null);
        const lastDrawnUnix = decoders.reduce((last, decoder) =>
          decoder.lastDrawnAtUnixMs !== null && (last === null || decoder.lastDrawnAtUnixMs > last)
            ? decoder.lastDrawnAtUnixMs : last,
        null);
        if (firstFrameUnix !== null && entry.firstFrameAtMs === null) {
          entry.firstFrameAtMs = firstFrameUnix;
        }
        if (lastFrameUnix !== null) entry.lastFrameAtMs = lastFrameUnix;
        if (firstDrawnUnix !== null && entry.firstDrawnAtMs === null) {
          entry.firstDrawnAtMs = firstDrawnUnix;
        }
        if (lastDrawnUnix !== null) entry.lastDrawnAtMs = lastDrawnUnix;
        entry.frames = Math.max(entry.frames, frames);
        entry.drawn = Math.max(entry.drawn, drawn);
        const failed = decoders.find((decoder) => decoder.failed !== null)?.failed ?? null;
        if (failed !== null) entry.decoderFailed = failed;
        // A frame counter that stops while the stream is still watched is a
        // viewer stall; the synth camera and the screen capture both produce
        // frames continuously, so an unchanged count is not source idleness.
        const stalled = !holding && entry.firstFrameAtMs !== null &&
          atMs - entry.lastFrameAtMs >= 2_000 && atMs - entry.startedAtMs >= 2_000;
        if (stalled) {
          const last = entry.stalls.at(-1);
          const startMs = Math.max(
            entry.lastFrameAtMs + 2_000,
            atMs - SAMPLE_INTERVAL_MS,
            entry.startedAtMs,
          );
          if (last !== undefined && last.endMs >= startMs && last.endMs <= atMs) last.endMs = atMs;
          else entry.stalls.push({ startMs, endMs: atMs });
        }
        if (!holding && entry.firstFrameAtMs === null && atMs - entry.expectedAtMs >= 10_000) {
          entry.neverShown = true;
        }
        if (!holding && entry.firstFrameAtMs !== null && atMs - entry.lastFrameAtMs >= 10_000) {
          entry.frozen = true;
        }
        if (tile !== undefined) {
          if (tile.canvasWidth !== null) entry.tileSize = `${tile.canvasWidth}x${tile.canvasHeight}`;
          if (tile.state === "cannot-play" && !entry.errors.includes("cannot-play")) {
            entry.errors.push("cannot-play");
          }
          if (tile.state === "reconnecting" && entry.lastState !== "reconnecting") {
            entry.reconnects += 1;
          }
          entry.lastState = tile.state;
        }
      }
    }
  }
  return [...streams.values()].map((stream) => ({
    ...stream,
    viewers: [...stream.viewers.values()].map((viewer) => {
      const span = (first, last) => first === null || last === null ? 0 : (last - first) / 1000;
      const rate = (count, seconds) => seconds < 1 ? null : Number((count / seconds).toFixed(1));
      return {
        ...viewer,
        neverShown: viewer.firstFrameAtMs === null && viewer.wasExpected &&
          viewer.pausedRounds + viewer.cannotPlayRounds < viewer.rounds &&
          (viewer.lastExpectedAtMs - viewer.expectedAtMs >= 5_000),
        timeToFirstFrameMs: viewer.firstFrameAtMs === null
          ? null
          : Math.max(0, viewer.firstFrameAtMs - viewer.startedAtMs),
        stallMs: viewer.stalls.reduce((total, stall) => total + (stall.endMs - stall.startMs), 0),
        deliveredFps: rate(viewer.frames, span(viewer.firstFrameAtMs, viewer.lastFrameAtMs)),
        decodedFps: rate(viewer.drawn, span(viewer.firstDrawnAtMs, viewer.lastDrawnAtMs)),
      };
    }),
  }));
}


function buildFindings() {
  const findings = [];
  const add = (severity, kind, text, evidenceAt, detail) => {
    findings.push({ severity, kind, text, evidenceAt, detail });
  };
  const coverage = evidence.setup.coverage;
  if (evidence.run.clients >= 3 && coverage !== undefined &&
    !coverage.atLeastThreeClientsSharingTogether) {
    add(5, "coverage", "fewer than three clients shared media together while both kinds were live",
      evidence.run.startedAt, coverage);
  }
  for (const action of evidence.actions) {
    if (action.kind === "watch_screen" && action.badgeWaitMs > 5_000) {
      add(4, "watch_card_late",
        `${action.name} waited ${action.badgeWaitMs} ms for ${action.sharer}'s screen card`,
        action.at, { action: action.kind, sharer: action.sharer });
    }
    if (action.kind === "watch_screen" && action.reopenedChannel === true) {
      add(4, "watch_card_stale",
        `${action.name} had to leave and reopen the channel to see ${action.sharer}'s screen card`,
        action.at, { action: action.kind, sharer: action.sharer });
    }
    if (action.ok) continue;
    add(5, "action_failed",
      `${action.name}: ${action.kind} failed (${action.error?.message ?? "unknown"})`,
      action.at,
      { action: action.kind, visible: action.visible ?? [] });
  }
  for (const stream of evidence.streams) {
    for (const viewer of stream.viewers) {
      if (viewer.stallMs > 0) {
        add(4, "stall",
          `${viewer.viewerName} watching ${stream.sharerName} ${stream.kind} stalled ${viewer.stallMs} ms`,
          new Date(viewer.stalls[0].endMs).toISOString(),
          { stream: stream.key, stalls: viewer.stalls });
      }
      if (viewer.pausedRounds > 0) {
        add(3, "paused",
          `${viewer.viewerName} had ${stream.sharerName} ${stream.kind} paused in ` +
          `${viewer.pausedRounds} of ${viewer.rounds} rounds`,
          new Date(stream.lastSeenAtMs).toISOString(), { stream: stream.key });
      }
      if (viewer.cannotPlayRounds > 0) {
        add(4, "cannot_play",
          `${viewer.viewerName} could not play ${stream.sharerName} ${stream.kind} in ` +
          `${viewer.cannotPlayRounds} of ${viewer.rounds} rounds`,
          new Date(stream.lastSeenAtMs).toISOString(), { stream: stream.key });
      }
      if (viewer.decoderFailed !== null) {
        add(5, "decoder_failed",
          `${viewer.viewerName} could not decode ${stream.sharerName} ${stream.kind} (${viewer.decoderFailed})`,
          new Date(stream.lastSeenAtMs).toISOString(), { stream: stream.key });
      }
      if (viewer.frozen) {
        add(5, "frozen",
          `${viewer.viewerName} watching ${stream.sharerName} ${stream.kind} froze`,
          new Date(stream.lastSeenAtMs).toISOString(), { stream: stream.key });
      }
      if (viewer.neverShown) {
        add(5, "never_shown",
          `${viewer.viewerName} never showed ${stream.sharerName} ${stream.kind}`,
          new Date(stream.firstSeenAtMs).toISOString(), { stream: stream.key });
      }
      if (viewer.lost) {
        add(5, "lost",
          `${viewer.viewerName} lost ${stream.sharerName} ${stream.kind} (${viewer.endReason})`,
          new Date(stream.lastSeenAtMs).toISOString(), { stream: stream.key });
      }
      for (const error of viewer.errors) {
        add(4, "viewer_error", `${viewer.viewerName}: ${error}`, new Date(stream.lastSeenAtMs).toISOString(),
          { stream: stream.key });
      }
    }
  }
  for (const [client, log] of appLogs) {
    for (const entry of log.pageErrors) {
      add(5, "page_error", `${client}: ${entry.message}`, entry.at, entry);
    }
    for (const entry of log.consoleErrors) {
      add(3, "console_error", `${client}: ${entry.text.slice(0, 240)}`,
        entry.at, { ...entry, text: entry.text.slice(0, 240) });
    }
  }
  // "The stream ended" right after a sharer stopped is the app telling the truth, not a fault.
  const stops = evidence.actions.filter((action) => action.ok &&
    (action.kind === "screen_stop" || action.kind === "camera_off")).map((action) => action.atMs);
  const afterStop = (text, atMs) => text.startsWith("The stream ended") &&
    stops.some((stopAt) => stopAt <= atMs && atMs - stopAt <= STOP_NOTICE_MS);
  const toastSeen = new Set();
  for (const sample of evidence.samples) {
    for (const toast of sample.dom?.toasts ?? []) {
      const key = `${sample.client}|${toast.text}`;
      if (toast.text === "" || toastSeen.has(key)) continue;
      toastSeen.add(key);
      if (afterStop(toast.text, sample.atMs)) {
        add(1, "expected_notice", `${sample.name} was told: ${toast.text}`, sample.at, { tone: toast.tone });
        continue;
      }
      add(4, "toast", `${sample.name} was told: ${toast.text}`, sample.at, { tone: toast.tone });
    }
    for (const warning of sample.dom?.warnings ?? []) {
      if (warning === "Reconnecting" || warning === "Catching up") continue;
      if (afterStop(warning, sample.atMs)) continue;
      add(4, "warning_text", `${sample.name}: ${warning}`, sample.at, { client: sample.client });
    }
    if (sample.voice?.mediaError !== null && sample.voice?.mediaError !== undefined) {
      add(4, "voice_media_error", `${sample.name}: voice media ${sample.voice.mediaError}`, sample.at,
        { deviceState: sample.voice.deviceState });
    }
    for (const participant of sample.participants?.participants ?? []) {
      if (participant.link?.state === "retrying") {
        add(3, "voice_reconnect",
          `${sample.name} link to ${participant.displayName ?? participant.accountId} is retrying`,
          sample.at, participant.link);
      }
    }
  }
  return findings
    .sort((left, right) => right.severity - left.severity || left.evidenceAt.localeCompare(right.evidenceAt))
    .slice(0, 60);
}

// -- Evidence ----------------------------------------------------------------

async function writeEvidence() {
  evidence.streams = analyzeStreams();
  evidence.findings = buildFindings();
  evidence.logs = Object.fromEntries(appLogs);
  evidence.processSummary = summarizeProcesses();
  evidence.processTotals = summarizeProcessTotals();
  await writeFile(
    path.join(runDirectory, "run.json"),
    `${JSON.stringify(evidence, null, 2)}\n`,
    "utf8",
  );
  await writeFile(path.join(runDirectory, "summary.md"), renderSummary(), "utf8");
}

function summarizeProcesses() {
  const perClient = new Map();
  for (const sample of evidence.processSamples) {
    if (sample.rows === undefined) continue;
    for (const app of apps) {
      const tree = descendantRows(sample.rows, app.appPid);
      if (tree.length === 0) continue;
      const cpu = tree.reduce((sum, row) => sum + (row.CPU ?? 0), 0);
      const entry = perClient.get(app.clientId) ?? {
        client: app.clientId,
        name: app.displayName,
        cpuSeconds: 0,
        firstCpu: cpu,
        firstAtMs: sample.atMs,
        lastAtMs: sample.atMs,
        peakWorkingSet: 0,
        peakPrivate: 0,
        processes: 0,
      };
      entry.cpuSeconds = Math.max(entry.cpuSeconds, cpu);
      entry.lastAtMs = sample.atMs;
      entry.peakWorkingSet = Math.max(entry.peakWorkingSet,
        tree.reduce((sum, row) => sum + (row.WorkingSet ?? 0), 0));
      entry.peakPrivate = Math.max(entry.peakPrivate,
        tree.reduce((sum, row) => sum + (row.Private ?? 0), 0));
      entry.processes = Math.max(entry.processes, tree.length);
      perClient.set(app.clientId, entry);
    }
  }
  return [...perClient.values()].map(({ firstCpu, firstAtMs, lastAtMs, ...entry }) => ({
    ...entry,
    avgCpuPercent: lastAtMs - firstAtMs < 10_000
      ? null
      : ((entry.cpuSeconds - firstCpu) / ((lastAtMs - firstAtMs) / 1000)) * 100,
  }));
}

/** Every client's tree together: the peak memory and the busiest gap between two samples. */
function summarizeProcessTotals() {
  let peakWorkingSet = 0;
  let peakPrivate = 0;
  let peakCpuPercent = null;
  let previous = null;
  let samples = 0;
  for (const sample of evidence.processSamples) {
    if (sample.rows === undefined) continue;
    samples += 1;
    const owned = new Map();
    for (const app of apps) {
      for (const row of descendantRows(sample.rows, app.appPid)) owned.set(row.Id, row);
    }
    const rows = [...owned.values()];
    peakWorkingSet = Math.max(peakWorkingSet, rows.reduce((sum, row) => sum + (row.WorkingSet ?? 0), 0));
    peakPrivate = Math.max(peakPrivate, rows.reduce((sum, row) => sum + (row.Private ?? 0), 0));
    // A gap counts only over the processes both samples saw, so one that exited does
    // not turn the difference negative.
    if (previous !== null && sample.atMs - previous.atMs >= 5_000) {
      let delta = 0;
      for (const [id, row] of owned) {
        const before = previous.rows.get(id);
        if (before !== undefined) delta += Math.max(0, (row.CPU ?? 0) - (before.CPU ?? 0));
      }
      const percent = (delta / ((sample.atMs - previous.atMs) / 1000)) * 100;
      peakCpuPercent = peakCpuPercent === null ? percent : Math.max(peakCpuPercent, percent);
    }
    previous = { atMs: sample.atMs, rows: owned };
  }
  return {
    samples,
    peakWorkingSet,
    peakPrivate,
    peakCpuPercent,
    logicalProcessors: os.cpus().length,
    totalMemory: os.totalmem(),
  };
}

function descendantRows(rows, rootPid) {
  const byParent = new Map();
  for (const row of rows) {
    const parent = row.ParentProcessId;
    if (parent === undefined) continue;
    const list = byParent.get(parent) ?? [];
    list.push(row);
    byParent.set(parent, list);
  }
  const selected = [];
  const queue = [rootPid];
  while (queue.length > 0) {
    const id = queue.shift();
    const row = rows.find((candidate) => candidate.Id === id);
    if (row === undefined) continue;
    selected.push(row);
    queue.push(...(byParent.get(id) ?? []).map((child) => child.Id));
  }
  return selected;
}

function renderSummary() {
  const lines = [];
  lines.push(`# Media load — ${evidence.run.mode} — ${evidence.run.startedAt}`);
  lines.push("");
  lines.push(`- clients: ${evidence.run.clients}`);
  lines.push(`- minutes: ${evidence.run.minutes}`);
  lines.push(`- seed: ${evidence.run.seed}`);
  lines.push(`- limits: cameras ${evidence.run.maxCameras ?? "none"}, screens ${evidence.run.maxScreens ?? "none"}`);
  lines.push(`- CDP ports: ${(evidence.run.cdpPorts ?? []).join(", ")}`);
  lines.push(`- capture: ${JSON.stringify(evidence.run.captureSource ?? null)}`);
  lines.push(`- browser flags: \`${evidence.run.browserFlags.join(" ")}\``);
  lines.push(`- random actions: ${evidence.run.actionCount ?? "—"}`);
  lines.push(`- samples: ${evidence.samples.length} (${new Set(evidence.samples.map((sample) => sample.at)).size} rounds)`);
  lines.push("");
  if (evidence.run.failure !== null) {
    lines.push(`**Run failure:** ${evidence.run.failure.message}`);
    lines.push("");
  }
  const coverage = evidence.setup.coverage ?? null;
  if (coverage !== null) {
    lines.push("## Coverage");
    lines.push("");
    lines.push(`- most cameras live at once: ${coverage.maxCameras}`);
    lines.push(`- most screens live at once: ${coverage.maxScreens}`);
    lines.push(`- most clients sharing at once: ${coverage.maxMixedClients}`);
    lines.push(`- at least three clients sharing together: ${coverage.atLeastThreeClientsSharingTogether ? "yes" : "no"}`);
    lines.push(`- 5 s rounds with both kinds live: ${coverage.sampleIntervalsWithBothKinds}`);
    lines.push(`- client observations with camera and screen on the same client: ${coverage.clientSamplesWithCameraAndScreen}`);
    lines.push("");
  }
  lines.push("## Delivered frames per kind");
  lines.push("");
  lines.push("Frames each viewer's decode worker received and pictures it drew, summed over every viewer's final count of every stream of that kind.");
  lines.push("");
  lines.push("| kind | streams | viewer links | frames delivered | pictures decoded | delivered fps (avg per link) | decoded fps (avg per link) |");
  lines.push("| --- | --- | --- | --- | --- | --- | --- |");
  for (const kind of ["camera", "screen"]) {
    const ofKind = evidence.streams.filter((stream) => stream.kind === kind);
    const links = ofKind.flatMap((stream) => stream.viewers);
    const mean = (values) => {
      const present = values.filter((value) => value !== null);
      return present.length === 0
        ? "n/a"
        : (present.reduce((sum, value) => sum + value, 0) / present.length).toFixed(1);
    };
    lines.push(`| ${kind} | ${ofKind.length} | ${links.length} | ` +
      `${links.reduce((sum, link) => sum + link.frames, 0)} | ` +
      `${links.reduce((sum, link) => sum + link.drawn, 0)} | ` +
      `${mean(links.map((link) => link.deliveredFps))} | ${mean(links.map((link) => link.decodedFps))} |`);
  }
  lines.push("");
  lines.push("## Streams");
  lines.push("");
  lines.push("| stream | kind | sharer | size | viewers | first frame (avg) | frames | decoded | delivered fps | decoded fps | stalls > 2 s | frozen | lost | never shown | reconnects | errors |");
  lines.push("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
  for (const stream of evidence.streams) {
    const viewers = stream.viewers;
    const first = viewers.filter((viewer) => viewer.timeToFirstFrameMs !== null);
    const average = first.length === 0
      ? "-"
      : `${Math.round(first.reduce((sum, viewer) => sum + viewer.timeToFirstFrameMs, 0) / first.length)} ms`;
    const fps = (key) => {
      const present = viewers.map((viewer) => viewer[key]).filter((value) => value !== null);
      return present.length === 0
        ? "-"
        : (present.reduce((sum, value) => sum + value, 0) / present.length).toFixed(1);
    };
    lines.push(`| ${stream.generation} | ${stream.kind} | ${stream.sharerName} | ` +
      `${stream.width === null ? "-" : `${stream.width}x${stream.height}@${stream.fps}`} | ` +
      `${viewers.length} | ${average} | ` +
      `${viewers.reduce((sum, viewer) => sum + viewer.frames, 0)} | ` +
      `${viewers.reduce((sum, viewer) => sum + viewer.drawn, 0)} | ` +
      `${fps("deliveredFps")} | ${fps("decodedFps")} | ` +
      `${viewers.filter((viewer) => viewer.stallMs > 0).length} | ` +
      `${viewers.filter((viewer) => viewer.frozen).length} | ` +
      `${viewers.filter((viewer) => viewer.lost).length} | ` +
      `${viewers.filter((viewer) => viewer.neverShown).length} | ` +
      `${viewers.reduce((sum, viewer) => sum + viewer.reconnects, 0)} | ` +
      `${viewers.reduce((sum, viewer) => sum + viewer.errors.length, 0)} |`);
  }
  lines.push("");
  lines.push("## Worst findings");
  lines.push("");
  for (const finding of evidence.findings.slice(0, 20)) {
    lines.push(`- [${finding.severity}] ${finding.text} — ${finding.evidenceAt}`);
  }
  lines.push("");
  lines.push("## Processes");
  lines.push("");
  lines.push("CPU % is the process tree's CPU seconds over the load window, as a share of one core.");
  lines.push("");
  lines.push("| client | processes | CPU seconds | avg CPU % (one core) | peak working set | peak private |");
  lines.push("| --- | --- | --- | --- | --- | --- |");
  for (const process of evidence.processSummary) {
    lines.push(`| ${process.name} | ${process.processes} | ${process.cpuSeconds.toFixed(1)} | ` +
      `${process.avgCpuPercent === null ? "-" : process.avgCpuPercent.toFixed(0)} | ` +
      `${mib(process.peakWorkingSet)} | ${mib(process.peakPrivate)} |`);
  }
  const total = evidence.processTotals;
  if (total !== null && total !== undefined) {
    lines.push("");
    lines.push(`All clients together: peak working set ${mib(total.peakWorkingSet)}, ` +
      `peak private ${mib(total.peakPrivate)}, peak CPU ${total.peakCpuPercent === null ? "-" : `${total.peakCpuPercent.toFixed(0)} %`} ` +
      `of one core between two samples (${total.logicalProcessors} logical processors, ${mib(total.totalMemory)} RAM), ` +
      `${total.samples} samples.`);
  }
  lines.push("");
  return `${lines.join("\n")}\n`;
}

function mib(bytes) {
  return `${Math.round(bytes / (1024 * 1024))} MiB`;
}

// -- Cleanup -----------------------------------------------------------------

async function closeEverything() {
  const result = { closedClients: 0, failures: [], processesLeft: [], failed: false };
  for (const app of apps) {
    try {
      await stopDesktopClient(app);
      result.closedClients += 1;
    } catch (error) {
      result.failures.push({ client: app.clientId, error: exactError(error) });
    }
  }
  if (pattern.child !== null && pattern.child.exitCode === null) {
    pattern.child.kill();
    await delay(500);
    if (pattern.child.exitCode === null) {
      spawnSync("taskkill.exe", ["/PID", String(pattern.child.pid), "/T", "/F"], { stdio: "ignore" });
    }
  }
  for (const app of apps) {
    const alive = app.appPid !== undefined && processAlive(app.appPid);
    if (alive) {
      result.processesLeft.push({ client: app.clientId, pid: app.appPid });
      spawnSync("taskkill.exe", ["/PID", String(app.appPid), "/T", "/F"], { stdio: "ignore" });
    }
  }
  if (runtimeOwner !== null && process.env.HUB_MEDIA_KEEP === "1") {
    // The root stays for its logs; its local mailbox does not outlive the run.
    try {
      await stopRuntimeMailbox(runtimeOwner);
    } catch (error) {
      result.failures.push({ mailbox: exactError(error) });
    }
    console.log(`kept runtime root: ${runtimeOwner.path}`);
  } else if (runtimeOwner !== null) {
    try {
      await removeRuntimeRoot(runtimeOwner);
    } catch (error) {
      result.failures.push({ runtimeRoot: exactError(error) });
    }
  }
  result.failed = result.failures.length > 0 || result.processesLeft.length > 0;
  process.stdout.write(
    `[${clock()}] cleanup: ${result.closedClients}/${apps.length} clients closed, ` +
    `${result.processesLeft.length} left, ${result.failures.length} failures\n`,
  );
  return result;
}

function processAlive(pid) {
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-Command", `Get-Process -Id ${pid} -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Id`],
    { encoding: "utf8", timeout: 10_000, windowsHide: true },
  );
  return result.status === 0 && result.stdout.trim() !== "";
}

// -- Utilities ---------------------------------------------------------------

async function freePorts(base, count) {
  const ports = [];
  for (let index = 0; index < count; index += 1) {
    const port = base + index;
    await new Promise((resolve, reject) => {
      const server = net.createServer();
      server.once("error", () => reject(new Error(`CDP port ${port} is already in use`)));
      server.listen(port, "127.0.0.1", () => server.close(resolve));
    });
    ports.push(port);
  }
  return ports;
}

function browserArguments({ source, pattern: usePattern, fakeScreen }) {
  const captureSource = (usePattern ? PATTERN_TITLE : source).replaceAll('"', "");
  const value = /\s/u.test(captureSource) ? `"${captureSource}"` : captureSource;
  return [
    "--use-fake-device-for-media-stream",
    "--use-fake-ui-for-media-stream",
    "--autoplay-policy=no-user-gesture-required",
    ...(fakeScreen ? [] : [`--auto-select-desktop-capture-source=${value}`]),
  ];
}

function randomBetween(min, max) {
  return Math.floor(min + rng() * (max - min + 1));
}

function parseArguments(values) {
  const result = {
    clients: DEFAULT_CLIENTS,
    minutes: DEFAULT_MINUTES,
    seed: DEFAULT_SEED,
    portBase: DEFAULT_PORT_BASE,
    maxCameras: DEFAULT_MAX_CAMERAS,
    maxScreens: DEFAULT_MAX_SCREENS,
    noLimits: false,
    pattern: true,
    fakeScreen: false,
    workerProbe: true,
    source: PATTERN_TITLE,
    probeDevices: false,
  };
  for (const value of values) {
    if (value === "--no-limits") result.noLimits = true;
    else if (value === "--no-pattern") result.pattern = false;
    else if (value === "--fake-screen") result.fakeScreen = true;
    else if (value === "--no-worker-probe") result.workerProbe = false;
    else if (value === "--probe-devices") { result.probeDevices = true; result.clients = 1; }
    else if (value.startsWith("--clients=")) result.clients = positiveInteger(value, "--clients");
    else if (value.startsWith("--minutes=")) result.minutes = positiveNumber(value, "--minutes");
    else if (value.startsWith("--seed=")) result.seed = value.slice("--seed=".length);
    else if (value.startsWith("--port-base=")) result.portBase = positiveInteger(value, "--port-base");
    else if (value.startsWith("--max-cameras=")) result.maxCameras = positiveInteger(value, "--max-cameras");
    else if (value.startsWith("--max-screens=")) result.maxScreens = positiveInteger(value, "--max-screens");
    else if (value.startsWith("--source=")) { result.source = value.slice("--source=".length); result.pattern = false; }
    else throw new Error(`unknown argument ${value}`);
  }
  assert.ok(result.seed.length > 0, "--seed must not be empty");
  assert.ok(result.portBase >= 1024 && result.portBase + 10 < 65_535, "--port-base is invalid");
  return result;
}

function positiveInteger(value, name) {
  const number = Number(value.slice(name.length + 1));
  assert.ok(Number.isSafeInteger(number) && number > 0, `${name} must be a positive integer`);
  return number;
}

function positiveNumber(value, name) {
  const number = Number(value.slice(name.length + 1));
  assert.ok(Number.isFinite(number) && number > 0, `${name} must be positive`);
  return number;
}

function stamp(date) {
  const pad = (value, width = 2) => String(value).padStart(width, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T` +
    `${pad(date.getHours())}-${pad(date.getMinutes())}-${pad(date.getSeconds())}`;
}

function clock() {
  return new Date().toISOString().slice(11, 19);
}

function exactError(error) {
  if (error !== null && typeof error === "object") {
    return {
      name: error.name ?? null,
      message: String(error.message ?? error).split("\n")[0].slice(0, 300),
      code: error.code ?? error.cause?.code ?? null,
      stack: typeof error.stack === "string" ? error.stack.split("\n").slice(0, 4).join("\n") : null,
    };
  }
  return { name: null, message: String(error), code: null, stack: null };
}

function xmur3(text) {
  let hash = 1779033703 ^ text.length;
  for (let index = 0; index < text.length; index += 1) {
    hash = Math.imul(hash ^ text.charCodeAt(index), 3432918353);
    hash = (hash << 13) | (hash >>> 19);
  }
  return () => {
    hash = Math.imul(hash ^ (hash >>> 16), 2246822507);
    hash = Math.imul(hash ^ (hash >>> 13), 3266489909);
    return (hash ^= hash >>> 16) >>> 0;
  };
}

function mulberry32(seed) {
  let state = seed;
  return () => {
    state |= 0;
    state = (state + 0x6d2b79f5) | 0;
    let value = Math.imul(state ^ (state >>> 15), 1 | state);
    value = (value + Math.imul(value ^ (value >>> 7), 61 | value)) ^ value;
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
  };
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) return;
      lastError = null;
    } catch (error) {
      lastError = exactError(error);
    }
    await delay(250);
  }
  throw new Error(lastError === null ? message : `${message}; last error: ${JSON.stringify(lastError)}`);
}
