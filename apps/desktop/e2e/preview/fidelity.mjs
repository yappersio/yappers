// Current-product quality by default (2026-10-07 owner's updated brief).
// --mode concept preserves the historical strict comparison below.
// Measures how far an implemented screen is from its approved concept mockup
// (docs/design/mockups/<exp>/index.html; the owner's rule of 2026-09-25 and
// 2026-09-26: every theme matches its concept 1:1). For each run it freezes
// and captures the mockup state and the preview harness's matching scenario
// (`mockup-<exp>-<state>`) at 1440x900, then reports
//
//   - element deltas, the main instrument: every pair in
//     e2e/preview/fidelity/<exp>.json (a mockup selector and an app
//     selector) compared by box, type, colour (CIEDE2000), radius, border,
//     shadow (structurally) and opacity, with the platform font that really
//     rendered each element's text (CDP);
//   - pixel deltas: a per-pixel YIQ distance computed in the browser with
//     canvases, a heatmap, a 50 % onion skin, a side-by-side sheet and
//     scores on a 24x15 grid of 60 px tiles;
//
// into e2e/preview/out/<--out>/<exp>-<state>[-<at>]/report.md and
// report.json. Exits 1 when any mapped element is missing or out of
// tolerance, so a theme pack can loop on it; 2 on a tool error.
//
//   node e2e/preview/fidelity.mjs --experience sky --state chat [--look sky-light]
//     [--port 1430] [--scale 1] [--at 0.25,0.5,0.75] [--time 1200]
//     [--threshold 0.1] [--out fidelity] [--determinism] [--outline]
//
// `--experience` and `--state` take lists (`all` for every experience);
// `--at` applies to `--state portal`. Freezing is fidelity-page.mjs's
// virtual clock: see the README's "Fidelity" section for how it works and
// what it cannot freeze.

import { spawn } from "node:child_process";
import { access, mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { chromium } from "playwright-core";

import { launchBundledChromium } from "../visual/compare.mjs";
import {
  compareImages,
  countDifferentPixels,
  installFidelityClock,
  outlinePage,
  probeElements,
  watchPreviewReady,
} from "./fidelity-page.mjs";
import { accountId, BASE_TIME_MS } from "./ids.mjs";
import { waitForMotionLockFree } from "./motion.mjs";
import { QUALITY_STATES, runQuality } from "./quality-runner.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const mockupDir = path.join(repoRoot, "docs", "design", "mockups");
const mappingDir = path.join(here, "fidelity");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const edgePath = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";

const EXPERIENCES = ["sky", "night", "lens", "horizon", "pixel", "relay"];
const STATES = ["chat", "voice", "portal", "messages"];
/** The "messages" state's own peer (the `default` scenario's own Aiko history, `fixtures/direct.mjs`); a real conversation with real timeline content, not a mockup-<exp> world. */
const MESSAGES_STATE_ROUTE = `/messages/classic/${accountId("aiko")}`;
const VIEWPORT = { width: 1440, height: 900 };
const DEFAULT_PORT = 1430;
/**
 * The virtual moment every capture is taken at, unless the mapping or
 * `--time` says otherwise: after the mockups' entrance (sky's sheets rise by
 * 900 ms), before their first scripted live event (night's typing at 1300 ms).
 */
const DEFAULT_TIME_MS = 1200;
/** One virtual frame. */
const FRAME_MS = 1000 / 60;
/**
 * The mockup renders one virtual frame in this many while it advances; every
 * frame still runs its timers, rAF callbacks and animation poses.
 */
const MOCKUP_RENDER_EVERY = 6;
/**
 * In manual mode the app runs frames until no one-shot timer is due within
 * this window (its mocked backend's answers have landed)...
 */
const APP_QUIET_MS = 300;
/** ...but at most this many frames. */
const APP_MAX_FRAMES = 120;
const RANDOM_SEED = 0x5eed;
const TILE_CSS_PX = 60;
const WORST_TILES = 12;
const PORTAL_TIMEOUT_MS = 10_000;
/**
 * Relay's place card (`decor/SpaceHeader.tsx`'s `PlaceCanvas`) draws its
 * door's world art in a `useLayoutEffect` gated on the texture cache, not on
 * an `<img>` `settleMedia` already waits out: on a fresh profile the world
 * bitmap is still baking (`worldBakeQueue.ts`'s idle chain) when
 * `enterManual`'s generic timer-quiet wait already reports quiet (the bake's
 * own promise chain is between two of its idle-scheduled steps, so nothing
 * is due), and the canvas stays blank -- black over the shell's dark
 * background (round 5, item 5). `data-ready` is the one signal the canvas
 * itself already carries once it has drawn (`data-ready=""`, present only
 * once its `art.status` is `"bitmap"`), so this waits on that directly
 * rather than growing another timing heuristic. A no-op wherever relay is
 * not the active experience: the selector then matches nothing.
 */
const RELAY_PLACE_ART_TIMEOUT_MS = 5_000;

/** Tolerances (the brief of 2026-09-26): geometry within 1 px, type and colour exact (a colour within CIEDE2000 1). */
const TOLERANCE = {
  geometryPx: 1,
  fontSizePx: 0.05,
  lineHeightPx: 0.05,
  letterSpacingPx: 0.05,
  deltaE: 1,
  alpha: 0.01,
  borderWidthPx: 0.5,
  shadowPx: 0.5,
  opacity: 0.01,
};

// ---- options ----

function list(value) {
  return value.split(",").map((entry) => entry.trim()).filter((entry) => entry.length > 0);
}

function parseArgs(argv) {
  const options = {
    mode: "quality",
    experiences: ["sky"],
    states: ["chat"],
    look: null,
    port: DEFAULT_PORT,
    scale: 1,
    at: [0.25, 0.5, 0.75],
    timeMs: null,
    threshold: 0.1,
    out: "fidelity",
    determinism: false,
    outline: false,
    locales: ["en", "tr"],
    viewports: [{ width: 1440, height: 900 }, { width: 1060, height: 720 }],
  };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    if (flag === "--determinism") {
      options.determinism = true;
      continue;
    }
    if (flag === "--outline") {
      options.outline = true;
      continue;
    }
    const value = argv[index + 1];
    if (value === undefined) throw new Error(`${flag} needs a value`);
    switch (flag) {
      case "--mode":
        options.mode = value;
        break;
      case "--locale":
        options.locales = list(value);
        break;
      case "--viewport":
        options.viewports = list(value).map((entry) => {
          const match = /^(\d+)x(\d+)$/.exec(entry);
          if (!match) throw new Error(`Invalid viewport ${entry}`);
          return { width: Number(match[1]), height: Number(match[2]) };
        });
        break;
      case "--experience":
        options.experiences = value === "all" ? EXPERIENCES : list(value);
        break;
      case "--state":
        options.states = value === "all" ? ["all"] : list(value);
        break;
      case "--look":
        options.look = value;
        break;
      case "--port":
        options.port = Number(value);
        break;
      case "--scale":
        options.scale = Number(value);
        break;
      case "--at":
        options.at = list(value).map((entry) => (entry === "still" ? entry : Number(entry)));
        break;
      case "--time":
        options.timeMs = Number(value);
        break;
      case "--threshold":
        options.threshold = Number(value);
        break;
      case "--out":
        options.out = value;
        break;
      default:
        throw new Error(`unknown option ${flag}`);
    }
    index += 1;
  }
  for (const experience of options.experiences) {
    if (!EXPERIENCES.includes(experience)) throw new Error(`unknown experience ${experience}`);
  }
  if (!["quality", "concept", "reference"].includes(options.mode)) {
    throw new Error("--mode is quality, reference or concept");
  }
  const states = options.mode === "concept" ? STATES :
    options.mode === "reference" ? ["chat", "voice"] : QUALITY_STATES;
  if (options.states.includes("all")) options.states = states;
  if (options.mode === "reference") {
    if (!argv.includes("--locale")) options.locales = ["en"];
    if (!argv.includes("--viewport")) options.viewports = [VIEWPORT];
    if (options.locales.some((locale) => locale !== "en") ||
      options.viewports.some((view) => view.width !== 1440 || view.height !== 900) || options.scale !== 1) {
      throw new Error("Approved reference contexts are EN, 1440x900, scale 1; use quality for other contexts");
    }
  }
  for (const state of options.states) {
    if (!states.includes(state)) throw new Error(`unknown ${options.mode} state ${state}`);
  }
  if (options.at.some((p) => p !== "still" && !(p >= 0 && p <= 1))) {
    throw new Error("--at takes fractions from 0 to 1, or still");
  }
  if (!(options.scale > 0)) throw new Error("--scale must be positive");
  if (options.mode === "concept" && options.experiences.length > 1 && options.look !== null) {
    throw new Error("--look applies to one experience at a time");
  }
  if (options.locales.some((locale) => !["en", "tr"].includes(locale))) throw new Error("Unsupported locale");
  return options;
}

