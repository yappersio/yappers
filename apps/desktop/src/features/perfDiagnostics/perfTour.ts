// The hidden "/perf-diags" tour (test 0.0.1, m6): with no input, it goes through every look in
// the reader's light or dark scheme and, in each, through the main pages, a side panel and a few
// Settings pages, timing every frame of each step, then puts the reader's look and page back. The
// look is switched as the picker previews one (`switchLook`, never committed), the pages through
// the shell's own navigation and Space travel (`PerfTourHost`); nothing is written or sent.
// `perfStats.ts` turns the samples into the report.

import { getDesktopBuildProvenance } from "../../bridge/diagnosticsBridge";
import { buildMessagesClassicRoute, buildSettingsRoute, productRoutePaths } from "../../app/router/routeDescriptors";
import { BUILD_VERSION } from "../../app/shell/buildInfo";
import type { MessageCatalog } from "../../i18n/types";
import { isAndroidRuntime } from "../../shared/platform/mobileRuntime";
import { isIosRuntime } from "../../shared/platform/iosRuntime";
import { appliedAppearanceStore, MEDIA_QUERIES } from "../../shared/theme/applyAppearance";
import { rollbackInstantly, switchLook } from "../../shared/theme/experienceSwitch";
import { EXPERIENCE_IDS, lookFor, type LookId, type Scheme } from "../../shared/theme/experiences";
import { longFrameSource, observeLongFrames } from "../../shared/ui/motion/loafObserver";
import { toast } from "../../shared/ui/overlay/toast";
import { appQuiet } from "../../shared/ui/portal/appQuiet";
import { shortId } from "../settings/diagnosticsModel";
import { estimateBudget, perfReport, type LongFrameTotals, type StepSample } from "./perfStats";

/** Where the reader is: what the tour puts back at the end. */
export interface PerfLocation {
  pathname: string;
  search: string;
  state: unknown;
}

/** What the shell lends the tour (`PerfTourHost`): its router, its Space travel and its panels. */
export interface PerfTourDriver {
  mobile: boolean;
  location(): PerfLocation;
  /** A route change as the shell's own navigation makes it. */
  go(path: string): void;
  restore(location: PerfLocation): void;
  /** Warms the first Space's scene, so its travel lands on a channel. */
  prepareSpace(): void;
  /** Travels to the first Space as its switcher entry does; false when there is none. */
  travelToSpace(): boolean;
  /** The side panel (the context column, the phone's drawer): open now, or null where the route has none. */
  panelShown(): boolean | null;
  setPanel(open: boolean): void;
}

export type PerfTourText = MessageCatalog["composer"]["perfDiagnostics"];

export type PerfTourResult = { kind: "done"; report: string } | { kind: "cancelled" };

let driver: PerfTourDriver | null = null;
let running = false;

/** The shell mounts its driver; the returned function takes it back. */
export function setPerfTourDriver(next: PerfTourDriver): () => void {
  driver = next;
  return () => {
    if (driver === next) driver = null;
  };
}

/** Whether a tour can start now: a shell is mounted and no tour runs. */
export function perfTourAvailable(): boolean {
  return driver !== null && !running;
}

/** Nothing counts as settled sooner than this after a step's action. */
const MIN_SETTLE_MS = 150;
/** The page has to stay still this long to count as settled. */
const QUIET_MS = 120;
/** A step that has not settled by then is cut off and marked. */
const STEP_LIMIT_MS = 6_000;
const POLL_MS = 50;
/** How long the idle frame rate is sampled before the first step. */
const IDLE_SAMPLE_MS = 1_000;

interface Step {
  look: LookId;
  /** The step's label; read when it runs, since a panel's state is only known then. */
  name(): string;
  /** Starts the step; false when it has nothing to act on here. */
  act(): boolean;
  /** Whether the step's destination is on screen. */
  arrived(): boolean;
}

class Cancelled extends Error {}

function wait(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) {
      reject(new Cancelled());
      return;
    }
    const timer = window.setTimeout(() => {
      signal.removeEventListener("abort", stop);
      resolve();
    }, ms);
    const stop = () => {
      window.clearTimeout(timer);
      reject(new Cancelled());
    };
    signal.addEventListener("abort", stop, { once: true });
  });
}

/** The logo's idle beats (a blink, a twinkle) come and go on their own; no step waits for them. */
const IDLE_BEATS = ".hub-scope-brand-bird";

