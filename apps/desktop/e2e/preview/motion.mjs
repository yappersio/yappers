// Motion smoothness check (hub-rebuild-plan.md 6.4): drives the preview in
// headed Microsoft Edge (never headless: headless composites in software)
// with hardware acceleration, at device scale factors and CPU throttling
// multiples, and grades named transitions against design-system 5.5's frame
// budgets. One run at a time, on an idle machine: this script takes a
// machine-wide lock so a parallel screenshot or motion run never shares the
// CPU and GPU with this one; `capture.mjs` waits on the same lock before a
// batch.
//
//   node e2e/preview/motion.mjs --port 1421 --transitions route-change,dialog-open
//     --look sky-light,night-dark --cpu 1,4 --scale 1,1.5 [--force]
//
// Run the shipped budgets against the production preview bundle:
//
//   npm run preview:motion:prod -- --transitions experience-switch,channel-switch ...
//
// The dev server's React development build adds `jsxDEV` work to every switch
// and channel mount (60-100 ms on a capture), which is not in the release
// bundle; the production runner builds `--mode preview` and serves `dist`, so
// its numbers are the ones the budgets describe. The dev server remains the
// right target while iterating on wiring, not on a frame budget.
//
// Most transition names in hub-rebuild-plan.md 6.4 belong to systems later
// packages build (the experience packs, the shell, voice, Workspaces). Until
// then, `TRANSITIONS` entries for them report "not wired yet" rather than
// fabricate a pass. Wired today, each on its own page (`WORLDS`, below):
// route change and channel switch, still in today's UI pending P2A's shell;
// the experience switch, in today's UI through P1A's `switchLook`; a dialog,
// a menu, a toast deck and a sheet, on P1C's `gallery-overlays` page through
// `window.__HUB_OVERLAYS__`; the portal lab's crossfade, late arrival and
// stress portal, on P1D's `gallery-art` page through
// `window.__HUB_PORTAL__.lab`; and a message arrival, an older-page load and
// a timeline fling, on P1E's `gallery-composites` page through
// `window.__HUB_COMPOSITES__`.
//
// Measurement, independent of the portal engine (plan 6.4 item 1-3):
// - An in-page recorder, installed fresh before each run and torn down
//   after: a `PerformanceObserver` for `long-animation-frame` entries, and a
//   `requestAnimationFrame` delta recorder for frame times. Everything it
//   collects between install and teardown is, by construction, inside the
//   run's window -- no cross-clock correlation needed for these.
// - Dropped compositor frames come from the CDP trace's `DroppedFrame`
//   events (category `disabled-by-default-devtools.timeline.frame`),
//   confirmed on a real Edge 153 trace of a scroll interaction (this file's
//   history has the probe). Each event's `args.hasPartialUpdate` splits them:
//   a *full* drop has no partial update (the compositor produced nothing for
//   that frame) and is graded; a *partial* drop means every composited
//   animation still advanced and only the main thread missed the frame, so
//   it is reported but never gates -- P1D's portal lab and this file's own
//   runs both showed dozens of partial drops at 4x CPU with a 3.8ms p95 and
//   no long frames, on transitions that are compositor-only by design. Both
//   counts are corrected against an idle-page baseline the same way (see
//   `measureDroppedFrameBaseline`), kept separately for full and partial.
//   For the two timed transitions (`experience-switch`, `channel-switch`) the
//   graded count is instead `presentedFrameDrops`: 60 Hz display slots with no
//   produced `DrawFrame` between the transition's own marks. Under tracing Edge
//   starts frames above the display rate, so during a composited crossfade raw
//   `DroppedFrame` events count extra BeginFrames that no screen ever showed --
//   a 250 ms crossfade drew every 4-23 ms while dozens were marked dropped.
//   Raw counts stay in `fullDroppedFramesRaw`; both timed windows stop at
//   settle (experience switch) or at the run's own end mark (channel switch),
//   so an ambient loop resuming in the quiet tail is not graded as the switch.
// - Compositing failures come from the CDP trace's `Animation` events
//   (category `blink.animations`, needed alongside the frame categories --
//   without it the event never appears). Confirmed empirically on a scratch
//   page (never guessed): a composited animation's `Animation` event never
//   carries `args.data.compositeFailed`; a non-composited one (animating
//   `width`, or `transform-origin` inside the keyframes) gets a second,
//   instant-phase `Animation` event with `args.data.compositeFailed` set to
//   a nonzero reason bitmask and `args.data.unsupportedProperties` naming
//   the property that could not composite (`["width"]`,
//   `["transform-origin"]`). Such an event inside a run's trace fails that
//   run's transition regardless of every other number, except reasons
//   graded benign (`isBenignCompositingFailure`, reported but not gated):
//   bitmask 131072 (a target with no visible change, e.g. `visibility: hidden`,
//   paints nothing, so it can never cost a visible frame) on its own, or with
//   exactly the ambient-hold bit 1024 (`ambientPolicy.ts`'s `holdAmbient()`
//   pausing an ambient loop for a portal or an experience switch, benign only
//   while `installAnimationWatch`'s live-animation watch never saw that element
//   reach `"running"` during the whole measured window). Any other combination,
//   and every `unsupportedProperties` failure, still fails;
//   `node motion.mjs --self-test` checks the grading against fixed trace
//   fixtures, no browser. The reported reason is `unsupportedProperties`
//   joined, or the raw bitmask if that array is empty.
// - A transition's own completion condition (dialog visible then gone, the
//   new route's content present, the menu open then closed, the portal
//   lab's `travel()` promise settling) ends `run()`; a generic 300 ms-
//   without-a-new-long-frame settle (`waitForQuiet`, capped by a timeout)
//   runs after, so trailing jank is still inside the measured window.
//
// Other agents edit files under this same dev server while a run is in
// flight; Vite's HMR client would otherwise reload the page mid-measurement.
// Every context routes its WebSocket connections to a handler that returns
// `undefined` instead of connecting them (Playwright's `routeWebSocket`), so
// the HMR socket never opens and no reload ever arrives -- the technique
// P1D's own lab script uses.

import assert from "node:assert/strict";
import { access, mkdir, rm, stat, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { chromium } from "playwright-core";

import { previewIds } from "./index.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const outDir = path.join(here, "out", "motion");
const lockPath = path.join(os.tmpdir(), "hub-motion.lock");

const LOCK_STALE_MS = 20 * 60_000;
const LOCK_RETRY_MS = 500;
const CPU_SAMPLE_MS = 2_000;
const CPU_BUSY_THRESHOLD = 0.25;
const WARMUP_RUNS = 1;
const SAMPLE_RUNS = 5;

/** Long-animation-frame budgets (design-system 5.5), in milliseconds, by CPU throttle multiple. */
const LONG_FRAME_BUDGET_MS = { 1: 50, 4: 100 };
/** Full dropped-compositor-frame budget (plan 6.4's P0 follow-up 2), by CPU throttle multiple. Partial-update drops are reported, never gated. */
const FULL_DROPPED_FRAME_BUDGET = { 1: 1, 4: 3 };
/** design-system 2.10 step 3: `hub:switch:start` to `hub:switch:ready`, at scale 1.5 / CPU 1x. */
const EXPERIENCE_SWITCH_CAPTURE_BUDGET_MS = 150;
const EXPERIENCE_SWITCH_CAPTURE_SCALE = 1.5;
const EXPERIENCE_SWITCH_CAPTURE_CPU = 1;
/** plan 6.4: `timeline-scroll`'s p95 frame time at 1x CPU. */
const TIMELINE_SCROLL_P95_BUDGET_MS = 16.7;

/** The generic post-`run()` settle: no new long frame for this long, capped by a timeout. */
const QUIET_WINDOW_MS = 300;
const QUIET_POLL_MS = 50;
const QUIET_TIMEOUT_MS = 4_000;
const ACTION_TIMEOUT_MS = 5_000;
/** A finite animation that keeps restarting fails the channel window instead of hanging it. */
const FINITE_ANIMATION_TIMEOUT_MS = 5_000;

/**
 * `experienceSwitch.ts`'s own mark names (design-system 2.10 step 3): a
 * `.mjs` script cannot import that `.ts` module, so these are mirrored here;
 * `tokenParity.test.ts`-style drift protection is not available across the
 * language boundary, but the names are exported as `SWITCH_MARKS` there too.
 */
const SWITCH_MARKS = {
  start: "hub:switch:start",
  ready: "hub:switch:ready",
  settled: "hub:switch:settled",
};

/**
 * The token-driving transitions a look swap must never start (design-system 2.10):
 * `motion-suppression.css` holds every transition while the new tokens are applied, and
 * these are the paint-work fades the compositor cannot run. A run that still sees one is
 * a failed suppression, not a slow frame.
 */
const TOKEN_TRANSITION_PROPERTIES = ["color", "box-shadow"];

/**
 * Every CDP trace this file starts uses the same categories: the frame and
 * timeline categories the dropped-frame and long-frame signals need, plus
 * `blink.animations` for the compositing-failure `Animation` events (see the
 * header comment) -- kept identical between the baseline trace and a run's
 * trace so neither measurement's overhead differs from the other's.
 */
const TRACE_CATEGORIES = "disabled-by-default-devtools.timeline.frame,devtools.timeline,blink.user_timing,blink.animations";

const { space, channel } = previewIds;
const TOKYO = space("tokyo");
const ROUTES = {
  home: "/home",
  people: "/people",
  activity: "/activity",
  tokyoGeneral: `/spaces/${TOKYO}/channels/${channel("tokyo", "general")}`,
  tokyoLounge: `/spaces/${TOKYO}/channels/${channel("tokyo", "lounge")}`,
  messages: "/messages",
};

function parseArgs(argv) {
  const options = {
    port: 1430,
    transitions: null,
    looks: ["sky-light"],
    cpu: [1, 4],
    scale: [1],
    force: false,
  };
  const list = (value) => value.split(",").filter((entry) => entry.length > 0);
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    const value = argv[index + 1];
    switch (flag) {
      case "--port":
        options.port = Number(value);
        break;
      case "--transitions":
        options.transitions = list(value);
        break;
      case "--look":
        options.looks = list(value);
        break;
      case "--cpu":
        options.cpu = list(value).map(Number);
        break;
      case "--scale":
        options.scale = list(value).map(Number);
        break;
      case "--force":
        options.force = true;
        index -= 1; // no value consumed
        break;
      default:
        throw new Error(`unknown option ${flag}`);
    }
    index += 1;
  }
  if (options.transitions === null) {
    throw new Error(
      "usage: motion.mjs --port <n> --transitions <list> [--look <list>] [--cpu <list>] [--scale <list>] [--force]",
    );
  }
  return options;
}

