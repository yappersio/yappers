// Chat timeline scroll cost (decision 2026-12-06: a busy Space channel stutters while scrolling).
// Opens the crowd Space's 600-message `#general` in the preview (dev server, or a preview-mode
// production build served by `vite preview`), loads a given number of history pages, then wheels
// up through the history and back down while it reads the main thread's own time (CDP
// Performance), a devtools timeline trace (paint, raster, composite, layout, style), long tasks,
// rAF frame intervals and the DOM it holds (nodes, mounted timeline items).
//
//   node e2e/perf/timeline-scroll.mjs --port 1447 --out timeline/before [--looks sky-dark,night-dark]
//     [--pages 2,6] [--viewport 1440x900]
//
// Writes e2e/perf/out/<--out>/report.json and report.txt.

import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { previewIds } from "../preview/index.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const arg = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(arg("--port", "1447"));
const out = path.resolve(here, "out", arg("--out", "timeline/run"));
const looks = arg("--looks", "sky-dark").split(",");
const pageCounts = arg("--pages", "1,3,6").split(",").map(Number);
const [width, height] = arg("--viewport", "1440x900").split("x").map(Number);
const DROPPED_FRAME_MS = 25;
const route = `/spaces/${previewIds.space("crowd-large-space")}/channels/${previewIds.channel("crowd-large-space", "general")}`;
const VIEWPORT = ".hub-scope-timeline.hub-part-viewport";

const TRACE_EVENTS = {
  Paint: "paint",
  RasterTask: "raster",
  "Layerize": "layerize",
  "UpdateLayer": "updateLayer",
  CompositeLayers: "composite",
  Layout: "layout",
  UpdateLayoutTree: "style",
  "PrePaint": "prePaint",
  FunctionCall: "script",
  EventDispatch: "events",
};

