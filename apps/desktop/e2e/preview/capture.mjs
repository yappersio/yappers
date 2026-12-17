// Screenshots the dev-only preview (`npm run dev:preview -- --port <n>`) for
// a list of (scenario, look, locale, viewport, scale) cases into
// e2e/preview/out/<--out>/<case>.png, plus one contact sheet per scenario
// (every requested look side by side, section 6.3). Reuses a preview server
// already listening on the given port, else starts one for the run. Drives
// Windows' Microsoft Edge headless through playwright-core when it is
// installed, else the visual harness's bundled Chromium; `--browser webkit`
// drives Playwright's WebKit, the engine of macOS WKWebView and Linux
// WebKitGTK. A case fails on an uncaught page error or an empty `#root`.
// Waits out a motion.mjs run before starting a batch (section 6.4: one run
// at a time, on an idle machine).
//
//   node e2e/preview/capture.mjs --port 1421 [--scenario a,b|package:P5|all]
//     [--route a,b] [--look a,b|all] [--locale en,tr,de,es,fr,pt-BR] [--scale 1,1.25]
//     [--out dir] [--viewport 1440x900,1060x720] [--theme a,b] [--scheme dark,light]
//     [--browser edge|chromium|webkit] [--settle ms]
//     [--delay ms] (existing preview read-latency control)
//     [--keyboard] [--forced-colors] [--reduced-motion] [--material solid]
//     [--theme-file file.json] [--scroll-to selector]
//     [--zoom 2] [--browser-keys] [--layout-shift] [--mobile] [--chat-mode lite|spaces]
//     [--overflow-report] [--wrap-report] [--placeholder-report] [--clip-report] [--flex-wrap-report]
//     [--target-report]
//     [--resize-viewports] [--no-screenshots] [--list]
//
// `--scenario` accepts committed world names, scenario-catalogue ids
// (section 6.3), `package:<id>` (every catalogue id that package's
// scenarios/*.mjs module owns), or `all`. `--route` filters world-scenario
// cases by route key (`--list` prints them); a catalogue id carries its own
// route already. `--theme` is `--look`'s alias, matching the URL contract.
//
// `--wrap-report` (wrap-rules.mjs) reports one-line parts that wrap, setting rows whose control
// drops under its label at 360 px or wider, and cut text with no tooltip or full accessible name.
// Either report also writes `layout-defects.jsonl` (every entry) and `defect-list.txt` (one
// deduplicated list by component and part; defect-list.mjs merges several runs). The wrap report
// also lists the cut text a tooltip covers (`cut-covered.txt`, to review our own copy), and
// `--flex-wrap-report` the wrapping flex rows that did wrap (`flex-wrap-list.txt`), and
// `--target-report` the controls under the phone's 44 px hit target (`target-list.txt`); none of
// these counts as a defect. `--placeholder-report` reports empty fields whose placeholder wraps,
// breaks inside a word or is clipped without an ellipsis (`placeholder-report.txt`, and in
// `layout-defects.jsonl` and `defect-list.txt`). `--clip-report` (ink-clip.mjs) reports text
// whose glyphs a box clips on the block axis, such as a descender under a tight line height in a
// truncating part (`clip-report.txt`, with the glyphs, font and clipping box of each entry, and in
// `layout-defects.jsonl` and `defect-list.txt`).
// `--layout-shift` sums every layout shift from the first paint through the scenario's steps, all
// of them and those without recent input, per case (`layout-shift.txt`: case, total, without
// input, count). `--resize-viewports` loads each page once and resizes it through `--viewport`'s list;
// `--no-screenshots` measures without shooting.

import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium, webkit } from "playwright-core";
import { auditTimelineHistory } from "./timeline-history.mjs";

import { launchBundledChromium } from "../visual/compare.mjs";
import { buildContactSheet } from "./contact-sheet.mjs";
import { collectClippedInk } from "./ink-clip.mjs";
import { collectTextOverlaps } from "./text-overlap.mjs";
import {
  catalogueIdsForPackage,
  PREVIEW_SCENARIO_NAMES,
  previewAccountKey,
  previewIds,
  SCENARIO_CATALOGUE,
} from "./index.mjs";
import { waitForMotionLockFree } from "./motion.mjs";
import { auditNightLines } from "./night-lines.mjs";
import {
  classifyCandidates,
  collectLayoutCandidates,
  collectPlaceholders,
  collectSmallTargets,
  collectWrappedRows,
  countByCategory,
  coveredCuts,
  formatDefectList,
  groupDefects,
} from "./wrap-rules.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const DEFAULT_PORT = 1430;
/** `--mobile`: an Android WebView user agent, so the preview renders the phone shell. */
const MOBILE_USER_AGENT =
  "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Mobile Safari/537.36";
const IOS_USER_AGENT = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Version/18.0 Mobile/15E148 Safari/604.1";
/** How long a case waits for `__HUB_PREVIEW__.ready`, which waits for `#root`'s first child: a tree that throws before its first commit never gets one. */
const READY_TIMEOUT_MS = 15_000;
/** `--resize-viewports`: how long a resized page settles before it is measured or shot. */
const RESIZE_SETTLE_MS = 350;

/**
 * The nine looks (design-system 3.4). Mirrors `shared/theme/experiences.ts`'s
 * `LOOK_IDS`, which this plain-Node script cannot import (no TS loader here);
 * `tokenParity.test.ts` (P1A) is what keeps the two lists honest.
 */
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
  "terminal-dark",
];

const { space, channel, account } = previewIds;
const channelRoute = (spaceKey, channelKey) =>
  `/spaces/${space(spaceKey)}/channels/${channel(spaceKey, channelKey)}`;

/** Every product route worth a screenshot for a bare world scenario, by key; `entry` opens whatever the app opens first. */
const ROUTES = {
  entry: null,
  home: "/home",
  people: "/people",
  messages: "/messages",
  "messages-aiko": `/messages/classic/${account("aiko")}`,
  "messages-elif": `/messages/classic/${account("elif")}`,
  spaces: "/spaces",
  tokyo: `/spaces/${space("tokyo")}`,
  "tokyo-general": channelRoute("tokyo", "general"),
  "tokyo-message-lab": channelRoute("tokyo", "message-lab"),
  "tokyo-trip-planning": channelRoute("tokyo", "trip-planning"),
  "tokyo-mods": channelRoute("tokyo", "mods"),
  "tokyo-lounge": channelRoute("tokyo", "lounge"),
  "istanbul-genel": channelRoute("istanbul", "genel"),
  "hub-dev-dev": channelRoute("hub-dev", "dev"),
  "hub-dev-releases": channelRoute("hub-dev", "releases"),
  "night-owls-late-night": channelRoute("night-owls", "late-night"),
  "film-club-watchlist": channelRoute("film-club", "watchlist"),
  "sunday-hikes": `/spaces/${space("sunday-hikes")}`,
  "sunday-hikes-general": channelRoute("sunday-hikes", "general"),
  devices: "/devices",
  activity: "/activity",
  settings: "/settings",
  ...Object.fromEntries(
    [
      "general",
      "profile",
      "appearance",
      "language",
      "notifications",
      "privacy",
      "contribution",
      "storage",
      "voice",
      "notifications",
      "mailbox",
      "network",
      "desktop",
      "devices",
      "about",
      "accounts",
      "activity",
      "chat",
      "stickers",
      "bots",
      "workspaces",
      "diagnostics",
      "help",
    ].map((section) => [`settings-${section}`, `/settings/${section}`]),
  ),
  // The inner tabs of a long settings page (`?tab=`, SettingsTabs); the first tab is the bare page.
  ...Object.fromEntries(
    [
      ["privacy", "previews"],
      ["privacy", "security"],
      ["appearance", "home"],
      ["appearance", "rendering"],
      ["contribution", "data"],
      ["contribution", "downloads"],
      ["notifications", "sounds"],
      ["network", "server"],
      ["about", "licences"],
      ["storage", "files"],
      ["storage", "limits"],
    ].map(([section, tab]) => [`settings-${section}-${tab}`, `/settings/${section}?tab=${tab}`]),
  ),
};