// ---- mapping files ----

/**
 * `fidelity/<exp>.json`: `look` (the look the app runs in), optional
 * `timeMs`, `portal` (how each side reaches a portal frame) and `pairs`,
 * each `{ label, mockup, app, states? }` with `states` defaulting to chat
 * and voice.
 */
async function loadMapping(experience) {
  const file = path.join(mappingDir, `${experience}.json`);
  const mapping = JSON.parse(await readFile(file, "utf8"));
  if (typeof mapping.look !== "string") throw new Error(`${file}: "look" is required`);
  if (!Array.isArray(mapping.pairs)) throw new Error(`${file}: "pairs" must be an array`);
  const labels = new Set();
  for (const pair of mapping.pairs) {
    for (const key of ["label", "mockup", "app"]) {
      if (typeof pair[key] !== "string" || pair[key] === "") throw new Error(`${file}: a pair needs "${key}"`);
    }
    if (labels.has(pair.label)) throw new Error(`${file}: duplicate label "${pair.label}"`);
    labels.add(pair.label);
    for (const state of pair.states ?? []) {
      if (!STATES.includes(state)) throw new Error(`${file}: "${pair.label}" names unknown state ${state}`);
    }
  }
  return mapping;
}

// ---- server and browser (as capture.mjs) ----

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
  const exited = new Promise((resolve) => server.once("exit", resolve));
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (server.exitCode !== null) throw new Error(`preview server exited with ${server.exitCode}`);
    if (await serverReady(origin)) return { server, exited };
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  server.kill();
  throw new Error("preview server did not start within 30s");
}

async function stopServer(handle) {
  if (handle === null || handle.server.exitCode !== null) return;
  handle.server.kill();
  await Promise.race([handle.exited, new Promise((resolve) => setTimeout(resolve, 5_000))]);
}

async function launchBrowser() {
  const edgeInstalled = await access(edgePath).then(
    () => true,
    () => false,
  );
  // sRGB output and greyscale text antialiasing, so captures do not depend on the monitor's profile;
  // software raster on one thread, because GPU raster of blurred layers varies from run to run.
  const args = [
    "--force-color-profile=srgb",
    "--disable-lcd-text",
    "--hide-scrollbars",
    "--disable-gpu",
    "--num-raster-threads=1",
  ];
  if (edgeInstalled) return chromium.launch({ executablePath: edgePath, headless: true, args });
  return (await launchBundledChromium()).browser;
}

// ---- capture ----

/** What one side of a run loads, and how it reaches its frozen frame. */
function captureSpecs(experience, state, at, mapping, options) {
  const look = options.look ?? mapping.look;
  const scheme = look.endsWith("-light") ? "light" : "dark";
  const timeMs = options.timeMs ?? mapping.timeMs ?? DEFAULT_TIME_MS;
  const portal = mapping.portal ?? null;
  const mockupFile = pathToFileURL(path.join(mockupDir, experience, "index.html")).href;
  // "messages" has no mockup frame of its own (P6's proposal, batch A round
  // item 13): none of the six concepts draw a distinct Direct Messages
  // screen, so it reuses each one's own #chat frame -- the same message
  // timeline styling, just under a different app-side route below.
  let mockupSuffix = state === "messages" ? "#chat" : `#${state}`;
  if (state === "portal" && portal?.mockupUrl) mockupSuffix = portal.mockupUrl.replaceAll("{p}", String(at));
  // "messages" is the `default` scenario's own real conversation, not a
  // mockup-<exp> world: every look renders the same Messages Classic route,
  // skinned by `look` alone, so this is the one state whose app side names
  // no mockup-<exp> scenario at all.
  const scenario = state === "messages" ? "default" : `mockup-${experience}-${state === "portal" ? "chat" : state}`;
  // Explicit, never the machine's own locale (the mockups are always
  // English): capturePage's browser context already forces English
  // (`locale: "en-US"`), but the URL param is the app's own switch
  // (previewUrl.ts, previewBackend.ts's `writeLocalePreference`), and the
  // capturePage guard below fails loudly if either one did not stick.
  // `quality=full` pins ambient "on" and material "glass": launchBrowser's
  // own `--disable-gpu` (below) makes the app detect software rendering and
  // tune both down on a fresh profile, which this tool's own fresh browser
  // context is, every single run.
  const query = new URLSearchParams({ scenario, look, locale: "en", quality: "full" });
  if (state === "messages") query.set("route", MESSAGES_STATE_ROUTE);
  return {
    mockup: {
      kind: "mockup",
      url: `${mockupFile}${mockupSuffix}`,
      label: `mockup ${experience}/index.html${mockupSuffix}`,
      scheme,
      timeMs,
      // At its own still the mockup's `#portal` frame is already exact.
      seek: state === "portal" && portal?.mockupSeek && at !== portal.still ? { code: portal.mockupSeek, p: at } : null,
    },
    app: {
      kind: "app",
      url: `http://127.0.0.1:${options.port}/?${query}`,
      label: `app ${scenario} (${look})`,
      scheme,
      timeMs,
      portal: state === "portal" ? { kind: portal?.kind ?? "space", trigger: portal?.appTrigger ?? null, p: at } : null,
    },
    look,
    timeMs,
  };
}

