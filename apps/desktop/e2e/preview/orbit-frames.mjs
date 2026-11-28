// Measures the Devices network map's frame interval for every look in the preview, with
// performance.now() timestamps around animation frames. Reuses a running preview server
// (`npm run dev:preview -- --port <n>`) and Edge headless.
//
//   node e2e/preview/orbit-frames.mjs --port 1427 [--frames 90] [--out dir]

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

const here = path.dirname(fileURLToPath(import.meta.url));
const LOOKS = ["relay-dark", "terminal-dark", "night-dark", "lens-light", "lens-dark",
  "sky-light", "sky-dark", "horizon-dark", "pixel-light", "pixel-dark"];

function argument(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  if (index < 0) return fallback;
  const value = process.argv[index + 1];
  if (value === undefined) throw new Error(`--${name} needs a value`);
  return value;
}

const port = argument("port", "1427");
const frames = Number(argument("frames", "90"));
const out = path.resolve(here, "out", argument("out", "orbit-galaxies"));
const viewport = argument("viewport", "1440x900").split("x").map(Number);

const browser = await chromium.launch({ channel: "msedge", headless: true });
const context = await browser.newContext({ viewport: { width: viewport[0], height: viewport[1] } });
const page = await context.newPage();
page.on("pageerror", (error) => console.error("page error:", error.message));
// Time every animation-frame callback as well as the interval between them, so a fast
// uncapped headless tick still reports the work each look actually submits.
await page.addInitScript(() => {
  const native = window.requestAnimationFrame.bind(window);
  window.__orbitFrameWork = [];
  window.requestAnimationFrame = (callback) => native((now) => {
    const start = performance.now();
    callback(now);
    window.__orbitFrameWork.push(performance.now() - start);
    if (window.__orbitFrameWork.length > 400) window.__orbitFrameWork.shift();
  });
});
await page.goto(`http://127.0.0.1:${port}/?scenario=default&route=/devices&look=relay-dark`,
  { waitUntil: "domcontentloaded" });
await page.waitForFunction(() => window.__HUB_PREVIEW__ !== undefined, null, { timeout: 15_000 });

const rows = [];
for (const look of LOOKS) {
  await page.evaluate((value) => window.__HUB_PREVIEW__.setLook(value), look);
  await page.waitForFunction((value) => {
    const host = document.querySelector(".network-orbit");
    return host?.dataset.orbitRenderer !== undefined && host.closest(".devices-network-stage")
      ?.dataset.orbitStyle !== undefined && window.__HUB_PREVIEW__ !== undefined &&
      document.documentElement.classList.contains(`hub-look-${value}`);
  }, look, { timeout: 15_000 });
  await page.waitForTimeout(1400);
  const renderer = await page.evaluate(() => document.querySelector(".network-orbit")?.dataset.orbitRenderer ?? "none");
  await page.evaluate(() => { window.__orbitFrameWork = []; });
  const samples = await page.evaluate((count) => new Promise((resolve) => {
    const intervals = [];
    let previous;
    const tick = (now) => {
      if (previous !== undefined) intervals.push(now - previous);
      previous = now;
      if (intervals.length >= count) resolve(intervals);
      else requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  }), frames);
  const work = await page.evaluate((count) => window.__orbitFrameWork.slice(-count), frames);
  const sorted = [...samples].sort((a, b) => a - b);
  const sortedWork = [...work].sort((a, b) => a - b);
  const mean = samples.reduce((sum, value) => sum + value, 0) / samples.length;
  const workMean = work.reduce((sum, value) => sum + value, 0) / Math.max(1, work.length);
  const percentile = (list, value) => list[Math.min(list.length - 1, Math.floor(list.length * value))] ?? 0;
  rows.push({ look, renderer, frames: samples.length, intervalMeanMs: Number(mean.toFixed(2)),
    intervalP95Ms: Number(percentile(sorted, 0.95).toFixed(2)),
    intervalMaxMs: Number(sorted[sorted.length - 1].toFixed(2)),
    workMeanMs: Number(workMean.toFixed(2)), workP95Ms: Number(percentile(sortedWork, 0.95).toFixed(2)) });
  console.log(`${look.padEnd(14)} ${renderer.padEnd(7)} interval ${mean.toFixed(2)} ms  ` +
    `p95 ${percentile(sorted, 0.95).toFixed(2)}  work ${workMean.toFixed(2)} ms  ` +
    `work p95 ${percentile(sortedWork, 0.95).toFixed(2)}`);
}

await mkdir(out, { recursive: true });
await writeFile(path.join(out, "frames.json"), `${JSON.stringify({ viewport, rows }, null, 2)}\n`);
console.log(`wrote ${path.join(out, "frames.json")}`);
await browser.close();