/** The routes each committed world makes sense on, when `--scenario` names a bare world rather than a catalogue id. */
const SCENARIO_ROUTES = {
  "content-landmarks": ["home", "spaces", "tokyo"],
  "content-people": ["people"],
  "link-map-crowd": ["home"],
  "push-privacy": ["settings-notifications"],
  default: Object.keys(ROUTES).filter(
    (key) => key !== "entry" && !key.startsWith("sunday-hikes"),
  ),
  "voice-connected": ["home", "spaces", "tokyo", "tokyo-general", "tokyo-lounge", "hub-dev-dev"],
  empty: ["home", "people", "messages", "spaces", "activity", "devices", "settings-mailbox"],
  "new-space": ["spaces", "sunday-hikes", "sunday-hikes-general"],
  loading: [
    "home",
    "people",
    "messages-aiko",
    "tokyo",
    "tokyo-general",
    "activity",
    "settings-voice",
  ],
  error: ["tokyo", "tokyo-general", "tokyo-lounge", "settings-voice", "settings-mailbox"],
  onboarding: ["entry"],
  offline: ["home", "messages-aiko", "tokyo", "tokyo-general", "activity", "settings-mailbox"],
  "space-file-waiting": ["tokyo-general"],
  "message-body": ["tokyo-message-lab", "messages-elif"],
  startup: ["entry"],
  "startup-optimizing": ["entry"],
};

function list(value) {
  return value.split(",").filter((entry) => entry.length > 0);
}

function parseArgs(argv) {
  const options = {
    port: DEFAULT_PORT,
    scenarios: ["all"],
    routes: null,
    looks: [null],
    locales: ["en"],
    scales: [1],
    out: "manual",
    viewports: ["1440x900", "1024x700"],
    schemes: ["dark"],
    browser: null,
    settleMs: 1_500,
    delayMs: null,
    keyboard: false,
    forcedColors: false,
    reducedMotion: false,
    mobile: false,
    ios: false,
    safeArea: null,
    overflowReport: false,
    wrapReport: false,
    flexWrapReport: false,
    targetReport: false,
    placeholderReport: false,
    clipReport: false,
    resizeViewports: false,
    screenshots: true,
    chatMode: null,
    material: null,
    themeFile: null,
    scrollTo: null,
    zoom: null,
    browserKeys: false,
    layoutShift: false,
    list: false,
  };
  const flags = {
    "--list": () => (options.list = true),
    "--keyboard": () => (options.keyboard = true),
    "--forced-colors": () => (options.forcedColors = true),
    "--reduced-motion": () => (options.reducedMotion = true),
    "--mobile": () => (options.mobile = true),
    "--ios": () => { options.mobile = true; options.ios = true; },
    "--overflow-report": () => (options.overflowReport = true),
    "--wrap-report": () => (options.wrapReport = true),
    "--flex-wrap-report": () => (options.flexWrapReport = true),
    "--target-report": () => (options.targetReport = true),
    "--placeholder-report": () => (options.placeholderReport = true),
    "--clip-report": () => (options.clipReport = true),
    "--resize-viewports": () => (options.resizeViewports = true),
    "--no-screenshots": () => (options.screenshots = false),
    "--browser-keys": () => (options.browserKeys = true),
    "--layout-shift": () => (options.layoutShift = true),
  };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    if (Object.hasOwn(flags, flag)) {
      flags[flag]();
      continue;
    }
    const value = argv[index + 1];
    switch (flag) {
      case "--safe-area":
        options.safeArea = value.split(",").map(Number);
        if (options.safeArea.length !== 2 || options.safeArea.some(n => !Number.isFinite(n) || n < 0)) throw new Error("--safe-area needs top,bottom pixels");
        break;
      case "--port":
        options.port = Number(value);
        break;
      case "--delay":
        options.delayMs = Number(value);
        if (!Number.isFinite(options.delayMs) || options.delayMs < 0) {
          throw new Error("--delay must be a non-negative finite number");
        }
        break;
      case "--scenario":
        options.scenarios = list(value);
        break;
      case "--route":
        options.routes = list(value);
        break;
      case "--look":
      case "--theme":
        options.looks = value === "all" ? LOOK_IDS : list(value);
        break;
      case "--locale":
        options.locales = list(value);
        break;
      case "--scale":
        options.scales = list(value).map(Number);
        break;
      case "--out":
        options.out = value;
        break;
      case "--viewport":
        options.viewports = list(value);
        break;
      case "--scheme":
        options.schemes = list(value);
        break;
      case "--browser":
        options.browser = value;
        break;
      case "--chat-mode":
        options.chatMode = value;
        break;
      case "--settle":
        options.settleMs = Number(value);
        break;
      case "--material":
        options.material = value;
        break;
      case "--theme-file": {
        const file = path.resolve(process.cwd(), value);
        const theme = JSON.parse(readFileSync(file, "utf8"));
        if (theme === null || typeof theme !== "object" || theme.format !== 1 ||
            typeof theme.base !== "string" || typeof theme.scheme !== "string" ||
            !LOOK_IDS.includes(`${theme.base}-${theme.scheme}`)) {
          throw new Error(`--theme-file ${value} is not a theme for an available look`);
        }
        options.themeFile = theme;
        break;
      }
      case "--scroll-to":
        options.scrollTo = value;
        break;
      case "--zoom":
        options.zoom = Number(value);
        break;
      default:
        throw new Error(`unknown option ${flag}`);
    }
    index += 1;
  }
  for (const route of options.routes ?? []) {
    if (!Object.hasOwn(ROUTES, route)) throw new Error(`unknown route key ${route}`);
  }
  for (const look of options.looks) {
    if (look !== null && !LOOK_IDS.includes(look)) throw new Error(`unknown look ${look}; use an exact preset ID or all`);
  }
  if (options.themeFile !== null && options.looks.length === 1 && options.looks[0] === null) {
    options.looks = [`${options.themeFile.base}-${options.themeFile.scheme}`];
  }
  return options;
}

