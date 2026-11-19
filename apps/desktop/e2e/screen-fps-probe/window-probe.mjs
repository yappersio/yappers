// The window-case screen-fps probe (owner report 2026-11-19).
//
// The runtime-e2e app's own Tauri/WebView2 window refuses Windows Graphics
// Capture with NotReadableError, and a native GDI window placed off every
// screen paints only at DWM's idle rate (~5 fps). So the window case uses one
// off-screen Edge process whose single window is both the 60 Hz canvas fixture
// and the capturer, running the production probe bundle. One browser tree, one
// window, a private profile, off-screen, killed by profile path, with a 120 s
// guard.
//
// `--case=visible` is the r2 baseline. `--case=covered` puts a plain topmost
// window exactly over the fixture before the capture starts, as another app
// covering the shared one would. `--case=minimized` minimizes the fixture two
// seconds into the run. The Chromium paint-throttling switches r2 passed
// (`--disable-renderer-backgrounding`, `--disable-backgrounding-occluded-windows`)
// are left off, so a covered or minimized window behaves as it does in a normal
// browser; only the probe's own one-second clock keeps its timer exemption.
//
//   npm run build:web
//   npm run build:screen-fps-probe
//   node e2e/screen-fps-probe/window-probe.mjs --case=visible
//   node e2e/screen-fps-probe/window-probe.mjs --case=covered
//   node e2e/screen-fps-probe/window-probe.mjs --case=minimized
//
// It prints the per-second table and writes target/screen-fps-probe/window-<case>.json.

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

const EDGE = "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";
const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const dist = path.join(desktopDir, "dist", "e2e");
const caseArg = process.argv.find((argument) => argument.startsWith("--case="));
const probeCase = caseArg?.slice("--case=".length) ?? "visible";
assert.ok(
  probeCase === "visible" || probeCase === "covered" || probeCase === "minimized",
  `unknown --case=${probeCase}`,
);
const outFile = path.join(repoRoot, "target", "screen-fps-probe", `window-${probeCase}.json`);
const seconds = 20;
let edge = null;
let cover = null;

const bundle = await readFile(path.join(dist, "probe.js"), "utf8");
const probeSource = bundle
  .replace(/export\s*\{\s*(\w+)\s+as\s+runProbe\s*\};?/u, "globalThis.__screenFpsProbeRun = $1;")
  .replace(/""\s*\+\s*import\.meta\.url/gu, "globalThis.location.href");

const page = `<!doctype html><meta charset="utf-8"><title>YappersFpsFixture</title>
<style>html,body{margin:0;width:100%;height:100%;overflow:hidden;background:#000}canvas{display:block;width:100vw;height:100vh}</style>
<canvas id="c"></canvas>
<button id="go" style="position:fixed;left:0;top:0;width:2px;height:2px;opacity:.01">go</button>
<script>
const canvas = document.getElementById("c");
canvas.width = window.innerWidth;
canvas.height = window.innerHeight;
const context = canvas.getContext("2d");
let frame = 0;
window.__frames = 0;
window.__fpsFixtureFrames = () => window.__frames;
function draw() {
  frame += 1;
  window.__frames = frame;
  context.fillStyle = "hsl(" + (frame % 360) + ",80%,45%)";
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.fillStyle = "#fff";
  context.fillRect((frame * 7) % canvas.width, 40, 60, 60);
  requestAnimationFrame(draw);
}
requestAnimationFrame(draw);
document.getElementById("go").addEventListener("click", () => {
  window.__result = { state: "running" };
  window.__screenFpsProbeRun({ surface: "window", seconds: ${seconds} })
    .then((result) => { window.__result = { state: "done", result }; })
    .catch((error) => { window.__result = { state: "failed", error: String(error?.stack ?? error) }; });
});
</script>`;