// ---- the machine-wide lock (also used by capture.mjs before a batch) ----

async function lockAge() {
  try {
    return Date.now() - (await stat(lockPath)).mtimeMs;
  } catch {
    return null; // no lock file
  }
}

/** Waits until no motion run holds the lock, clearing it first if it is stale; does not take the lock itself. */
export async function waitForMotionLockFree() {
  for (;;) {
    const age = await lockAge();
    if (age === null) return;
    if (age > LOCK_STALE_MS) {
      await rm(lockPath, { force: true });
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, LOCK_RETRY_MS));
  }
}

/** Takes the machine-wide lock, waiting out a live holder and clearing a stale one; returns the release function. */
async function acquireMotionLock() {
  for (;;) {
    try {
      await writeFile(lockPath, `${process.pid}\n`, { flag: "wx" });
      return () => rm(lockPath, { force: true });
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
      const age = await lockAge();
      if (age !== null && age > LOCK_STALE_MS) {
        await rm(lockPath, { force: true });
        continue;
      }
      await new Promise((resolve) => setTimeout(resolve, LOCK_RETRY_MS));
    }
  }
}

// ---- CPU sample (Windows has no load average; os.cpus() deltas instead) ----

function cpuTimes() {
  return os.cpus().map((cpu) => cpu.times);
}

function cpuBusyFraction(before, after) {
  let busy = 0;
  let total = 0;
  for (let index = 0; index < before.length; index += 1) {
    const a = before[index];
    const b = after[index];
    const idle = b.idle - a.idle;
    const sum = b.user - a.user + (b.nice - a.nice) + (b.sys - a.sys) + idle + (b.irq - a.irq);
    busy += sum - idle;
    total += sum;
  }
  return total > 0 ? busy / total : 0;
}

async function sampleCpu() {
  const before = cpuTimes();
  await new Promise((resolve) => setTimeout(resolve, CPU_SAMPLE_MS));
  return cpuBusyFraction(before, cpuTimes());
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** Runs `action` up to `attempts` times, returning on the first success; rethrows the last error. */
async function retry(action, attempts) {
  let lastError;
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    try {
      return await action();
    } catch (error) {
      lastError = error;
    }
  }
  throw lastError;
}

// ---- the in-page recorder: long-animation-frame entries and rAF deltas ----

/** Installs a fresh recorder on `page`, replacing any earlier one. */
async function installRecorder(page) {
  await page.evaluate(() => {
    const state = { loFrames: [], frameTimes: [], layoutShifts: [], running: true, observer: null, shiftObserver: null, rafId: null };
    window.__hubMotion__ = state;
    // Layout shifts in the window, input-driven ones included: a click that opens a panel marks its
    // own shifts `hadRecentInput`, which CLS leaves out, so both sums are kept.
    try {
      state.shiftObserver = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) state.layoutShifts.push({ value: entry.value, input: entry.hadRecentInput });
      });
      state.shiftObserver.observe({ type: "layout-shift", buffered: false });
    } catch {
      state.shiftObserver = null;
    }
    try {
      state.observer = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) {
          state.loFrames.push({
            startTime: entry.startTime,
            duration: entry.duration,
            blockingDuration: entry.blockingDuration,
            scripts: (entry.scripts ?? []).map((script) => ({
              name: script.name || script.invoker || script.sourceURL || "unknown",
              duration: script.duration,
            })),
          });
        }
      });
      state.observer.observe({ type: "long-animation-frame", buffered: false });
    } catch {
      state.observer = null; // long-animation-frame unsupported; long-frame results are then "not measured"
    }
    let last = null;
    const step = (time) => {
      if (!state.running) return;
      if (last !== null) state.frameTimes.push(time - last);
      last = time;
      state.rafId = requestAnimationFrame(step);
    };
    state.rafId = requestAnimationFrame(step);
  });
}

/** Stops and disconnects the recorder, returning what it collected; safe to call once per `installRecorder`. */
async function teardownRecorder(page) {
  return page
    .evaluate(() => {
      const state = window.__hubMotion__;
      if (!state) return { loFrames: [], frameTimes: [], layoutShifts: [], supported: false };
      state.running = false;
      if (state.rafId !== null) cancelAnimationFrame(state.rafId);
      const supported = state.observer !== null;
      state.observer?.disconnect();
      state.shiftObserver?.takeRecords().forEach((entry) => state.layoutShifts.push({ value: entry.value, input: entry.hadRecentInput }));
      state.shiftObserver?.disconnect();
      return { loFrames: state.loFrames, frameTimes: state.frameTimes, layoutShifts: state.layoutShifts, supported };
    })
    .catch(() => ({ loFrames: [], frameTimes: [], layoutShifts: [], supported: false }));
}

async function peekLongFrameCount(page) {
  return page.evaluate(() => window.__hubMotion__?.loFrames.length ?? 0).catch(() => 0);
}

/** Waits for `QUIET_WINDOW_MS` with no new long-animation-frame entry, capped by `QUIET_TIMEOUT_MS`. Bounded, not a busy loop: a measurement tool's settle wait, not a production idle poll. */
async function waitForQuiet(page) {
  const deadline = Date.now() + QUIET_TIMEOUT_MS;
  let lastCount = await peekLongFrameCount(page);
  let quietSince = Date.now();
  for (;;) {
    await sleep(QUIET_POLL_MS);
    const count = await peekLongFrameCount(page);
    const now = Date.now();
    if (count !== lastCount) {
      lastCount = count;
      quietSince = now;
    }
    if (now - quietSince >= QUIET_WINDOW_MS) return;
    if (now >= deadline) return;
  }
}

function percentile(sortedValues, fraction) {
  if (sortedValues.length === 0) return null;
  const index = Math.min(sortedValues.length - 1, Math.floor(sortedValues.length * fraction));
  return sortedValues[index];
}

/** One display refresh at 60 Hz. */
const DISPLAY_FRAME_MS = 1000 / 60;

/**
 * The full drops a person can see: 60 Hz display slots with no new compositor
 * frame between two `DrawFrame` events. Under CDP tracing Edge starts frames
 * well above the display rate (the dropped-frame comment above measures about
 * 300 BeginFrames/s against a 60 Hz screen), and during a composited animation
 * it draws at that same high rate. A `DroppedFrame` event then means one of
 * those extra BeginFrames produced nothing, not that the screen held a frame:
 * an experience-switch crossfade has produced a frame every 4-23 ms while
 * sixty-odd such events fired in its 250 ms. Counting *visible* slots from the
 * frames that were actually drawn keeps the budget about what the eye sees.
 * `drawTimes` and the window are in milliseconds; the function sorts the slice
 * it uses. Null when the trace has too few frames to tell (grading then falls
 * back to the raw `DroppedFrame` count).
 */
function presentedFrameDrops(drawTimes, from, to) {
  const times = drawTimes.filter((time) => time >= from && time <= to).sort((a, b) => a - b);
  if (times.length < 2) return null;
  let drops = 0;
  for (let index = 1; index < times.length; index += 1) {
    const gap = times[index] - times[index - 1];
    drops += Math.max(0, Math.round(gap / DISPLAY_FRAME_MS) - 1);
  }
  return drops;
}

function selfTestPresentedFrameDrops() {
  const steady = Array.from({ length: 16 }, (_, index) => index * DISPLAY_FRAME_MS);
  assert.equal(presentedFrameDrops(steady, 0, steady[steady.length - 1]), 0, "a steady 60 Hz frame stream drops nothing");
  const late = [0, 16.7, 33.3, 50, 100, 116.7];
  assert.equal(presentedFrameDrops(late, 0, 116.7), 2, "a 50 ms gap counts the two display slots it held");
  assert.equal(presentedFrameDrops([100], 0, 200), null, "a trace without a pair of frames is not measurable");
}

// ---- transitions: how to trigger and confirm each one ----

/** Waits for the dynamically-imported preview entry to install `window.__HUB_PREVIEW__` (`load` fires before it resolves). */
async function waitForPreviewControls(page) {
  // `waitForFunction(fn, arg, options)`: the options object belongs third,
  // after `arg` (`null`, this predicate takes none) -- passed second, as it
  // was, Playwright takes it *as* `arg` and silently keeps its own 30s
  // default timeout instead of ACTION_TIMEOUT_MS's 5s, which then outlasts
  // voice-join/voice-leave's own overall run budget (batch A round, item 7).
  await page.waitForFunction(() => window.__HUB_PREVIEW__ !== undefined, null, { timeout: ACTION_TIMEOUT_MS });
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
}

/**
 * Waits for the product router itself, not a role selector: Playwright's role
 * selector generation has crashed on the People heading in Edge, and the
 * route is the fact this transition is about.
 */
async function waitForRoute(page, routePath) {
  await page.waitForFunction(
    (expected) => window.__HUB_PREVIEW__?.currentRoute?.() === expected,
    routePath,
    { timeout: ACTION_TIMEOUT_MS },
  );
}

async function gotoRoute(page, routePath) {
  await waitForPreviewControls(page);
  await page.evaluate((target) => window.__HUB_PREVIEW__.navigate(target), routePath);
  await page.waitForTimeout(250);
}

/** Waits for the shell root's context column to show docked (`true`) or not (released or none), and its motion to end. */
async function waitForContext(page, docked) {
  await page.waitForFunction(
    (expected) => {
      const root = document.querySelector('[data-scope="shell"][data-part="root"]');
      return root !== null && (root.getAttribute("data-context") === "docked") === expected &&
        root.dataset.contextMotion === undefined;
    },
    docked,
    { timeout: ACTION_TIMEOUT_MS },
  );
}

/** Clicks a Space channel header's side-panel button (`members`, `pins`, `shared`). */
async function clickChannelTool(page, tool) {
  await page.locator(`[data-scope="channel-header"][data-tool="${tool}"] button`).first().click();
}

/** Waits for the shell root's route (`data-route`). */
async function waitForShellRoute(page, route) {
  await page.waitForFunction(
    (expected) => document.querySelector('[data-scope="shell"][data-part="root"]')?.getAttribute("data-route") === expected,
    route,
    { timeout: ACTION_TIMEOUT_MS },
  );
}