async function open(browser, look) {
  const context = await browser.newContext({ viewport: { width, height }, locale: "en-US", colorScheme: "dark" });
  const page = await context.newPage();
  page.setDefaultTimeout(30_000);
  const client = await context.newCDPSession(page);
  await client.send("Performance.enable");
  const query = new URLSearchParams({ scenario: "spaces-members-500-timeline", run: "none", look, locale: "en", quality: "full", route });
  await page.goto(`http://127.0.0.1:${port}/?${query}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.locator(`${VIEWPORT}:visible`).first().waitFor({ state: "visible" });
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.waitForTimeout(1_500);
  return { context, page, client };
}

/** Loads history pages (wheeling up as a reader does) until `pages` pages are held, or the channel's start shows. */
async function loadPages(page, pages) {
  const count = () => page.evaluate(() => Number(document.querySelector('[data-scope="timeline"][data-part="root"]')?.dataset.messageCount ?? 0));
  await page.locator(`${VIEWPORT}:visible`).first().hover();
  for (let guard = 0; guard < 400 && (await count()) < pages * 50; guard += 1) {
    if (await page.locator('[data-scope="timeline"][data-part="head"]').count() > 0) break;
    await page.mouse.wheel(0, -4_000);
    await page.waitForTimeout(60);
  }
  // Back to the newest message, as a reader who opens the channel.
  for (let guard = 0; guard < 200; guard += 1) {
    const left = await page.evaluate((selector) => {
      const viewport = document.querySelector(selector);
      return viewport.scrollHeight - viewport.clientHeight - viewport.scrollTop;
    }, VIEWPORT);
    if (left < 2) break;
    await page.mouse.wheel(0, 6_000);
    await page.waitForTimeout(60);
  }
  await page.waitForTimeout(800);
}

async function cdpMetrics(client) {
  const { metrics } = await client.send("Performance.getMetrics");
  return Object.fromEntries(metrics.map((metric) => [metric.name, metric.value]));
}

async function domFacts(page) {
  return page.evaluate(() => {
    const root = document.querySelector('[data-scope="timeline"][data-part="root"]');
    return {
      messages: Number(root?.dataset.messageCount ?? 0),
      windowed: root?.dataset.windowed !== undefined,
      items: root?.querySelectorAll('[data-scope="timeline"][data-part="item"]').length ?? 0,
      timelineNodes: root?.querySelectorAll("*").length ?? 0,
      documentNodes: document.querySelectorAll("*").length,
    };
  });
}

/** Collects a devtools timeline trace while `action` runs; sums the main costs by kind. */
async function traced(client, action) {
  const events = [];
  const collect = (data) => events.push(...data.value);
  client.on("Tracing.dataCollected", collect);
  await client.send("Tracing.start", {
    categories: "devtools.timeline,disabled-by-default-devtools.timeline,blink,cc,gpu,viz",
    transferMode: "ReportEvents",
  });
  await action();
  const done = new Promise((resolve) => client.once("Tracing.tracingComplete", resolve));
  await client.send("Tracing.end");
  await done;
  client.off("Tracing.dataCollected", collect);
  const sums = Object.fromEntries(Object.values(TRACE_EVENTS).map((name) => [name, 0]));
  for (const event of events) {
    const kind = TRACE_EVENTS[event.name];
    if (kind === undefined || event.ph !== "X" || typeof event.dur !== "number") continue;
    sums[kind] += event.dur / 1000;
  }
  return Object.fromEntries(Object.entries(sums).map(([key, ms]) => [key, Math.round(ms)]));
}

async function measureScroll(page, client) {
  const viewport = page.locator(`${VIEWPORT}:visible`).first();
  await viewport.hover();
  await page.evaluate(() => {
    window.__HUB_REACT_PROFILE__?.reset();
    const held = { longTasks: [], frames: [], last: null, active: true };
    window.__SCROLL_RUN__ = held;
    held.observer = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) held.longTasks.push(entry.duration);
    });
    held.observer.observe({ type: "longtask" });
    const frame = (now) => {
      if (!held.active) return;
      if (held.last !== null) held.frames.push(now - held.last);
      held.last = now;
      held.raf = requestAnimationFrame(frame);
    };
    held.raf = requestAnimationFrame(frame);
  });
  const before = await cdpMetrics(client);
  const started = Date.now();
  let maxDom = { items: 0, timelineNodes: 0 };
  const trace = await traced(client, async () => {
    // A reader's wheel: 40 notches up, then 40 down, about 60 a second.
    for (const delta of [...Array(40).fill(-240), ...Array(40).fill(240)]) {
      await page.mouse.wheel(0, delta);
      await page.waitForTimeout(16);
    }
    const facts = await domFacts(page);
    maxDom = { items: facts.items, timelineNodes: facts.timelineNodes };
    await page.waitForTimeout(300);
  });
  const after = await cdpMetrics(client);
  const data = await page.evaluate(() => {
    const held = window.__SCROLL_RUN__;
    held.active = false;
    cancelAnimationFrame(held.raf);
    held.observer.disconnect();
    const scopes = window.__HUB_REACT_PROFILE__?.read().scopes ?? {};
    return {
      commits: Object.values(scopes).reduce((sum, scope) => sum + scope.commits, 0),
      renderMs: Object.values(scopes).reduce((sum, scope) => sum + scope.actualMs, 0),
      longTasks: held.longTasks,
      frames: held.frames,
    };
  });
  const delta = (key) => Math.round(((after[key] ?? 0) - (before[key] ?? 0)) * 1000);
  const frames = data.frames.filter((ms) => ms < 1_000).sort((a, b) => a - b);
  const percentile = (p) => Math.round(frames[Math.min(frames.length - 1, Math.floor(frames.length * p))] ?? 0);
  return {
    wallMs: Date.now() - started,
    taskMs: delta("TaskDuration"),
    scriptMs: delta("ScriptDuration"),
    layoutMs: delta("LayoutDuration"),
    styleMs: delta("RecalcStyleDuration"),
    layouts: Math.round((after.LayoutCount ?? 0) - (before.LayoutCount ?? 0)),
    styleRecalcs: Math.round((after.RecalcStyleCount ?? 0) - (before.RecalcStyleCount ?? 0)),
    trace,
    commits: data.commits,
    renderMs: Math.round(data.renderMs),
    longTasks: data.longTasks.length,
    longTaskMs: Math.round(data.longTasks.reduce((sum, ms) => sum + ms, 0)),
    frames: frames.length,
    droppedFrames: frames.filter((ms) => ms > DROPPED_FRAME_MS).length,
    frameP50: percentile(0.5),
    frameP95: percentile(0.95),
    frameMax: Math.round(frames[frames.length - 1] ?? 0),
    domDuringScroll: maxDom,
  };
}

await mkdir(out, { recursive: true });
const browser = await chromium.launch({
  executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  headless: true,
});
const rows = [];
try {
  for (const look of looks) {
    for (const pages of pageCounts) {
      const { context, page, client } = await open(browser, look);
      try {
        await loadPages(page, pages);
        const dom = await domFacts(page);
        // A warm-up pass, then the measured one.
        await measureScroll(page, client);
        const result = await measureScroll(page, client);
        const row = { look, pages, ...dom, ...result };
        rows.push(row);
        process.stdout.write(`${look} ${dom.messages} msgs${dom.windowed ? " (windowed)" : ""}: ` +
          `items ${dom.items}, nodes ${dom.timelineNodes}/${dom.documentNodes}; ` +
          `task ${row.taskMs} ms, script ${row.scriptMs}, layout ${row.layoutMs} (${row.layouts}), ` +
          `style ${row.styleMs} (${row.styleRecalcs}); trace ${JSON.stringify(row.trace)}; commits ${row.commits} ` +
          `(${row.renderMs} ms); long tasks ${row.longTasks} (${row.longTaskMs} ms); ` +
          `frames p50 ${row.frameP50} p95 ${row.frameP95} max ${row.frameMax}, dropped ${row.droppedFrames}/${row.frames}\n`);
      } finally {
        await context.close();
      }
    }
  }
} finally {
  await browser.close();
}
await writeFile(path.join(out, "report.json"), `${JSON.stringify({ port, width, height, rows }, null, 2)}\n`);
await writeFile(path.join(out, "report.txt"), rows.map((row) => JSON.stringify(row)).join("\n") + "\n");