/** `--scenario`'s value expanded to scenario ids: catalogue ids, bare world names, or both for `"all"`. */
function resolveScenarioIds(requested) {
  const ids = new Set();
  for (const name of requested) {
    if (name === "all") {
      for (const id of PREVIEW_SCENARIO_NAMES) ids.add(id);
      for (const id of Object.keys(SCENARIO_CATALOGUE)) ids.add(id);
    } else if (name.startsWith("package:")) {
      for (const id of catalogueIdsForPackage(name.slice("package:".length))) ids.add(id);
    } else {
      ids.add(name);
    }
  }
  return [...ids];
}

/** One case per (route, look, locale, viewport, scale) for `scenarioId`. */
function casesForScenario(scenarioId, options) {
  const catalogueEntry = SCENARIO_CATALOGUE[scenarioId];
  const routeEntries = catalogueEntry
    ? [[scenarioId, catalogueEntry.route ?? null]]
    : (SCENARIO_ROUTES[scenarioId] ?? []).filter(
        (key) => options.routes === null || options.routes.includes(key),
      ).map((key) => [key, ROUTES[key]]);

  const cases = [];
  for (const [routeKey, route] of routeEntries) {
    for (const look of options.looks) {
      for (const locale of options.locales) {
        for (const scale of options.scales) {
          for (const viewport of options.viewports) {
            for (const scheme of options.schemes) {
              const [width, height] = viewport.split("x").map(Number);
              const query = new URLSearchParams({ scenario: scenarioId });
              if (catalogueEntry?.steps?.length) query.set("run", "none");
              if (route !== null) query.set("route", route);
              // A catalogue entry may set more URL parameters (`?lock=`, `?deadhand=`, ...).
              for (const [key, value] of Object.entries(catalogueEntry?.params ?? {})) query.set(key, value);
              if (look !== null) query.set("look", look);
              // Always explicit, never the machine's own system locale
              // (previewBackend.ts only calls writeLocalePreference when the
              // URL names one): omitting it for the default "en" case used
              // to leave the app's locale detection to fall back to
              // navigator.languages, which reads the OS's own language.
              query.set("locale", locale);
              // Pins ambient "on" and material "glass" (previewUrl.ts):
              // this tool does not pass `--disable-gpu` itself, but a
              // screenshot showcasing a look should not depend on whichever
              // way this machine's own graphics safety check happens to
              // land, on a fresh profile every context either way.
              query.set("quality", "full");
              // A phone preview of a connected account starts in the product
              // shell, like desktop. Without a chosen mode the mobile gate
              // paints MobileModeChoice on every route, so the phone guards
              // below wait forever and a bare route shot would capture the gate.
              const chatMode = options.chatMode ??
                (options.mobile && scenarioId !== "onboarding" ? "spaces" : null);
              if (chatMode !== null) query.set("chatMode", chatMode);
              if (options.delayMs !== null) query.set("delay", String(options.delayMs));
              if (options.material !== null) query.set("material", options.material);
              cases.push({
                scenario: scenarioId,
                name: [
                  scenarioId,
                  routeKey,
                  `${look ?? "base"}-${scheme}`,
                  locale,
                  `x${scale}`,
                  viewport,
                ].join("--"),
                url: `http://127.0.0.1:${options.port}/?${query}`,
                scheme,
                width,
                height,
                scale,
              });
            }
          }
        }
      }
    }
  }
  return cases;
}

function buildCases(options) {
  return resolveScenarioIds(options.scenarios).flatMap((id) => casesForScenario(id, options));
}

async function serverReady(origin) {
  try {
    return (await fetch(origin)).ok;
  } catch {
    return false;
  }
}

async function startServer(port) {
  const origin = `http://127.0.0.1:${port}`;
  if (await serverReady(origin)) return null;
  const server = spawn(
    process.execPath,
    [vite, "--configLoader", "runner", "--mode", "preview", "--host", "127.0.0.1",
      "--port", String(port), "--strictPort"],
    { cwd: desktopDir, stdio: "ignore", windowsHide: true },
  );
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (server.exitCode !== null) throw new Error(`preview server exited with ${server.exitCode}`);
    if (await serverReady(origin)) return server;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  server.kill();
  throw new Error("preview server did not start within 30s");
}

async function stopServer(server) {
  if (server === null || server.exitCode !== null) return;
  server.kill();
  await Promise.race([
    new Promise((resolve) => server.once("exit", resolve)),
    new Promise((resolve) => setTimeout(resolve, 5_000)),
  ]);
}

async function launchBrowser(choice) {
  if (choice === "webkit") return webkit.launch({ headless: true });
  if (choice === "edge" || choice === null) {
    try { return await chromium.launch({ channel: "msedge", headless: true }); }
    catch (error) { if (choice === "edge") throw error; }
  }
  return (await launchBundledChromium()).browser;
}

const KEYBOARD_SELECTOR =
  'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"]), [role="button"], [role="link"]';

/**
 * The name and role Chrome's own accessibility tree computes for the DOM
 * node at CDP `nodeId`, via `Accessibility.getPartialAXTree` -- the accname
 * algorithm a real assistive technology uses, not a DOM-only guess. A
 * DOM-only check of `aria-label` and `textContent` (this function's
 * predecessor) reports every control named only by a wrapping `<label>`, a
 * `<label for>`, `aria-labelledby` or `alt` text as having no accessible
 * name, which is how P1B ended up adding redundant `aria-label`s to a
 * checkbox, a switch, a radio and a slider just to pass this same audit.
 */
async function computedAccessibleName(client, nodeId) {
  try {
    const { nodes } = await client.send("Accessibility.getPartialAXTree", { nodeId, fetchRelatives: false });
    const node = nodes.find((entry) => !entry.ignored) ?? nodes[0];
    return { name: (node?.name?.value ?? "").trim(), role: node?.role?.value ?? null, ignored: node?.ignored ?? false };
  } catch {
    return { name: "", role: null, ignored: false };
  }
}

/**
 * A CSS-level focus ring: an outline or box-shadow on the focused element
 * itself, on its own `::before`/`::after`, or on an ancestor that shares its
 * nearest `data-scope` value, climbing through unlabelled wrapper elements
 * and stopping at the first ancestor whose `data-scope` names a different
 * component. A component often draws the ring on its own root or on a part
 * that only looks like the control, not on the focusable element itself: a
 * native radio inside a choice card draws it on the card, a switch's input
 * draws it on the track, Relay draws it on a chamfered `::after` -- checking
 * only `getComputedStyle(document.activeElement)` (this function's
 * predecessor) reported every one of those as having no visible ring.
 */
async function hasCssFocusRing(page) {
  return page.evaluate(() => {
    function ringOn(el) {
      const has = (style) => (style.outlineStyle !== "none" && style.outlineWidth !== "0px") || style.boxShadow !== "none";
      return has(window.getComputedStyle(el)) || has(window.getComputedStyle(el, "::before")) || has(window.getComputedStyle(el, "::after"));
    }
    const el = document.activeElement;
    if (el === null || el === document.body) return false;
    if (ringOn(el)) return true;
    const scope = el.closest("[data-scope]")?.getAttribute("data-scope") ?? null;
    if (scope === null) return el.parentElement !== null && el.parentElement !== document.body && ringOn(el.parentElement);
    let node = el.parentElement;
    for (let hops = 0; node !== null && node !== document.body && hops < 15; hops += 1) {
      if (ringOn(node)) return true;
      const nodeScope = node.getAttribute("data-scope");
      if (nodeScope !== null && nodeScope !== scope) break; // a different component's root: left this one
      node = node.parentElement;
    }
    return false;
  });
}

