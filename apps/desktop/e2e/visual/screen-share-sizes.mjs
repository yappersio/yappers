// Screen share and call stage at small window sizes, in every look: screenshots plus DOM checks
// for overlap, clipped or overflowing text and controls outside the window.
//
//   node e2e/visual/screen-share-sizes.mjs [--port 1447] [--label before|after]
//     [--case a,b|all] [--look a,b|all] [--size 640x480,900x600,1280x800,1920x1080]
//     [--out dir] [--no-screenshots]
//
// Drives the dev preview (`npm run dev:preview`, mock backend, `e2e/preview/`) through playwright-core
// and the scenario catalogue's own steps. Each (case, look) page loads once and is resized through
// the sizes (as `capture.mjs --resize-viewports` does). Screenshots go to
// `<repo>/../_targets/ui-shots/screen-share/<label>/<case>/<look>-<size>.png`, outside the repo;
// `report.json` and `summary.txt` sit beside them. Exits 1 when any case has a finding.

import { spawn } from "node:child_process";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import { launchBundledChromium } from "./compare.mjs";
import { SCENARIO_CATALOGUE } from "../preview/index.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const DEFAULT_OUT = "C:\\Users\\user\\Desktop\\iroh-hub\\_targets\\ui-shots\\screen-share";

const LOOKS = [
  "sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark",
  "pixel-light", "pixel-dark", "relay-dark", "terminal-dark",
];
const SIZES = ["640x480", "900x600", "1280x800", "1920x1080"];
const READY_TIMEOUT_MS = 15_000;

const clickTarget = (selector) => ({ kind: "click-target", selector });
const LIVE_SCREEN = '.call-surface .call-tile[data-kind="screen"][data-state="screen-watched"]';
const FOCUS_SCREEN = '.call-surface[data-focus] .call-focus .call-tile[data-kind="screen"]';
const SCREEN_WATCH = `${LIVE_SCREEN} [data-call-part="watch"]`;
/** Watch Aiko's share from the stage: the tile opens on its own, Watch enlarges it. */
const WATCH = [
  { kind: "wait-for", selector: '.call-surface .call-tile[data-kind="screen"]' },
  { kind: "wait", ms: 1_500 },
  { ...clickTarget(`${SCREEN_WATCH}, .call-surface .call-tile[data-kind="screen"] [data-call-part="watch"]`), optional: true },
  { kind: "wait", ms: 800 },
];

/**
 * Every state audited. `scenario` names a catalogue entry (its route and steps are used); `steps`
 * replaces its steps; `after` runs once the steps are done, with the backend's own hooks.
 */
const CASES = [
  { id: "stage-grid-5", scenario: "call-media-five-unfocused" },
  { id: "stage-focused-5", scenario: "call-media-five-focused" },
  { id: "stage-focused-many", scenario: "vl-screen-strip-many" },
  { id: "stage-large", scenario: "call-media-five-large" },
  { id: "stage-two-screens", scenario: "call-media-second-screen" },
  { id: "stage-tile-states", scenario: "call-media-tile-states" },
  { id: "stage-cameras-3", scenario: "call-media-space-3" },
  { id: "stage-voice-large", scenario: "call-media-voice-large" },
  { id: "watch-aiko", scenario: "screen-share-watching", steps: WATCH },
  {
    id: "watch-reconnecting", scenario: "screen-share-watching", steps: WATCH,
    after: (page) => page.evaluate(() => window.__HUB_PREVIEW__.backend.screenShare.viewerNotice("reconnecting")),
  },
  {
    id: "watch-catching-up", scenario: "screen-share-watching", steps: WATCH,
    after: (page) => page.evaluate(() => window.__HUB_PREVIEW__.backend.screenShare.viewerNotice("catching_up")),
  },
  {
    id: "watch-ended-link-lost", scenario: "screen-share-watching", steps: WATCH,
    after: (page) => page.evaluate(() => window.__HUB_PREVIEW__.backend.screenShare.endWatch("link_lost")),
  },
  { id: "go-live-dialog", scenario: "screen-share-go-live" },
  { id: "go-live-window", scenario: "screen-share-native-picker-window" },
  { id: "go-live-native-picker", scenario: "screen-share-native-picker" },
  { id: "go-live-privacy", scenario: "screen-share-privacy" },
  { id: "go-live-video-device", scenario: "video-source-go-live" },
  { id: "own-share-live", scenario: "screen-share-live" },
  {
    id: "own-share-notice-slow", scenario: "screen-share-live",
    after: (page) => page.evaluate(() => {
      const share = window.__HUB_PREVIEW__.backend.screenShare;
      share.sharerNotice("path_pressure");
      share.sharerNotice("relay_budget");
    }),
  },
  // The channel list's voice panel while sharing, folded out (below 900 px it lives in the nav drawer).
  {
    id: "own-share-expanded", scenario: "screen-share-live", drawer: true,
    steps: [...SCENARIO_CATALOGUE["screen-share-live"].steps, { ...clickTarget('[data-share-part="expand"]'), optional: true }, { kind: "wait", ms: 600 }],
  },
  { id: "panel-watching", scenario: "screen-share-watching", steps: WATCH, drawer: true },
  { id: "settings-share-voice", scenario: "screen-share-native-settings" },
  { id: "dm-share-call", scenario: "vl-dm-screen" },
  { id: "dm-share-watching", scenario: "vl-dm-screen-watching" },
  { id: "dm-share-large", scenario: "vl-dm-screen-large" },
  { id: "channel-live-badge", scenario: "screen-share-channel-list" },
];

