// The webview's own CPU in the key flows (UI polish pass, 2026-10-22: "evaluate CPU from every
// angle"), on a DEV preview server: scrolling a 600-message channel, typing in the composer,
// switching channels and Spaces, opening Settings pages, the backdrop gallery and the voice
// panel. Each flow runs twice in a fresh page. The measured pass reads the main thread's own
// time (CDP Performance: task, script, layout, style), the root React Profiler's commits and
// render time, long tasks over 50 ms and rAF intervals (a frame longer than 25 ms counts as
// dropped). The counting pass installs a DevTools-style commit hook and counts which
// components rendered, so the measured pass carries none of its walking cost.
//
//   node e2e/perf/ui-cpu.mjs --port 5193 --out ui-cpu/after [--look sky-dark]
//     [--viewport 1440x900] [--flow scroll,type,...]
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
const port = Number(arg("--port", "5193"));
const out = path.resolve(here, "out", arg("--out", "ui-cpu/run"));
const look = arg("--look", "sky-dark");
const [width, height] = arg("--viewport", "1440x900").split("x").map(Number);
const DROPPED_FRAME_MS = 25;
const channel = (space, name) => `/spaces/${previewIds.space(space)}/channels/${previewIds.channel(space, name)}`;

/** Before React loads: counts the components each commit rendered (the counting pass only). */
function installRenderCounter() {
  const counts = new Map();
  const named = (fiber) => {
    const type = fiber.type;
    if (type === null || type === undefined) return null;
    if (typeof type === "function") return type.displayName || type.name || null;
    if (typeof type === "object") {
      const inner = type.render ?? type.type;
      return type.displayName || inner?.displayName || inner?.name || null;
    }
    return null;
  };
  // Only children this commit created again are visited: a subtree React bailed out of keeps its
  // old fibers (`child === alternate.child`), whose flags still say what they did back then.
  const visit = (fiber) => {
    for (let node = fiber; node !== null; node = node.sibling) {
      // Function, class, forwardRef, memo and simple memo components that did work this commit.
      if ([0, 1, 11, 14, 15].includes(node.tag) && (node.alternate === null || (node.flags & 1) !== 0)) {
        const name = named(node);
        if (name !== null) counts.set(name, (counts.get(name) ?? 0) + 1);
      }
      if (node.child !== null && (node.alternate === null || node.child !== node.alternate.child)) visit(node.child);
    }
  };
  window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    renderers: new Map(),
    inject(renderer) {
      this.renderers.set(1, renderer);
      return 1;
    },
    checkDCE() {},
    onScheduleFiberRoot() {},
    onCommitFiberRoot(_id, root) {
      if (window.__UI_CPU_COUNTING__) visit(root.current.child);
    },
    onCommitFiberUnmount() {},
    onPostCommitFiberRoot() {},
  };
  window.__UI_CPU_COUNTS__ = {
    reset() {
      counts.clear();
    },
    read() {
      return [...counts].sort((a, b) => b[1] - a[1]);
    },
  };
}