/**
 * The pixel-level fallback (section 6.5 `--keyboard`): screenshots the
 * focused element's box, padded a few pixels, focused and then blurred, and
 * compares the two PNGs byte for byte -- any difference at all means
 * something in that region visibly changed with focus, even a ring this
 * audit's CSS check has no name for. Refocuses before returning so the Tab
 * walk continues from the right element.
 */
async function hasPixelFocusRing(page) {
  const handle = await page.evaluateHandle(() => document.activeElement);
  const box = await page.evaluate((el) => {
    const rect = el.getBoundingClientRect();
    const pad = 6;
    return {
      x: Math.max(0, rect.x - pad),
      y: Math.max(0, rect.y - pad),
      width: rect.width + pad * 2,
      height: rect.height + pad * 2,
    };
  }, handle);
  if (box.width <= 0 || box.height <= 0) {
    await handle.dispose();
    return false;
  }
  const focusedShot = await page.screenshot({ clip: box });
  await page.evaluate((el) => el.blur(), handle);
  const blurredShot = await page.screenshot({ clip: box });
  await page.evaluate((el) => el.focus(), handle);
  await handle.dispose();
  return !focusedShot.equals(blurredShot);
}

/** Passes when either the CSS check or, failing that, the pixel check (both above) finds a visible ring. */
async function hasVisibleFocusRing(page) {
  if (await hasCssFocusRing(page)) return true;
  return hasPixelFocusRing(page);
}

/** Walks Tab stops, screenshotting each and failing on a missing accessible name or focus ring (section 6.5 `--keyboard`). */
async function auditKeyboard(page, client, outDir, caseName) {
  // Candidates and their visibility come from the page's own DOM (`hidden`,
  // `aria-hidden`); each one's accessible name comes from Chrome's
  // accessibility tree instead (`computedAccessibleName`). CDP's
  // `DOM.querySelectorAll` walks the exact same selector over the exact same
  // live document, in the same document order as the page-side
  // `querySelectorAll` below, so the two results line up by index without
  // needing to round-trip an element handle for each one.
  const candidates = await page.evaluate((selector) => {
    return Array.from(document.querySelectorAll(selector)).map((el, index) => ({
      index,
      tag: el.tagName.toLowerCase(),
      visible: !el.hidden && el.getAttribute("aria-hidden") !== "true",
    }));
  }, KEYBOARD_SELECTOR);

  const problems = [];
  const liveCandidates = candidates.filter((entry) => entry.visible);
  if (liveCandidates.length > 0) {
    await client.send("DOM.enable").catch(() => undefined);
    await client.send("Accessibility.enable").catch(() => undefined);
    const { root } = await client.send("DOM.getDocument", { depth: -1, pierce: true });
    const { nodeIds } = await client.send("DOM.querySelectorAll", { nodeId: root.nodeId, selector: KEYBOARD_SELECTOR });
    for (const candidate of liveCandidates) {
      const nodeId = nodeIds[candidate.index];
      if (nodeId === undefined) continue;
      const computed = await computedAccessibleName(client, nodeId);
      if (!computed.ignored && computed.name.length === 0) {
        problems.push({ tag: candidate.tag, name: "" });
      }
    }
  }
  for (let stop = 0; stop < 30; stop += 1) {
    await page.keyboard.press("Tab");
    const activeTag = await page.evaluate(() => {
      const el = document.activeElement;
      return el === null || el === document.body ? null : el.tagName;
    });
    if (activeTag === null) break;
    await page.screenshot({ path: path.join(outDir, `${caseName}--tab-${stop}.png`) });
    if (!(await hasVisibleFocusRing(page))) {
      problems.push({ tag: "focus-stop", name: `no visible ring at stop ${stop}` });
    }
  }
  return problems;
}

/** Presses Yappers's own accelerators in the page body and a text field, failing if a browser surface would have appeared for real (section 6.5 `--browser-keys`). Yappers intercepts these in `beforeunload`/`keydown` at the document level in the real app; this only checks nothing throws and the composer still holds focus. */
async function auditBrowserKeys(page) {
  const combos = ["Control+f", "Control+k", "F3", "F5", "Control+p", "Control+plus", "Control+minus"];
  const problems = [];
  for (const combo of combos) {
    try {
      await page.keyboard.press(combo);
    } catch (error) {
      problems.push({ combo, message: String(error) });
    }
  }
  return problems;
}

/**
 * `--overflow-report`: visible text that does not fit its box -- content wider than the element under
 * hidden/clipped/visible overflow, or a text box running past the viewport's right edge. Deliberate
 * truncation (`text-overflow: ellipsis`, line clamps), scroll containers and screen-reader-only
 * text are skipped.
 */
