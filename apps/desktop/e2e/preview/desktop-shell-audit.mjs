// Run from apps/desktop against an already running local mocked preview.
// node e2e/preview/desktop-shell-audit.mjs [output-name] [all|look-list] [port]
import { chromium } from "playwright-core";
import { mkdir, readFile, writeFile } from "node:fs/promises";

if (process.argv.includes("--help")) {
  console.log("Usage: node e2e/preview/desktop-shell-audit.mjs [output-name] [all|look-list] [port=1430]");
  process.exit(0);
}
const port = Number(process.argv[4] ?? 1430);
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error("Invalid local preview port");
const previewUrl = `http://127.0.0.1:${port}/`;
const root = `e2e/preview/out/${process.argv[2] ?? "desktop-shell-audit"}`;
const supportedLooks = ["sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark", "pixel-light", "pixel-dark", "relay-dark"];
const looks = process.argv[3] && process.argv[3] !== "all" ? process.argv[3].split(",") : supportedLooks;
for (const look of looks) if (!supportedLooks.includes(look)) throw new Error(`Unknown look: ${look}`);
const configuration = JSON.parse(await readFile("src-tauri/tauri.conf.json", "utf8"));
const { minWidth: minimumWidth, minHeight: minimumHeight } = configuration.app.windows.find(window => window.label === "main");
const maximumWidth = 1920;
const widthStep = 50;
const widths = [...new Set([
  ...Array.from({ length: Math.floor((maximumWidth - minimumWidth) / widthStep) + 1 }, (_, i) => minimumWidth + i * widthStep),
  1100, 1280, 1440, maximumWidth,
])].sort((a, b) => a - b);
await mkdir(root, { recursive: true });
await writeFile(`${root}/configuration.json`, JSON.stringify({ minimumWidth, minimumHeight, maximumWidth, widthStep, widths, looks }, null, 2));