function parseArgs(argv) {
  const args = {};
  for (let index = 0; index < argv.length; index += 1) {
    if (!argv[index].startsWith("--")) continue;
    const key = argv[index].slice(2);
    const next = argv[index + 1];
    if (next === undefined || next.startsWith("--")) args[key] = "true";
    else { args[key] = next; index += 1; }
  }
  return args;
}

const list = (value, all) => (value === undefined || value === "all" ? all : value.split(",").map((part) => part.trim()));

async function waitForServer(url, server) {
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    if (server.exitCode !== null) throw new Error("preview Vite exited before it answered");
    try { if ((await fetch(url)).ok) return; } catch { /* still starting */ }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error("preview Vite did not start in time");
}

async function launchBrowser() {
  try { return await chromium.launch({ channel: "msedge", headless: true }); }
  catch { return (await launchBundledChromium()).browser; }
}

/** Runs one catalogue step as `capture.mjs` does. */
async function runStep(page, step) {
  if (step.kind === "click") {
    const name = await page.evaluate((key) => window.__HUB_PREVIEW__.t(key), step.nameKey);
    await page.getByRole(step.role, { name, exact: true }).first().click();
  } else if (step.kind === "click-target") {
    const target = page.locator(step.selector).first();
    if (step.optional && !(await target.isVisible().catch(() => false))) return;
    // A control folded away, or one a layer sits on, still answers the app's own step runner.
    const clicked = (await target.isVisible()) ? await target.click({ timeout: 4_000 }).then(() => true, () => false) : false;
    if (!clicked) await page.evaluate((s) => window.__HUB_PREVIEW__.run([s]), step);
  } else if (step.kind === "hover-target") await page.locator(step.selector).first().hover({ timeout: 4_000 }).catch(() => undefined);
  else if (step.kind === "wait-for") await page.locator(step.selector).first().waitFor({ state: "visible", timeout: 10_000 });
  else if (step.kind === "wait") await page.waitForTimeout(step.ms);
  else if (step.kind === "scroll-target") await page.locator(step.selector).first().scrollIntoViewIfNeeded();
  else await page.evaluate((s) => window.__HUB_PREVIEW__.run([s]), step);
}

/**
 * The in-page audit. Self-contained (it runs in `page.evaluate`). `tol` is the pixel tolerance.
 * Findings: `outside` (a visible control or text past the window or past a clipping ancestor),
 * `clipped` (text cut by its own box with no ellipsis), `overflow` (a box whose content is wider
 * than itself and nothing scrolls it), `broken-word`, and `overlap` (two controls or text runs
 * whose boxes cross, neither inside the other).
 */