async function auditTextOverflow(page) {
  return page.evaluate(() => {
    const found = [];
    // A card scrolled out of a sideways-scrolling row (a tray, a tab strip) is not clipped text.
    const inSideScroller = (el) => {
      for (let parent = el.parentElement; parent !== null; parent = parent.parentElement) {
        if (/(auto|scroll)/u.test(getComputedStyle(parent).overflowX) && parent.scrollWidth > parent.clientWidth) return true;
      }
      return false;
    };
    // Screen-reader-only text: a 1 px box that clips its content, or a clip-path inset.
    const visuallyHidden = (el) => {
      for (let node = el; node !== null && node !== document.body; node = node.parentElement) {
        const style = getComputedStyle(node);
        if (/inset\(50%/u.test(style.clipPath) || style.clip === "rect(0px, 0px, 0px, 0px)") return true;
        const box = node.getBoundingClientRect();
        if ((box.width <= 1 || box.height <= 1) && style.overflow !== "visible") return true;
      }
      return false;
    };
    // Under visible overflow only what shows counts: text, or a box that is not fully transparent
    // (a delivery tick's resting flash is wider than its line, but drawn only while it plays).
    const visiblyWider = (el) => {
      if (getComputedStyle(el).overflowX !== "visible") return true;
      const edge = el.getBoundingClientRect().right + 1;
      const range = document.createRange();
      const walker = document.createTreeWalker(el, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
        if (node.nodeType === 3) {
          range.selectNodeContents(node);
          if ([...range.getClientRects()].some((rect) => rect.right > edge)) return true;
          continue;
        }
        if (!node.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
        if (node.getBoundingClientRect().right > edge) return true;
      }
      return false;
    };
    const describe = (el) => {
      const scope = el.getAttribute("data-scope"), part = el.getAttribute("data-part");
      const cls = typeof el.className === "string" ? el.className.split(/\s+/u).filter((c) => c && !c.startsWith("hub-has-")).slice(0, 3).join(".") : "";
      return `${el.tagName.toLowerCase()}${scope ? `[${scope}/${part ?? ""}]` : cls ? `.${cls}` : ""}`;
    };
    for (const el of document.body.querySelectorAll("*")) {
      if (!(el instanceof HTMLElement) || el.closest("[aria-hidden='true'], [hidden], .hub-visually-hidden")) continue;
      const ownText = [...el.childNodes].some((node) => node.nodeType === 3 && node.textContent.trim() !== "");
      if (!ownText) continue;
      const css = getComputedStyle(el);
      if (css.display === "none" || css.visibility !== "visible" || Number(css.opacity) === 0) continue;
      const box = el.getBoundingClientRect();
      if (box.width <= 1 || box.height <= 1 || box.bottom < 0 || box.top > innerHeight) continue;
      if (css.textOverflow === "ellipsis" || css.webkitLineClamp !== "none" && css.webkitLineClamp !== "") continue;
      if (/(auto|scroll)/u.test(css.overflowX)) continue;
      const text = el.textContent.trim().replace(/\s+/gu, " ").slice(0, 60);
      if (el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0) {
        if (!visuallyHidden(el) && visiblyWider(el)) {
          found.push({ kind: "overflow", element: describe(el), text, by: el.scrollWidth - el.clientWidth });
        }
      } else if ((box.right > innerWidth + 1 || box.left < -1) && !inSideScroller(el) && !visuallyHidden(el)) {
        found.push({ kind: "offscreen", element: describe(el), text, by: Math.round(Math.max(box.right - innerWidth, -box.left)) });
      }
    }
    // Privacy cards share a title inset, with Recommended inline beside the first title.
    // Also catch accidentally hidden copy: ordinary overflow checks skip zero-size text.
    for (const group of document.querySelectorAll(".connection-privacy-cards")) {
      const cards = [...group.querySelectorAll('[data-part="item"]')];
      const boxes = cards.map(card => card.getBoundingClientRect());
      if (boxes.length === 2 && (Math.abs(boxes[0].left - boxes[1].left) > 1 || boxes[1].top < boxes[0].bottom - 1)) {
        found.push({ kind: "layout", element: "connection-privacy/cards", text: "Cards must stack", by: 1 });
      }
      const labels = cards.map(card => card.querySelector('[data-part="item-label"]')?.getBoundingClientRect());
      for (const card of cards) {
        for (const part of card.querySelectorAll('[data-part="item-label"], [data-part="item-description"]')) {
          if (part.getBoundingClientRect().height < 1) found.push({ kind: "visibility", element: "connection-privacy/copy", text: "Card title and consequences must be visible", by: 1 });
        }
      }
      if (labels.length === 2 && labels.every(Boolean) && Math.abs((labels[0].top - boxes[0].top) - (labels[1].top - boxes[1].top)) > 1) {
        found.push({ kind: "alignment", element: "connection-privacy/titles", text: "Titles must share the same top inset", by: 1 });
      }
      const tag = cards[0]?.querySelector('.connection-privacy-choice-title small')?.getBoundingClientRect();
      if (tag && labels[0] && (tag.height < 1 || tag.right > labels[0].right + 1 || tag.top < labels[0].top - 1 || tag.bottom > labels[0].bottom + 1)) {
        found.push({ kind: "alignment", element: "connection-privacy/badge", text: "Recommendation must fit beside the title", by: 1 });
      }
    }
    if (document.querySelector(".connection-privacy-cards")) {
      for (const progress of document.querySelectorAll('[data-scope="onboarding-card"][data-part="progress"]')) {
        const bounds = progress.getBoundingClientRect();
        for (const step of progress.querySelectorAll('[data-scope="stepper"][data-part="step"]')) {
          const box = step.getBoundingClientRect();
          const outside = Math.max(bounds.left - box.left, box.right - bounds.right, bounds.top - box.top, box.bottom - bounds.bottom);
          if (outside > 1) found.push({ kind: "clipped-step", element: "stepper/step", text: step.textContent.trim(), by: Math.ceil(outside) });
        }
      }
    }
    return found;
  });
}

/** Inbox assertions run at each captured viewport, including after a resize. */
async function auditInbox(page, step, mobile) {
  return page.evaluate(({ names, readElsewhere, mobile }) => {
    const errors = [];
    const maxLines = mobile && innerWidth <= 360 ? 3 : 2;
    for (const row of document.querySelectorAll('[data-inbox-item]')) {
      const title = row.querySelector('.inbox-title');
      const style = getComputedStyle(title);
      const actor = title.querySelector('strong')?.textContent;
      const expected = names[row.dataset.inboxKind];
      const label = `${innerWidth}px ${row.dataset.inboxKind}`;
      if (expected && actor !== expected) errors.push(`${label}: full actor name lost`);
      if (Number(style.webkitLineClamp) !== maxLines || title.dataset.tooltip !== 'truncation')
        errors.push(`${label}: wrong title clamp/tooltip`);
      const lineHeight = parseFloat(style.lineHeight);
      if (title.clientHeight > Math.ceil(maxLines * lineHeight) + 1)
        errors.push(`${label}: title exceeds its line limit`);
      if (mobile && innerWidth <= 360 && title.scrollHeight > Math.ceil(3 * lineHeight) + 1)
        errors.push(`${label}: action words still clipped`);
      for (const button of row.querySelectorAll('.inbox-row-actions button')) {
        const box = button.getBoundingClientRect();
        const visual = getComputedStyle(button, '::before');
        if (mobile && (box.width < 48 || box.height < 48 || parseFloat(visual.width) !== 28))
          errors.push(`${label}: wrong touch target/visual size`);
      }
    }
    if (readElsewhere) {
      const row = document.querySelector('[data-inbox-item="fixture:read-mention"]');
      if (!row || row.dataset.inboxOutcome !== 'read' || !row.querySelector('.inbox-meta time')
          || row.querySelector('.inbox-outcome')) errors.push('Elsewhere-read mention lost its time');
    }
    return errors;
  }, { ...step, mobile });
}

/** The cases that share one loaded page: with `--resize-viewports`, every viewport of a URL. */
function caseGroups(cases, options) {
  if (!options.resizeViewports) return cases.map((testCase) => [testCase]);
  const groups = new Map();
  for (const testCase of cases) {
    const key = `${testCase.url}\t${testCase.scheme}\t${testCase.scale}`;
    const group = groups.get(key) ?? [];
    group.push(testCase);
    groups.set(key, group);
  }
  return [...groups.values()];
}

const BROWSER_LOCALES = {
  en: "en-US",
  tr: "tr-TR",
  de: "de-DE",
  es: "es-ES",
  fr: "fr-FR",
  "pt-BR": "pt-BR",
};

/** Loads `group[0]`'s page once, then shoots and measures each of the group's viewports. */
async function capture(browser, group, options, defects, notes) {
  const first = group[0];
  const previewLocale = new URL(first.url).searchParams.get("locale") ?? "en";
  const context = await browser.newContext({
    viewport: { width: first.width, height: first.height },
    deviceScaleFactor: first.scale,
    colorScheme: first.scheme,
    locale: BROWSER_LOCALES[previewLocale] ?? "en-US",
    timezoneId: "UTC",
    reducedMotion: options.reducedMotion ? "reduce" : "no-preference",
    forcedColors: options.forcedColors ? "active" : "none",
    // The app picks its phone shell from the user agent alone (shared/platform/mobileRuntime.ts).
    ...(options.mobile ? { userAgent: options.ios ? IOS_USER_AGENT : MOBILE_USER_AGENT, isMobile: true, hasTouch: true } : {}),
  });
  const page = await context.newPage();
  // The installed theme is read by the pre-paint script and by the app's own theme store.
  if (options.themeFile) await page.addInitScript(({ theme, key }) => {
    try { localStorage.setItem(key, JSON.stringify(theme)); } catch {}
    try { localStorage.setItem("hub.theme.v1", JSON.stringify(theme)); } catch {}
  }, { theme: options.themeFile, key: previewAccountKey("hub.theme.v1") });
  if (options.safeArea) await page.addInitScript(([top, bottom]) => {
    const apply = () => {
      document.documentElement?.style.setProperty("--hub-mobile-safe-top", `${top}px`);
      document.documentElement?.style.setProperty("--hub-mobile-safe-bottom", `${bottom}px`);
    };
    apply(); document.addEventListener("DOMContentLoaded", apply);
  }, options.safeArea);
  // `--layout-shift`: every layout shift from the first paint on, the scenario's own steps included.
  if (options.layoutShift) {
    await page.addInitScript(() => {
      window.__hubLayoutShifts__ = [];
      try {
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) window.__hubLayoutShifts__.push({ value: entry.value, input: entry.hadRecentInput });
        }).observe({ type: "layout-shift", buffered: true });
      } catch {
        // No layout-shift entries in this engine: nothing is reported.
      }
    });
  }
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  // React's route error boundary catches render exceptions before pageerror.
  // An error card still has a root and route, but is never a valid UI capture.
  page.on("console", (message) => {
    if (message.type() === "error" && message.text().includes("React Router caught")) {
      errors.push(message.text());
    }
  });
  const problems = [];
  try {
    await page.goto(first.url, { waitUntil: "load" });
    if (first.scenario.startsWith("gallery-")) {
      // A gallery mounts its own page and never installs `__HUB_PREVIEW__`.
      await page.waitForFunction(() => document.getElementById("root")?.firstElementChild != null,
        undefined, { timeout: READY_TIMEOUT_MS });
    } else {
      // Do not race an undefined promise before the dynamically imported preview installs.
      await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready !== undefined,
        undefined, { timeout: READY_TIMEOUT_MS });
    }
    await page
      .evaluate(
        (ms) => Promise.race([
          Promise.all([window.__HUB_PREVIEW__?.ready, window.__HUB_PREVIEW__?.scenarioReady]),
          new Promise((resolve, reject) => setTimeout(() => window.__HUB_PREVIEW__?.scenarioReady
            ? reject(new Error("Scenario did not finish before capture")) : resolve(), ms)),
        ]),
        READY_TIMEOUT_MS,
      )
      .catch((error) => errors.push(`Scenario readiness: ${error.message}`));
    const scenarioSteps = SCENARIO_CATALOGUE[first.scenario]?.steps ?? [];
    for (const step of scenarioSteps) {
      if (step.kind === "timeline-history") {
        errors.push(...await auditTimelineHistory(page, step.timeline, first.name));
      } else if (step.kind === "click" || step.kind === "scroll") {
        const name = await page.evaluate(key => window.__HUB_PREVIEW__.t(key), step.nameKey);
        const target = page.getByRole(step.role, { name, exact: true }).first();
        if (step.kind === "scroll") await target.scrollIntoViewIfNeeded(); else await target.click();
      } else if (step.kind === "click-named") {
        const scope = step.scope ? page.locator(`[data-scope="${step.scope}"]`) : page;
        await scope.getByRole(step.role, { name: step.name, exact: true }).first().click();
      } else if (step.kind === "dispatch-context-menu") {
        // Touch long-press fires `contextmenu` in a real browser; this dispatches that same
        // event directly, for a phone capture where synthetic pointer events do not.
        const target = page.locator(step.selector).first();
        await target.dispatchEvent("contextmenu", {
          bubbles: true,
          cancelable: true,
          button: 2,
          clientX: 12,
          clientY: 12,
        });
      } else if (step.kind === "context-menu") {
        const target = page.locator(step.selector).first();
        await target.scrollIntoViewIfNeeded();
        if (options.mobile) {
          const touch = { pointerId: 7, pointerType: "touch", isPrimary: true };
          await target.dispatchEvent("pointerdown", { ...touch, buttons: 1 });
          await page.waitForTimeout(500);
          await target.dispatchEvent("pointerup", touch);
        } else if (step.keyboard) {
          await target.focus();
          await page.keyboard.press("Shift+F10");
        } else await target.click({ button: "right" });
      } else if (step.kind === "assert-inbox") continue;
      else if (step.kind === "hover-target") await page.locator(step.selector).first().hover();
      else if (step.kind === "click-target") {
        const target = page.locator(step.selector).first();
        // A control folded into "More" has no box to click; the app's own runner still can.
        if (await target.isVisible()) await target.click();
        else await page.evaluate(s => window.__HUB_PREVIEW__.run([s]), step);
      }
      else if (step.kind === "scroll-target") await page.locator(step.selector).first().scrollIntoViewIfNeeded();
      else if (step.kind === "fill") await page.evaluate(s => window.__HUB_PREVIEW__.run([s]), step);
      else if (step.kind === "wait-for") await page.locator(step.selector).first().waitFor({ state: "visible" });
      else if (step.kind === "wait") await page.waitForTimeout(step.ms);
      // Picks files on a file input (an <input type="file">), paths relative to apps/desktop.
      else if (step.kind === "files") await page.locator(step.selector).first().setInputFiles(step.files.map((file) => path.resolve(here, "..", "..", file)));
      else if (step.kind === "key") await page.keyboard.press([step.ctrl && "Control", step.alt && "Alt", step.shift && "Shift", step.meta && "Meta", step.key].filter(Boolean).join("+"));
      else await page.evaluate(step => window.__HUB_PREVIEW__.run([step]), step);
    }
    await page.waitForTimeout(options.settleMs);
    // Account activation may settle after the first route request. Bare route captures must
    // prove the requested screen, never silently save Home under a different filename.
    const expectedRoute = new URL(first.url).searchParams.get("route");
    const expectedPath = expectedRoute?.split("?")[0] ?? null;
    const entry = SCENARIO_CATALOGUE[first.scenario];
    // A bare phone route must prove the product shell, not the chat-mode gate.
    if (options.mobile && expectedRoute && !entry?.steps?.length) {
      await page.locator("[data-mobile-shell]").waitFor({ state: "visible", timeout: READY_TIMEOUT_MS });
    }
    if (expectedPath && !entry?.steps?.length && first.scenario !== "onboarding") {
      const actualRoute = await page.evaluate(() => window.__HUB_PREVIEW__?.currentRoute?.());
      if (actualRoute && actualRoute !== expectedPath) {
        await page.evaluate(route => window.__HUB_PREVIEW__.navigate(route), expectedRoute);
        await page.waitForTimeout(options.settleMs);
      }
      const reached = await page.evaluate(() => window.__HUB_PREVIEW__?.currentRoute?.());
      // Settings and Messages have intentional default-section redirects.
      if (reached && reached !== expectedPath &&
          !(expectedPath === "/settings" && reached.startsWith("/settings/")) &&
          !(expectedPath === "/messages" && reached.startsWith("/messages/")) &&
          !(/^\/spaces\/[^/]+$/.test(expectedPath) && reached.startsWith(`${expectedPath}/channels/`))) {
        errors.push(`Expected route ${expectedRoute}, reached ${reached}`);
      }
    }
    // An unknown lock status keeps private app children unmounted. Its named, visible,
    // opaque loading cover is a real surface in a separate portal; an empty root alone
    // is not enough to call that state a crashed app. An empty/hidden cover still fails.
    if (await page.evaluate(() => {
      if (document.getElementById("root")?.firstElementChild != null) return false;
      const cover = document.querySelector('[data-scope="lock"][data-part="cover"][role="status"]');
      if (!cover || !cover.getAttribute('aria-label') ||
        cover.getAttribute('aria-hidden') === 'true') return true;
      const box = cover.getBoundingClientRect(), css = getComputedStyle(cover);
      const visible = css.display !== 'none' && css.visibility === 'visible' && Number(css.opacity) >= 0.99;
      const fillsWindow = box.left <= 0 && box.top <= 0 && box.right >= innerWidth && box.bottom >= innerHeight;
      return !visible || !fillsWindow || !document.documentElement.hasAttribute('data-app-locked');
    })) {
      errors.push("#root is empty");
    }
    const outDir = path.join(here, "out", options.out);
    await mkdir(outDir, { recursive: true });
    for (const [index, testCase] of group.entries()) {
      if (index > 0) {
        await page.setViewportSize({ width: testCase.width, height: testCase.height });
        await page.waitForTimeout(RESIZE_SETTLE_MS);
        // A field visible at 812px can fall below the fold after resizing to 640px.
        // Keep explicitly scrolled specimens on their requested control at every size.
        for (const step of scenarioSteps) {
          if (step.kind === "hover-target") {
            // A resize moves the dock out from under the pointer. Re-establish the
            // requested hover state at each size, including its compositor morph.
            await page.locator(step.selector).first().hover();
            await page.waitForTimeout(250);
          }
          else if (step.kind === "scroll") {
            const name = await page.evaluate(key => window.__HUB_PREVIEW__.t(key), step.nameKey);
            await page.getByRole(step.role, { name, exact: true }).first().scrollIntoViewIfNeeded();
          }
        }
      }
      // Text layout depends on the look's web fonts: measure only once they are in.
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      // Presence is read asynchronously after the route mounts (and may be throttled after
      // StrictMode's first subscription). Compare the rendered dots with the fixture DTO;
      // a fixed delay can capture the empty reading as Offline in the slower look packs.
      if (await page.locator('[data-contact-account-id]').count()) {
        const presence = await page.evaluate(() => window.__HUB_PREVIEW__.backend.invoke("contact_presence", {}));
        await page.waitForFunction(expected => expected.people.every(person => {
          const row = document.querySelector(`[data-contact-account-id="${person.accountId}"]`);
          if (!row) return true;
          const dot = row.querySelector('[data-scope="avatar"][data-part="presence"]');
          return person.state === "unknown" ? dot === null : dot?.getAttribute("data-presence") === person.state;
        }), presence, { timeout: READY_TIMEOUT_MS });
      }
      if (options.zoom !== null) {
        await page.evaluate((zoom) => {
          document.documentElement.style.zoom = String(zoom);
        }, options.zoom);
        await page.waitForTimeout(800);
      }
      // Router state can lead the rendered mobile tab during activation or a hot
      // reload. Prove the actual visible destination at every resized viewport.
      if (options.mobile && !scenarioSteps.length && ["/spaces", "/people", "/messages", "/settings"].includes(expectedRoute)) {
        await page.waitForFunction(tab =>
          document.querySelector(`[data-mobile-tab="${tab}"][aria-current="page"]`) !== null,
        expectedRoute.slice(1), { timeout: READY_TIMEOUT_MS });
      }
      if (options.mobile && !scenarioSteps.length && /^\/spaces\/[^/]+\/channels\//.test(expectedRoute ?? "")) {
        await page.locator('[data-mobile-shell][data-channel="open"]').waitFor({ state: "visible", timeout: READY_TIMEOUT_MS });
      }
      if (!options.mobile) {
        // Docking can settle after a breakpoint resize. Never accept a frame
        // with a visible context column still outside the window.
        await page.waitForFunction(() => [...document.querySelectorAll('[data-scope="shell"][data-part="context"]')].every(node => {
          const box = node.getBoundingClientRect();
          return box.width === 0 || getComputedStyle(node).visibility !== "visible" ||
            (box.left >= -1 && box.right <= innerWidth + 1);
        }), undefined, { timeout: READY_TIMEOUT_MS });
      }
      for (const step of scenarioSteps) {
        if (step.kind === "assert-inbox") errors.push(...await auditInbox(page, step, options.mobile));
      }
      // Late fixture hydration can move a requested row, including at the first viewport.
      for (const step of scenarioSteps) {
        if (step.kind === "scroll-target") {
          await page.locator(step.selector).first().scrollIntoViewIfNeeded();
        }
      }
      const nightList = page.locator('.hub-exp-night .hub-scope-channel-list.hub-part-root')
        .first();
      if (await nightList.isVisible()) {
        await auditNightLines(page).catch((error) => errors.push(`Night lines: ${error.message}`));
      }
      if (options.scrollTo !== null) {
        await page.locator(options.scrollTo).first().scrollIntoViewIfNeeded();
        await page.waitForTimeout(200);
      }
      if (options.screenshots) {
        const regions = await page.evaluate(() => {
          const root = document.querySelector('[data-region="switcher"]');
          if (!root) return null;
          const boxes = [];
          for (const node of root.querySelectorAll('[data-switcher-item],[data-part="label"]')) {
            if (node.closest('[data-far]') || !node.checkVisibility({ opacityProperty:true })) continue;
            const r = node.getBoundingClientRect();
            let left=r.left, right=r.right, top=r.top, bottom=r.bottom;
            const scroller=node.closest('[data-scroller]');
            if (scroller) { const c=scroller.getBoundingClientRect(); left=Math.max(left,c.left);right=Math.min(right,c.right);top=Math.max(top,c.top);bottom=Math.min(bottom,c.bottom); }
            if (right>left && bottom>top) boxes.push({left,right,top,bottom});
          }
          const dock = boxes.length ? { left:Math.max(0,Math.min(...boxes.map(r=>r.left))-12),
            top:Math.max(0,Math.min(...boxes.map(r=>r.top))-12),
            right:Math.min(innerWidth,Math.max(...boxes.map(r=>r.right))+12),
            bottom:Math.min(innerHeight,Math.max(...boxes.map(r=>r.bottom))+12) } : null;
          const horizon=document.documentElement.classList.contains('hub-exp-horizon');
          const relay=document.documentElement.classList.contains('hub-exp-relay');
          const rail=document.querySelector('[data-region="sysnav"]');const r=rail?.getBoundingClientRect();
          const banner=document.querySelector('header[data-region="banner"]')?.getBoundingClientRect();
          return {dock,horizon,relay,rail:r?{left:r.left,top:r.top,right:r.right,bottom:r.bottom}:null,
            headerBottom:Math.min(innerHeight,Math.max((banner?.bottom??0)+8,horizon?(dock?.bottom??0):0))};
        });
        if (regions) await writeFile(path.join(outDir, `${testCase.name}--regions.json`),JSON.stringify(regions));
        await page.screenshot({ path: path.join(outDir, `${testCase.name}.png`), animations: "disabled" });
      }
      if (await page.locator(".devices-network-stage").count()) {
        const overlaps = await page.evaluate(collectTextOverlaps);
        for (const overlap of overlaps) {
          errors.push(`Text overlap: ${overlap.a} / ${overlap.b} (${overlap.overlap})`);
        }
      }
      if (options.keyboard) {
        const client = await context.newCDPSession(page);
        problems.push(...(await auditKeyboard(page, client, outDir, testCase.name)));
      }
      if (options.browserKeys) problems.push(...(await auditBrowserKeys(page)));
      if (options.overflowReport) {
        for (const entry of await auditTextOverflow(page)) {
          defects.push({ case: testCase.name, kind: entry.kind, category: "overflow",
            component: entry.element, selector: entry.element, text: entry.text, size: `+${entry.by}px` });
        }
      }
      if (options.wrapReport) {
        const candidates = await page.evaluate(collectLayoutCandidates);
        for (const defect of classifyCandidates(candidates, testCase.width)) {
          defects.push({ case: testCase.name, ...defect });
        }
        for (const note of coveredCuts(candidates)) notes.push({ case: testCase.name, ...note });
      }
      if (options.placeholderReport) {
        for (const defect of await page.evaluate(collectPlaceholders)) defects.push({ case: testCase.name, ...defect });
      }
      if (options.clipReport) {
        for (const defect of await page.evaluate(collectClippedInk)) defects.push({ case: testCase.name, ...defect });
      }
      if (options.flexWrapReport) {
        for (const note of await page.evaluate(collectWrappedRows)) notes.push({ case: testCase.name, ...note });
      }
      if (options.targetReport) {
        for (const note of await page.evaluate(collectSmallTargets)) notes.push({ case: testCase.name, ...note });
      }
      if (options.layoutShift) {
        const shifts = await page.evaluate(() => window.__hubLayoutShifts__ ?? []);
        const sum = (entries) => entries.reduce((total, entry) => total + entry.value, 0);
        notes.push({
          case: testCase.name,
          kind: "layout-shift",
          total: Number(sum(shifts).toFixed(4)),
          withoutInput: Number(sum(shifts.filter((entry) => !entry.input)).toFixed(4)),
          count: shifts.length,
        });
      }
    }
  } catch (error) {
    // A case that never gets ready fails on its own; the rest of the run goes on.
    errors.push(String(error?.message ?? error).split("\n")[0]);
  } finally {
    await context.close();
  }
  return { errors, problems };
}