const server = createServer(async (request, response) => {
  const url = request.url ?? "/";
  if (url === "/") {
    response.writeHead(200, { "content-type": "text/html" });
    response.end(page);
    return;
  }
  try {
    const body = await readFile(path.join(dist, url.replace(/^\//u, "")));
    response.writeHead(200, { "content-type": "text/javascript" });
    response.end(body);
  } catch {
    response.writeHead(404);
    response.end();
  }
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const port = server.address().port;
const temp = await mkdtemp(path.join(os.tmpdir(), "edge-window-fps-"));
const profile = path.join(temp, "profile");

function profileProcesses() {
  const command =
    `$items = Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -like '*${profile}*' -and $_.Name -notin @('powershell.exe','bash.exe','conhost.exe') } | Select-Object ProcessId,Name; ` +
    `$items | ConvertTo-Json -Compress`;
  const result = spawnSync("powershell.exe", ["-NoProfile", "-Command", command], {
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.status !== 0 || result.stdout.trim() === "") return [];
  const parsed = JSON.parse(result.stdout);
  return Array.isArray(parsed) ? parsed : [parsed];
}

function killProfileProcesses() {
  for (const entry of profileProcesses()) {
    spawnSync("taskkill", ["/pid", String(entry.ProcessId), "/T", "/F"], {
      stdio: "ignore",
      windowsHide: true,
    });
  }
}

/** A plain, unfocused, solid window that covers the fixture without touching the owner's screen. */
function startCover(bounds) {
  const left = Math.round(bounds.left - 20);
  const top = Math.round(bounds.top - 40);
  const width = Math.round(bounds.width + 40);
  const height = Math.round(bounds.height + 80);
  const script = `
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Windows.Forms;
public class YappersCoverForm : Form {
  protected override bool ShowWithoutActivation { get { return true; } }
  protected override CreateParams CreateParams {
    get {
      CreateParams cp = base.CreateParams;
      cp.ExStyle |= 0x08000000;
      return cp;
    }
  }
}
"@ -ReferencedAssemblies System.Windows.Forms
$form = New-Object YappersCoverForm
$form.Text = "YappersFpsCover"
$form.FormBorderStyle = [System.Windows.Forms.FormBorderStyle]::None
$form.StartPosition = [System.Windows.Forms.FormStartPosition]::Manual
$form.Location = New-Object System.Drawing.Point(${left}, ${top})
$form.Size = New-Object System.Drawing.Size(${width}, ${height})
$form.TopMost = $true
$form.ShowInTaskbar = $false
$form.BackColor = [System.Drawing.Color]::FromArgb(18, 18, 20)
$form.Show()
[Console]::Out.WriteLine("ready")
[Console]::Out.Flush()
[System.Windows.Forms.Application]::Run($form)
`;
  cover = spawn("powershell.exe", ["-NoProfile", "-STA", "-Command", script], {
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
  const child = cover;
  return new Promise((resolve, reject) => {
    let settled = false;
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      reject(new Error("the cover window did not start"));
    }, 30_000);
    let output = "";
    child.stdout.on("data", (chunk) => {
      output += chunk.toString();
      if (settled || !output.includes("ready")) return;
      settled = true;
      clearTimeout(timer);
      resolve(child);
    });
    child.stderr.on("data", (chunk) => process.stderr.write(chunk));
    child.on("exit", (code) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(new Error(`the cover window exited (${code})`));
    });
  });
}

function stopCover() {
  if (cover === null) return;
  spawnSync("taskkill", ["/pid", String(cover.pid), "/T", "/F"], {
    stdio: "ignore",
    windowsHide: true,
  });
  cover = null;
}

const watchdog = setTimeout(() => {
  stopCover();
  killProfileProcesses();
  process.exitCode = 2;
}, 120_000);

function table(result, fixtureFrames) {
  const lines = [
    `# window capture, ${probeCase}, ${result.seconds} s (${result.codec}, asked ${result.asked.width}x${result.asked.height}@${result.asked.fps}, hint ${result.contentHint}, encoded ${result.encodedSize.width}x${result.encodedSize.height}, content ${fixtureFrames} canvas frames)`,
    "",
    "| s | visibility | settings fps | settings size | displaySurface | delivered | given | encoded | sent | batches | keyframes | encode ms | pipeline drops | host drops | content frames |",
    "|---:|---|---:|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
  ];
  for (const row of result.rows) {
    const s = row.settings;
    lines.push(
      `| ${row.second} | ${row.visibility ?? "-"} | ${s.frameRate ?? "-"} | ${s.width ?? "-"}x${s.height ?? "-"} | ${s.displaySurface ?? "-"} | ${row.deliveredDelta} | ${row.givenDelta} | ${row.encodedDelta} | ${row.sentDelta} | ${row.batchesDelta} | ${row.keyframesDelta} | ${row.encodeMsAvg.toFixed(1)} | ${row.pipelineDroppedDelta} | ${row.hostDroppedDelta} | ${row.fixtureDelta ?? "-"} |`,
    );
  }
  const t = result.totals;
  lines.push(
    "",
    `Totals: delivered ${t.delivered} (${t.fpsDelivered.toFixed(1)} fps), given ${t.given} (${t.fpsGiven.toFixed(1)} fps), encoded ${t.encoded} (${t.fpsEncoded.toFixed(1)} fps), sent ${t.sent} (${t.fpsSent.toFixed(1)} fps), pipeline drops ${t.pipelineDropped}, host drops ${t.hostDropped}.`,
  );
  return lines.join("\n");
}

try {
  await mkdir(path.dirname(outFile), { recursive: true });
  const cdpPort = 9600 + Math.floor(Math.random() * 100);
  edge = spawn(EDGE, [
    `--remote-debugging-port=${cdpPort}`,
    `--user-data-dir=${profile}`,
    "--no-first-run",
    "--no-default-browser-check",
    // Only the probe's own one-second clock keeps its exemption; paint
    // throttling and occlusion handling stay at the browser defaults.
    "--disable-background-timer-throttling",
    "--auto-select-window-capture-source-by-title=YappersFpsFixture",
    "--lang=en-US",
    "--window-position=-32000,-32000",
    "--window-size=1280,720",
    `--app=http://127.0.0.1:${port}/`,
  ], { stdio: "ignore", windowsHide: true });

  let browser = null;
  for (let i = 0; i < 120; i += 1) {
    try {
      const response = await fetch(`http://127.0.0.1:${cdpPort}/json/version`);
      if (response.ok) {
        browser = await chromium.connectOverCDP(`http://127.0.0.1:${cdpPort}`);
        break;
      }
    } catch {}
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  assert.ok(browser, "Edge CDP did not start");
  const context = browser.contexts()[0];
  let probe = null;
  for (let i = 0; i < 120; i += 1) {
    probe = context.pages().find((candidate) => candidate.url().startsWith(`http://127.0.0.1:${port}/`));
    if (probe) break;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  assert.ok(probe, "the probe page did not open");
  probe.on("console", (message) => {
    if (message.type() === "error" || message.type() === "warning") {
      console.error("[probe]", message.text());
    }
  });
  probe.on("pageerror", (error) => console.error("[probe pageerror]", error.message));

  const cdp = await browser.newBrowserCDPSession();
  const { targetInfos } = await cdp.send("Target.getTargets");
  const target = targetInfos.find(
    (info) => info.type === "page" && info.url.startsWith(`http://127.0.0.1:${port}/`),
  );
  assert.ok(target, "the probe target is missing from the browser");
  const { windowId, bounds } = await cdp.send("Browser.getWindowForTarget", {
    targetId: target.targetId,
  });

  if (probeCase === "covered") {
    await startCover(bounds);
    // Let Chromium's occlusion tracker see the cover before the capture starts.
    await new Promise((resolve) => setTimeout(resolve, 1_500));
  }

  await probe.evaluate(probeSource);
  await probe.click("#go");
  if (probeCase === "minimized") {
    for (let i = 0; i < 20; i += 1) {
      if ((await probe.evaluate(() => window.__result?.state)) === "running") break;
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    // Two baseline seconds, then the fixture is minimized for the rest.
    await new Promise((resolve) => setTimeout(resolve, 2_000));
    await cdp.send("Browser.setWindowBounds", {
      windowId,
      bounds: { windowState: "minimized" },
    });
  }
  for (let i = 0; i < 60; i += 1) {
    const state = await probe.evaluate(() => window.__result?.state);
    if (state === "done" || state === "failed") break;
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  const state = await probe.evaluate(() => window.__result);
  if (state.state !== "done") throw new Error(`probe failed: ${state.error}`);
  const fixtureFrames = await probe.evaluate(() => window.__frames);
  await writeFile(outFile, JSON.stringify({ ...state.result, case: probeCase, fixtureFrames }, null, 2));
  process.stdout.write(`${table(state.result, fixtureFrames)}\n\nResult: ${outFile}\n`);
  await browser.close().catch(() => undefined);
} finally {
  clearTimeout(watchdog);
  stopCover();
  killProfileProcesses();
  server.close();
  await new Promise((resolve) => setTimeout(resolve, 1500));
  const after = profileProcesses();
  if (after.length > 0) {
    killProfileProcesses();
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
  const remaining = profileProcesses();
  if (remaining.length > 0) {
    console.error("FAIL: profile processes remained:", JSON.stringify(remaining));
    process.exitCode = 3;
  } else {
    process.stdout.write("after 0\n");
  }
  await rm(temp, { recursive: true, force: true }).catch(() => undefined);
}
