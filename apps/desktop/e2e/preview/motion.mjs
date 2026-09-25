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
// Most transition names in hub-rebuild-plan.md 6.4 belong to systems later
// packages build (the portal engine, the experience packs, the shell). Until
// then, `TRANSITIONS` entries for them report "not wired yet" rather than
// fabricate a pass; the ones already reachable in today's UI (route change,
// channel switch, a dialog, a menu, the message timeline's scroll, and the
// experience switch through P1A's `switchLook`) run and are graded for real.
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
//   history has the probe); `Tracing.start`/`Tracing.end` wrap exactly one
//   run, so every `DroppedFrame` in that trace is inside the window, the
//   same way the in-page recorder's window works. `PipelineReporter` events
//   exist too but describe the whole per-frame pipeline, not specifically
//   dropped ones; `DroppedFrame` is the direct, unambiguous signal.
// - A transition's own completion condition (dialog visible then gone, the
//   new route's content present, the menu open then closed, the scroll
//   settled) ends `run()`; a generic 300 ms-without-a-new-long-frame settle
//   (`waitForQuiet`, capped by a timeout) runs after, so trailing jank is
//   still inside the measured window.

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
/** Dropped compositor frames allowed per transition, by CPU throttle multiple. */
const DROPPED_FRAME_BUDGET = { 1: 1, 4: 3 };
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

const { space, channel } = previewIds;
const TOKYO = space("tokyo");
const ROUTES = {
  home: "/home",
  people: "/people",
  tokyoGeneral: `/spaces/${TOKYO}/channels/${channel("tokyo", "general")}`,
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
    const state = { loFrames: [], frameTimes: [], running: true, observer: null, rafId: null };
    window.__hubMotion__ = state;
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
      if (!state) return { loFrames: [], frameTimes: [], supported: false };
      state.running = false;
      if (state.rafId !== null) cancelAnimationFrame(state.rafId);
      const supported = state.observer !== null;
      state.observer?.disconnect();
      return { loFrames: state.loFrames, frameTimes: state.frameTimes, supported };
    })
    .catch(() => ({ loFrames: [], frameTimes: [], supported: false }));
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

// ---- transitions: how to trigger and confirm each one in today's UI ----

/** Waits for the dynamically-imported preview entry to install `window.__HUB_PREVIEW__` (`load` fires before it resolves). */
async function waitForPreviewControls(page) {
  await page.waitForFunction(() => window.__HUB_PREVIEW__ !== undefined, { timeout: ACTION_TIMEOUT_MS });
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
}

async function gotoRoute(page, routePath) {
  await waitForPreviewControls(page);
  await page.evaluate((target) => window.__HUB_PREVIEW__.navigate(target), routePath);
  await page.waitForTimeout(250);
}

/**
 * One entry per name in hub-rebuild-plan.md 6.4. `setup(page)` (optional)
 * puts the page on the right screen once, before that transition's warmup
 * and sample runs. `run(page, ctx)` performs the transition and resolves
 * once its own completion condition is met (a dialog gone, the new route's
 * content present, a menu closed, the scroll settled); `runOnce` adds the
 * generic quiet-settle after. `run: null` means the system this transition
 * exercises is not in the working tree yet.
 */