/** The `:nth-child` chain from a matched element to its first text-bearing descendant, as one selector. */
function textSelector(selector, textPath) {
  if (textPath === null) return null;
  return [`:is(${selector})`, ...textPath.path.map((n) => `:nth-child(${n})`)].join(" > ");
}

/** The platform fonts CDP reports for the text each probe points at, most glyphs first. */
async function renderedFonts(session, probes) {
  await session.send("DOM.enable");
  await session.send("CSS.enable");
  const { root } = await session.send("DOM.getDocument", { depth: 0 });
  const fonts = [];
  for (const probe of probes) {
    const selector = probe.found ? textSelector(probe.selector, probe.textPath) : null;
    if (selector === null) {
      fonts.push(null);
      continue;
    }
    try {
      const { nodeId } = await session.send("DOM.querySelector", { nodeId: root.nodeId, selector });
      if (nodeId === 0) {
        fonts.push(null);
        continue;
      }
      const result = await session.send("CSS.getPlatformFontsForNode", { nodeId });
      fonts.push(
        [...result.fonts].sort((left, right) => right.glyphCount - left.glyphCount).map((font) => font.familyName),
      );
    } catch {
      fonts.push(null);
    }
  }
  return fonts;
}

/**
 * Loads one side in a fresh context with the virtual clock installed,
 * brings it to its frozen frame, screenshots it and probes `selectors`.
 */
async function capturePage(browser, spec, selectors, options) {
  const context = await browser.newContext({
    viewport: VIEWPORT,
    deviceScaleFactor: options.scale,
    colorScheme: spec.scheme,
    locale: "en-US",
    timezoneId: "UTC",
    reducedMotion: "no-preference",
  });
  await context.addInitScript(installFidelityClock, {
    manual: spec.kind === "mockup",
    holdIntervals: spec.kind === "app",
    epochMs: BASE_TIME_MS,
    seed: RANDOM_SEED,
  });
  if (spec.kind === "app") await context.addInitScript(watchPreviewReady);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  let settleFrames = null;
  let portalVariant = null;
  let quality = null;
  // Wall-clock milliseconds per phase, for the report (the capture itself runs on the virtual clock).
  const timings = {};
  let phaseStart = Date.now();
  const mark = (name) => {
    timings[name] = Date.now() - phaseStart;
    phaseStart = Date.now();
  };
  try {
    await page.goto(spec.url, { waitUntil: "load" });
    if (spec.kind === "mockup") {
      await page.evaluate(() => window.__FID__.settleMedia());
      mark("load");
      await page.evaluate(({ ms, dt, every }) => window.__FID__.advance(ms, dt, every), {
        ms: spec.timeMs,
        dt: FRAME_MS,
        every: MOCKUP_RENDER_EVERY,
      });
      if (spec.seek !== null) {
        await page.evaluate(({ code, p }) => new Function("p", code)(p), spec.seek);
        await page.evaluate((dt) => window.__FID__.step(dt), FRAME_MS);
        await page.evaluate((dt) => window.__FID__.step(dt), FRAME_MS);
      }
    } else {
      await page.evaluate(() => window.__FID_READY__);
      await page.evaluate(() => window.__FID__.settleMedia());
      mark("load");
      // The mockups are always English; every app capture must be too,
      // regardless of the machine's own system locale (P3's report of
      // Turkish captures). The context's own `locale: "en-US"` and the URL's
      // `locale=en` above should already guarantee this -- this is the
      // guard, not the fix: it fails loudly instead of silently comparing
      // against the wrong-language strings.
      const htmlLang = await page.evaluate(() => document.documentElement.lang);
      if (!htmlLang.toLowerCase().startsWith("en")) {
        throw new Error(
          `app page rendered with <html lang="${htmlLang}">, not English, at ${spec.url} -- the preview locale did not stick`,
        );
      }
      // Full quality, same reasoning as the locale guard above: this tool's
      // own `--disable-gpu` (launchBrowser) makes the app detect software
      // rendering and tune ambient/material down on this fresh profile
      // unless `?quality=full` (captureSpecs) pinned them first.
      quality = await page.evaluate(() => ({
        material: document.documentElement.dataset.hubMaterial ?? null,
        ambient: document.documentElement.dataset.hubAmbient ?? null,
      }));
      if (quality.material !== "glass" || quality.ambient !== "on") {
        throw new Error(
          `app page rendered material="${quality.material}" ambient="${quality.ambient}", not "glass"/"on", at ${spec.url} -- the graphics safety check auto-tuned it down`,
        );
      }
      if (spec.portal !== null) {
        portalVariant = await freezeAppPortal(page, spec.portal, options.scale);
        mark("portal");
      }
      settleFrames = await page.evaluate(
        ({ dt, age, quiet, max }) => window.__FID__.enterManual(dt, age, quiet, max),
        { dt: FRAME_MS, age: spec.timeMs, quiet: APP_QUIET_MS, max: APP_MAX_FRAMES },
      );
      await page.evaluate(
        (timeout) =>
          window.__FID__.until(
            () => [...document.querySelectorAll('[data-scope="relay-place"]')].every((el) => el.hasAttribute("data-ready")),
            timeout,
          ),
        RELAY_PLACE_ART_TIMEOUT_MS,
      );
    }
    mark("freeze");
    const media = await page.evaluate(() => window.__FID__.settleMedia());
    const png = await page.screenshot({ animations: "allow", caret: "hide" });
    mark("capture");
    const probes = await page.evaluate(probeElements, selectors);
    const session = await context.newCDPSession(page);
    const fonts = await renderedFonts(session, probes);
    probes.forEach((probe, index) => {
      if (probe.found) probe.renderedFonts = fonts[index];
    });
    const outline = options.outline ? await page.evaluate(outlinePage) : null;
    const clock = await page.evaluate(() => ({ vt: window.__FID__.now(), pendingTimers: window.__FID__.pendingTimers() }));
    clock.settleFrames = settleFrames;
    mark("probe");
    return { png, probes, outline, errors, media, clock, timings, portalVariant, quality };
  } finally {
    await context.close();
  }
}

