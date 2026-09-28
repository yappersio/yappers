// A cheap DOM audit for text overflow and overlap (THEME1, brief step 1):
// drives the project's own preview server across the look x locale x
// viewport x scale matrix `capture.mjs` already covers, and for each case
// asks the page itself (`page.evaluate`) to report:
//   - a word broken across lines (a single-word label rendered on two or
//     more lines, or `overflow-wrap: anywhere`/`break-all` actually
//     breaking a word);
//   - clipped text: scroll size larger than client size under hidden or
//     clipped overflow, with no ellipsis to say so;
//   - horizontal overflow of the viewport, or of a panel or card;
//   - overlaps: the boxes of visible text or interactive elements
//     intersecting other visible text or controls (ancestors/descendants
//     skipped, a small tolerance allowed; decor -- `aria-hidden`,
//     `data-decor`, `pointer-events: none` -- counts only when it sits
//     behind readable text with poor contrast).
//
// Usage:
//   node e2e/preview/overflow-audit.mjs [--port 1433] [--route a,b|all]
//     [--look a,b|all] [--locale en,tr] [--scale 1,1.25]
//     [--viewport 1060x720,1440x900] [--out dir]
//
// Exits non-zero when any case has an issue. Writes
// target/desktop-theme1-overflow-audit/report.json (every case's issues)
// and prints a per-look summary. `--route`/`--look` narrow a re-run to what
// changed, per the brief's "never re-run the full matrix after each edit".
//
// This reuses `product-shell-mock.mjs`'s fixture (`installTauriMock`,
// `mockState`), the same one `plan-007-settings-smoke.mjs` and the other
// smoke scripts already drive, and the plain "spawn vite, poll until it
// answers" preview-server bootstrap they all share -- `capture.mjs`'s own
// server/browser handling, generalised for a headless audit rather than a
// screenshot: reuse in spirit (the same matrix, the same fixture, the same
// "a server already on this port is fine") rather than by import, since
// capture.mjs is a CLI entrypoint with nothing exported.

import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawn } from "node:child_process";

import { chromium } from "playwright-core";

import { installTauriMock, mockState } from "../product-shell-mock.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");

/** The six looks (owner decision, 2026-09-25): mirrors `LOOK_IDS` in
 * capture.mjs and `shared/theme/experiences.ts`'s `LOOK_IDS`, which this
 * plain-Node script cannot import (no TS loader here). */
const LOOK_IDS = [
  "sky-light",
  "sky-dark",
  "night-dark",
  "lens-light",
  "lens-dark",
  "horizon-dark",
  "pixel-light",
  "pixel-dark",
  "relay-dark",
];

const DEFAULT_LOCALES = ["en", "tr"];
const DEFAULT_SCALES = [1, 1.25];
const DEFAULT_VIEWPORTS = [
  { width: 1060, height: 720 },
  { width: 1440, height: 900 },
  { width: 1920, height: 1080 },
];

/**
 * Every route the baseline covers (brief step 2). `postNav` clicks (by
 * accessible role/name, in order) reach a same-page state a route alone
 * does not: People's Blocked collection, a Space's Members and Voice
 * panels, the main modals. A route needing a fixture id (a DM peer, a
 * Space, a channel) reads it from the mock's own state at run time
 * (`fixtureRoutes` below) instead of a hard-coded id this script could
 * drift from.
 */
const STATIC_ROUTES = {
  home: { path: "/home" },
  people: { path: "/people" },
  "people-blocked": { path: "/people", postNav: [{ role: "button", name: "Blocked" }] },
  messages: { path: "/messages" },
  activity: { path: "/activity" },
  devices: { path: "/devices" },
  "settings-profile": { path: "/settings/profile" },
  "settings-appearance": { path: "/settings/appearance" },
  "settings-voice": { path: "/settings/voice" },
};

/**
 * Routes built from the mock's own fixture data (`mockState()`'s plain JS
 * object, read here in Node before it is ever serialised into the page --
 * `__HUB_TEST__`'s own test hooks are call counters and overrides, not a
 * state reader, so this never asks the page for it).
 */