/** Waits for this device to be in the Lounge's call (its call strip shows) or out of it. */
async function waitForVoiceJoined(page, joined) {
  await page.waitForFunction(
    (expected) => (document.querySelector("[data-call-strip]") !== null) === expected,
    joined,
    { timeout: ACTION_TIMEOUT_MS },
  );
}

/** Leaves through the voice panel's own Leave key. */
async function leaveVoice(page) {
  await page.locator('[data-voice-part="panel-leave"]').click();
}

// The same idle-wait rule as the fidelity fix (fidelity.mjs's own
// `waitForIdleBakes`, duplicated here: these are two separate CLI scripts,
// neither importing the other's internals): a fresh page has none of a
// look's portal textures baked yet, and Prepare's 150 ms budget
// (portalEngine.ts's PREPARE_WAIT_MS) is nowhere near enough for a cold bake
// queue, so a portal clicked too soon correctly falls back to quick or
// crossfade -- not what "space-portal-quick"/"space-portal-rapid"/"handoff"
// mean to measure.
const PORTAL_BAKE_IDLE_MS = 2_000;
const PORTAL_BAKE_QUIET_ROUNDS = 3;
const PORTAL_BAKE_QUIET_BUDGET_MS = 40;
/** Same multiplier and reasoning as fidelity.mjs's own `PORTAL_BAKE_IDLE_SCALE_MULTIPLIER`: `--scale 2` bakes about 4x the pixels of scale 1, and a cold profile needs about 8s there. */
const PORTAL_BAKE_IDLE_SCALE_MULTIPLIER = 4;

function waitForIdleBakes({ maxMs, quietRounds, quietBudgetMs }) {
  return new Promise((resolve) => {
    const deadline = performance.now() + maxMs;
    let quiet = 0;
    const tick = (deadlineInfo) => {
      quiet = !deadlineInfo.didTimeout && deadlineInfo.timeRemaining() >= quietBudgetMs ? quiet + 1 : 0;
      const remaining = deadline - performance.now();
      if (quiet >= quietRounds || remaining <= 0) {
        resolve();
        return;
      }
      requestIdleCallback(tick, { timeout: Math.max(0, remaining) });
    };
    requestIdleCallback(tick, { timeout: maxMs });
  });
}

/** The idle-bake wait's own cap for `--scale`, same fix as fidelity.mjs's `portalBakeIdleMs` (a P3 visual review report: `--scale 2` aborted with "ran quick" at the 1x cap). */
function portalBakeIdleMs(scale) {
  if (scale <= 1) return PORTAL_BAKE_IDLE_MS;
  const maxMs = PORTAL_BAKE_IDLE_MS * PORTAL_BAKE_IDLE_SCALE_MULTIPLIER;
  console.log(`motion: --scale ${scale} raises the idle-bake wait to ${maxMs}ms (from ${PORTAL_BAKE_IDLE_MS}ms)`);
  return maxMs;
}

async function settleIdleBakes(page, scale) {
  await page.evaluate(waitForIdleBakes, {
    maxMs: portalBakeIdleMs(scale),
    quietRounds: PORTAL_BAKE_QUIET_ROUNDS,
    quietBudgetMs: PORTAL_BAKE_QUIET_BUDGET_MS,
  });
}

/** A full Sky portal's own nominal length (design-system 4.1's MOCKUP_TRAVEL_MS), with margin. */
const SKY_PORTAL_SETTLE_MS = 1_800;
/** Well under portalStore.ts's RAPID_TRAVEL_MS (2500ms), so the next click still reads as rapid. */
const RAPID_GAP_MS = 400;

/**
 * A Space's own switcher tile, by `data-switcher-item` (`switcherModel.ts`'s
 * own `space:<id>` item id, set on the element by `SwitcherHost.tsx`) rather
 * than its accessible name: `getByRole("button", { name: "Istanbul" })` (no
 * `exact`) also matched "Istanbul menu", crashing `space-portal-quick`/
 * `space-portal-rapid` (P3 visual review) -- and `exact` alone would not fix
 * it back, since a Space this device owns folds an "Owner" fact into that
 * same name (`SwitcherHost.tsx`'s own `labelOf`), sky's own Istanbul among
 * them (`owner: LOCAL_KEY`, fixtures/mockups.mjs).
 */
function switcherSpaceButton(page, spaceKey) {
  return page.locator(`[data-switcher-item="space:${space(spaceKey)}"]`);
}

/**
 * The pages a transition can run on. `app` is today's real product UI (the
 * default preview scenario, `window.__HUB_PREVIEW__`); `gallery-art` and
 * `gallery-composites` are P1D's and P1E's development-only gallery pages,
 * each exposing its own devtools hooks once mounted.
 */
// Every world's query carries `quality=full` (previewUrl.ts): motion must
// grade the real "on" ambient (drift, cloud shadows, glass...), not whatever
// the graphics safety check decides for this launch's own Edge -- a fresh
// profile every context (`openWorldPage`), so without this the check would
// fire, and tune down, on every single run.
const WORLDS = {
  app: {
    query: (look, locale) => `scenario=default&look=${look}&locale=${locale}&quality=full`,
    async ready(page) {
      await waitForPreviewControls(page);
    },
  },
  "mockup-sky-chat": {
    query: (look, locale) => `scenario=mockup-sky-chat&look=${look}&locale=${locale}&quality=full`,
    async ready(page) {
      await waitForPreviewControls(page);
    },
  },
  onboarding: {
    query: (look, locale) => `scenario=onboarding-entry&look=${look}&locale=${locale}&quality=full`,
    async ready(page) {
      await waitForPreviewControls(page);
    },
  },
  // Six busy channel windows in a balanced Workspace (`dev/previewWorkspaceSeed.ts`).
  "workspaces-six": {
    query: (look, locale) => `scenario=workspaces-six-channels&route=%2Fworkspaces&look=${look}&locale=${locale}&quality=full`,
    async ready(page) {
      await waitForPreviewControls(page);
      await page.waitForFunction(
        () => document.querySelectorAll("[data-workspace-window] [data-scope='message-group']").length >= 6 &&
          document.querySelector(".workspace-separator.is-x") !== null,
        null,
        { timeout: 15_000 },
      );
    },
  },
  "gallery-art": {
    query: (look, locale) => `scenario=gallery-art&look=${look}&locale=${locale}&quality=full`,
    async ready(page) {
      await page.waitForFunction(() => window.__HUB_PORTAL__?.lab != null, null, { timeout: ACTION_TIMEOUT_MS });
    },
  },
  "gallery-composites": {
    query: (look, locale) => `scenario=gallery-composites&look=${look}&locale=${locale}&quality=full`,
    async ready(page) {
      await page.waitForFunction(() => window.__HUB_COMPOSITES__ != null, null, { timeout: ACTION_TIMEOUT_MS });
    },
  },
  "gallery-overlays": {
    query: (look, locale) => `scenario=gallery-overlays&look=${look}&locale=${locale}&quality=full`,
    async ready(page) {
      await page.waitForFunction(() => window.__HUB_OVERLAYS__ != null, null, { timeout: ACTION_TIMEOUT_MS });
    },
  },
};

/**
 * One entry per name in hub-rebuild-plan.md 6.4. `world` (only meaningful
 * when `run` is not null) picks which page `main()` opens for this
 * transition, from `WORLDS`. `setup(page)` (optional) puts the page on the
 * right screen once, before that transition's warmup and sample runs.
 * `run(page, ctx)` performs the transition and resolves once its own
 * completion condition is met; `runOnce` adds the generic quiet-settle
 * after. `run: null` means the system this transition exercises is not in
 * the working tree yet.
 */