/**
 * Real wall-clock cap on the idle wait below: on a fresh profile, the pack's
 * portal textures (Sky's veil and rim, Night's and Relay's own) and the
 * destination's world bitmap all bake the first time anything needs them
 * (`ensureSkyTexture`, `bakeWorld` and each pack's own equivalents), well
 * past the engine's 150 ms Prepare budget (`portalEngine.ts`'s
 * `PREPARE_WAIT_MS`). Real use never sees this: by the time anyone actually
 * travels, those bakes are long finished.
 */
const PORTAL_BAKE_IDLE_MS = 2_000;
/** `--scale 2`'s own `deviceScaleFactor` bakes roughly 4x the pixels of scale 1 (twice the width, twice the height), and a cold profile needs about 8s there -- this tool's own multiplier on `PORTAL_BAKE_IDLE_MS`, not a guess independent of it. */
const PORTAL_BAKE_IDLE_SCALE_MULTIPLIER = 4;

/** The idle-bake wait's own cap for `--scale`: raised past `PORTAL_BAKE_IDLE_MS` above 1x, since a cold profile's bake is real work, not fixed overhead (a P3 visual review report: `--scale 2` aborted with "ran quick" at the 1x cap). */
function portalBakeIdleMs(scale) {
  if (scale <= 1) return PORTAL_BAKE_IDLE_MS;
  const maxMs = PORTAL_BAKE_IDLE_MS * PORTAL_BAKE_IDLE_SCALE_MULTIPLIER;
  console.log(`fidelity: --scale ${scale} raises the idle-bake wait to ${maxMs}ms (from ${PORTAL_BAKE_IDLE_MS}ms)`);
  return maxMs;
}
/** The variant (`full`, `quick`, `crossfade`...) of the most recently frozen portal in `window.__HUB_PORTAL__.log`. */
function frozenPortalVariant() {
  for (const entries of Object.values(window.__HUB_PORTAL__.log)) {
    const frozen = entries.find((entry) => entry.marks.frozen != null);
    if (frozen !== undefined) return frozen.variant;
  }
  return null;
}

/**
 * Asks the portal engine to pause the next portal of `kind` at `p`
 * (`window.__HUB_PORTAL__.freeze`), clicks the destination and waits for the
 * engine's `frozen` mark. The one frame-checked wait in this tool: the
 * engine has no event for it.
 *
 * A fresh profile has none of the destination's portal textures baked, so
 * Prepare's 150 ms budget runs out and the engine correctly falls back to
 * the quick director -- a capture real use never hits, because the bakes
 * finish long before anyone actually travels. So before freezing: hover the
 * trigger (starts the 80 ms Prepare intent, `usePortalPrepare.ts`, which
 * calls the very same `director.prepare()` a real hover would -- the one
 * that bakes these textures), wait for Sky's own bakes to actually land in
 * the texture cache (`window.__HUB_PREVIEW__.whenSkyTexturesBaked`,
 * previewControls.ts; a no-op outside Sky), capped at `portalBakeIdleMs` in
 * case a build predates the hook or a bake hangs, and only then set the
 * freeze and click. A generic idle-callback heuristic used to stand in for
 * this and could report quiet between two of Sky's own bake tiles before
 * the whole job actually finished (round 5, item 3: 1 run in 5 fell back to
 * "quick"); this waits on the pack's own state instead. Returns the
 * director variant the engine actually chose, and throws when a `--state
 * portal` capture still ran anything but `full`, rather than silently
 * reporting a mismatch against the wrong frame.
 */
async function freezeAppPortal(page, portal, scale) {
  if (portal.trigger === null) throw new Error("the mapping has no portal.appTrigger for this experience");
  const hooked = await page.evaluate(() => window.__HUB_PORTAL__ !== undefined);
  if (!hooked) throw new Error("window.__HUB_PORTAL__ is missing: the portal engine is not in this build");
  await page.hover(portal.trigger);
  await page.evaluate(
    (timeout) =>
      Promise.race([
        window.__HUB_PREVIEW__.whenSkyTexturesBaked(),
        new Promise((resolve) => window.setTimeout(resolve, timeout)),
      ]),
    portalBakeIdleMs(scale),
  );
  await page.evaluate(({ kind, p }) => window.__HUB_PORTAL__.freeze(kind, p), portal);
  await page.click(portal.trigger);
  await page.evaluate(
    (timeout) =>
      window.__FID__.until(
        () => Object.values(window.__HUB_PORTAL__.log).some((entries) => entries.some((entry) => entry.marks.frozen != null)),
        timeout,
      ),
    PORTAL_TIMEOUT_MS,
  );
  const variant = await page.evaluate(frozenPortalVariant);
  if (variant !== "full") {
    throw new Error(
      `--state portal ran the "${variant ?? "unknown"}" director, not "full" (a cold profile's portal textures did not finish baking before Prepare's 150 ms budget ran out)`,
    );
  }
  return variant;
}

// ---- element deltas ----