/** A finite animation (a transition's, not an ambient loop's or an idle beat's) is still playing. */
function animating(): boolean {
  if (typeof document.getAnimations !== "function") return false;
  return document.getAnimations().some((animation) => {
    if (animation.playState !== "running" && !animation.pending) return false;
    const effect = animation.effect;
    if (effect instanceof KeyframeEffect && effect.target?.closest(IDLE_BEATS)) return false;
    return Number.isFinite(Number(effect?.getComputedTiming().endTime ?? Infinity));
  });
}

/** Something on screen still moves: a portal, a look switch, a sheet's spring or an animation. */
function moving(): boolean {
  return !appQuiet() || document.querySelector('[data-settling="true"]') !== null || animating();
}

/**
 * Resolves with the moment the page came to rest after `start`: the destination is there and
 * nothing has moved for `QUIET_MS`. `timedOut` past `STEP_LIMIT_MS`.
 */
async function settle(arrived: () => boolean, start: number, signal: AbortSignal): Promise<{ at: number; timedOut: boolean }> {
  await wait(MIN_SETTLE_MS, signal);
  let quietSince: number | null = null;
  for (;;) {
    const now = performance.now();
    if (arrived() && !moving()) {
      quietSince ??= now;
      if (now - quietSince >= QUIET_MS) return { at: quietSince, timedOut: false };
    } else {
      quietSince = null;
    }
    if (now - start >= STEP_LIMIT_MS) return { at: now, timedOut: true };
    await wait(POLL_MS, signal);
  }
}