function auditPage() {
  const tol = 1.5;
  const vw = document.documentElement.clientWidth;
  const vh = document.documentElement.clientHeight;
  const out = [];
  const visible = (el) => {
    const style = getComputedStyle(el);
    if (style.visibility === "hidden" || style.display === "none" || Number(style.opacity) === 0) return false;
    const rect = el.getBoundingClientRect();
    if (rect.width < 1 || rect.height < 1) return false;
    // A closed disclosure, an off-screen parked layer or a zero-size ancestor hides it.
    for (let node = el.parentElement; node !== null; node = node.parentElement) {
      const parent = getComputedStyle(node);
      if (parent.display === "none" || parent.visibility === "hidden" || Number(parent.opacity) === 0) return false;
      if (node.hasAttribute("inert") || node.getAttribute("aria-hidden") === "true") return false;
    }
    return true;
  };
  const label = (el) => {
    const scope = el.getAttribute("data-scope");
    const part = el.getAttribute("data-part") ?? el.getAttribute("data-call-part");
    const name = el.getAttribute("aria-label") ?? el.textContent?.trim().replace(/\s+/g, " ").slice(0, 36) ?? "";
    const cls = typeof el.className === "string" ? el.className.split(/\s+/).filter(Boolean).slice(0, 2).join(".") : "";
    return `${el.tagName.toLowerCase()}${scope ? `[${scope}${part ? `/${part}` : ""}]` : ""}${cls ? `.${cls}` : ""}${name ? ` "${name}"` : ""}`;
  };
  const box = (r) => [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
  const ownText = (el) => [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim() !== "");
  const interactive = (el) => ["BUTTON", "A", "INPUT", "SELECT", "TEXTAREA"].includes(el.tagName) ||
    ["button", "link", "radio", "checkbox", "switch", "combobox", "slider", "tab", "menuitem"].includes(el.getAttribute("role") ?? "");
  const decor = (el) => el.getAttribute("aria-hidden") === "true" || el.hasAttribute("data-decor") ||
    getComputedStyle(el).pointerEvents === "none";

  /** The ancestors whose box clips or scrolls what is inside. */
  const clippers = (el) => {
    const list = [];
    for (let node = el.parentElement; node !== null && node !== document.body; node = node.parentElement) {
      const style = getComputedStyle(node);
      const clips = (v) => v === "hidden" || v === "clip" || v === "auto" || v === "scroll";
      if (clips(style.overflowX) || clips(style.overflowY)) list.push({ node, style });
    }
    return list;
  };

  /** The part of `el`'s box the person can see: cut to every ancestor that clips or scrolls. */
  const shown = (el, rect) => {
    let left = rect.left; let top = rect.top; let right = rect.right; let bottom = rect.bottom;
    for (const { node } of clippers(el)) {
      const c = node.getBoundingClientRect();
      left = Math.max(left, c.left); top = Math.max(top, c.top);
      right = Math.min(right, c.right); bottom = Math.min(bottom, c.bottom);
    }
    left = Math.max(left, 0); top = Math.max(top, 0); right = Math.min(right, vw); bottom = Math.min(bottom, vh);
    return { left, top, right, bottom, width: right - left, height: bottom - top };
  };

  // Only what belongs to the call, the stage, the share, its dialogs, toasts and the window's own keys.
  const ROOTS = ".call-expansion, .call-surface, .call-strip, .call-place-bar, .hub-scope-call-stage, " +
    ".hub-scope-voice-panel, .hub-scope-voice-chip, .hub-scope-voice-channel, .hub-scope-voice-participant, " +
    ".hub-scope-voice-tile, .hub-scope-share-panel, .hub-scope-share-watching, .hub-scope-share-live, " +
    ".hub-scope-go-live, .hub-scope-native-sources, .hub-scope-live-badge, .hub-scope-window-controls, " +
    "[role='dialog'], [role='alertdialog'], .hub-scope-toast, [data-hub-toast], .hub-scope-stream-volume";
  const inRoots = (el) => el.closest(ROOTS) !== null;

  const items = [];
  for (const el of document.body.querySelectorAll("*")) {
    if (!visible(el) || el.closest(".hub-visually-hidden") !== null) continue;
    const isControl = interactive(el);
    const hasText = ownText(el);
    if (!isControl && !hasText) continue;
    const rect = el.getBoundingClientRect();
    const seen = shown(el, rect);
    if (el.closest("[role='listbox'], [role='menu'], [role='tooltip'], .hub-scope-toast") !== null) continue;
    if (seen.width > tol && seen.height > tol) items.push({ el, rect: seen, isControl, hasText, decorative: decor(el), mine: inRoots(el) });
    if ((decor(el) && !isControl) || !inRoots(el)) continue;
    // A popup (a select's list, a menu, a tooltip, a toast) lies over what is under it on purpose.
    if (el.closest("[role='listbox'], [role='menu'], [role='tooltip'], .hub-scope-toast") !== null) continue;

    // Outside the window, or cut by a clipping ancestor. A scrolling ancestor between the element
    // and the clip means the person can scroll to it, so it is not a finding.
    let hiddenBy = null;
    let scrolls = false;
    for (const { node, style } of clippers(el)) {
      const c = node.getBoundingClientRect();
      const scrollX = style.overflowX === "auto" || style.overflowX === "scroll";
      const scrollY = style.overflowY === "auto" || style.overflowY === "scroll";
      const clipsX = style.overflowX === "hidden" || style.overflowX === "clip";
      const clipsY = style.overflowY === "hidden" || style.overflowY === "clip";
      const outX = rect.right > c.right + tol || rect.left < c.left - tol;
      const outY = rect.bottom > c.bottom + tol || rect.top < c.top - tol;
      if ((scrollX && outX) || (scrollY && outY)) { scrolls = true; break; }
      if ((clipsX && outX) || (clipsY && outY)) { hiddenBy = `clip:${label(node)}`; break; }
    }
    if (hiddenBy === null && !scrolls &&
      (rect.right > vw + tol || rect.bottom > vh + tol || rect.left < -tol || rect.top < -tol)) hiddenBy = "window";    if (hiddenBy !== null && !(el.getAttribute("data-scope") === "button" && el.getAttribute("data-part") === "label")) {
      out.push({ kind: "outside", el: label(el), by: hiddenBy, box: box(rect), control: isControl });
    }

    if (hasText) {
      const style = getComputedStyle(el);
      const cuts = ["hidden", "clip"].includes(style.overflowX) || ["hidden", "clip"].includes(style.overflowY);
      const hiddenOnPurpose = style.clipPath !== "none" || el.getAttribute("data-part") === "trigger";
      if (cuts && !hiddenOnPurpose && style.textOverflow !== "ellipsis" && style.webkitLineClamp === "none" &&
        (el.scrollWidth > el.clientWidth + tol || el.scrollHeight > el.clientHeight + tol)) {
        out.push({ kind: "clipped", el: label(el), scroll: [el.scrollWidth, el.scrollHeight], client: [el.clientWidth, el.clientHeight] });
      }
      // A word split across lines.
      const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
        if (node.parentElement !== el) continue;
        for (const m of node.textContent.matchAll(/\S{3,}/g)) {
          const range = document.createRange();
          range.setStart(node, m.index);
          range.setEnd(node, m.index + m[0].length);
          const lines = new Set([...range.getClientRects()].filter((r) => r.width > 0.5).map((r) => Math.round(r.top / 4)));
          if (lines.size > 1) out.push({ kind: "broken-word", el: label(el), word: m[0] });
        }
      }
    }
    // A box whose content is wider than it, with nothing to scroll it.
    if (isControl && el.getAttribute("data-scope") !== "info-tip" && el.scrollWidth > el.clientWidth + tol && el.clientWidth > 0) {
      const style = getComputedStyle(el);
      if (style.overflowX === "visible") out.push({ kind: "overflow", el: label(el), scroll: el.scrollWidth, client: el.clientWidth });
    }
  }

  // Overlaps: two controls or text runs that cross and are not nested.
  const seen = new Set();
  for (let i = 0; i < items.length; i += 1) {
    for (let j = i + 1; j < items.length; j += 1) {
      const a = items[i];
      const b = items[j];
      if (a.el.contains(b.el) || b.el.contains(a.el)) continue;
      if (a.decorative && b.decorative) continue;
      if (!a.mine && !b.mine) continue;
      // The strip's step key floats over a tile on purpose.
      if ((a.el.classList.contains("call-strip-step") && b.el.closest(".call-tile") !== null) ||
        (b.el.classList.contains("call-strip-step") && a.el.closest(".call-tile") !== null)) continue;
      // Parts of one call tile stack on purpose (the tile's whole-face press, its name, its keys).
      if (a.el.closest(".call-tile") !== null && a.el.closest(".call-tile") === b.el.closest(".call-tile") &&
        (a.el.classList.contains("call-tile-pin") || b.el.classList.contains("call-tile-pin"))) continue;
      if (a.el.closest(".hub-sync-logo-trigger, [data-scope='shell'][data-part='home-mark']") !== null &&
        b.el.closest(".hub-sync-logo-trigger, [data-scope='shell'][data-part='home-mark']") !== null) continue;
      const w = Math.min(a.rect.right, b.rect.right) - Math.max(a.rect.left, b.rect.left);
      const h = Math.min(a.rect.bottom, b.rect.bottom) - Math.max(a.rect.top, b.rect.top);
      if (w <= tol || h <= tol) continue;
      // Two things on different layers (one under a modal or a menu) are not a collision.
      const point = (r) => [r.left + r.width / 2, r.top + r.height / 2];
      const [ax, ay] = point({ left: Math.max(a.rect.left, b.rect.left), top: Math.max(a.rect.top, b.rect.top), width: w, height: h });
      const top = document.elementFromPoint(Math.min(vw - 1, Math.max(0, ax)), Math.min(vh - 1, Math.max(0, ay)));
      const reachable = top !== null && (a.el.contains(top) || b.el.contains(top) || top.contains(a.el) || top.contains(b.el));
      if (!reachable) continue;
      const key = `${label(a.el)}|${label(b.el)}`;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push({
        kind: "overlap", a: label(a.el), b: label(b.el), aBox: box(a.rect), bBox: box(b.rect),
        shared: [Math.round(w), Math.round(h)], control: a.isControl && b.isControl,
      });
    }
  }
  // The stage's own checks: a tile cut by its box or hidden behind the floating call bar, a focused
  // picture too small to read, and keys that cover a good part of the picture.
  const bar = document.querySelector(".hub-scope-call-stage.hub-part-controls");
  const barRect = bar !== null && visible(bar) ? bar.getBoundingClientRect() : null;
  const area = (r) => Math.max(0, r.width) * Math.max(0, r.height);
  const common = (a, b) => ({ width: Math.min(a.right, b.right) - Math.max(a.left, b.left),
    height: Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) });
  for (const tile of document.querySelectorAll(".call-tile")) {
    if (!visible(tile) || tile.hasAttribute("data-offpage")) continue;
    const full = tile.getBoundingClientRect();
    const seen = shown(tile, full);
    const fraction = area(seen) / Math.max(1, area(full));
    const name = tile.querySelector(".call-tile-name")?.textContent?.trim() ?? "";
    const fades = tile.closest(".call-grid[data-scroll]")?.matches("[data-overflow-end], [data-overflow-start]") ?? false;
    if (fraction > 0.03 && fraction < 0.9 && !fades) out.push({ kind: "tile-cut", el: label(tile), name, visible: Math.round(fraction * 100) });
    if (barRect !== null && !tile.closest(".call-focus")) {
      const hit = common(seen, barRect);
      if (hit.width > tol && hit.height > tol && area(hit) > 0.1 * area(seen)) {
        out.push({ kind: "tile-under-bar", el: label(tile), name, covered: Math.round(100 * area(hit) / Math.max(1, area(seen))) });
      }
    }
  }
  for (const tile of document.querySelectorAll(".call-focus .call-tile")) {
    if (!visible(tile)) continue;
    const r = tile.getBoundingClientRect();
    if (r.width < 340 || r.height < 190) out.push({ kind: "tiny-picture", el: label(tile), size: [Math.round(r.width), Math.round(r.height)] });
    let covered = 0;
    for (const over of tile.querySelectorAll(".call-tile-bar, .call-tile-label, .call-tile-watch")) {
      if (visible(over)) covered += area(common(r, over.getBoundingClientRect()));
    }
    if (barRect !== null) covered += area(common(r, barRect));
    if (covered > 0.3 * area(r)) out.push({ kind: "controls-cover-picture", el: label(tile), covered: Math.round(100 * covered / area(r)) });
  }
  // A dialog whose content does not fit the window scrolls: the person sees a cut field first.
  for (const dialog of document.querySelectorAll("[role='dialog'], [role='alertdialog']")) {
    if (!visible(dialog)) continue;
    for (const part of [dialog, ...dialog.querySelectorAll("*")]) {
      const style = getComputedStyle(part);
      if ((style.overflowY === "auto" || style.overflowY === "scroll") && part.scrollHeight > part.clientHeight + tol) {
        out.push({ kind: "dialog-scrolls", el: label(part), scroll: part.scrollHeight, client: part.clientHeight });
        break;
      }
    }
    const r = dialog.getBoundingClientRect();
    if (r.top < -tol || r.bottom > vh + tol || r.left < -tol || r.right > vw + tol) {
      out.push({ kind: "dialog-outside-window", el: label(dialog), box: box(r) });
    }
  }
  // The page itself must not scroll sideways.
  const doc = document.documentElement;
  if (doc.scrollWidth > doc.clientWidth + tol) out.push({ kind: "page-scroll-x", scroll: doc.scrollWidth, client: doc.clientWidth });
  return out;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const port = Number.parseInt(args.port ?? "1447", 10);
  const label = args.label ?? "run";
  const outRoot = path.join(args.out ?? DEFAULT_OUT, label);
  const looks = list(args.look, LOOKS);
  const sizes = list(args.size, SIZES);
  const cases = CASES.filter((entry) => list(args.case, CASES.map((c) => c.id)).includes(entry.id));
  const url = `http://127.0.0.1:${port}`;

  const server = spawn(process.execPath,
    [vite, "--configLoader", "runner", "--mode", "preview", "--host", "127.0.0.1", "--port", String(port), "--strictPort"],
    { cwd: desktopDir, stdio: "ignore", windowsHide: true });
  // A re-run of some cases keeps the rows of the others from an earlier run under the same label.
  let report = [];
  try {
    const earlier = JSON.parse(await readFile(path.join(outRoot, "report.json"), "utf8"));
    const rerun = new Set(args.resume === "true" ? [] : cases.flatMap((entry) => looks.map((look) => `${entry.id}/${look}`)));
    report = earlier.filter((row) => !rerun.has(`${row.case}/${row.look}`));
  } catch { /* no earlier report */ }
  const kept = report.length;
  // `--resume` skips the (case, look) pairs an earlier run under this label already finished.
  const done = new Set(args.resume === "true" ? report.map((row) => `${row.case}/${row.look}`) : []);
  const saveReport = () => writeFile(path.join(outRoot, "report.json"), JSON.stringify(report, null, 1));
  let browser = null;
  const contexts = new Map();
  try {
    await waitForServer(url, server);
    browser = await launchBrowser();
    for (const entry of cases) {
      const catalogue = SCENARIO_CATALOGUE[entry.scenario];
      if (catalogue === undefined) throw new Error(`unknown scenario ${entry.scenario}`);
      for (const look of looks) {
        if (done.has(`${entry.id}/${look}`)) continue;
        const [firstW, firstH] = sizes[sizes.length - 1].split("x").map(Number);
        // One context per colour scheme: its HTTP cache keeps the dev server's modules warm.
        const scheme = look.endsWith("light") ? "light" : "dark";
        if (!contexts.has(scheme)) {
          contexts.set(scheme, await browser.newContext({
            viewport: { width: firstW, height: firstH }, locale: "en-US", timezoneId: "UTC",
            reducedMotion: "reduce", colorScheme: scheme,
          }));
        }
        const context = contexts.get(scheme);
        const started = Date.now();
        // A step that times out (the dev server was slow) gets one more go before it is a finding.
        for (let attempt = 0; attempt < 2; attempt += 1) {
        const page = await context.newPage();
        await page.setViewportSize({ width: firstW, height: firstH });
        const errors = [];
        const rows = [];
        page.on("pageerror", (error) => errors.push(error.message));
        const query = new URLSearchParams({ scenario: entry.scenario, look, locale: "en", quality: "full" });
        if (catalogue.steps?.length) query.set("run", "none");
        if (catalogue.route) query.set("route", catalogue.route);
        for (const [key, value] of Object.entries(catalogue.params ?? {})) query.set(key, value);
        try {
          await page.goto(`${url}/?${query}`, { waitUntil: "load", timeout: 90_000 });
          await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready !== undefined, undefined, { timeout: READY_TIMEOUT_MS });
          await page.evaluate((ms) => Promise.race([
            Promise.all([window.__HUB_PREVIEW__.ready, window.__HUB_PREVIEW__.scenarioReady]),
            new Promise((resolve) => setTimeout(resolve, ms)),
          ]), READY_TIMEOUT_MS);
          // Steps run at the largest size, as a person opens a stage on a big window first.
          for (const step of entry.steps ?? catalogue.steps ?? []) await runStep(page, step);
          if (entry.after) { await entry.after(page); await page.waitForTimeout(700); }
          await page.waitForTimeout(600);
          for (const size of sizes.slice().reverse()) {
            const [width, height] = size.split("x").map(Number);
            await page.setViewportSize({ width, height });
            await page.waitForTimeout(700);
            if (entry.drawer) {
              // Under 900 px the channel list and its voice panel sit in the nav drawer.
              const toggle = page.locator('[data-shell-part="drawer-toggle"]').first();
              if (await toggle.isVisible().catch(() => false)) {
                await toggle.click({ timeout: 3_000 }).catch(() => undefined);
                await page.waitForTimeout(500);
              }
            }
            // A tile still gliding to its place after the resize (the stage's own FLIP) is not a
            // finding: only what the page shows twice, 600 ms apart, counts.
            const first = await page.evaluate(auditPage);
            await page.waitForTimeout(600);
            const second = await page.evaluate(auditPage);
            const keyOf = (f) => JSON.stringify([f.kind, f.el ?? f.a, f.b ?? f.by ?? "", f.name ?? ""]);
            const again = new Set(second.map(keyOf));
            const findings = first.filter((f) => again.has(keyOf(f)));
            const shot = path.join(outRoot, entry.id, `${look}-${size}.png`);
            if (args["no-screenshots"] !== "true") {
              await mkdir(path.dirname(shot), { recursive: true });
              await page.screenshot({ path: shot, timeout: 90_000 });
            }
            rows.push({ case: entry.id, look, size, findings, errors: [...errors], shot });
          }
          report.push(...rows);
          attempt = 2;
        } catch (error) {
          if (attempt === 1) {
            report.push({ case: entry.id, look, size: "all", findings: [{ kind: "run-error", message: String(error.message).split("\n")[0] }], errors, shot: null });
          }
        } finally {
          await page.close();
        }
        }
        await mkdir(outRoot, { recursive: true });
        await saveReport();
        process.stdout.write(`${entry.id} ${look}: ${report.slice(kept).filter((r) => r.case === entry.id && r.look === look).map((r) => r.findings.length).join(",")} (${Math.round((Date.now() - started) / 1000)}s)\n`);
      }
    }
  } finally {
    if (browser !== null) await browser.close();
    server.kill();
  }

  await mkdir(outRoot, { recursive: true });
  await saveReport();
  // One line per distinct finding, with the cases and sizes it shows in.
  const groups = new Map();
  for (const row of report) {
    for (const f of row.findings) {
      const key = f.kind === "overlap" ? `overlap: ${f.a} X ${f.b}`
        : `${f.kind}: ${f.el ?? f.message ?? ""}${f.by ? ` (${f.by})` : ""}${f.name ? ` ${f.name}` : ""}`;
      const group = groups.get(key) ?? new Set();
      group.add(`${row.case}/${row.look}/${row.size}`);
      groups.set(key, group);
    }
  }
  const lines = [...groups].map(([key, where]) => `${key}\n    ${where.size}x e.g. ${[...where].slice(0, 3).join(", ")}`);
  await writeFile(path.join(outRoot, "summary.txt"), lines.join("\n") + "\n");
  process.stdout.write(`${report.length} shots, ${groups.size} distinct findings, report in ${outRoot}\n`);
  process.exitCode = groups.size > 0 ? 1 : 0;
}

await main();