function srgbToLab([r, g, b]) {
  const linear = (channel) => {
    const c = channel / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  const [R, G, B] = [linear(r), linear(g), linear(b)];
  const x = (R * 0.4124564 + G * 0.3575761 + B * 0.1804375) / 0.95047;
  const y = R * 0.2126729 + G * 0.7151522 + B * 0.072175;
  const z = (R * 0.0193339 + G * 0.119192 + B * 0.9503041) / 1.08883;
  const f = (t) => (t > 216 / 24389 ? Math.cbrt(t) : ((24389 / 27) * t + 16) / 116);
  const [fx, fy, fz] = [f(x), f(y), f(z)];
  return [116 * fy - 16, 500 * (fx - fy), 200 * (fy - fz)];
}

/** CIEDE2000 between two sRGB colours. */
function deltaE2000(first, second) {
  const [L1, a1, b1] = srgbToLab(first);
  const [L2, a2, b2] = srgbToLab(second);
  const rad = Math.PI / 180;
  const C1 = Math.hypot(a1, b1);
  const C2 = Math.hypot(a2, b2);
  const Cbar7 = ((C1 + C2) / 2) ** 7;
  const G = 0.5 * (1 - Math.sqrt(Cbar7 / (Cbar7 + 25 ** 7)));
  const a1p = (1 + G) * a1;
  const a2p = (1 + G) * a2;
  const C1p = Math.hypot(a1p, b1);
  const C2p = Math.hypot(a2p, b2);
  const hue = (b, a) => (a === 0 && b === 0 ? 0 : (Math.atan2(b, a) / rad + 360) % 360);
  const h1p = hue(b1, a1p);
  const h2p = hue(b2, a2p);
  const dLp = L2 - L1;
  const dCp = C2p - C1p;
  let dhp = 0;
  if (C1p * C2p !== 0) {
    dhp = h2p - h1p;
    if (dhp > 180) dhp -= 360;
    else if (dhp < -180) dhp += 360;
  }
  const dHp = 2 * Math.sqrt(C1p * C2p) * Math.sin((dhp * rad) / 2);
  const Lbp = (L1 + L2) / 2;
  const Cbp = (C1p + C2p) / 2;
  let hbp = h1p + h2p;
  if (C1p * C2p !== 0) {
    if (Math.abs(h1p - h2p) > 180) hbp = h1p + h2p < 360 ? (h1p + h2p + 360) / 2 : (h1p + h2p - 360) / 2;
    else hbp = (h1p + h2p) / 2;
  }
  const T =
    1 -
    0.17 * Math.cos((hbp - 30) * rad) +
    0.24 * Math.cos(2 * hbp * rad) +
    0.32 * Math.cos((3 * hbp + 6) * rad) -
    0.2 * Math.cos((4 * hbp - 63) * rad);
  const dTheta = 30 * Math.exp(-(((hbp - 275) / 25) ** 2));
  const Rc = 2 * Math.sqrt(Cbp ** 7 / (Cbp ** 7 + 25 ** 7));
  const Sl = 1 + (0.015 * (Lbp - 50) ** 2) / Math.sqrt(20 + (Lbp - 50) ** 2);
  const Sc = 1 + 0.045 * Cbp;
  const Sh = 1 + 0.015 * Cbp * T;
  const Rt = -Math.sin(2 * dTheta * rad) * Rc;
  return Math.sqrt((dLp / Sl) ** 2 + (dCp / Sc) ** 2 + (dHp / Sh) ** 2 + Rt * (dCp / Sc) * (dHp / Sh));
}

function formatColor(color) {
  if (color === null) return "none";
  const [r, g, b, a] = color.map((value, index) => (index < 3 ? Math.round(value) : Math.round(value * 1000) / 1000));
  return a === 1 ? `rgb(${r} ${g} ${b})` : `rgba(${r} ${g} ${b} / ${a})`;
}

/** Colour distance: 0 when equal within tolerance; else dE2000 plus 100 x the alpha difference. */
function colorDistance(first, second) {
  if (first === null || second === null) return first === second ? 0 : 100;
  if (first[3] === 0 && second[3] === 0) return 0;
  const alpha = Math.abs(first[3] - second[3]);
  const deltaE = deltaE2000(first, second);
  if (deltaE < TOLERANCE.deltaE && alpha <= TOLERANCE.alpha) return 0;
  return deltaE + alpha * 100;
}

const round = (value, digits = 1) => Math.round(value * 10 ** digits) / 10 ** digits;
const signed = (value) => `${value > 0 ? "+" : ""}${round(value)}`;

/**
 * "Hub <Family>" -> its `local()` source (`shared/fonts/fonts.css`'s own
 * aliases, e.g. "Hub Bahnschrift" -> "Bahnschrift": a Windows system face
 * declared under its own name so the type roles get its real width and
 * weight axes, design-system 3.6). Parsed from the real stylesheet, once,
 * rather than a second copy of the mapping that could drift from it. Keyed
 * lower-case; `main()` populates this before any capture runs.
 */
let FONT_ALIASES = new Map();

async function loadFontAliases() {
  const css = await readFile(path.join(desktopDir, "src", "shared", "fonts", "fonts.css"), "utf8");
  const aliases = new Map();
  for (const block of css.matchAll(/@font-face\s*\{([^}]*)\}/gu)) {
    const family = block[1].match(/font-family:\s*["']([^"']+)["']/u)?.[1];
    const local = block[1].match(/local\(\s*["']([^"']+)["']\s*\)/u)?.[1];
    if (family !== undefined && local !== undefined) aliases.set(family.toLowerCase(), local);
  }
  return aliases;
}

/**
 * The first family of a computed `font-family` list, unquoted, lower-cased,
 * and resolved through `FONT_ALIASES`: the mockups declare a system face
 * directly ("Bahnschrift"), the app through its own "Hub <Family>" alias, so
 * comparing the bare declared names would fault every pair using one, even
 * where CDP's own rendered-font check (`renderedFonts`, `typeDeltas`) agrees
 * they render identically.
 */