/** requestAnimationFrame times until the returned function runs. */
function recordFrames(): () => number[] {
  const times: number[] = [];
  let recording = true;
  const tick = (time: number) => {
    if (!recording) return;
    times.push(time);
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
  return () => {
    recording = false;
    return times;
  };
}

function intervalsUntil(times: readonly number[], end: number): number[] {
  const intervals: number[] = [];
  for (let index = 1; index < times.length && times[index]! <= end; index += 1) {
    intervals.push(times[index]! - times[index - 1]!);
  }
  return intervals;
}

async function measure(step: Step, signal: AbortSignal): Promise<StepSample> {
  const stopFrames = recordFrames();
  const longFrames: LongFrameTotals | null = longFrameSource() === null ? null : { count: 0, totalMs: 0 };
  const seen: { startTime: number; duration: number }[] = [];
  const stopLong = observeLongFrames((frame) => seen.push(frame));
  const start = performance.now();
  const base = { look: step.look, step: step.name() };
  try {
    if (!step.act()) return { ...base, outcome: "skipped", intervals: [], wallMs: 0, longFrames: null };
    const settled = await settle(step.arrived, start, signal);
    if (longFrames !== null) {
      for (const frame of seen) {
        if (frame.startTime < start || frame.startTime > settled.at) continue;
        longFrames.count += 1;
        longFrames.totalMs += frame.duration;
      }
    }
    return {
      ...base,
      outcome: settled.timedOut ? "timedOut" : "measured",
      intervals: intervalsUntil(stopFrames(), settled.at),
      wallMs: settled.at - start,
      longFrames,
    };
  } finally {
    stopFrames();
    stopLong();
  }
}

/** The panel's state before the tour turned it; restored if the tour stops in between. */
interface PanelMemory {
  was: boolean | null;
}

function lookSteps(tour: PerfTourDriver, look: LookId, scheme: Scheme, panel: PanelMemory): Step[] {
  // A route may settle on a page under the one asked for (Messages opens its list).
  const under = (path: string) => () => tour.location().pathname.startsWith(path);
  const go = (path: string) => () => {
    tour.go(path);
    return true;
  };
  const page = (name: string, path: string): Step => ({ look, name: () => name, act: go(path), arrived: under(path) });
  const panelName = (opens: boolean | null) => (opens === null ? "panel" : opens ? "panel-open" : "panel-close");
  // The panel turns the other way, then back, so it ends as the reader left it.
  const turnPanel: Step = {
    look,
    name: () => {
      const shown = tour.panelShown();
      return panelName(shown === null ? null : !shown);
    },
    act: () => {
      const shown = tour.panelShown();
      if (shown === null) return false;
      panel.was = shown;
      tour.setPanel(!shown);
      return true;
    },
    arrived: () => true,
  };
  const turnBack: Step = {
    look,
    name: () => panelName(panel.was),
    act: () => {
      const was = panel.was;
      panel.was = null;
      if (was === null || tour.panelShown() === null) return false;
      tour.setPanel(was);
      return true;
    },
    arrived: () => true,
  };
  const messages = tour.mobile ? buildMessagesClassicRoute(null) : productRoutePaths.messages;
  // The phone opens Settings on its list; the desktop on its first page.
  const settingsPages = tour.mobile
    ? (["profile", "privacy", "notifications"] as const)
    : (["privacy", "language", "notifications"] as const);
  return [
    {
      look,
      name: () => "switch",
      act: () => {
        void switchLook({ selection: { kind: "fixed", look }, schemePreference: scheme });
        return true;
      },
      arrived: () => appliedAppearanceStore.getState().effective.look === look,
    },
    {
      look,
      name: () => "spaces",
      act: () => tour.travelToSpace() || go(productRoutePaths.spaces)(),
      arrived: under(productRoutePaths.spaces),
    },
    turnPanel,
    turnBack,
    page("messages", messages),
    page("people", productRoutePaths.people),
    page("home", productRoutePaths.home),
    { look, name: () => "settings", act: go(buildSettingsRoute(null)), arrived: under(productRoutePaths.settings) },
    ...settingsPages.map((section) => page(`settings-${section}`, buildSettingsRoute(section))),
    page("settings-close", productRoutePaths.home),
  ];
}

function platformName(): string {
  if (isAndroidRuntime()) return "android";
  if (isIosRuntime()) return "ios";
  const data = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData;
  return `desktop (${data?.platform || navigator.platform || "unknown"})`;
}

async function buildLine(): Promise<string> {
  try {
    const build = await getDesktopBuildProvenance();
    return `${shortId(build.sourceSha)}, ${build.worktreeState}, ${build.profile}`;
  } catch {
    return "unavailable";
  }
}

async function header(steps: number): Promise<[string, string][]> {
  const { effective } = appliedAppearanceStore.getState();
  const memory = (navigator as Navigator & { deviceMemory?: number }).deviceMemory;
  const reduced = window.matchMedia(MEDIA_QUERIES.reducedMotion).matches;
  return [
    ["app version", BUILD_VERSION],
    ["build", await buildLine()],
    ["platform", platformName()],
    ["user agent", navigator.userAgent],
    ["device pixel ratio", String(window.devicePixelRatio)],
    ["viewport", `${window.innerWidth}x${window.innerHeight}`],
    ["screen", `${window.screen.width}x${window.screen.height}`],
    ["cpu threads", String(navigator.hardwareConcurrency ?? "n/a")],
    ["device memory", memory === undefined ? "n/a" : `${memory} GB`],
    ["reduced motion", `${reduced ? "on" : "off"} (system), ${effective.motion} (app)`],
    ["scheme", effective.scheme],
    ["material / ambient", `${effective.material} / ${effective.ambient}`],
    ["long frames", longFrameSource() ?? "n/a"],
    ["steps", String(steps)],
  ];
}

/**
 * Runs the tour with a progress toast that can stop it, and always puts the reader's look and
 * page back. `cancelled` when the reader stopped it (the toast says so) or it could not start.
 */
export async function runPerfTour(text: PerfTourText): Promise<PerfTourResult> {
  const tour = driver;
  if (tour === null || running) return { kind: "cancelled" };
  running = true;
  const controller = new AbortController();
  const signal = controller.signal;
  const original = tour.location();
  // Every look in the reader's scheme (a dark-only look in its dark one).
  const { scheme } = appliedAppearanceStore.getState().effective;
  const panel: PanelMemory = { was: null };
  const steps = EXPERIENCE_IDS.flatMap((experience) => lookSteps(tour, lookFor(experience, scheme), scheme, panel));
  const progress = toast.show({
    tone: "progress",
    title: text.progressTitle,
    description: `0/${steps.length}`,
    action: { label: text.cancel, onAction: () => controller.abort() },
    onDismiss: () => controller.abort(),
    owner: "perf-diags",
  });
  try {
    // Start from Home, at rest, with the first Space's channels known.
    tour.prepareSpace();
    tour.go(productRoutePaths.home);
    await settle(() => tour.location().pathname === productRoutePaths.home, performance.now(), signal);
    const stopIdle = recordFrames();
    await wait(IDLE_SAMPLE_MS, signal);
    const budget = estimateBudget(intervalsUntil(stopIdle(), Infinity));
    const samples: StepSample[] = [];
    for (const [index, step] of steps.entries()) {
      toast.update(progress, { description: `${index + 1}/${steps.length}` });
      samples.push(await measure(step, signal));
    }
    return { kind: "done", report: perfReport(await header(steps.length), budget, samples) };
  } catch (error) {
    if (!(error instanceof Cancelled)) throw error;
    toast.show({ tone: "info", title: text.cancelled });
    return { kind: "cancelled" };
  } finally {
    toast.dismiss(progress);
    if (panel.was !== null && tour.panelShown() !== null) tour.setPanel(panel.was);
    rollbackInstantly();
    tour.restore(original);
    running = false;
  }
}