const TRANSITIONS = {
  "route-change": {
    async setup(page) {
      await gotoRoute(page, ROUTES.home);
    },
    async run(page) {
      const peopleHeading = page.getByRole("heading", { name: "People", exact: true });
      await page.getByRole("link", { name: "People", exact: true }).click();
      await peopleHeading.waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
      await page.getByRole("link", { name: "Home", exact: true }).click();
      await peopleHeading.waitFor({ state: "hidden", timeout: ACTION_TIMEOUT_MS });
    },
  },
  "channel-switch": {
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
  "dialog-open": {
    async setup(page) {
      await gotoRoute(page, ROUTES.people);
    },
    async run(page) {
      const dialog = page.getByRole("dialog");
      await page.getByRole("button", { name: "Add person", exact: true }).click();
      await dialog.waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
      await page.keyboard.press("Escape");
      await dialog.waitFor({ state: "hidden", timeout: ACTION_TIMEOUT_MS });
    },
  },
  "menu-open": {
    async setup(page) {
      await gotoRoute(page, ROUTES.people);
    },
    async run(page) {
      const menu = page.getByRole("menu");
      await page
        .getByRole("button", { name: /^More actions for/u })
        .first()
        .click();
      await menu.waitFor({ state: "visible", timeout: ACTION_TIMEOUT_MS });
      await page.keyboard.press("Escape");
      await menu.waitFor({ state: "hidden", timeout: ACTION_TIMEOUT_MS });
    },
  },
  "timeline-scroll": {
    async setup(page) {
      await gotoRoute(page, ROUTES.tokyoGeneral);
    },
    async run(page) {
      const timeline = page.locator(".scoped-channel-timeline");
      await timeline.hover();
      await page.mouse.wheel(0, 2_400);
      let last = await timeline.evaluate((element) => element.scrollTop);
      const deadline = Date.now() + ACTION_TIMEOUT_MS;
      for (;;) {
        await sleep(100);
        const current = await timeline.evaluate((element) => element.scrollTop);
        if (current === last) return;
        last = current;
        if (Date.now() > deadline) return;
      }
    },
  },
  "experience-switch": {
    async setup() {},
    // Handled in runOnce: it alternates through --look via ctx.nextLook()
    // and goes through window.__HUB_PREVIEW__.setLook (P1A's switchLook),
    // not a page interaction.
    run: "experience-switch",
  },
  "toast-deck": { run: null },
  "voice-join": { run: null },
  "voice-leave": { run: null },
  "sheet-open": { run: null },
  "canvas-drag": { run: null },
  "message-arrival": { run: null },
  "older-page-load": { run: null },
  "ambient-idle": {
    async setup(page) {
      await gotoRoute(page, ROUTES.home);
    },
    async run(page) {
      await page.waitForTimeout(1_000);
    },
  },
  "space-portal": { run: null },
  "space-portal-quick": { run: null },
  "space-portal-rapid": { run: null },
  "space-portal-late-arrival": { run: null },
  "peer-portal": { run: null },
  handoff: { run: null },
};

function budgetFor(cpuMultiple) {
  return {
    longFrameMs: LONG_FRAME_BUDGET_MS[cpuMultiple] ?? LONG_FRAME_BUDGET_MS[1],
    droppedFrames: DROPPED_FRAME_BUDGET[cpuMultiple] ?? DROPPED_FRAME_BUDGET[1],
  };
}

/** Reads the portal engine's own frame log (once shared/ui/portal exists); `null` if the page never set it. */
async function readPortalLog(page) {
  return page.evaluate(() => window.__HUB_PORTAL__?.log ?? null).catch(() => null);
}

const BASELINE_WINDOW_MS = 1_000;

/**
 * The CDP trace's `DroppedFrame` events have a noise floor even on a fully
 * idle page: measured directly (never guessed) on this machine, a quiet
 * second showed 27-64 of them, almost all with `hasPartialUpdate: true` --
 * Edge keeps issuing BeginFrames well above the display's refresh rate
 * under CDP tracing (about 300 in that second, against ~280 DrawFrame),
 * and "dropped" here counts any of those a frame was not produced for, due
 * or not. `runOnce` uses this rate to report each run's *excess* dropped
 * frames over what an idle page already shows for that long, instead of
 * grading the raw count (plan 6.4's own P0 follow-up found every
 * `experience-switch` case failing this way despite a 3.7ms p95 and no
 * long frames: the drops were baseline noise, not real ones).
 */
async function measureDroppedFrameBaseline(page, client, cpuMultiple) {
  await client.send("Emulation.setCPUThrottlingRate", { rate: cpuMultiple });
  const traceEvents = [];
  const onData = (params) => {
    for (const event of params.value ?? []) traceEvents.push(event);
  };
  client.on("Tracing.dataCollected", onData);
  await client.send("Tracing.start", {
    categories: "disabled-by-default-devtools.timeline.frame,devtools.timeline,blink.user_timing",
    transferMode: "ReportEvents",
  });
  await page.waitForTimeout(BASELINE_WINDOW_MS);
  await client.send("Tracing.end");
  await new Promise((resolve) => client.once("Tracing.tracingComplete", resolve));
  client.off("Tracing.dataCollected", onData);
  await client.send("Emulation.setCPUThrottlingRate", { rate: 1 });
  const droppedFrames = traceEvents.filter((event) => event.name === "DroppedFrame").length;
  return { droppedFrames, windowMs: BASELINE_WINDOW_MS, perMs: droppedFrames / BASELINE_WINDOW_MS };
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
 * Runs one CDP trace window around `name`'s transition: sets CPU throttling,
 * installs the in-page recorder, marks the trigger, runs the transition
 * (plus the generic quiet settle), tears the recorder down, and parses the
 * trace's `DroppedFrame` events -- all naturally scoped to this call, since
 * `Tracing.start`/`Tracing.end` wrap exactly this window. `baseline` (from
 * `measureDroppedFrameBaseline`) turns the raw count into the number in
 * excess of what an idle page shows for a window this long.
 */
async function runOnce(page, client, name, cpuMultiple, ctx, baseline) {
  await client.send("Emulation.setCPUThrottlingRate", { rate: cpuMultiple });
  await page.evaluate(() => performance.clearMarks());
  await installRecorder(page);

  const traceEvents = [];
  const onData = (params) => {
    for (const event of params.value ?? []) traceEvents.push(event);
  };
  client.on("Tracing.dataCollected", onData);
  await client.send("Tracing.start", {
    categories: "disabled-by-default-devtools.timeline.frame,devtools.timeline,blink.user_timing",
    transferMode: "ReportEvents",
  });
  const windowStartedAt = Date.now();

  let switchMarks = null;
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
  }
  await waitForQuiet(page);
  const windowMs = Date.now() - windowStartedAt;

  await client.send("Tracing.end");
  await new Promise((resolve) => client.once("Tracing.tracingComplete", resolve));
  client.off("Tracing.dataCollected", onData);
  await client.send("Emulation.setCPUThrottlingRate", { rate: 1 });

  const recorded = await teardownRecorder(page);
  const rawDroppedFrames = traceEvents.filter((event) => event.name === "DroppedFrame").length;
  const expectedIdleDrops = baseline.perMs * windowMs;
  const droppedFrames = Math.max(0, Math.round(rawDroppedFrames - expectedIdleDrops));
  const portalLog = await readPortalLog(page);

  return {
    longFrames: recorded.loFrames,
    longFramesSupported: recorded.supported,
    frameTimes: recorded.frameTimes,
    droppedFrames,
    rawDroppedFrames,
    windowMs,
    switchMarks,
    portalLog,
  };
}

/** design-system 5.5 / plan 6.4, applied to one sample's `longFrames`/`frameTimes` window. */
function gradeWindow(samples, cpuMultiple, { checkP95 = false } = {}) {
  const { longFrameMs, droppedFrames: droppedBudget } = budgetFor(cpuMultiple);
  const measured = samples.filter((sample) => sample.longFramesSupported);
  const allLongFrames = measured.flatMap((sample) => sample.longFrames);
  const overBudget = allLongFrames.filter((frame) => frame.duration > longFrameMs);
  const maxLongFrameMs = allLongFrames.reduce((max, frame) => Math.max(max, frame.duration), 0);
  const maxDroppedFrames = samples.reduce((max, sample) => Math.max(max, sample.droppedFrames), 0);
  const maxRawDroppedFrames = samples.reduce((max, sample) => Math.max(max, sample.rawDroppedFrames ?? 0), 0);
  const allFrameTimes = samples.flatMap((sample) => sample.frameTimes).sort((a, b) => a - b);
  const p95FrameMs = percentile(allFrameTimes, 0.95);

  const reasons = [];
  if (measured.length === 0) {
    reasons.push("long-animation-frame not supported by this Edge build: long-frame count is not measured");
  } else if (overBudget.length > 0) {
    reasons.push(`${overBudget.length} long-animation-frame(s) over ${longFrameMs}ms (max ${maxLongFrameMs.toFixed(1)}ms)`);
  }
  if (maxDroppedFrames > droppedBudget) {
    reasons.push(`${maxDroppedFrames} dropped frame(s) over the ${droppedBudget}-frame budget`);
  }
  if (checkP95 && p95FrameMs !== null && p95FrameMs >= TIMELINE_SCROLL_P95_BUDGET_MS) {
    reasons.push(`p95 frame time ${p95FrameMs.toFixed(1)}ms at or over the ${TIMELINE_SCROLL_P95_BUDGET_MS}ms budget`);
  }

  const failed = reasons.some((reason) => !reason.startsWith("long-animation-frame not supported"));
  return {
    status: failed ? "fail" : measured.length === 0 ? "partial" : "pass",
    reasons,
    numbers: {
      maxLongFrameMs: Number(maxLongFrameMs.toFixed(1)),
      framesOverBudget: overBudget.length,
      droppedFrames: maxDroppedFrames,
      droppedFramesRaw: maxRawDroppedFrames,
      p95FrameMs: p95FrameMs === null ? null : Number(p95FrameMs.toFixed(1)),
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
  // Ready to settled: the normal long-frame/dropped-frame budgets, sliced to
  // that sub-window by startTime (the in-page recorder and performance.mark
  // share the page's clock, so this slice needs no cross-clock correlation).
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
  const failed = reasons.some(
    (reason) => reason.includes("over the") || (reason.startsWith("ready-to-settled:") && readyToSettled.status === "fail"),
  );
  return {
    status: failed ? "fail" : "pass",
    reasons,
    numbers: { ...readyToSettled.numbers, captureFrameMs: Number(maxCaptureMs.toFixed(1)) },
  };
}

function grade(name, cpuMultiple, scale, samples) {
  if (name === "experience-switch") return gradeExperienceSwitch(samples, cpuMultiple, scale);
  return gradeWindow(samples, cpuMultiple, { checkP95: name === "timeline-scroll" });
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
          const context = await browser.newContext({
            viewport: { width: 1440, height: 900 },
            deviceScaleFactor: scale,
          });
          const page = await context.newPage();
          const client = await context.newCDPSession(page);
          await page.goto(`http://127.0.0.1:${options.port}/?scenario=default&look=${look}&locale=en`);
          await page.waitForLoadState("load");
          await waitForPreviewControls(page);
          // A background tab gets its rAF (and other timers) throttled to
          // about 1Hz: without this, some runs showed a single ~1000ms
          // "long animation frame" and a ~1000ms p95 frame time -- Chrome
          // deprioritizing an unfocused tab, not real jank. Brought to
          // front only after the initial load settles: doing it before
          // `goto` made that very navigation hang (probably an Edge focus
          // quirk while a page is still attaching).
          await page.bringToFront();

          // Once per (scale, cpu) on this page, on an otherwise idle screen:
          // the dropped-frame noise floor every run's count is corrected
          // against (measureDroppedFrameBaseline's own comment has the why).
          const baselines = new Map();
          for (const cpuMultiple of options.cpu) {
            baselines.set(cpuMultiple, await measureDroppedFrameBaseline(page, client, cpuMultiple));
          }

          for (const name of options.transitions) {
            if (TRANSITIONS[name].run === null) {
              report.results.push({ transition: name, look, scale, status: "skipped", reason: "not wired to any UI yet" });
              continue;
            }
            await TRANSITIONS[name].setup?.(page);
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
                baselineDroppedFramesPerSecond: Number((baseline.perMs * 1000).toFixed(1)),
                ...verdict,
              });
            }
          }
          await context.close();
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
  await main();
}