function primaryFamily(fontFamily) {
  const declared = (fontFamily.split(",")[0] ?? "").trim().replace(/^["']|["']$/g, "").toLowerCase();
  return (FONT_ALIASES.get(declared) ?? declared).toLowerCase();
}

/** Every out-of-tolerance delta between a mockup probe and an app probe, each with a severity. */
function elementDeltas(mockup, app) {
  const deltas = [];
  const push = (property, expected, actual, severity) => deltas.push({ property, expected, actual, severity });

  for (const key of ["x", "y", "width", "height"]) {
    const difference = app.box[key] - mockup.box[key];
    if (Math.abs(difference) > TOLERANCE.geometryPx) {
      push(key, round(mockup.box[key]), `${round(app.box[key])} (${signed(difference)})`, Math.abs(difference));
    }
  }
  const ms = mockup.style;
  const as = app.style;

  // Type and text colour only where one side holds text of its own: a
  // container's inherited font says nothing. Map the text element itself
  // (a name, a label) to compare its type.
  if (mockup.ownText || app.ownText) typeDeltas(mockup, app, push);
  const background = colorDistance(ms.backgroundColor, as.backgroundColor);
  if (background > 0) {
    push("background-color", formatColor(ms.backgroundColor), formatColor(as.backgroundColor), background);
  }
  const mockupKinds = ms.background.kinds.join(", ") || "none";
  const appKinds = as.background.kinds.join(", ") || "none";
  if (mockupKinds !== appKinds) {
    push("background-image", mockupKinds, appKinds, 15);
  } else if (ms.background.colors.length !== as.background.colors.length) {
    push("background-image stops", ms.background.colors.length, as.background.colors.length, 10);
  } else {
    ms.background.colors.forEach((color, index) => {
      const distance = colorDistance(color, as.background.colors[index]);
      if (distance > 0) {
        push(`background-image stop ${index + 1}`, formatColor(color), formatColor(as.background.colors[index]), distance);
      }
    });
  }
  geometryStyleDeltas(ms, as, push);
  return deltas;
}

/** Font family (declared and rendered), size, weight, line height, letter spacing and text colour. */
function typeDeltas(mockup, app, push) {
  const ms = mockup.style;
  const as = app.style;
  const mockupFamily = primaryFamily(ms.fontFamily);
  const appFamily = primaryFamily(as.fontFamily);
  if (mockupFamily !== appFamily) push("font-family", ms.fontFamily, as.fontFamily, 20);
  const mockupRendered = mockup.renderedFonts?.[0] ?? null;
  const appRendered = app.renderedFonts?.[0] ?? null;
  if (mockupRendered !== null && appRendered !== null && mockupRendered !== appRendered) {
    push("rendered font", mockupRendered, appRendered, 20);
  }
  if (Math.abs(ms.fontSize - as.fontSize) > TOLERANCE.fontSizePx) {
    push("font-size", `${ms.fontSize}px`, `${as.fontSize}px`, Math.abs(ms.fontSize - as.fontSize) * 4);
  }
  if (ms.fontWeight !== as.fontWeight) {
    push("font-weight", ms.fontWeight, as.fontWeight, Math.abs(ms.fontWeight - as.fontWeight) / 20);
  }
  if (typeof ms.lineHeight !== typeof as.lineHeight) {
    push("line-height", ms.lineHeight, as.lineHeight, 5);
  } else if (typeof ms.lineHeight === "number" && Math.abs(ms.lineHeight - as.lineHeight) > TOLERANCE.lineHeightPx) {
    const difference = Math.abs(ms.lineHeight - as.lineHeight);
    push("line-height", `${round(ms.lineHeight, 2)}px`, `${round(as.lineHeight, 2)}px`, difference * 2);
  }
  if (Math.abs(ms.letterSpacing - as.letterSpacing) > TOLERANCE.letterSpacingPx) {
    const difference = Math.abs(ms.letterSpacing - as.letterSpacing);
    push("letter-spacing", `${round(ms.letterSpacing, 2)}px`, `${round(as.letterSpacing, 2)}px`, difference * 10);
  }

  const distance = colorDistance(ms.color, as.color);
  if (distance > 0) push("color", formatColor(ms.color), formatColor(as.color), distance);
}

/** Corner radii, borders, shadows (layer by layer) and opacity. */
function geometryStyleDeltas(ms, as, push) {
  const corners = ["top-left", "top-right", "bottom-right", "bottom-left"];
  ms.radius.forEach((value, index) => {
    const difference = as.radius[index] - value;
    if (Math.abs(difference) > TOLERANCE.geometryPx) {
      push(`radius ${corners[index]}`, `${round(value)}px`, `${round(as.radius[index])}px`, Math.abs(difference));
    }
  });

  const sides = ["top", "right", "bottom", "left"];
  ms.border.forEach((border, index) => {
    const other = as.border[index];
    const width = border.style === "none" ? 0 : border.width;
    const otherWidth = other.style === "none" ? 0 : other.width;
    if (Math.abs(width - otherWidth) > TOLERANCE.borderWidthPx) {
      push(`border-${sides[index]}-width`, `${width}px`, `${otherWidth}px`, Math.abs(width - otherWidth) * 2);
    }
    if (width > 0 && otherWidth > 0) {
      if (border.style !== other.style) push(`border-${sides[index]}-style`, border.style, other.style, 5);
      const distance = colorDistance(border.color, other.color);
      if (distance > 0) push(`border-${sides[index]}-color`, formatColor(border.color), formatColor(other.color), distance);
    }
  });

  const shadowText = (layer) =>
    `${layer.inset ? "inset " : ""}${layer.x} ${layer.y} ${layer.blur} ${layer.spread} ${formatColor(layer.color)}`;
  if (ms.boxShadow.length !== as.boxShadow.length) {
    push(
      "box-shadow layers",
      ms.boxShadow.map(shadowText).join(", ") || "none",
      as.boxShadow.map(shadowText).join(", ") || "none",
      10 * Math.abs(ms.boxShadow.length - as.boxShadow.length),
    );
  } else {
    ms.boxShadow.forEach((layer, index) => {
      const other = as.boxShadow[index];
      const geometry = ["x", "y", "blur", "spread"].some((key) => Math.abs(layer[key] - other[key]) > TOLERANCE.shadowPx);
      const distance = colorDistance(layer.color, other.color);
      if (layer.inset !== other.inset || geometry || distance > 0) {
        push(`box-shadow layer ${index + 1}`, shadowText(layer), shadowText(other), 5 + distance);
      }
    });
  }

  if (Math.abs(ms.opacity - as.opacity) > TOLERANCE.opacity) {
    push("opacity", ms.opacity, as.opacity, Math.abs(ms.opacity - as.opacity) * 50);
  }
}

/** One row of the element table. */
function compareElement(pair, mockup, app) {
  const row = { label: pair.label, mockupSelector: pair.mockup, appSelector: pair.app, mockupBox: null, appBox: null };
  if (mockup.error || app.error) {
    return { ...row, status: "error", severity: 1000, deltas: [], note: mockup.error ?? app.error };
  }
  if (!mockup.found) {
    const note = "the mapping's mockup selector matches nothing";
    return { ...row, status: "missing in mockup", severity: 1000, deltas: [], note };
  }
  row.mockupBox = mockup.box;
  if (!app.found) return { ...row, status: "missing in app", severity: 1000, deltas: [], note: "nothing in the app matches" };
  row.appBox = app.box;
  const deltas = elementDeltas(mockup, app).sort((left, right) => right.severity - left.severity);
  const notes = [];
  if (!app.visible && mockup.visible) notes.push("hidden in the app");
  if (app.count > 1) notes.push(`app selector matches ${app.count}, first taken`);
  if (mockup.count > 1) notes.push(`mockup selector matches ${mockup.count}, first taken`);
  const severity = round(deltas.reduce((sum, delta) => sum + delta.severity, 0) + (!app.visible && mockup.visible ? 100 : 0), 2);
  return {
    ...row,
    status: severity === 0 ? "ok" : "out",
    severity,
    deltas,
    note: notes.join("; "),
    text: { mockup: mockup.textPath?.text ?? null, app: app.textPath?.text ?? null },
    renderedFonts: { mockup: mockup.renderedFonts ?? null, app: app.renderedFonts ?? null },
  };
}

// ---- one run ----

function intersects(box, tile) {
  return (
    box !== null &&
    box.x < tile.x + tile.size &&
    box.x + box.width > tile.x &&
    box.y < tile.y + tile.size &&
    box.y + box.height > tile.y
  );
}

function dataUrlToBuffer(dataUrl) {
  return Buffer.from(dataUrl.slice(dataUrl.indexOf(",") + 1), "base64");
}

async function runOne(browser, experience, state, at, mapping, options) {
  const name = `${experience}-${state}${state === "portal" ? `-${at}` : ""}`;
  const outDir = path.join(here, "out", options.out, name);
  await mkdir(outDir, { recursive: true });
  const specs = captureSpecs(experience, state, at, mapping, options);
  const pairs = mapping.pairs.filter((pair) => (pair.states ?? ["chat", "voice"]).includes(state));

  const capture = (spec, side) => capturePage(browser, spec, pairs.map((pair) => pair[side]), options);
  const [mockup, app] = await Promise.all([capture(specs.mockup, "mockup"), capture(specs.app, "app")]);
  let determinism = null;
  if (options.determinism) {
    const [mockupAgain, appAgain] = await Promise.all([capture(specs.mockup, "mockup"), capture(specs.app, "app")]);
    determinism = {
      mockup: await sameCapture(browser, mockup.png, mockupAgain.png),
      app: await sameCapture(browser, app.png, appAgain.png),
    };
    // The second captures stay next to the first when they differ, for a look at what moved.
    if (!determinism.mockup.identicalBytes) await writeFile(path.join(outDir, "mockup-again.png"), mockupAgain.png);
    if (!determinism.app.identicalBytes) await writeFile(path.join(outDir, "app-again.png"), appAgain.png);
  }

  const elements = pairs
    .map((pair, index) => compareElement(pair, mockup.probes[index], app.probes[index]))
    .sort((left, right) => right.severity - left.severity);
  elements.forEach((element, index) => {
    element.index = index + 1;
  });

  const context = await browser.newContext({ viewport: { width: 400, height: 300 } });
  let pixels;
  try {
    const page = await context.newPage();
    pixels = await page.evaluate(compareImages, {
      mockup: `data:image/png;base64,${mockup.png.toString("base64")}`,
      app: `data:image/png;base64,${app.png.toString("base64")}`,
      scale: options.scale,
      threshold: options.threshold,
      tileCss: TILE_CSS_PX,
      labels: { mockup: specs.mockup.label, app: specs.app.label },
      marks: elements
        .filter((element) => element.status !== "ok")
        .map((element) => ({ index: element.index, mockup: element.mockupBox, app: element.appBox })),
      worstCount: WORST_TILES,
    });
  } finally {
    await context.close();
  }

  await Promise.all([
    writeFile(path.join(outDir, "mockup.png"), mockup.png),
    writeFile(path.join(outDir, "app.png"), app.png),
    writeFile(path.join(outDir, "side-by-side.png"), dataUrlToBuffer(pixels.images.side)),
    writeFile(path.join(outDir, "overlay.png"), dataUrlToBuffer(pixels.images.overlay)),
    writeFile(path.join(outDir, "diff.png"), dataUrlToBuffer(pixels.images.diff)),
    writeFile(path.join(outDir, "boxes.png"), dataUrlToBuffer(pixels.images.boxes)),
    ...(mockup.outline === null ? [] : [writeFile(path.join(outDir, "mockup-outline.txt"), `${mockup.outline}\n`)]),
    ...(app.outline === null ? [] : [writeFile(path.join(outDir, "app-outline.txt"), `${app.outline}\n`)]),
  ]);

  const inTolerance = elements.filter((element) => element.status === "ok").length;
  const missing = elements.filter((element) => element.status.startsWith("missing") || element.status === "error").length;
  const mismatchPercent = round((100 * pixels.mismatched) / pixels.total, 2);
  const worst = pixels.worst.map((tile, index) => ({
    index: index + 1,
    ...tile,
    mismatch: round(tile.mismatch * 100, 1),
    meanDelta: round(tile.meanDelta, 3),
    elements: elements
      .filter((element) => intersects(element.mockupBox, tile) || intersects(element.appBox, tile))
      .map((element) => element.label),
  }));
  const summary =
    `${experience} ${state}${state === "portal" ? ` @${at}` : ""}: ${inTolerance}/${elements.length} mapped elements in tolerance` +
    `${missing > 0 ? ` (${missing} missing)` : ""}, pixel mismatch ${mismatchPercent}%` +
    `${app.portalVariant !== null ? `, portal director "${app.portalVariant}"` : ""}`;
  const report = {
    summary,
    experience,
    state,
    at: state === "portal" ? at : null,
    portalVariant: app.portalVariant,
    // Always "en": both sides render English regardless of the machine's
    // own system locale (captureSpecs's own `locale=en`, the app-side guard
    // in capturePage).
    locale: "en",
    // Always material "glass", ambient "on" on the app side: captureSpecs's
    // own `quality=full`, the app-side guard in capturePage.
    quality: app.quality,
    look: specs.look,
    timeMs: specs.timeMs,
    scale: options.scale,
    threshold: options.threshold,
    mockup: { url: specs.mockup.url, errors: mockup.errors, media: mockup.media, clock: mockup.clock, timings: mockup.timings },
    app: { url: specs.app.url, errors: app.errors, media: app.media, clock: app.clock, timings: app.timings },
    determinism,
    elements: { inTolerance, total: elements.length, missing, rows: elements },
    pixels: { mismatched: pixels.mismatched, total: pixels.total, mismatchPercent, worstTiles: worst, tiles: pixels.tiles },
    images: {
      mockup: "mockup.png",
      app: "app.png",
      sideBySide: "side-by-side.png",
      overlay: "overlay.png",
      diff: "diff.png",
      boxes: "boxes.png",
    },
  };
  await writeFile(path.join(outDir, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  await writeFile(path.join(outDir, "report.md"), markdownReport(report));
  return { report, failed: inTolerance < elements.length, outDir };
}

/** The determinism check: the two captures of one page, byte for byte and pixel for pixel. */
async function sameCapture(browser, first, second) {
  const identicalBytes = first.equals(second);
  if (identicalBytes) return { identicalBytes, differentPixels: 0, maxChannelDelta: 0 };
  const context = await browser.newContext({ viewport: { width: 400, height: 300 } });
  try {
    const page = await context.newPage();
    const { different, maxDelta } = await page.evaluate(countDifferentPixels, {
      first: `data:image/png;base64,${first.toString("base64")}`,
      second: `data:image/png;base64,${second.toString("base64")}`,
    });
    return { identicalBytes, differentPixels: different, maxChannelDelta: maxDelta };
  } finally {
    await context.close();
  }
}

// ---- report ----

const cell = (value) => String(value ?? "").replaceAll("|", "\\|").replaceAll("\n", " ");

function markdownReport(report) {
  const lines = [];
  const title = `${report.experience} #${report.state}${report.at === null ? "" : ` at p = ${report.at}`}`;
  lines.push(`# Fidelity: ${title}`, "", `**${report.summary}**`, "");
  lines.push(`- Mockup: \`${report.mockup.url}\``);
  lines.push(`- App: \`${report.app.url}\``);
  if (report.portalVariant !== null) lines.push(`- Portal director: \`${report.portalVariant}\``);
  lines.push(`- Quality: material \`${report.quality.material}\`, ambient \`${report.quality.ambient}\``);
  lines.push(
    `- Frozen at ${report.timeMs} ms of virtual time; scale ${report.scale}; pixel threshold ${report.threshold} (YIQ); ` +
      `tolerances: geometry ${TOLERANCE.geometryPx} px, colour dE2000 < ${TOLERANCE.deltaE}, type exact.`,
  );
  if (report.determinism !== null) {
    const verdict = (side) =>
      side.identicalBytes
        ? "identical PNG bytes"
        : `${side.differentPixels} pixels differ between two runs, by at most ${side.maxChannelDelta}/255 per channel`;
    lines.push(`- Determinism: mockup ${verdict(report.determinism.mockup)}; app ${verdict(report.determinism.app)}.`);
  }
  for (const [side, errors] of [
    ["mockup", report.mockup.errors],
    ["app", report.app.errors],
  ]) {
    if (errors.length > 0) lines.push(`- Page errors (${side}): ${errors.map(cell).join(" / ")}`);
  }
  lines.push("", "## Images", "");
  lines.push("| Side by side | Diff (worst tiles numbered) |", "| --- | --- |");
  lines.push("| ![side by side](side-by-side.png) | ![diff](diff.png) |");
  lines.push("", "| Onion skin (50 %) | Element boxes (mockup cyan, app magenta dashed) |", "| --- | --- |");
  lines.push("| ![overlay](overlay.png) | ![boxes](boxes.png) |");
  lines.push("", `## Elements, by severity (${report.elements.inTolerance}/${report.elements.total} in tolerance)`, "");
  lines.push("| # | Element | Status | Severity | Deltas (mockup -> app) | Note |", "| --- | --- | --- | --- | --- | --- |");
  for (const row of report.elements.rows) {
    const deltas = row.deltas.map((delta) => `${delta.property}: ${delta.expected} -> ${delta.actual}`).join("; ");
    lines.push(`| ${row.index} | ${cell(row.label)} | ${row.status} | ${row.severity} | ${cell(deltas)} | ${cell(row.note)} |`);
  }
  lines.push("", "Selectors:", "");
  for (const row of report.elements.rows) {
    lines.push(`- ${row.index}. ${cell(row.label)}: mockup \`${row.mockupSelector}\`, app \`${row.appSelector}\``);
  }
  lines.push("", `## Worst tiles (${report.pixels.mismatchPercent}% of pixels mismatched overall)`, "");
  lines.push(
    "| # | Tile (row, column) | Area (CSS px) | Mismatch | Mean difference | Mapped elements there |",
    "| --- | --- | --- | --- | --- | --- |",
  );
  for (const tile of report.pixels.worstTiles) {
    lines.push(
      `| ${tile.index} | ${tile.row + 1}, ${tile.column + 1} | x ${tile.x}-${tile.x + tile.size}, y ${tile.y}-${tile.y + tile.size} | ` +
        `${tile.mismatch}% | ${tile.meanDelta} | ${cell(tile.elements.join(", ")) || "(none mapped)"} |`,
    );
  }
  lines.push("");
  return `${lines.join("\n")}\n`;
}

// ---- main ----

/**
 * The portal fractions one experience runs at: `still` is the mockup's own
 * `#portal` frame (`portal.still`). A mockup whose script cannot be seeked
 * (no `mockupSeek`, no `{p}` in `mockupUrl`) only has its still.
 */
function portalPoints(experience, mapping, requested) {
  const portal = mapping.portal;
  if (typeof portal?.still !== "number") throw new Error(`fidelity/${experience}.json: portal.still is required`);
  const points = requested.map((p) => (p === "still" ? portal.still : p));
  const seekable = typeof portal.mockupSeek === "string" || (portal.mockupUrl ?? "").includes("{p}");
  if (seekable || points.every((p) => p === portal.still)) return [...new Set(points)];
  process.stdout.write(`note ${experience}: the mockup can only show its still, so portal runs at p = ${portal.still}
`);
  return [portal.still];
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.mode !== "concept") {
    await waitForMotionLockFree();
    const server = await startServer(options.port);
    let browser = null;
    try {
      browser = await launchBrowser();
      if (await runQuality(browser, options)) process.exitCode = 1;
    } finally {
      await browser?.close();
      await stopServer(server);
    }
    return;
  }
  const mappings = new Map();
  for (const experience of options.experiences) mappings.set(experience, await loadMapping(experience));
  FONT_ALIASES = await loadFontAliases();

  await waitForMotionLockFree();
  const server = await startServer(options.port);
  let browser = null;
  let failed = false;
  const summaries = [];
  try {
    browser = await launchBrowser();
    for (const experience of options.experiences) {
      for (const state of options.states) {
        for (const at of state === "portal" ? portalPoints(experience, mappings.get(experience), options.at) : [null]) {
          const started = Date.now();
          const result = await runOne(browser, experience, state, at, mappings.get(experience), options);
          failed ||= result.failed;
          summaries.push(result.report.summary);
          const seconds = round((Date.now() - started) / 1000, 1);
          const where = path.relative(desktopDir, result.outDir);
          process.stdout.write(`${result.failed ? "OUT " : "ok  "}${result.report.summary} (${seconds}s) -> ${where}\n`);
        }
      }
    }
  } finally {
    await browser?.close();
    await stopServer(server);
  }
  await writeFile(path.join(here, "out", options.out, "summary.txt"), `${summaries.join("\n")}\n`);
  if (failed) process.exitCode = 1;
}

main().catch((error) => {
  process.stderr.write(`${error.stack ?? error}\n`);
  process.exitCode = 2;
});