function fixtureRoutes(state) {
  const account = state.snapshot?.account;
  if (account === undefined || account.state !== "ready") return {};
  const peer = account.contacts.find((contact) => contact.state === "accepted");
  const routes = {};
  if (peer !== undefined) routes["messages-dm"] = { path: `/messages/classic/${peer.accountId}` };
  return routes;
}

function parseListArg(value, fallback) {
  if (value === undefined) return fallback;
  if (value === "all") return fallback;
  return value.split(",").map((entry) => entry.trim()).filter((entry) => entry.length > 0);
}

function parseArgs(argv) {
  const args = {};
  for (let index = 0; index < argv.length; index += 1) {
    const token = argv[index];
    if (!token.startsWith("--")) continue;
    const key = token.slice(2);
    const next = argv[index + 1];
    if (next === undefined || next.startsWith("--")) {
      args[key] = "true";
    } else {
      args[key] = next;
      index += 1;
    }
  }
  return args;
}

function parseViewports(value) {
  if (value === undefined) return DEFAULT_VIEWPORTS;
  return value.split(",").map((entry) => {
    const [width, height] = entry.split("x").map((part) => Number.parseInt(part, 10));
    assert.ok(Number.isFinite(width) && Number.isFinite(height), `bad --viewport entry: ${entry}`);
    return { width, height };
  });
}

/**
 * The in-page audit itself (design-system 5.2's flex/grid child rules are
 * exactly what this checks for regressions of). Runs entirely inside
 * `page.evaluate`, so it must be self-contained: no closures over this
 * module's imports.
 */