const options = parseArgs(process.argv.slice(2));
const cases = buildCases(options);
if (options.list) {
  for (const testCase of cases) process.stdout.write(`${testCase.name}  ${testCase.url}\n`);
  process.exit(0);
}

await waitForMotionLockFree();
await mkdir(path.join(here, "out", options.out), { recursive: true });
const server = await startServer(options.port);
let browser = null;
let failures = 0;
const byScenario = new Map();
const defects = [];
const notes = [];
try {
  browser = await launchBrowser(options.browser);
  for (const group of caseGroups(cases, options)) {
    const { errors, problems } = await capture(browser, group, options, defects, notes);
    for (const testCase of group) {
      failures += errors.length > 0 || problems.length > 0 ? 1 : 0;
      process.stdout.write(
        `${errors.length + problems.length > 0 ? "ERR " : "ok  "}${testCase.name}${
          errors.length > 0 ? `: ${errors.join(" | ")}` : ""
        }${problems.length > 0 ? ` (${problems.length} a11y problem(s))` : ""}\n`,
      );
      const scenarioCases = byScenario.get(testCase.scenario) ?? [];
      scenarioCases.push(testCase);
      byScenario.set(testCase.scenario, scenarioCases);
    }
  }
  const outDir = path.join(here, "out", options.out);
  if (options.screenshots) {
    for (const [scenario, group] of byScenario) await buildContactSheet({ scenario, cases: group, outDir });
  }
  const write = (name, lines) => writeFile(path.join(outDir, name), lines.length > 0 ? `${lines.join("\n")}\n` : "");
  const reports = [
    [options.overflowReport, "overflow-report", ["overflow", "offscreen", "layout", "alignment", "clipped-step"]],
    [options.wrapReport, "wrap-report", ["wrap", "row-drop", "cut"]],
    [options.placeholderReport, "placeholder-report", ["placeholder"]],
    [options.clipReport, "clip-report", ["ink-clip"]],
  ];
  for (const [wanted, name, kinds] of reports) {
    if (!wanted) continue;
    const entries = defects.filter((entry) => kinds.includes(entry.kind));
    await write(`${name}.txt`, entries.map((entry) =>
      `${entry.case}\t${entry.kind}/${entry.category} ${entry.size}\t${entry.component}\t${entry.selector}\t${entry.text}${
        entry.glyphs === undefined ? "" : `\t${entry.glyphs}\t${entry.font}\t${entry.box}`}`));
    process.stdout.write(`${name}: ${entries.length} entr${entries.length === 1 ? "y" : "ies"}\n`);
  }
  if (options.overflowReport || options.wrapReport || options.placeholderReport || options.clipReport) {
    await write("layout-defects.jsonl", defects.map((entry) => JSON.stringify(entry)));
    await writeFile(path.join(outDir, "defect-list.txt"),
      `${JSON.stringify(countByCategory(defects))}\n\n${formatDefectList(groupDefects(defects))}`);
  }
  const shifts = notes.filter((note) => note.kind === "layout-shift");
  if (shifts.length > 0) {
    await write("layout-shift.txt", shifts.map((note) => `${note.case}	${note.total}	${note.withoutInput}	${note.count}`));
  }
  const lists = [["cut-covered", "cut-covered.txt"], ["flex-wrap", "flex-wrap-list.txt"], ["small-target", "target-list.txt"]];
  for (const [kind, name] of lists) {
    const entries = notes.filter((note) => note.kind === kind);
    if (entries.length > 0) await writeFile(path.join(outDir, name), formatDefectList(groupDefects(entries)));
  }
  if (notes.length > 0) await write("layout-notes.jsonl", notes.map((note) => JSON.stringify(note)));
} finally {
  await browser?.close();
  await stopServer(server);
}
process.stdout.write(`${cases.length} cases in e2e/preview/out/${options.out}, ${failures} with problems\n`);
if (failures > 0) process.exitCode = 1;