const TRANSITIONS = {
  "route-change": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.home);
    },
    async run(page) {
      // The system nav's links carry their badge in the name, e.g.
      // "People, 1 pending request".
      await page.getByRole("link", { name: /^People(,|$)/ }).click();
      await waitForRoute(page, "/people");
      // The route is set before the view has painted; the heading is its own stable id.
      await page.locator("#people-heading").waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
      await page.getByRole("link", { name: /^Home(,|$)/ }).click();
      await waitForRoute(page, "/home");
      await page.locator("#people-heading").waitFor({ state: "hidden", timeout: ACTION_TIMEOUT_MS });
    },
  },
  // The context column's side panels (ui-panels 2026-10-24): closed and reopened from the channel
  // header's buttons, each a round trip so warmup and samples start alike. Members is the default
  // panel, so its round trip closes it first; Pinned starts from a closed column.
  "members-panel": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.tokyoGeneral);
      await waitForContext(page, true);
    },
    async run(page) {
      await clickChannelTool(page, "members");
      await waitForContext(page, false);
      await clickChannelTool(page, "members");
      await waitForContext(page, true);
    },
  },
  "pins-panel": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.tokyoGeneral);
      await waitForContext(page, true);
      await clickChannelTool(page, "members");
      await waitForContext(page, false);
    },
    async run(page) {
      await clickChannelTool(page, "pins");
      await waitForContext(page, true);
      await clickChannelTool(page, "pins");
      await waitForContext(page, false);
    },
  },
  // A live Workspace seam drag across six channel windows: one move per frame, 160 px out and
  // back, then the release's commit. Each window's frame, glass and timeline follow the seam.
  "workspace-seam-resize": {
    world: "workspaces-six",
    async run(page) {
      const seam = page.locator(".workspace-separator.is-x").first();
      await seam.waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
      const box = await seam.boundingBox();
      const x = box.x + box.width / 2, y = box.y + box.height / 2;
      const frame = () => page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => resolve())));
      await page.mouse.move(x, y);
      await page.mouse.down();
      for (const offset of [...Array.from({ length: 41 }, (_, i) => -4 * i), ...Array.from({ length: 81 }, (_, i) => -160 + 4 * i), ...Array.from({ length: 41 }, (_, i) => 160 - 4 * i)]) {
        await page.mouse.move(x + offset, y);
        await frame();
      }
      await page.mouse.up();
      await page.locator(".workspace-separator.is-x").first().waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
    },
  },
  // A popover out of its trigger: the composer's emoji picker, opened and closed with Escape.
  "emoji-popover": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.tokyoGeneral);
    },
    async run(page) {
      await page.locator('button[aria-label="Emoji"]:visible').first().click();
      const surface = page.locator('[data-scope="popover"][data-part="content"]:visible').first();
      await surface.waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
      await page.keyboard.press("Escape");
      await page.locator('[data-scope="popover"][data-part="content"]').first()
        .waitFor({ state: "detached", timeout: ACTION_TIMEOUT_MS });
    },
  },
  // A main page switch: a Space to Activity through the system navigation, and back through the switcher.
  "space-route-switch": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.tokyoGeneral);
    },
    async run(page) {
      await page.locator(`a[href="${ROUTES.activity}"]:visible`).first().click();
      await waitForShellRoute(page, "activity");
      await switcherSpaceButton(page, "tokyo").first().click();
      await waitForShellRoute(page, "spaces");
    },
  },
  "channel-switch": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.tokyoGeneral);
    },
    async run(page) {
      // Not `exact`: a channel with unread messages (trip-planning always
      // does, in the default fixtures) carries its unread count in the same
      // link's accessible name, e.g. "trip-planning12".
      await page.getByRole("link", { name: "trip-planning" }).first().click();
      await page.getByPlaceholder("Message #trip-planning").waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
      await page.getByRole("link", { name: "general" }).first().click();
      await page.getByPlaceholder("Message #general").waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
    },
  },
  // dialog-open, menu-open, toast-deck and sheet-open all run on P1C's
  // gallery-overlays page through window.__HUB_OVERLAYS__ (each hook
  // resolves when its own animation ends, so no extra waitFor is needed
  // here); route-change and channel-switch are the only two transitions
  // still left on today's UI, pending P2A's shell.
  "dialog-open": {
    world: "gallery-overlays",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_OVERLAYS__.openDialog());
      await page.evaluate(() => window.__HUB_OVERLAYS__.closeDialog());
    },
  },
  "menu-open": {
    world: "gallery-overlays",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_OVERLAYS__.openMenu());
      await page.evaluate(() => window.__HUB_OVERLAYS__.closeMenu());
    },
  },
  "toast-deck": {
    world: "gallery-overlays",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_OVERLAYS__.showToasts(3));
    },
  },
  "sheet-open": {
    world: "gallery-overlays",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_OVERLAYS__.openSheet());
      await page.evaluate(() => window.__HUB_OVERLAYS__.closeSheet());
    },
  },
  "experience-switch": {
    world: "app",
    async setup() {},
    // Handled in runOnce: it alternates through --look via ctx.nextLook()
    // and goes through window.__HUB_PREVIEW__.setLook (P1A's switchLook),
    // not a page interaction.
    run: "experience-switch",
  },
  "space-portal": {
    world: "gallery-art",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_PORTAL__.lab.travel("crossfade"));
    },
  },
  "space-portal-late-arrival": {
    world: "gallery-art",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_PORTAL__.lab.travel("late-arrival"));
    },
  },
  "portal-stress": {
    world: "gallery-art",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_PORTAL__.lab.travel("stress"));
    },
  },
  "peer-portal": {
    world: "gallery-art",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_PORTAL__.lab.travel("peer"));
    },
  },
  "message-arrival": {
    world: "gallery-composites",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_COMPOSITES__.arrive());
    },
  },
  "older-page-load": {
    world: "gallery-composites",
    async setup() {},
    async run(page) {
      await page.evaluate(() => window.__HUB_COMPOSITES__.loadOlder());
    },
  },
  "timeline-scroll": {
    world: "gallery-composites",
    async setup() {},
    async run(page) {
      const viewport = page.locator("[data-composites-gallery] [data-scope='timeline'][data-part='viewport']");
      await viewport.waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
      await viewport.hover();
      await page.mouse.wheel(0, 2_400);
      let last = await viewport.evaluate((element) => element.scrollTop);
      const deadline = Date.now() + ACTION_TIMEOUT_MS;
      for (;;) {
        await sleep(100);
        const current = await viewport.evaluate((element) => element.scrollTop);
        if (current === last) return;
        last = current;
        if (Date.now() > deadline) return;
      }
    },
  },
  // Both round-trip ("Join voice" on the stage, the voice panel's Leave), like route-change and
  // channel-switch do, so each can repeat across warmup and sample runs; the
  // pair only differs in which half starts and ends the round trip, so the
  // named transition is always the first click inside `run`.
  "voice-join": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.tokyoLounge);
    },
    async run(page) {
      await page.getByRole("button", { name: "Join voice", exact: true }).click();
      await waitForVoiceJoined(page, true);
      await leaveVoice(page);
      await waitForVoiceJoined(page, false);
    },
  },
  "voice-leave": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.tokyoLounge);
      await page.getByRole("button", { name: "Join voice", exact: true }).click();
      await waitForVoiceJoined(page, true);
    },
    async run(page) {
      await leaveVoice(page);
      await waitForVoiceJoined(page, false);
      await page.getByRole("button", { name: "Join voice", exact: true }).click();
      await waitForVoiceJoined(page, true);
    },
  },
  "ambient-idle": {
    world: "app",
    async setup(page) {
      await gotoRoute(page, ROUTES.home);
    },
    async run(page) {
      await page.waitForTimeout(1_000);
    },
  },
  // Real pack travel in a mockup world (docs/design/mockups/sky), not P1D's
  // lab: a click on the Istanbul switcher item, per portalStore.ts's
  // `choosePortalVariant`. "Rapid" round-trips within RAPID_TRAVEL_MS
  // (2500ms) of the previous settle, so the second leg reads rapid and goes
  // quick; "quick" primes one settled portal in `setup` and then keeps every
  // click inside that same rapid window, so the whole sampled run measures
  // the quick director's own steady state rather than the moment it kicks in.
  "space-portal-quick": {
    world: "mockup-sky-chat",
    async setup(page, scale) {
      await settleIdleBakes(page, scale);
      await switcherSpaceButton(page, "sky-istanbul").click();
      await page.waitForTimeout(SKY_PORTAL_SETTLE_MS);
    },
    async run(page) {
      await page.waitForTimeout(RAPID_GAP_MS);
      await page.getByRole("button", { name: "Tokyo Crew" }).click();
      await page.waitForTimeout(SKY_PORTAL_SETTLE_MS * 0.6);
      await page.waitForTimeout(RAPID_GAP_MS);
      await switcherSpaceButton(page, "sky-istanbul").click();
      await page.waitForTimeout(SKY_PORTAL_SETTLE_MS * 0.6);
    },
  },
  "space-portal-rapid": {
    world: "mockup-sky-chat",
    async setup(page, scale) {
      await settleIdleBakes(page, scale);
    },
    async run(page) {
      await switcherSpaceButton(page, "sky-istanbul").click();
      await page.waitForTimeout(SKY_PORTAL_SETTLE_MS);
      await page.waitForTimeout(RAPID_GAP_MS);
      await page.getByRole("button", { name: "Tokyo Crew" }).click();
      await page.waitForTimeout(SKY_PORTAL_SETTLE_MS);
    },
  },
  // The onboarding handoff (design-system 5.3.6; `handoffMode: "play"`,
  // scenarios.mjs) plays for real once this device's joiner pairing session
  // reaches a ready account -- a one-shot lifecycle event, unlike every other
  // transition above: there is no in-preview way to sign back out and re-arm
  // it, so a warmup or sample call after the first is a deliberate no-op
  // (checked by the pairing button's absence) rather than a crash. The first
  // call is the one real sample this transition gets per run. Every
  // onboarding start opens on "Pick your experience", whose Continue leads
  // to the entry card with "Pair this device".
  handoff: {
    world: "onboarding",
    async setup(page, scale) {
      await settleIdleBakes(page, scale);
    },
    async run(page) {
      const continueButton = page.getByRole("button", { name: "Continue", exact: true });
      if ((await continueButton.count()) > 0) await continueButton.click();
      const pairButton = page.getByRole("button", { name: "Pair this device" });
      await pairButton.waitFor({ timeout: 5_000 }).catch(() => undefined);
      if ((await pairButton.count()) === 0) return;
      await pairButton.click();
      await page
        .waitForFunction(() => window.location.pathname.length > 1, null, { timeout: 20_000 })
        .catch(() => undefined);
      await page.waitForTimeout(2_000);
    },
  },
};

function budgetFor(cpuMultiple) {
  return {
    longFrameMs: LONG_FRAME_BUDGET_MS[cpuMultiple] ?? LONG_FRAME_BUDGET_MS[1],
    fullDroppedFrames: FULL_DROPPED_FRAME_BUDGET[cpuMultiple] ?? FULL_DROPPED_FRAME_BUDGET[1],
  };
}

/**
 * The portal lab's own frame log (`frameLogger.ts`), keyed by `"<look>:
 * <kind>"` with a list per key; `runOnce` clears it before every run, so the
 * entry with the highest `seq` across every key is unambiguously this run's
 * (there is exactly one portal kind in the lab, `"space"`, but reading the
 * max `seq` instead of assuming that key needs no assumption about it).
 * `null` on a page that never set `window.__HUB_PORTAL__`, or an empty log.
 */
async function readLatestPortalEntry(page) {
  return page
    .evaluate(() => {
      const log = window.__HUB_PORTAL__?.log;
      if (!log) return null;
      const all = Object.values(log).flat();
      if (all.length === 0) return null;
      return all.reduce((latest, entry) => (entry.seq > latest.seq ? entry : latest));
    })
    .catch(() => null);
}

const BASELINE_WINDOW_MS = 1_000;

/**
 * The CDP trace's `DroppedFrame` events have a noise floor even on a fully
 * idle page: measured directly (never guessed) on this machine, a quiet
 * second showed 27-64 of them, almost all with `args.hasPartialUpdate:
 * true` -- Edge keeps issuing BeginFrames well above the display's refresh
 * rate under CDP tracing (about 300 in that second, against ~280
 * DrawFrame), and "dropped" here counts any of those a frame was not
 * produced for, due or not. Full and partial drops are corrected against
 * their own idle rate separately, the same way: `runOnce` reports each
 * run's *excess* over what an idle page on this same world already shows
 * for that long, instead of grading the raw count (plan 6.4's own P0
 * follow-up found every `experience-switch` case failing this way despite
 * a 3.7ms p95 and no long frames -- the drops were baseline noise, not real
 * ones; the follow-up after that found the survivors were almost all
 * partial updates, hence the full/partial split this function now feeds).
 */