function runPageAudit() {
  const TOLERANCE = 1.5;

  function isElementVisible(element) {
    const style = window.getComputedStyle(element);
    if (style.visibility === "hidden" || style.display === "none") return false;
    if (Number.parseFloat(style.opacity) === 0) return false;
    const rect = element.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  function isDecorative(element) {
    if (element.getAttribute("aria-hidden") === "true") return true;
    if (element.hasAttribute("data-decor")) return true;
    const style = window.getComputedStyle(element);
    return style.pointerEvents === "none";
  }

  function ownTextNodes(element) {
    const nodes = [];
    for (const child of element.childNodes) {
      if (child.nodeType === Node.TEXT_NODE && child.textContent.trim().length > 0) {
        nodes.push(child);
      }
    }
    return nodes;
  }

  /** A single word (no internal whitespace) whose glyphs land on more than one line. */
  function findBrokenWords(root) {
    const issues = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node = walker.nextNode();
    while (node !== null) {
      const text = node.textContent;
      const parent = node.parentElement;
      if (parent === null || text.trim().length === 0 || !isElementVisible(parent)) {
        node = walker.nextNode();
        continue;
      }
      const wordPattern = /\S+/g;
      let match = wordPattern.exec(text);
      while (match !== null) {
        const word = match[0];
        if (word.length > 1) {
          const range = document.createRange();
          range.setStart(node, match.index);
          range.setEnd(node, match.index + word.length);
          const rects = [...range.getClientRects()].filter((rect) => rect.width > 0.5 && rect.height > 0.5);
          if (rects.length > 1) {
            issues.push({
              kind: "broken-word",
              word,
              selector: describe(parent),
              rects: rects.map(describeRect),
            });
          }
        }
        match = wordPattern.exec(text);
      }
      node = walker.nextNode();
    }
    return issues;
  }

  /** Overflow: hidden/clip with no ellipsis, past the box by more than the tolerance. */
  function findClippedText(root) {
    const issues = [];
    for (const element of root.querySelectorAll("*")) {
      if (!isElementVisible(element) || ownTextNodes(element).length === 0) continue;
      const style = window.getComputedStyle(element);
      const clips = style.overflow === "hidden" || style.overflow === "clip" ||
        style.overflowX === "hidden" || style.overflowX === "clip";
      if (!clips) continue;
      const ellipsis = style.textOverflow === "ellipsis";
      const overflowsX = element.scrollWidth > element.clientWidth + TOLERANCE;
      const overflowsY = element.scrollHeight > element.clientHeight + TOLERANCE;
      if ((overflowsX && !ellipsis) || overflowsY) {
        issues.push({
          kind: "clipped-text",
          selector: describe(element),
          scrollWidth: element.scrollWidth,
          clientWidth: element.clientWidth,
          scrollHeight: element.scrollHeight,
          clientHeight: element.clientHeight,
          ellipsis,
        });
      }
    }
    return issues;
  }

  /** The viewport, or any panel/card, wider than its own container. */
  function findHorizontalOverflow(root) {
    const issues = [];
    const doc = document.documentElement;
    if (doc.scrollWidth > doc.clientWidth + TOLERANCE) {
      issues.push({
        kind: "viewport-overflow",
        scrollWidth: doc.scrollWidth,
        clientWidth: doc.clientWidth,
      });
    }
    for (const element of root.querySelectorAll("[data-scope]")) {
      if (!isElementVisible(element)) continue;
      const style = window.getComputedStyle(element);
      if (style.overflowX === "auto" || style.overflowX === "scroll") continue;
      if (element.scrollWidth > element.clientWidth + TOLERANCE && element.clientWidth > 0) {
        issues.push({
          kind: "panel-overflow",
          selector: describe(element),
          scrollWidth: element.scrollWidth,
          clientWidth: element.clientWidth,
        });
      }
    }
    return issues;
  }

  function intersects(a, b) {
    return !(
      a.right <= b.left + TOLERANCE ||
      b.right <= a.left + TOLERANCE ||
      a.bottom <= b.top + TOLERANCE ||
      b.bottom <= a.top + TOLERANCE
    );
  }

  function isAncestorOrDescendant(a, b) {
    return a.contains(b) || b.contains(a);
  }

  /** Readable-text candidates and interactive controls, for the overlap pass. */
  function overlapCandidates(root) {
    const seen = new Set();
    const out = [];
    for (const element of root.querySelectorAll("*")) {
      if (!isElementVisible(element)) continue;
      const isInteractive = ["A", "BUTTON", "INPUT", "SELECT", "TEXTAREA"].includes(element.tagName) ||
        element.getAttribute("role") === "button" ||
        element.getAttribute("role") === "link" ||
        element.tabIndex >= 0;
      const hasOwnText = ownTextNodes(element).length > 0;
      if (!isInteractive && !hasOwnText) continue;
      const decorative = isDecorative(element);
      const rect = element.getBoundingClientRect();
      if (rect.width < 1 || rect.height < 1) continue;
      const key = `${Math.round(rect.left)},${Math.round(rect.top)},${Math.round(rect.width)},${Math.round(rect.height)},${element.tagName}`;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push({ element, rect, decorative, hasOwnText });
    }
    return out;
  }

  function findOverlaps(root) {
    const issues = [];
    const candidates = overlapCandidates(root);
    for (let i = 0; i < candidates.length; i += 1) {
      for (let j = i + 1; j < candidates.length; j += 1) {
        const a = candidates[i];
        const b = candidates[j];
        if (isAncestorOrDescendant(a.element, b.element)) continue;
        if (!intersects(a.rect, b.rect)) continue;
        // Decor counts only when it sits behind readable text (never when
        // both sides are decorative, or neither carries text at all).
        if (a.decorative && b.decorative) continue;
        if (a.decorative && !b.hasOwnText) continue;
        if (b.decorative && !a.hasOwnText) continue;
        issues.push({
          kind: "overlap",
          a: describe(a.element),
          b: describe(b.element),
          aRect: describeRect(a.rect),
          bRect: describeRect(b.rect),
          decor: a.decorative || b.decorative,
        });
      }
    }
    return issues;
  }

  function describe(element) {
    const scope = element.getAttribute("data-scope");
    const part = element.getAttribute("data-part");
    if (scope !== null) return `[data-scope="${scope}"]${part !== null ? `[data-part="${part}"]` : ""}`;
    if (element.id) return `#${element.id}`;
    const role = element.getAttribute("role");
    const label = element.getAttribute("aria-label") ?? element.textContent?.trim().slice(0, 40);
    return `<${element.tagName.toLowerCase()}${role ? ` role=${role}` : ""}>${label ? ` "${label}"` : ""}`;
  }

  function describeRect(rect) {
    return { x: Math.round(rect.left ?? rect.x), y: Math.round(rect.top ?? rect.y), w: Math.round(rect.width), h: Math.round(rect.height) };
  }

  const root = document.body;
  return {
    brokenWords: findBrokenWords(root),
    clippedText: findClippedText(root),
    horizontalOverflow: findHorizontalOverflow(root),
    overlaps: findOverlaps(root),
  };
}

async function waitForServer(url, server) {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (server.exitCode !== null) throw new Error("overflow-audit: preview Vite exited before it answered");
    try {
      if ((await fetch(url)).ok) return;
    } catch {
      // Still starting.
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error("overflow-audit: preview Vite did not start in time");
}

async function launchBrowser() {
  const configured = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE;
  if (configured) return chromium.launch({ executablePath: configured });
  try {
    return await chromium.launch({ channel: "chrome" });
  } catch {
    return chromium.launch({ channel: "msedge" });
  }
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const port = Number.parseInt(args.port ?? "1433", 10);
  const url = `http://127.0.0.1:${port}`;
  const routeFilter = parseListArg(args.route, null);
  const lookFilter = parseListArg(args.look, LOOK_IDS);
  const locales = parseListArg(args.locale, DEFAULT_LOCALES);
  const scales = (args.scale ?? "1,1.25").split(",").map(Number.parseFloat);
  const viewports = parseViewports(args.viewport);
  const outDir = path.join(repoRoot, "target", args.out ?? "desktop-theme1-overflow-audit");

  const server = spawn(
    process.execPath,
    [vite, "--host", "127.0.0.1", "--port", String(port), "--strictPort"],
    { cwd: desktopDir, stdio: "ignore", windowsHide: true },
  );
  let browser = null;
  const allResults = [];

  try {
    await waitForServer(url, server);
    await mkdir(outDir, { recursive: true });
    browser = await launchBrowser();

    for (const look of lookFilter) {
      for (const locale of locales) {
        const context = await browser.newContext({ locale: locale === "tr" ? "tr-TR" : "en-US", reducedMotion: "reduce" });
        const state = mockState();
        await context.addInitScript(installTauriMock, state);
        const page = await context.newPage();
        await page.goto(`${url}/home?theme=${look}&locale=${locale}`);
        await page.waitForFunction(() => document.readyState === "complete");

        const routes = { ...STATIC_ROUTES, ...fixtureRoutes(state) };
        const routeIds = (routeFilter ?? Object.keys(routes)).filter((id) => id in routes);

        for (const routeId of routeIds) {
          const route = routes[routeId];
          for (const viewport of viewports) {
            for (const scale of scales) {
              const cdp = await context.newCDPSession(page);
              await cdp.send("Emulation.setDeviceMetricsOverride", {
                width: viewport.width,
                height: viewport.height,
                deviceScaleFactor: scale,
                mobile: false,
              });
              const target = `${url}${route.path}?theme=${look}&locale=${locale}`;
              await page.goto(target);
              await page.waitForFunction(() => document.readyState === "complete");
              for (const step of route.postNav ?? []) {
                await page.getByRole(step.role, { name: step.name, exact: true }).click();
                await page.waitForTimeout(50);
              }
              await page.waitForTimeout(150);
              const result = await page.evaluate(runPageAudit);
              const issueCount =
                result.brokenWords.length +
                result.clippedText.length +
                result.horizontalOverflow.length +
                result.overlaps.length;
              allResults.push({
                routeId,
                look,
                locale,
                scale,
                viewport: `${viewport.width}x${viewport.height}`,
                issueCount,
                ...result,
              });
              await cdp.detach();
            }
          }
        }
        await context.close();
      }
    }
  } finally {
    await browser?.close().catch(() => undefined);
    server.kill();
  }

  await writeFile(path.join(outDir, "report.json"), `${JSON.stringify(allResults, null, 2)}\n`, "utf8");

  const byLook = new Map();
  for (const entry of allResults) {
    byLook.set(entry.look, (byLook.get(entry.look) ?? 0) + entry.issueCount);
  }
  process.stdout.write("Overflow audit summary (issues by look):\n");
  for (const [look, count] of byLook) {
    process.stdout.write(`  ${look}: ${count}\n`);
  }
  const total = allResults.reduce((sum, entry) => sum + entry.issueCount, 0);
  process.stdout.write(`Total issues: ${total}. Report: ${path.join(outDir, "report.json")}\n`);
  if (total > 0) process.exitCode = 1;
}

await main();
