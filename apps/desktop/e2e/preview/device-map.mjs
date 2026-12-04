// Captures the Devices network map in every look, on the WebGPU path and on the forced three.js
// fallback (navigator.gpu removed before load), at 1x and 2x. Reuses a running preview server
// (`npm run dev:preview -- --port <n>`) and Edge headless. Reduced motion pins the scene clock,
// so two runs of one build give the same frames.
//
//   node e2e/preview/device-map.mjs --port 1489 [--out device-map/after] [--looks a,b] [--paths webgpu,fallback]

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

const here = path.dirname(fileURLToPath(import.meta.url));
const ALL_LOOKS = ["sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark",
  "pixel-light", "pixel-dark", "relay-dark", "terminal-dark"];

function argument(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  if (index < 0) return fallback;
  const value = process.argv[index + 1];
  if (value === undefined) throw new Error(`--${name} needs a value`);
  return value;
}

const port = argument("port", "1489");
const out = path.resolve(here, "out", argument("out", "device-map/latest"));
const looks = argument("looks", ALL_LOOKS.join(",")).split(",");
const paths = argument("paths", "webgpu,fallback").split(",");
const scales = argument("dpr", "1,2").split(",").map(Number);
const viewport = argument("viewport", "1280x860").split("x").map(Number);

const browser = await chromium.launch({ channel: "msedge", headless: true,
  args: ["--enable-unsafe-webgpu", "--ignore-gpu-blocklist"] });
const rows = [];
await mkdir(out, { recursive: true });
for (const renderPath of paths) {
  for (const dpr of scales) {
    const context = await browser.newContext({ viewport: { width: viewport[0], height: viewport[1] },
      deviceScaleFactor: dpr, reducedMotion: "reduce" });
    if (renderPath === "fallback") {
      await context.addInitScript(() => {
        Object.defineProperty(Navigator.prototype, "gpu", { configurable: true, get: () => undefined });
      });
    }
    const page = await context.newPage();
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (message) => { if (message.type() === "error" || message.type() === "warning") errors.push(message.text()); });
    for (const look of looks) {
      await page.goto(`http://127.0.0.1:${port}/?scenario=default&route=/devices&look=${look}`,
        { waitUntil: "domcontentloaded", timeout: 180_000 });
      await page.waitForFunction((value) => {
        const host = document.querySelector(".network-orbit");
        return host?.dataset.orbitRenderer !== undefined &&
          document.documentElement.classList.contains(`hub-look-${value}`);
      }, look, { timeout: 120_000 });
      await page.waitForTimeout(2600);
      const renderer = await page.evaluate(() => document.querySelector(".network-orbit")?.dataset.orbitRenderer ?? "none");
      const stage = page.locator(".devices-network-stage").first();
      const file = path.join(out, `${look}-${renderPath}-${dpr}x.png`);
      await stage.screenshot({ path: file });
      rows.push({ look, path: renderPath, dpr, renderer, file: path.relative(out, file), errors: [...errors] });
      errors.length = 0;
      console.log(`${look.padEnd(14)} ${renderPath.padEnd(9)} ${dpr}x renderer=${renderer}`);
    }
    await context.close();
  }
}
await writeFile(path.join(out, "index.json"), `${JSON.stringify({ viewport, rows }, null, 2)}\n`);
console.log(`wrote ${out}`);
await browser.close();