async function measureDroppedFrameBaseline(page, client, cpuMultiple) {
  await client.send("Emulation.setCPUThrottlingRate", { rate: cpuMultiple });
  const traceEvents = [];
  const onData = (params) => {
    for (const event of params.value ?? []) traceEvents.push(event);
  };
  client.on("Tracing.dataCollected", onData);
  await client.send("Tracing.start", { categories: TRACE_CATEGORIES, transferMode: "ReportEvents" });
  await page.waitForTimeout(BASELINE_WINDOW_MS);
  await client.send("Tracing.end");
  await new Promise((resolve) => client.once("Tracing.tracingComplete", resolve));
  client.off("Tracing.dataCollected", onData);
  await client.send("Emulation.setCPUThrottlingRate", { rate: 1 });
  const dropEvents = traceEvents.filter((event) => event.name === "DroppedFrame");
  const full = dropEvents.filter((event) => event.args?.hasPartialUpdate !== true).length;
  const partial = dropEvents.length - full;
  return {
    windowMs: BASELINE_WINDOW_MS,
    full: { count: full, perMs: full / BASELINE_WINDOW_MS },
    partial: { count: partial, perMs: partial / BASELINE_WINDOW_MS },
  };
}

/** `looks[0]` and, when there is a second, an alternating target; ping-pongs on every call. Degenerates to `looks[0]` both ways when only one is given. */
function createLookCycle(looks) {
  const start = looks[0];
  const target = looks.find((look) => look !== start) ?? start;
  let current = start;
  return () => {
    const next = current === start ? target : start;
    current = next;
    return next;
  };
}

/**
 * Confirmed empirically against this Edge build (scratchpad/p2sky/
 * compositeprobe.mjs, run directly: four targets animated the same
 * transform, only the `visibility: hidden` one produced this exact
 * bitmask with no `unsupportedProperties`; a paused-then-played,
 * offscreen-positioned or inline target did not). An invisible target
 * paints nothing, so an animation on it falling back to the main thread can
 * never cost a visible frame -- unlike every other reason here, this one
 * alone never gates a transition (see `gradeWindow`'s `failed`), though it
 * is still reported: `portalEngine.ts`'s `settle()` calls `ctx.world.resume()`
 * unconditionally on both world slots, so an ambient loop legitimately
 * resumes on the one still hidden after a place change, and that is worth
 * knowing about even though it costs nothing.
 */
const VISIBILITY_HIDDEN_COMPOSITE_BIT = 131_072;
/**
 * Confirmed empirically (scratchpad/p2sky/compfail4.mjs, run directly:
 * `ambientPolicy.ts`'s `holdAmbient()` -- called by the portal engine and the
 * experience switch to pause every ambient loop where it stands -- produces
 * this exact bitmask on the loop's own animations for as long as they are
 * held). A held animation's `currentTime` cannot advance, by definition of
 * `pause()`, so this reason alone is graded benign only when the trace's own
 * live-animation watch (`installAnimationWatch` below) never saw that
 * element's animations reach `"running"` during the whole measured window;
 * if a hold released early and the loop resumed before the window closed,
 * the same bitmask is a real compositing fallback and still fails the run.
 */
const AMBIENT_HOLD_COMPOSITE_BIT = 1_024;
/** The exact prefix `gradeWindow` recognises to exempt a reason from failing, alongside its existing "long-animation-frame not supported" one. */
const BENIGN_COMPOSITING_PREFIX = "compositing note (hidden target, not gated)";

/**
 * Whether a compositing failure of `bitmask` is benign given whether that
 * animation's target was ever seen `"running"` during the measured window
 * (`wasAdvancing`) and the trace's own `unsupportedProperties`. Only the
 * visibility-hidden reason alone is a blanket benign; the ambient-hold bit is
 * benign only while the target was never seen running. Any named unsupported
 * property is always a real fallback.
 */
function isBenignCompositingFailure(bitmask, wasAdvancing, unsupportedProperties = []) {
  if (unsupportedProperties.length > 0) return false;
  // The hidden target on its own paints nothing.
  if (bitmask === VISIBILITY_HIDDEN_COMPOSITE_BIT) return true;
  // A hold released early is a real fallback; benign only when the element never ran.
  if (bitmask === (VISIBILITY_HIDDEN_COMPOSITE_BIT | AMBIENT_HOLD_COMPOSITE_BIT)) return !wasAdvancing;
  if (bitmask === AMBIENT_HOLD_COMPOSITE_BIT) return !wasAdvancing;
  return false;
}

/**
 * A compositing failure's reason, from an `Animation` trace event's
 * `args.data.compositeFailed` (a nonzero reason bitmask, present only on a
 * failure -- confirmed empirically absent from a composited animation's own
 * events) and `args.data.unsupportedProperties` (the CSS property names, when
 * that specific reason is a named property). Falls back to the raw bitmask
 * so a reason without a named property is still reported, never swallowed.
 * The failure event itself carries neither the animation's name nor its
 * target, only the async id (`id2.local`) it shares with that animation's
 * own begin event (`ph: "b"`, which does carry `displayName`/`nodeName`, or
 * failing those its raw `nodeId`); joined back here so a reason names its
 * element whenever the trace lets it. `advancingNodeIds` (backend node ids,
 * `installAnimationWatch`'s own collection) is what `isBenignCompositingFailure`
 * checks a `1024` failure's `nodeId` against.
 */
function compositingFailureReasons(traceEvents, advancingNodeIds) {
  const beginById = new Map();
  for (const event of traceEvents) {
    if (event.name === "Animation" && event.ph === "b" && event.id2?.local !== undefined) {
      beginById.set(event.id2.local, event.args?.data ?? {});
    }
  }
  return traceEvents
    .filter((event) => event.name === "Animation" && typeof event.args?.data?.compositeFailed === "number" && event.args.data.compositeFailed !== 0)
    .map((event) => {
      const bitmask = event.args.data.compositeFailed;
      const properties = event.args.data.unsupportedProperties;
      const reason =
        Array.isArray(properties) && properties.length > 0
          ? properties.join(", ")
          : `compositeFailed bitmask ${bitmask}`;
      const begin = event.id2?.local !== undefined ? beginById.get(event.id2.local) : undefined;
      const target = begin?.displayName || begin?.nodeName || (begin !== undefined ? `node ${begin.nodeId}` : null);
      const wasAdvancing = begin?.nodeId !== undefined && advancingNodeIds.has(begin.nodeId);
      return {
        text: target ? `${target}: ${reason}` : reason,
        benign: isBenignCompositingFailure(bitmask, wasAdvancing, Array.isArray(properties) ? properties : []),
      };
    });
}

/**
 * Marks every element whose animation is seen `"running"` with `data-motion-seen-running`: the
 * one page-side signal `compositingFailureReasons` needs to tell a `holdAmbient()` pause from an
 * animation that composited fine the whole time. `document.getAnimations()` is sampled once per
 * frame, so an `Element.animate()` loop started in the window and a CSS `animation-play-state`
 * resume are both seen even though neither fires a start event; the initial scan covers
 * animations already running at install time. `play()` is patched too, as a cheap early mark.
 * The marks are written once when the watch stops, not per frame, so the watch adds no DOM
 * writes to the transition it measures. Stopped by the returned function;
 * `collectAdvancingNodeIds` reads the marks.
 */
async function installAnimationWatch(page) {
  await page.evaluate(() => {
    const marked = new Set();
    const mark = (target) => {
      if (!(target instanceof Element) || marked.has(target)) return;
      marked.add(target);
    };
    const markRunning = () => {
      for (const animation of document.getAnimations()) {
        if (animation.playState === "running") mark(animation.effect?.target);
      }
    };
    // `ambientPolicy.ts`'s resume calls `play()`: no animationstart or transition event follows.
    const nativePlay = Animation.prototype.play;
    Animation.prototype.play = function patchedPlay(...args) {
      const result = nativePlay.apply(this, args);
      mark(this.effect?.target);
      return result;
    };
    const onStart = (event) => mark(event.target);
    // Existing animations at install time; every later frame catches starts and play-state resumes.
    markRunning();
    let frame = window.requestAnimationFrame(function sample() {
      markRunning();
      frame = window.requestAnimationFrame(sample);
    });
    document.addEventListener("animationstart", onStart, true);
    document.addEventListener("transitionrun", onStart, true);
    document.addEventListener("transitionstart", onStart, true);
    window.__motionWatchStop__ = () => {
      document.removeEventListener("animationstart", onStart, true);
      document.removeEventListener("transitionrun", onStart, true);
      document.removeEventListener("transitionstart", onStart, true);
      window.cancelAnimationFrame(frame);
      Animation.prototype.play = nativePlay;
      // One DOM write per seen element, after the measured window: a per-frame attribute
      // write on every target would add style work to the transition it is measuring.
      for (const element of marked) element.setAttribute("data-motion-seen-running", "");
    };
  });
  return async () => {
    await page.evaluate(() => window.__motionWatchStop__?.());
  };
}

/**
 * Records `transitionrun` events for the token-driving properties while a look switch runs.
 * Installed only around `experience-switch`; the returned stop function hands back every
 * event with its page-clock time, so runOnce keeps only the span between the switch's own
 * start and settled marks. A transition that still starts shows up here even when the trace
 * names no compositing bit for it.
 */
async function installTokenTransitionWatch(page) {
  await page.evaluate((properties) => {
    const events = [];
    const describe = (target) => {
      if (!(target instanceof Element)) return "";
      const classes = typeof target.className === "string"
        ? target.className.trim().split(/\s+/).filter(Boolean)
        : [];
      return `${target.tagName.toLowerCase()}${target.id === "" ? "" : `#${target.id}`}${classes.length === 0 ? "" : `.${classes.join(".")}`}`;
    };
    const onRun = (event) => {
      if (!properties.includes(event.propertyName)) return;
      events.push({ property: event.propertyName, at: performance.now(), target: describe(event.target) });
    };
    document.addEventListener("transitionrun", onRun, true);
    window.__motionTokenTransitionsStop__ = () => {
      document.removeEventListener("transitionrun", onRun, true);
      return events;
    };
  }, TOKEN_TRANSITION_PROPERTIES);
  return async () => page.evaluate(() => window.__motionTokenTransitionsStop__?.() ?? []);
}

