// The stage header's tools while the context column opens and closes (owner report 2026-11-21:
// pressing Members made the header's icons blink, one appearing and leaving for an instant).
// Records the stage header's controls every animation frame through each panel toggle and fails
// when, in any frame:
// - the set of controls is neither the set before the press nor the set after it, or changes
//   more than once (a tool that pops in and out);
// - a control sits outside the stage's clipped frame (shown, then hidden, then shown);
// - a control kept through the toggle moves backwards or past its end (a jump or an overshoot).
//
//   node e2e/preview/header-tool-stability.mjs [--port 1469] [--look all|sky-dark,...]
//
// Starts its own preview server and headless Edge, and closes both before it exits.
import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import { previewIds } from "./index.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const LOOK_IDS = ["sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark",
  "pixel-light", "pixel-dark", "relay-dark", "terminal-dark"];
/** How long one toggle is recorded: the column's run and its settle. */
const RECORD_MS = 900;
/** Sub-pixel layout noise a kept control may show against its path. */
const TOLERANCE_PX = 2;

function option(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  return index >= 0 && process.argv[index + 1] ? process.argv[index + 1] : fallback;
}
const port = Number(option("port", "1469"));
const lookOption = option("look", "all");
const looks = lookOption === "all" ? LOOK_IDS : lookOption.split(",");
const origin = `http://127.0.0.1:${port}`;
const { space, channel, account } = previewIds;

/** The routes whose stage header sits beside the context column, and the toggles pressed there. */
const CASES = [
  { name: "space-channel", route: `/spaces/${space("tokyo")}/channels/${channel("tokyo", "general")}`,
    toggles: ["tool:members", "tool:members", "tool:shared", "tool:shared", "tool:members", "tool:shared",
      "tool:pins", "tool:pins", "context-toggle", "context-toggle"] },
  { name: "voice-stage", route: `/spaces/${space("tokyo")}/channels/${channel("tokyo", "lounge")}`,
    toggles: ["context-toggle", "context-toggle"] },
  { name: "direct", route: `/messages/classic/${account("elif")}`, ready: '[data-tool="pins"] button',
    toggles: ["tool:pins", "tool:pins", "tool:shared", "tool:shared", "context-toggle", "context-toggle"] },
  { name: "group", route: "group", toggles: ["context-toggle", "context-toggle"] },
];

async function serverReady() {
  try { return (await fetch(origin)).ok; } catch { return false; }
}