async function open(browser, query, counting) {
  const context = await browser.newContext({ viewport: { width, height }, locale: "en-US", colorScheme: "dark" });
  const page = await context.newPage();
  page.setDefaultTimeout(20_000);
  if (counting) await page.addInitScript(installRenderCounter);
  const client = await context.newCDPSession(page);
  await client.send("Performance.enable");
  await page.goto(`http://127.0.0.1:${port}/?${new URLSearchParams({ look, locale: "en", quality: "full", ...query })}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready && window.__HUB_REACT_PROFILE__);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.waitForTimeout(2_000);
  return { context, page, client };
}

async function cdpMetrics(client) {
  const { metrics } = await client.send("Performance.getMetrics");
  return Object.fromEntries(metrics.map((metric) => [metric.name, metric.value]));
}

async function measure(page, client, counting, action) {
  await page.evaluate((count) => {
    window.__HUB_REACT_PROFILE__.reset();
    window.__UI_CPU_COUNTS__?.reset();
    window.__UI_CPU_COUNTING__ = count;
    const held = { longTasks: [], frames: [], last: null, active: true };
    window.__UI_CPU_RUN__ = held;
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
  }, counting);
  const before = await cdpMetrics(client);
  const started = Date.now();
  await action();
  await page.waitForTimeout(300);
  const after = await cdpMetrics(client);
  const data = await page.evaluate(() => {
    const held = window.__UI_CPU_RUN__;
    held.active = false;
    cancelAnimationFrame(held.raf);
    held.observer.disconnect();
    window.__UI_CPU_COUNTING__ = false;
    const scopes = window.__HUB_REACT_PROFILE__.read().scopes;
    const commits = Object.values(scopes).reduce((sum, scope) => sum + scope.commits, 0);
    const renderMs = Object.values(scopes).reduce((sum, scope) => sum + scope.actualMs, 0);
    const maxCommitMs = Math.max(0, ...Object.values(scopes).map((scope) => scope.maxActualMs));
    return {
      commits,
      renderMs,
      maxCommitMs,
      longTasks: held.longTasks,
      frames: held.frames,
      components: window.__UI_CPU_COUNTS__?.read() ?? null,
    };
  });
  const delta = (key) => Math.round(((after[key] ?? 0) - (before[key] ?? 0)) * 1000);
  const frames = data.frames.filter((ms) => ms < 1_000);
  return {
    wallMs: Date.now() - started,
    taskMs: delta("TaskDuration"),
    scriptMs: delta("ScriptDuration"),
    layoutMs: delta("LayoutDuration"),
    styleMs: delta("RecalcStyleDuration"),
    layouts: Math.round((after.LayoutCount ?? 0) - (before.LayoutCount ?? 0)),
    commits: data.commits,
    renderMs: Math.round(data.renderMs),
    maxCommitMs: Math.round(data.maxCommitMs),
    longTasks: data.longTasks.length,
    longTaskMs: Math.round(data.longTasks.reduce((sum, ms) => sum + ms, 0)),
    frames: frames.length,
    droppedFrames: frames.filter((ms) => ms > DROPPED_FRAME_MS).length,
    components: data.components,
  };
}

async function travel(page, route, title) {
  await page.evaluate((path) => window.__HUB_PREVIEW__.navigate(path), route);
  await page.locator('[data-scope="channel-header"][data-part="title"]:visible').filter({ hasText: title })
    .first().waitFor({ state: "visible" });
  await page.waitForTimeout(600);
}

async function settingsPage(page, section) {
  await page.evaluate((path) => window.__HUB_PREVIEW__.navigate(path), `/settings/${section}`);
  await page.locator(".settings-route h2:visible").first().waitFor({ state: "visible" });
  await page.waitForTimeout(500);
}

/** Each flow: the page it opens, what it does before measuring, and the measured action. */
const FLOWS = {
  scroll: {
    query: { scenario: "spaces-text-long", run: "none" },
    async setup(page) {
      await page.locator('.hub-scope-timeline.hub-part-viewport:visible').first().hover();
    },
    async action(page) {
      for (const delta of [...Array(12).fill(-700), ...Array(12).fill(700)]) {
        await page.mouse.wheel(0, delta);
        await page.waitForTimeout(90);
      }
    },
  },
  type: {
    query: { scenario: "spaces-text", run: "none" },
    async setup(page) {
      const input = page.locator('.hub-scope-space-composer textarea:visible, [data-scope="composer"] textarea:visible').first();
      await input.focus();
    },
    async action(page) {
      await page.keyboard.type("A bounded typing workload checks every keystroke without sending.", { delay: 35 });
    },
  },
  switch: {
    query: { scenario: "default", route: channel("tokyo", "general"), run: "none" },
    async setup() {},
    async action(page) {
      for (let round = 0; round < 2; round += 1) {
        await travel(page, channel("tokyo", "trip-planning"), "trip-planning");
        await travel(page, channel("istanbul", "genel"), "genel");
        await travel(page, channel("hub-dev", "dev"), "dev");
        await travel(page, channel("tokyo", "general"), "general");
      }
    },
  },
  settings: {
    query: { scenario: "default", route: "/settings/general", run: "none" },
    async setup() {},
    async action(page) {
      for (const section of ["appearance", "privacy", "notifications", "voice", "network", "devices", "about", "profile"]) {
        await settingsPage(page, section);
      }
    },
  },
  gallery: {
    query: { scenario: "default", route: "/settings/appearance", run: "none" },
    async setup(page) {
      await page.locator('[data-scope="backdrop-picker"], .hub-scope-backdrop-picker').first().scrollIntoViewIfNeeded()
        .catch(() => undefined);
      await page.locator(".settings-route").first().hover();
    },
    async action(page) {
      for (const delta of [...Array(14).fill(600), ...Array(14).fill(-600)]) {
        await page.mouse.wheel(0, delta);
        await page.waitForTimeout(90);
      }
    },
  },
  voice: {
    query: { scenario: "voice-connected", run: "none" },
    async setup() {},
    async action(page) {
      // The panel as it sits: speaking indicators move every 650 ms.
      await page.waitForTimeout(5_000);
    },
  },
};

const wanted = (arg("--flow", Object.keys(FLOWS).join(","))).split(",");
await mkdir(out, { recursive: true });
const browser = await chromium.launch({
  executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  headless: true,
});
const rows = {};
try {
  for (const name of wanted) {
    const flow = FLOWS[name];
    const row = {};
    for (const counting of [false, true]) {
      const { context, page, client } = await open(browser, flow.query, counting);
      try {
        await flow.setup(page);
        await page.waitForTimeout(800);
        const result = await measure(page, client, counting, () => flow.action(page));
        if (counting) row.components = result.components.slice(0, 20);
        else Object.assign(row, { ...result, components: undefined });
      } finally {
        await context.close();
      }
    }
    rows[name] = row;
    process.stdout.write(`${name}: task ${row.taskMs} ms, script ${row.scriptMs} ms, layout ${row.layoutMs} ms, ` +
      `style ${row.styleMs} ms, commits ${row.commits} (${row.renderMs} ms, max ${row.maxCommitMs}), ` +
      `long tasks ${row.longTasks} (${row.longTaskMs} ms), dropped ${row.droppedFrames}/${row.frames}\n`);
  }
} finally {
  await browser.close();
}
await writeFile(path.join(out, "report.json"), `${JSON.stringify({ port, look, width, height, rows }, null, 2)}\n`);
const lines = Object.entries(rows).map(([name, row]) => [
  `## ${name}`,
  `task ${row.taskMs} ms, script ${row.scriptMs} ms, layout ${row.layoutMs} ms (${row.layouts}), style ${row.styleMs} ms`,
  `commits ${row.commits}, render ${row.renderMs} ms, max commit ${row.maxCommitMs} ms`,
  `long tasks ${row.longTasks} (${row.longTaskMs} ms), dropped frames ${row.droppedFrames} of ${row.frames}`,
  `renders: ${row.components.map(([component, count]) => `${component} ${count}`).join(", ")}`,
  "",
].join("\n"));
await writeFile(path.join(out, "report.txt"), lines.join("\n"));