/** The backend node ids `installAnimationWatch` marked, then clears the marks so they never leak into the next sample. */
async function collectAdvancingNodeIds(page, client) {
  const { root } = await client.send("DOM.getDocument", { depth: -1 });
  const { nodeIds } = await client.send("DOM.querySelectorAll", {
    nodeId: root.nodeId,
    selector: "[data-motion-seen-running]",
  });
  const advancing = new Set();
  for (const nodeId of nodeIds) {
    const { node } = await client.send("DOM.describeNode", { nodeId });
    advancing.add(node.backendNodeId);
  }
  await page.evaluate(() => {
    for (const element of document.querySelectorAll("[data-motion-seen-running]")) {
      element.removeAttribute("data-motion-seen-running");
    }
  });
  return advancing;
}

/**
 * Checks the compositing-failure grading (`isBenignCompositingFailure`,
 * `compositingFailureReasons`) against fixed trace-event fixtures, no
 * browser involved: `node motion.mjs --self-test` (round 5, item 4). Throws
 * on the first wrong grade.
 */
function selfTestCompositingGrade() {
  assert.equal(isBenignCompositingFailure(VISIBILITY_HIDDEN_COMPOSITE_BIT, false), true, "a hidden target alone is benign");
  assert.equal(isBenignCompositingFailure(VISIBILITY_HIDDEN_COMPOSITE_BIT, true), true, "a hidden target alone stays benign even if it were somehow seen running");
  assert.equal(isBenignCompositingFailure(VISIBILITY_HIDDEN_COMPOSITE_BIT | AMBIENT_HOLD_COMPOSITE_BIT, false), true, "hidden + a held ambient loop, never seen running: benign");
  assert.equal(isBenignCompositingFailure(VISIBILITY_HIDDEN_COMPOSITE_BIT | AMBIENT_HOLD_COMPOSITE_BIT, true), false, "hidden + a held loop seen running: a real fallback");
  assert.equal(isBenignCompositingFailure(VISIBILITY_HIDDEN_COMPOSITE_BIT | 32, true), false, "hidden + invalid-state is not proven benign");
  assert.equal(isBenignCompositingFailure(VISIBILITY_HIDDEN_COMPOSITE_BIT | 32 | AMBIENT_HOLD_COMPOSITE_BIT, true), false, "hidden + invalid-state + hold is not proven benign");
  assert.equal(isBenignCompositingFailure(VISIBILITY_HIDDEN_COMPOSITE_BIT | 256, true), false, "an unverified reason combined with hidden is not benign");
  assert.equal(isBenignCompositingFailure(VISIBILITY_HIDDEN_COMPOSITE_BIT, false, ["width"]), false, "a named unsupported property is never benign");
  assert.equal(isBenignCompositingFailure(AMBIENT_HOLD_COMPOSITE_BIT, false), true, "held the whole window: benign");
  assert.equal(isBenignCompositingFailure(AMBIENT_HOLD_COMPOSITE_BIT, true), false, "seen running: a real fallback, not just the hold");
  assert.equal(isBenignCompositingFailure(8, false), false, "an unrecognised reason is never graded benign");

  const beginEvent = { name: "Animation", ph: "b", id2: { local: "0x1" }, args: { data: { nodeId: 42, nodeName: "world drift" } } };
  const heldFailure = {
    name: "Animation",
    ph: "n",
    id2: { local: "0x1" },
    args: { data: { compositeFailed: AMBIENT_HOLD_COMPOSITE_BIT } },
  };
  const heldReasons = compositingFailureReasons([beginEvent, heldFailure], new Set());
  assert.deepEqual(
    heldReasons,
    [{ text: "world drift: compositeFailed bitmask 1024", benign: true }],
    "held ambient loop, never seen running: graded benign",
  );

  const stillAdvancingReasons = compositingFailureReasons([beginEvent, heldFailure], new Set([42]));
  assert.deepEqual(
    stillAdvancingReasons,
    [{ text: "world drift: compositeFailed bitmask 1024", benign: false }],
    "same bitmask, but node 42 was seen running: not benign",
  );

  const namedPropertyFailure = {
    name: "Animation",
    ph: "n",
    id2: { local: "0x1" },
    args: { data: { compositeFailed: 8, unsupportedProperties: ["width"] } },
  };
  const namedReasons = compositingFailureReasons([beginEvent, namedPropertyFailure], new Set());
  assert.deepEqual(
    namedReasons,
    [{ text: "world drift: width", benign: false }],
    "an unsupported-property failure still fails, and names the property",
  );
}

/**
 * The animation watch against fake page globals: an `Element.animate()` loop started after
 * install and a CSS animation resumed through `animation-play-state` are both running at a
 * sampled frame, and the stop cancels the frame loop. No browser.
 */
async function selfTestAnimationWatch() {
  const saved = {
    window: globalThis.window,
    document: globalThis.document,
    Element: globalThis.Element,
    Animation: globalThis.Animation,
  };
  class FakeElement {
    marked = false;
    setAttribute(name) {
      if (name === "data-motion-seen-running") this.marked = true;
    }
  }
  class FakeAnimation {
    play() {}
  }
  const initial = new FakeElement();
  const animated = new FakeElement();
  const resumedElement = new FakeElement();
  const animations = [{ playState: "running", effect: { target: initial } }];
  const frames = [];
  const cancelled = new Set();
  let nextFrame = 0;
  const fakeWindow = {
    __motionWatchStop__: null,
    requestAnimationFrame(callback) {
      frames.push(callback);
      nextFrame += 1;
      return nextFrame;
    },
    cancelAnimationFrame(id) {
      cancelled.add(id);
    },
  };
  const fakeDocument = {
    getAnimations: () => animations,
    addEventListener() {},
    removeEventListener() {},
  };
  globalThis.window = fakeWindow;
  globalThis.document = fakeDocument;
  globalThis.Element = FakeElement;
  globalThis.Animation = FakeAnimation;
  try {
    const fakePage = { evaluate: async (callback) => callback() };
    const stop = await installAnimationWatch(fakePage);
    // A loop started by Element.animate() during the window.
    animations.push({ playState: "running", effect: { target: animated } });
    // A CSS animation resumed by animation-play-state.
    const resumed = { playState: "paused", effect: { target: resumedElement } };
    animations.push(resumed);
    resumed.playState = "running";
    const frame = frames.shift();
    assert.equal(typeof frame, "function", "the watch scheduled a frame");
    frame();
    assert.equal(animated.marked, false, "the watch writes no per-frame attribute");
    assert.equal(resumedElement.marked, false, "the watch writes no per-frame attribute");
    await stop();
    assert.equal(initial.marked, true, "a running Element.animate loop at install is seen");
    assert.equal(animated.marked, true, "an Element.animate loop started in the window is seen");
    assert.equal(resumedElement.marked, true, "a CSS animation-play-state resume is seen");
    assert.ok(cancelled.size > 0, "stopping cancels the frame loop");
  } finally {
    if (saved.window === undefined) delete globalThis.window; else globalThis.window = saved.window;
    if (saved.document === undefined) delete globalThis.document; else globalThis.document = saved.document;
    if (saved.Element === undefined) delete globalThis.Element; else globalThis.Element = saved.Element;
    if (saved.Animation === undefined) delete globalThis.Animation; else globalThis.Animation = saved.Animation;
  }
}

async function selfTest() {
  const checks = [
    ["compositing grade", selfTestCompositingGrade],
    ["presented frame drops", selfTestPresentedFrameDrops],
    ["animation watch", selfTestAnimationWatch],
  ];
  for (const [label, check] of checks) {
    await check();
    process.stdout.write(`ok  ${label}\n`);
  }
  process.stdout.write(`${checks.length} self-test(s) passed\n`);
}

/**
 * The channel switch ends on the product's settled frame, not when a placeholder first appears.
 * Sample `document.getAnimations()` once per frame and close the window after two consecutive
 * frames with no running finite animation (entrances, crossfades, route transitions); ambient
 * loops are infinite and are left to `waitForQuiet`.
 */
async function waitForFiniteAnimations(page) {
  await page.evaluate(async (timeoutMs) => {
    const finite = (animation) => {
      const end = animation.effect?.getComputedTiming?.().endTime;
      return typeof end === "number" && Number.isFinite(end) && end > 0;
    };
    const deadline = performance.now() + timeoutMs;
    let quietFrames = 0;
    while (quietFrames < 2) {
      if (performance.now() >= deadline) {
        throw new Error(`finite animations kept restarting for ${timeoutMs} ms`);
      }
      await new Promise((resolve) => requestAnimationFrame(resolve));
      const running = document.getAnimations().some(
        (animation) => finite(animation) && animation.playState === "running",
      );
      quietFrames = running ? 0 : quietFrames + 1;
    }
  }, FINITE_ANIMATION_TIMEOUT_MS);
}

/**
 * Runs one CDP trace window around `name`'s transition: sets CPU throttling,
 * installs the in-page recorder, clears the portal lab's own log, runs the
 * transition (plus the generic quiet settle), tears the recorder down, and
 * parses the trace's `DroppedFrame` and `Animation` events -- all naturally
 * scoped to this call, since `Tracing.start`/`Tracing.end` wrap exactly this
 * window. `baseline` (from `measureDroppedFrameBaseline`) turns each raw
 * count into the number in excess of what an idle page shows for a window
 * this long.
 */