/** Ambient artwork can continue; moving control boxes must settle after resize. */
async function waitForHeaderLayout(page) {
  await page.evaluate(() => new Promise(resolve => {
    let previous = "", stable = 0, frames = 0;
    const tick = () => {
      const state = [...document.querySelectorAll('header[data-region="banner"] button,[data-region="switcher"] button')]
        .filter(node => !node.closest("[inert],[data-far]") && node.checkVisibility({ opacityProperty: true, visibilityProperty: true }))
        .map(node => {
          const box = node.getBoundingClientRect();
          return [box.x, box.y, box.width, box.height].map(value => value.toFixed(1)).join(",");
        }).join("|");
      stable = state === previous ? stable + 1 : 0;
      previous = state;
      if (stable >= 4 || ++frames > 100) resolve();
      else requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  }));
}

/** This function runs in the page; its helpers deliberately have no Node closure. */
function collectHeaderLayout() {
  const header = document.querySelector('header[data-region="banner"]');
  const switcher = document.querySelector('[data-region="switcher"]');
  if (!header) throw new Error("Preview has no desktop header");
  const all = [...document.querySelectorAll(
    'header[data-region="banner"] button,header[data-region="banner"] a[href],header[data-region="banner"] [data-scope="voice-chip"][data-part="root"],header[data-region="banner"] [data-scope="dm-call-chip"][data-part="root"]',
  ), ...(switcher ? [...switcher.querySelectorAll("button,a[href]")]
    .filter(node => node.getBoundingClientRect().top < header.getBoundingClientRect().bottom) : [])];
  const nodes = [...new Set(all)].filter(node => !node.closest("[inert],[data-far]") &&
    node.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && node.getBoundingClientRect().width > 2);
  const boxes = nodes.map(node => {
    const box = node.getBoundingClientRect();
    let left = box.left, right = box.right, top = box.top, bottom = box.bottom;
    for (let parent = node.parentElement; parent; parent = parent.parentElement) {
      const css = getComputedStyle(parent), bounds = parent.getBoundingClientRect();
      if (["hidden", "clip", "auto", "scroll"].includes(css.overflowX)) {
        left = Math.max(left, bounds.left); right = Math.min(right, bounds.right);
      }
      if (["hidden", "clip", "auto", "scroll"].includes(css.overflowY)) {
        top = Math.max(top, bounds.top); bottom = Math.min(bottom, bounds.bottom);
      }
    }
    return { node, name: node.getAttribute("aria-label") || node.textContent.trim(),
      left, right, top, bottom, rawLeft: box.left, rawRight: box.right };
  });
  const issues = [];
  for (let i = 0; i < boxes.length; i++) {
    const a = boxes[i];
    if (!a.node.closest("[data-scroller]") && (a.rawLeft < -.5 || a.rawRight > innerWidth + .5)) {
      issues.push({ kind: "outside", control: a.name });
    }
    for (let j = i + 1; j < boxes.length; j++) {
      const b = boxes[j];
      if (a.node.contains(b.node) || b.node.contains(a.node)) continue;
      const dx = Math.min(a.right, b.right) - Math.max(a.left, b.left);
      const dy = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
      if (dx > 1 && dy > 1) issues.push({ kind: "overlap", a: a.name, b: b.name, dx, dy });
    }
  }
  const labels = [...(switcher?.querySelectorAll('[data-part="label"], [data-part="name"]') ?? [])]
    .filter(node => !node.closest('[inert],[data-far],[data-orientation="vertical"]') && node.checkVisibility({ opacityProperty: true, visibilityProperty: true }));
  for (const label of labels) {
    const box = label.getBoundingClientRect();
    const scroller = label.closest("[data-scroller]")?.getBoundingClientRect();
    const cutsItself = label.clientWidth > 1 && getComputedStyle(label).overflowX !== "visible" && label.scrollWidth > label.clientWidth + 1;
    const cutsAtEdge = scroller && box.right > scroller.left && box.left < scroller.right &&
      (box.left < scroller.left - 1 || box.right > scroller.right + 1);
    if (cutsItself || cutsAtEdge) issues.push({ kind: "cut-label", text: label.textContent.trim() });
  }
  const stage = document.querySelector('[data-scope="shell"][data-part="stage"]');
  return {
    issues,
    voicePill: !!header.querySelector('[data-scope="voice-chip"]'),
    presentation: switcher?.getAttribute("data-presentation"),
    headerBottom: header.getBoundingClientRect().bottom,
    stageTop: stage.getBoundingClientRect().top,
    gutter: getComputedStyle(stage).getPropertyValue("--hub-shell-gutter").trim(),
  };
}

const results = [], jobs = [...looks];
async function worker() {
  const browser = await chromium.launch({ executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", headless: true });
  try {
    for (;;) {
      const look = jobs.shift();
      if (!look) break;
      for (const locale of ["en", "tr"]) for (const zoom of [1, 1.5]) {
        const context = await browser.newContext({ viewport: { width: minimumWidth, height: 900 } });
        // The audit never contacts a remote source or starts a preview service.
        await context.route("**/*", route => route.request().url().startsWith(previewUrl) ? route.continue() : route.abort());
        try {
          const page = await context.newPage();
          await page.goto(previewUrl + "?" + new URLSearchParams({ scenario: "workspaces-three", route: "/workspaces", look, locale, chatMode: "spaces" }));
          await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
          await page.evaluate(() => window.__HUB_PREVIEW__.ready);
          await page.evaluate(value => { document.documentElement.style.zoom = String(value); }, zoom);
          await page.waitForTimeout(700);
          await page.evaluate(() => document.fonts.ready);
          for (const height of [900, minimumHeight]) for (const width of widths) {
            await page.setViewportSize({ width, height });
            await page.waitForTimeout(180);
            await waitForHeaderLayout(page);
            results.push({ look, locale, zoom, width, height, ...await page.evaluate(collectHeaderLayout) });
          }
        } finally { await context.close(); }
      }
      console.log("measured", look);
      await writeFile(`${root}/results.json`, JSON.stringify(results, null, 2));
    }
  } finally { await browser.close(); }
}
const workers = await Promise.allSettled(Array.from({ length: Math.min(3, looks.length) }, worker));
await writeFile(`${root}/results.json`, JSON.stringify(results, null, 2));
const summary = looks.map(look => {
  const cases = results.filter(result => result.look === look);
  return {
    look, cases: cases.length,
    overlapCases: cases.filter(result => result.issues.some(issue => issue.kind === "overlap")).length,
    outsideCases: cases.filter(result => result.issues.some(issue => issue.kind === "outside")).length,
    cutLabelCases: cases.filter(result => result.issues.some(issue => issue.kind === "cut-label")).length,
    voicePillCases: cases.filter(result => result.voicePill).length,
  };
});
await writeFile(`${root}/summary.json`, JSON.stringify(summary, null, 2));
console.log(JSON.stringify(summary));
const failures = workers.filter(result => result.status === "rejected");
for (const failure of failures) console.error(failure.reason);
if (failures.length || results.some(result => result.issues.length) || results.length !== looks.length * widths.length * 8) process.exitCode = 1;