async function startServer() {
  const server = spawn(process.execPath, [vite, "--configLoader", "runner", "--mode", "preview", "--host",
    "127.0.0.1", "--port", String(port), "--strictPort"], { cwd: desktopDir, stdio: "ignore", windowsHide: true });
  const deadline = Date.now() + 30_000;
  while (!(await serverReady())) {
    if (server.exitCode !== null || Date.now() > deadline) throw new Error("preview server did not start");
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  return server;
}

/** Opens `route` in `look`; the group case creates a group and opens it. */
async function open(page, look, entry) {
  await page.goto(`${origin}/?look=${look}&route=${encodeURIComponent(entry.route === "group" ? "/messages" : entry.route)}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  if (entry.route === "group") {
    await page.evaluate(async () => {
      const preview = window.__HUB_PREVIEW__;
      const made = await preview.backend.invoke("scoped_create_group", { name: "Header probe", members: [] });
      preview.navigate(`/messages/groups/${made.group.groupId}`);
    });
  }
  await page.waitForSelector(`[data-scope="shell"][data-part="stage-header"] ${entry.ready ?? ":is(button, input)"}`,
    { state: "attached", timeout: 15_000 });
  await settle(page);
}

async function settle(page) {
  await page.waitForFunction(() => document.querySelector('[data-context-motion="busy"]') === null,
    undefined, { timeout: 5_000 }).catch(() => console.log("  (motion still busy after 5 s)"));
  await page.waitForTimeout(400);
}

/** The control a toggle presses, or null when the route has none. */
async function target(page, toggle) {
  if (toggle === "context-toggle") return page.$('[data-shell-part="context-toggle"]');
  return page.$(`[data-part="stage-header"] [data-tool="${toggle.slice(5)}"] button`);
}

/** Records the stage header's controls every frame from now until `stop()`. */
function record() {
  const stage = document.querySelector('[data-scope="shell"][data-part="stage"]');
  const header = document.querySelector('[data-scope="shell"][data-part="stage-header"]');
  const frames = [];
  let running = true;
  const sample = () => {
    const frame = stage.getBoundingClientRect();
    const controls = [...header.querySelectorAll("button, input")]
      .filter((node) => node.checkVisibility({ opacityProperty: true, visibilityProperty: true }) &&
        node.getBoundingClientRect().width > 0.5)
      .map((node) => {
        // What the control shows (its icon, a title's avatar), not its box: a control that holds
        // content of its own may stretch with the stage's frame while that content stays put.
        const shown = [...node.children].find((child) => child.getBoundingClientRect().width > 0.5) ?? node;
        const box = shown.getBoundingClientRect();
        const centre = box.left + box.width / 2;
        return {
          key: node.closest("[data-tool]")?.dataset.tool ?? node.getAttribute("aria-label") ??
            node.getAttribute("placeholder") ?? node.tagName,
          x: box.left,
          clipped: centre < frame.left || centre > frame.right,
        };
      });
    frames.push({ at: performance.now(), controls });
    if (running) requestAnimationFrame(sample);
  };
  sample();
  window.__headerToolFrames = { frames, stop: () => { running = false; } };
}

/** Every rule a recording of one toggle breaks, as readable lines. */
function judge(frames) {
  const problems = [];
  const setOf = (frame) => frame.controls.map((control) => control.key).sort().join(",");
  const startSet = setOf(frames[0]);
  const endSet = setOf(frames.at(-1));
  let changes = 0;
  for (let index = 1; index < frames.length; index += 1) {
    const set = setOf(frames[index]);
    if (set !== setOf(frames[index - 1])) changes += 1;
    if (set !== startSet && set !== endSet) problems.push(`frame ${index}: controls [${set}]`);
    for (const control of frames[index].controls) {
      if (control.clipped) problems.push(`frame ${index}: ${control.key} outside the stage's frame`);
    }
  }
  if (changes > 1) problems.push(`the control set changed ${changes} times (${startSet} -> ${endSet})`);
  const first = new Map(frames[0].controls.map((control) => [control.key, control.x]));
  const last = new Map(frames.at(-1).controls.map((control) => [control.key, control.x]));
  for (const [key, from] of first) {
    const to = last.get(key);
    if (to === undefined) continue;
    const low = Math.min(from, to) - TOLERANCE_PX;
    const high = Math.max(from, to) + TOLERANCE_PX;
    let previous = from;
    for (let index = 1; index < frames.length; index += 1) {
      const x = frames[index].controls.find((control) => control.key === key)?.x;
      if (x === undefined) continue;
      if (x < low || x > high) problems.push(`frame ${index}: ${key} at ${Math.round(x)} outside ${Math.round(from)}..${Math.round(to)}`);
      else if ((to - from) * (x - previous) < -TOLERANCE_PX * Math.abs(to - from)) {
        problems.push(`frame ${index}: ${key} moved back (${Math.round(previous)} -> ${Math.round(x)})`);
      }
      previous = x;
    }
  }
  return [...new Set(problems)];
}

const server = await startServer();
let browser;
let failures = 0;
try {
  browser = await chromium.launch({ channel: "msedge", headless: true });
  for (const look of looks) {
    for (const entry of CASES) {
      const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
      try {
        await open(page, look, entry);
        for (const [index, toggle] of entry.toggles.entries()) {
          const control = await target(page, toggle);
          if (control === null) {
            console.log(`${look} ${entry.name} #${index} ${toggle}: no such control, skipped`);
            continue;
          }
          await page.evaluate(record);
          await control.click();
          await page.waitForTimeout(RECORD_MS);
          const frames = await page.evaluate(() => {
            window.__headerToolFrames.stop();
            return window.__headerToolFrames.frames;
          });
          const problems = judge(frames);
          const label = `${look} ${entry.name} #${index} ${toggle} (${frames.length} frames)`;
          if (problems.length === 0) console.log(`ok   ${label}`);
          else {
            failures += 1;
            console.log(`FAIL ${label}\n  ${problems.slice(0, 8).join("\n  ")}`);
          }
          await settle(page);
        }
      } catch (error) {
        failures += 1;
        console.log(`FAIL ${look} ${entry.name}: ${String(error).split("\n")[0]}`);
      } finally {
        await page.close();
      }
    }
  }
} finally {
  await browser?.close();
  spawn("taskkill", ["/T", "/F", "/PID", String(server.pid)], { stdio: "ignore", windowsHide: true });
}
console.log(failures === 0 ? "header tools stable" : `${failures} toggle(s) broke the header's tools`);
process.exitCode = failures === 0 ? 0 : 1;