async function runOnce(page, client, name, cpuMultiple, ctx, baseline) {
  await client.send("Emulation.setCPUThrottlingRate", { rate: cpuMultiple });
  await page.evaluate(() => {
    performance.clearMarks();
    window.__HUB_PORTAL__?.clear();
  });
  await installRecorder(page);
  const stopAnimationWatch = await installAnimationWatch(page);
  const stopTokenWatch = name === "experience-switch" ? await installTokenTransitionWatch(page) : null;

  const traceEvents = [];
  const onData = (params) => {
    for (const event of params.value ?? []) traceEvents.push(event);
  };
  client.on("Tracing.dataCollected", onData);
  await client.send("Tracing.start", { categories: TRACE_CATEGORIES, transferMode: "ReportEvents" });
  const windowStartedAt = Date.now();

  let switchMarks = null;
  await page.evaluate(() => performance.mark("motion:run:start"));
  if (name === "experience-switch") {
    const target = ctx.nextLook();
    await page.evaluate((look) => window.__HUB_PREVIEW__?.setLook(look), target);
    switchMarks = await page.evaluate((marks) => {
      const entries = performance.getEntriesByType("mark");
      const byName = (markName) => entries.find((entry) => entry.name === markName)?.startTime ?? null;
      return { start: byName(marks.start), ready: byName(marks.ready), settled: byName(marks.settled) };
    }, SWITCH_MARKS);
  } else {
    // A link's accessible name can change under the click (an unread badge
    // clearing) and detach the element Playwright already resolved to;
    // retried here rather than debugged away, since a re-render mid-click
    // is a real, if rare, thing a real user's click can race too.
    await retry(() => TRANSITIONS[name].run(page), 3);
    if (name === "channel-switch") await waitForFiniteAnimations(page);
  }
  await page.evaluate(() => performance.mark("motion:run:end"));
  await waitForQuiet(page);
  const windowMs = Date.now() - windowStartedAt;

  await client.send("Tracing.end");
  await new Promise((resolve) => client.once("Tracing.tracingComplete", resolve));
  client.off("Tracing.dataCollected", onData);
  await client.send("Emulation.setCPUThrottlingRate", { rate: 1 });
  await stopAnimationWatch();
  const rawTokenTransitions = stopTokenWatch === null ? [] : await stopTokenWatch();

  const recorded = await teardownRecorder(page);
  const allDropEvents = traceEvents.filter((event) => event.name === "DroppedFrame");
  // The trace's own marks time the visible span of a transition: the
  // experience switch's start/settled, or the generic run start/end wrapped
  // around `run()`. The wait-for-quiet tail after that span resumes ambient
  // loops and is not part of the transition. Raw drop events outside the span
  // are dropped from both the count and the baseline correction; the frames a
  // person actually sees inside it are counted from DrawFrame gaps below.
  const traceMarkTime = (name) => {
    const event = traceEvents.find((entry) => entry.name === name);
    return event === undefined ? null : event.ts / 1000;
  };
  const switchStart = traceMarkTime(SWITCH_MARKS.start);
  const switchReady = traceMarkTime(SWITCH_MARKS.ready);
  const switchSettled = traceMarkTime(SWITCH_MARKS.settled);
  const runStart = traceMarkTime("motion:run:start");
  const runEnd = traceMarkTime("motion:run:end");
  const switchWindow = switchStart !== null && switchSettled !== null ? { start: switchStart, end: switchSettled } : null;
  const runWindow = runStart !== null && runEnd !== null ? { start: runStart, end: runEnd } : null;
  const measuredWindow = name === "experience-switch" ? switchWindow : name === "channel-switch" ? runWindow : null;
  const dropWindowMs = measuredWindow === null ? windowMs : Math.max(0, measuredWindow.end - measuredWindow.start);
  const dropEvents = measuredWindow === null
    ? allDropEvents
    : allDropEvents.filter((event) => {
        const at = event.ts / 1000;
        return at >= measuredWindow.start && at <= measuredWindow.end;
      });
  const rawFullDroppedFrames = dropEvents.filter((event) => event.args?.hasPartialUpdate !== true).length;
  const rawPartialDroppedFrames = dropEvents.length - rawFullDroppedFrames;
  const fullDroppedFrames = Math.max(0, Math.round(rawFullDroppedFrames - baseline.full.perMs * dropWindowMs));
  const partialDroppedFrames = Math.max(0, Math.round(rawPartialDroppedFrames - baseline.partial.perMs * dropWindowMs));
  const drawTimes = [];
  const seenFrames = new Set();
  for (const event of traceEvents) {
    if (event.name !== "DrawFrame") continue;
    const frameSeqId = event.args?.frameSeqId;
    const layerTreeId = event.args?.layerTreeId;
    const key = frameSeqId === undefined ? `event:${event.ts}` : `${layerTreeId ?? ""}:${frameSeqId}`;
    if (seenFrames.has(key)) continue;
    seenFrames.add(key);
    drawTimes.push(event.ts / 1000);
  }
  const presentedDroppedFrames = measuredWindow === null
    ? null
    : presentedFrameDrops(
        drawTimes,
        name === "experience-switch" ? switchReady ?? measuredWindow.start : measuredWindow.start,
        measuredWindow.end,
      );
  const advancingNodeIds = await collectAdvancingNodeIds(page, client);
  const compositingTrace = measuredWindow === null
    ? traceEvents
    : traceEvents.filter((event) => {
        const at = event.ts / 1000;
        return at >= measuredWindow.start && at < measuredWindow.end;
      });
  const compositingFailures = compositingFailureReasons(compositingTrace, advancingNodeIds);
  const portalEntry = await readLatestPortalEntry(page);
  const tokenTransitions =
    name === "experience-switch" && switchMarks !== null &&
    switchMarks.start !== null && switchMarks.settled !== null
      ? rawTokenTransitions.filter((event) => event.at >= switchMarks.start && event.at <= switchMarks.settled)
      : [];

  return {
    longFrames: recorded.loFrames,
    longFramesSupported: recorded.supported,
    frameTimes: recorded.frameTimes,
    layoutShifts: recorded.layoutShifts ?? [],
    fullDroppedFrames,
    rawFullDroppedFrames,
    partialDroppedFrames,
    rawPartialDroppedFrames,
    presentedDroppedFrames,
    compositingFailures,
    tokenTransitions,
    windowMs,
    dropWindowMs,
    switchMarks,
    portalEntry,
  };
}

/** design-system 5.5 / plan 6.4, applied to one sample's `longFrames`/`frameTimes` window. */
function gradeWindow(samples, cpuMultiple, { checkP95 = false } = {}) {
  const { longFrameMs, fullDroppedFrames: fullDropBudget } = budgetFor(cpuMultiple);
  const measured = samples.filter((sample) => sample.longFramesSupported);
  const allLongFrames = measured.flatMap((sample) => sample.longFrames);
  const overBudget = allLongFrames.filter((frame) => frame.duration > longFrameMs);
  const maxLongFrameMs = allLongFrames.reduce((max, frame) => Math.max(max, frame.duration), 0);

  const maxFullDropped = samples.reduce(
    (max, sample) => Math.max(max, sample.presentedDroppedFrames ?? sample.fullDroppedFrames),
    0,
  );
  const maxFullDroppedRaw = samples.reduce((max, sample) => Math.max(max, sample.rawFullDroppedFrames ?? 0), 0);
  const maxPartialDropped = samples.reduce((max, sample) => Math.max(max, sample.partialDroppedFrames), 0);
  const maxPartialDroppedRaw = samples.reduce((max, sample) => Math.max(max, sample.rawPartialDroppedFrames ?? 0), 0);
  const compositingEntries = samples.flatMap((sample) => sample.compositingFailures ?? []);
  const compositingReasons = [...new Set(compositingEntries.filter((entry) => !entry.benign).map((entry) => entry.text))];
  const compositingBenign = [...new Set(compositingEntries.filter((entry) => entry.benign).map((entry) => entry.text))];

  const allFrameTimes = samples.flatMap((sample) => sample.frameTimes).sort((a, b) => a - b);
  const p95FrameMs = percentile(allFrameTimes, 0.95);
  // Reported, never graded: the most any one sample shifted, all shifts and those without input.
  const shiftSum = (sample, input) =>
    (sample.layoutShifts ?? []).filter((entry) => input || !entry.input).reduce((sum, entry) => sum + entry.value, 0);
  const layoutShift = samples.reduce((max, sample) => Math.max(max, shiftSum(sample, true)), 0);
  const layoutShiftWithoutInput = samples.reduce((max, sample) => Math.max(max, shiftSum(sample, false)), 0);

  const reasons = [];
  if (measured.length === 0) {
    reasons.push("long-animation-frame not supported by this Edge build: long-frame count is not measured");
  } else if (overBudget.length > 0) {
    reasons.push(`${overBudget.length} long-animation-frame(s) over ${longFrameMs}ms (max ${maxLongFrameMs.toFixed(1)}ms)`);
  }
  if (maxFullDropped > fullDropBudget) {
    reasons.push(`${maxFullDropped} full dropped frame(s) over the ${fullDropBudget}-frame budget`);
  }
  if (compositingReasons.length > 0) {
    reasons.push(`compositing fell back to the main thread: ${compositingReasons.join("; ")}`);
  }
  if (compositingBenign.length > 0) {
    reasons.push(`${BENIGN_COMPOSITING_PREFIX}: ${compositingBenign.join("; ")}`);
  }
  if (checkP95 && p95FrameMs !== null && p95FrameMs >= TIMELINE_SCROLL_P95_BUDGET_MS) {
    reasons.push(`p95 frame time ${p95FrameMs.toFixed(1)}ms at or over the ${TIMELINE_SCROLL_P95_BUDGET_MS}ms budget`);
  }

  const failed = reasons.some(
    (reason) => !reason.startsWith("long-animation-frame not supported") && !reason.startsWith(BENIGN_COMPOSITING_PREFIX),
  );
  return {
    status: failed ? "fail" : measured.length === 0 ? "partial" : "pass",
    reasons,
    numbers: {
      maxLongFrameMs: Number(maxLongFrameMs.toFixed(1)),
      framesOverBudget: overBudget.length,
      fullDroppedFrames: maxFullDropped,
      fullDroppedFramesRaw: maxFullDroppedRaw,
      partialDroppedFrames: maxPartialDropped,
      partialDroppedFramesRaw: maxPartialDroppedRaw,
      compositingFailures: compositingReasons,
      compositingBenign,
      p95FrameMs: p95FrameMs === null ? null : Number(p95FrameMs.toFixed(1)),
      layoutShift: Number(layoutShift.toFixed(4)),
      layoutShiftWithoutInput: Number(layoutShiftWithoutInput.toFixed(4)),
    },
  };
}

function gradeExperienceSwitch(samples, cpuMultiple, scale) {
  const withMarks = samples.filter((sample) => sample.switchMarks?.start !== null && sample.switchMarks?.ready !== null);
  if (withMarks.length === 0) {
    return { status: "fail", reasons: ["no hub:switch:start/ready marks: switchLook did not run"], numbers: {} };
  }
  const captureMs = withMarks.map((sample) => sample.switchMarks.ready - sample.switchMarks.start);
  const maxCaptureMs = Math.max(...captureMs);
  const reasons = [];
  const gateApplies = cpuMultiple === EXPERIENCE_SWITCH_CAPTURE_CPU && scale === EXPERIENCE_SWITCH_CAPTURE_SCALE;
  if (gateApplies && maxCaptureMs > EXPERIENCE_SWITCH_CAPTURE_BUDGET_MS) {
    reasons.push(`capture frame ${maxCaptureMs.toFixed(1)}ms over the ${EXPERIENCE_SWITCH_CAPTURE_BUDGET_MS}ms budget`);
  } else if (!gateApplies) {
    reasons.push(
      `capture frame ${maxCaptureMs.toFixed(1)}ms (budget only gates at ${EXPERIENCE_SWITCH_CAPTURE_SCALE}x scale, ${EXPERIENCE_SWITCH_CAPTURE_CPU}x CPU)`,
    );
  }
  // Ready to settled: the normal long-frame/dropped-frame/compositing
  // budgets, with longFrames sliced to that sub-window by startTime (the
  // in-page recorder and performance.mark share the page's clock, so this
  // slice needs no cross-clock correlation). The trace's own start/settled
  // marks slice drop events and compositing failures to the switch window in
  // runOnce, and `gradeWindow` gates on *presented* display frames (DrawFrame
  // gaps) rather than raw BeginFrame misses: under tracing Edge starts frames
  // above the display rate, so a composited crossfade can draw every 4-23 ms
  // while dozens of extra BeginFrames are marked dropped. The raw count stays
  // in `fullDroppedFramesRaw` for the record.
  const readyToSettled = gradeWindow(
    samples.map((sample) => ({
      ...sample,
      longFrames:
        sample.switchMarks?.ready === null || sample.switchMarks?.settled === null
          ? sample.longFrames
          : sample.longFrames.filter(
              (frame) => frame.startTime >= sample.switchMarks.ready && frame.startTime <= sample.switchMarks.settled,
            ),
    })),
    cpuMultiple,
  );
  reasons.push(...readyToSettled.reasons.map((reason) => `ready-to-settled: ${reason}`));
  const tokenTransitions = samples.flatMap((sample) => sample.tokenTransitions ?? []);
  if (tokenTransitions.length > 0) {
    const details = [...new Set(tokenTransitions.map((entry) =>
      entry.target === "" ? entry.property : `${entry.property} on ${entry.target}`))];
    reasons.push(`token transition(s) ran during the switch: ${details.join("; ")}`);
  }
  const failed = reasons.some(
    (reason) =>
      reason.includes("over the") ||
      reason.startsWith("token transition") ||
      (reason.startsWith("ready-to-settled:") && readyToSettled.status === "fail"),
  );
  return {
    status: failed ? "fail" : "pass",
    reasons,
    numbers: {
      ...readyToSettled.numbers,
      captureFrameMs: Number(maxCaptureMs.toFixed(1)),
      captureFramesMs: captureMs.map((ms) => Number(ms.toFixed(1))),
      tokenTransitions: tokenTransitions.length,
    },
  };
}

/**
 * `space-portal-late-arrival`'s own invariant (plan 6.4): the portal must
 * not reveal phase B before the destination's data actually arrived, or a
 * frame would show the still-loading stage as it uncovers. `marks.arrived`
 * is null when the engine's own hold limit (700ms) revealed instead of a
 * real arrival -- not a bug, so only compared when both marks are present.
 * Otherwise the same budgets as every other transition.
 */
function gradeLateArrival(samples, cpuMultiple) {
  const base = gradeWindow(samples, cpuMultiple);
  const reasons = [...base.reasons];
  const phaseBTimings = samples.map((sample) => {
    const marks = sample.portalEntry?.marks;
    if (!marks) return null;
    return {
      navigateToPhaseBms:
        marks.phaseBStart != null && marks.navigate != null ? Math.round(marks.phaseBStart - marks.navigate) : null,
      phaseBAfterNominalMs:
        marks.phaseBStart != null && marks.phaseBNominal != null ? Math.round(marks.phaseBStart - marks.phaseBNominal) : null,
      arrivedBeforePhaseB: marks.arrived == null || marks.phaseBStart == null ? null : marks.phaseBStart >= marks.arrived,
    };
  });
  const uncovered = phaseBTimings.filter((timing) => timing?.arrivedBeforePhaseB === false).length;
  if (uncovered > 0) {
    reasons.push(`${uncovered} run(s) revealed phase B before the destination arrived (stage shown uncovered early)`);
  }
  if (phaseBTimings.every((timing) => timing === null)) {
    reasons.push("no portal log entry found: late-arrival marks unavailable");
  }
  const failed = uncovered > 0 || base.status === "fail";
  return {
    status: failed ? "fail" : base.status,
    reasons,
    numbers: { ...base.numbers, phaseBTimings },
  };
}

function grade(name, cpuMultiple, scale, samples) {
  if (name === "experience-switch") return gradeExperienceSwitch(samples, cpuMultiple, scale);
  if (name === "space-portal-late-arrival") return gradeLateArrival(samples, cpuMultiple);
  return gradeWindow(samples, cpuMultiple, { checkP95: name === "timeline-scroll" });
}

/**
 * Opens one context and page for `world` (see `WORLDS`), at `look` and
 * `scale`: blocks the Vite HMR socket first (so another agent's concurrent
 * edit cannot reload this page mid-run -- see the header comment), then
 * navigates and waits for that world's own ready condition.
 */
async function openWorldPage(browser, world, port, look, scale) {
  // Explicit, never the machine's own system locale: the URL's own
  // `locale=en` below is the app's switch (previewBackend.ts), and the
  // context's `locale` is the platform-level one (navigator.languages,
  // Intl), same belt-and-suspenders pairing as fidelity.mjs's capturePage.
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: scale,
    locale: "en-US",
  });
  await context.routeWebSocket(/.*/, () => undefined);
  const page = await context.newPage();
  const client = await context.newCDPSession(page);
  await page.goto(`http://127.0.0.1:${port}/?${WORLDS[world].query(look, "en")}`);
  await page.waitForLoadState("load");
  await WORLDS[world].ready(page);
  // A background tab gets its rAF (and other timers) throttled to about
  // 1Hz: without this, some runs showed a single ~1000ms "long animation
  // frame" and a ~1000ms p95 frame time -- Chrome deprioritizing an
  // unfocused tab, not real jank. Brought to front only after the page's
  // own ready condition, not before goto: doing it before made that very
  // navigation hang on this world (probably an Edge focus quirk while a
  // page is still attaching).
  await page.bringToFront();
  return { context, page, client };
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  for (const name of options.transitions) {
    if (!Object.hasOwn(TRANSITIONS, name)) {
      throw new Error(`unknown transition ${name} (see the TRANSITIONS registry in motion.mjs)`);
    }
  }

  const busyFraction = await sampleCpu();
  if (busyFraction > CPU_BUSY_THRESHOLD && !options.force) {
    throw new Error(
      `machine is ${Math.round(busyFraction * 100)}% busy (over the ${Math.round(CPU_BUSY_THRESHOLD * 100)}% threshold); ` +
        "pass --force to run anyway, or wait for other agents' runs to finish",
    );
  }

  const release = await acquireMotionLock();
  const report = { cpuBusyFraction: busyFraction, results: [] };
  try {
    const edgeInstalled = await access("C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe").then(
      () => true,
      () => false,
    );
    if (!edgeInstalled) throw new Error("Microsoft Edge is required for the motion check (headed, never headless)");
    const browser = await chromium.launch({ channel: "msedge", headless: false });
    try {
      for (const look of options.looks) {
        for (const scale of options.scale) {
          for (const name of options.transitions) {
            if (TRANSITIONS[name].run === null) {
              report.results.push({ transition: name, look, scale, status: "skipped", reason: "not wired to any UI yet" });
            }
          }

          const worldsNeeded = [
            ...new Set(options.transitions.filter((name) => TRANSITIONS[name].run !== null).map((name) => TRANSITIONS[name].world)),
          ];
          for (const world of worldsNeeded) {
            const { context, page, client } = await openWorldPage(browser, world, options.port, look, scale);

            // Once per (look, scale, world, cpu), on an otherwise idle
            // screen: the dropped-frame noise floor every run's count on
            // this same page is corrected against (measureDroppedFrameBaseline's
            // own comment has the why).
            const baselines = new Map();
            for (const cpuMultiple of options.cpu) {
              baselines.set(cpuMultiple, await measureDroppedFrameBaseline(page, client, cpuMultiple));
            }

            for (const name of options.transitions) {
              if (TRANSITIONS[name].run === null || TRANSITIONS[name].world !== world) continue;
              await TRANSITIONS[name].setup?.(page, scale);
              const lookCycle = createLookCycle(options.looks);
              for (const cpuMultiple of options.cpu) {
                const baseline = baselines.get(cpuMultiple);
                for (let warmup = 0; warmup < WARMUP_RUNS; warmup += 1) {
                  await runOnce(page, client, name, cpuMultiple, { nextLook: lookCycle }, baseline);
                }
                const samples = [];
                for (let run = 0; run < SAMPLE_RUNS; run += 1) {
                  samples.push(await runOnce(page, client, name, cpuMultiple, { nextLook: lookCycle }, baseline));
                }
                const verdict = grade(name, cpuMultiple, scale, samples);
                report.results.push({
                  transition: name,
                  look,
                  scale,
                  cpu: cpuMultiple,
                  baselineFullDroppedFramesPerSecond: Number((baseline.full.perMs * 1000).toFixed(1)),
                  baselinePartialDroppedFramesPerSecond: Number((baseline.partial.perMs * 1000).toFixed(1)),
                  ...verdict,
                });
              }
            }
            await context.close();
          }
        }
      }
    } finally {
      await browser.close();
    }
  } finally {
    await release();
  }

  await mkdir(outDir, { recursive: true });
  const reportPath = path.join(outDir, `report-${Date.now()}.json`);
  await writeFile(reportPath, JSON.stringify(report, null, 2));
  for (const result of report.results) {
    const label = `${result.transition} look=${result.look} scale=${result.scale}${result.cpu ? ` cpu=${result.cpu}x` : ""}`;
    const numbers = result.numbers ? ` ${JSON.stringify(result.numbers)}` : "";
    const reasons = result.reasons?.length ? ` -- ${result.reasons.join("; ")}` : result.reason ? ` -- ${result.reason}` : "";
    process.stdout.write(`${result.status.toUpperCase().padEnd(7)} ${label}${numbers}${reasons}\n`);
  }
  process.stdout.write(`cpu busy before run: ${Math.round(busyFraction * 100)}%\nreport: ${reportPath}\n`);
  if (report.results.some((result) => result.status === "fail")) process.exitCode = 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  if (process.argv.includes("--self-test")) await selfTest();
  else await main();
}
