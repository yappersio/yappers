import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { DEFAULT_APPEARANCE, type AppearanceDocument } from "../../state/appearance/appearanceSchema";
import { appearanceStore, currentDocument } from "../../state/appearance/appearanceStore";
import { appliedAppearanceStore, applyAppearanceToDocument, DEFAULT_ENV } from "./applyAppearance";
import { createCardSchedule } from "./ExperiencePicker";
import {
  cancelSwitches,
  commitSwitch,
  reapplyAppearance,
  registerSwitchGate,
  rollbackInstantly,
  setAppearanceEnv,
  setSwitchAnnouncer,
  switchForEnvironment,
  switchLook,
  switchStatusStore,
  VIEW_TRANSITION_BOUND_MS,
  type SwitchGate,
} from "./experienceSwitch";
import type { LookId } from "./experiences";
import { FEATURES } from "./featureSupport";

// A minimal DOM: the switch runs its no-View-Transition path (FEATURES is
// detected without a window, so the scrim fallback plays), and every font load
// waits on a gate the test opens, which holds a switch in Prepare.

interface FontGate {
  promise: Promise<void>;
  open(): void;
}

function fontGate(): FontGate {
  let open: () => void = () => undefined;
  const promise = new Promise<void>((resolve) => {
    open = resolve;
  });
  return { promise, open };
}

let fonts = fontGate();
/** The fallback scrim's animations reject (as a cancelled animation would). */
let scrimRejects = false;

function fakeElement(): Record<string, unknown> {
  return {
    dataset: {},
    style: {},
    setAttribute: () => undefined,
    remove: () => undefined,
    append: () => undefined,
    animate: () => ({ finished: scrimRejects ? Promise.reject(new Error("AbortError")) : Promise.resolve() }),
  };
}

function installDom(): void {
  const classes = new Set<string>();
  const root = {
    classList: {
      add: (...names: string[]) => names.forEach((name) => classes.add(name)),
      remove: (name: string) => classes.delete(name),
      [Symbol.iterator]: () => classes.values(),
    },
    dataset: {},
    style: { setProperty: () => undefined },
    ownerDocument: null as unknown,
  };
  const document = {
    visibilityState: "visible",
    hasFocus: () => true,
    documentElement: root,
    body: fakeElement(),
    getElementById: () => null,
    createElement: () => fakeElement(),
    fonts: { load: () => fonts.promise },
  };
  root.ownerDocument = document;
  Object.assign(globalThis, {
    document,
    window: {
      document,
      // Through globalThis, so fake timers apply once installed.
      setTimeout: (callback: () => void, ms?: number) => globalThis.setTimeout(callback, ms),
      clearTimeout: (id: ReturnType<typeof setTimeout>) => globalThis.clearTimeout(id),
      innerWidth: 1440,
      innerHeight: 900,
      devicePixelRatio: 1,
    },
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
  });
}

function removeDom(): void {
  for (const name of ["document", "window", "getComputedStyle"]) {
    Reflect.deleteProperty(globalThis, name);
  }
}

const fixed = (look: LookId) => ({ selection: { kind: "fixed", look } as const, schemePreference: "dark" as const });
const lookOnScreen = () => appliedAppearanceStore.getState().effective.look;
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(() => {
  installDom();
  fonts = fontGate();
  setAppearanceEnv(DEFAULT_ENV);
  const start: AppearanceDocument = { ...DEFAULT_APPEARANCE, selection: { kind: "fixed", look: "sky-light" } };
  appearanceStore.setState({ committed: start, preview: null, saveFailed: false });
  applyAppearanceToDocument(start, DEFAULT_ENV);
});

afterEach(async () => {
  vi.useRealTimers();
  scrimRejects = false;
  cancelSwitches();
  fonts.open();
  await tick();
  setSwitchAnnouncer(null);
  removeDom();
});

describe("experience switch requests", () => {
  it("a preview switch applies its patch after Prepare and leaves a preview", async () => {
    const done = switchLook(fixed("relay-dark"));
    await tick();
    expect(switchStatusStore.getState().phase).toBe("preparing");
    expect(lookOnScreen()).toBe("sky-light");
    fonts.open();
    await done;
    expect(lookOnScreen()).toBe("relay-dark");
    expect(appearanceStore.getState().preview?.selection).toEqual({ kind: "fixed", look: "relay-dark" });
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "sky-light" });
    expect(switchStatusStore.getState().phase).toBe("idle");
  });

  it("rule 5: a rollback during Prepare cancels the switch, so no preview lands later", async () => {
    const done = switchLook(fixed("relay-dark"));
    await tick();
    rollbackInstantly();
    fonts.open();
    await done;
    expect(lookOnScreen()).toBe("sky-light");
    expect(appearanceStore.getState().preview).toBeNull();
  });

  it("D1: a commit right after a card input stores the choice with pickedAt and leaves no preview", async () => {
    const announced: LookId[] = [];
    setSwitchAnnouncer((look) => announced.push(look));
    void switchLook(fixed("relay-dark"));
    await tick();
    const committed = commitSwitch(fixed("relay-dark"));
    appearanceStore.getState().pick(fixed("relay-dark"));
    rollbackInstantly(); // the picker unmounts right after Continue
    fonts.open();
    await committed;
    const state = appearanceStore.getState();
    expect(state.committed.selection).toEqual({ kind: "fixed", look: "relay-dark" });
    expect(state.committed.pickedAt).not.toBeNull();
    expect(state.preview).toBeNull();
    expect(lookOnScreen()).toBe("relay-dark");
    expect(announced).toEqual(["relay-dark"]);
  });

  it("D1: committing a different choice than the running preview cancels the preview", async () => {
    void switchLook(fixed("relay-dark"));
    await tick();
    const committed = commitSwitch(fixed("lens-dark"));
    appearanceStore.getState().pick(fixed("lens-dark"));
    fonts.open();
    await committed;
    expect(lookOnScreen()).toBe("lens-dark");
    expect(appearanceStore.getState().preview).toBeNull();
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "lens-dark" });
  });

  it("A3: running A, then an environment refresh: the screen ends on A", async () => {
    const done = switchLook(fixed("relay-dark"));
    await tick();
    await reapplyAppearance();
    fonts.open();
    await done;
    await tick();
    expect(lookOnScreen()).toBe("relay-dark");
    expect(currentDocument(appearanceStore.getState()).selection).toEqual({ kind: "fixed", look: "relay-dark" });
  });

  it("A3: running A, pending B, then a refresh: B still starts", async () => {
    void switchLook(fixed("relay-dark"));
    await tick();
    const second = switchLook(fixed("pixel-dark"));
    void reapplyAppearance();
    fonts.open();
    await second;
    await tick();
    expect(lookOnScreen()).toBe("pixel-dark");
  });

  it("B2: a switch applies only its patch, never a stale copy of other fields", async () => {
    const done = switchLook(fixed("relay-dark"));
    await tick();
    appearanceStore.getState().previewPatch({ density: "compact" });
    fonts.open();
    await done;
    const document = currentDocument(appearanceStore.getState());
    expect(document.density).toBe("compact");
    expect(document.selection).toEqual({ kind: "fixed", look: "relay-dark" });
  });

  it("a whole document asks only for the fields that differ", async () => {
    appearanceStore.getState().previewPatch({ ambient: "low" });
    const done = switchLook({ ...DEFAULT_APPEARANCE, selection: { kind: "fixed", look: "night-dark" } });
    fonts.open();
    await done;
    const document = currentDocument(appearanceStore.getState());
    expect(document.selection).toEqual({ kind: "fixed", look: "night-dark" });
  });

  it("B8: a commit to the look already on screen is announced too", async () => {
    const announced: LookId[] = [];
    setSwitchAnnouncer((look) => announced.push(look));
    await switchLook(fixed("sky-light"), { commit: true });
    expect(announced).toEqual(["sky-light"]);
  });

  it("the newest request wins while one prepares; the replaced one never applies", async () => {
    void switchLook(fixed("relay-dark"));
    await tick();
    const replaced = switchLook(fixed("lens-dark"));
    const newest = switchLook(fixed("horizon-dark"));
    await replaced;
    fonts.open();
    await newest;
    expect(lookOnScreen()).toBe("horizon-dark");
  });
});

/** A gate like a modal: notifies its subscribers when it changes. */
function fakeGate(initial: boolean) {
  let blocked = initial;
  const listeners = new Set<() => void>();
  const gate: SwitchGate = {
    blocked: () => blocked,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
  return {
    gate,
    set(value: boolean) {
      blocked = value;
      [...listeners].forEach((listener) => listener());
    },
  };
}

function track(promise: Promise<void>): { done: boolean } {
  const state = { done: false };
  void promise.then(() => {
    state.done = true;
  });
  return state;
}

describe("experience switch requests, second review", () => {
  it("S1: a running L and a pending commit H, then committing L: the screen and the store end on L", async () => {
    fonts.open();
    void switchLook(fixed("lens-dark"));
    await tick();
    void switchLook(fixed("horizon-dark"), { commit: true });
    const committed = commitSwitch(fixed("lens-dark"));
    appearanceStore.getState().pick(fixed("lens-dark"));
    await committed;
    await tick();
    await tick();
    expect(lookOnScreen()).toBe("lens-dark");
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "lens-dark" });
    expect(appearanceStore.getState().preview).toBeNull();
  });

  it("S2: unregistering a blocking gate while a commit is held lets the commit run", async () => {
    fonts.open();
    const modal = fakeGate(true);
    const unregister = registerSwitchGate(modal.gate);
    const committed = track(switchLook(fixed("relay-dark"), { commit: true }));
    await tick();
    expect(committed.done).toBe(false);
    unregister();
    await tick();
    await tick();
    expect(committed.done).toBe(true);
    expect(lookOnScreen()).toBe("relay-dark");
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "relay-dark" });
  });

  it("S2: a late Prepare, then a modal, then a rollback settles the request at once", async () => {
    vi.useFakeTimers();
    const modal = fakeGate(false);
    const unregister = registerSwitchGate(modal.gate);
    const request = track(switchLook(fixed("relay-dark")));
    await vi.advanceTimersByTimeAsync(10);
    modal.set(true);
    // Fonts never arrive: Prepare gives up at 1500 ms, then waits for the modal.
    await vi.advanceTimersByTimeAsync(1_600);
    expect(request.done).toBe(false);
    rollbackInstantly();
    await vi.advanceTimersByTimeAsync(0);
    expect(request.done).toBe(true);
    expect(switchStatusStore.getState().phase).toBe("idle");
    expect(lookOnScreen()).toBe("sky-light");
    unregister();
  });

  it("S3: a held preview, a reduced-motion change, then cancelSwitches(): the new environment applies", async () => {
    fonts.open();
    const modal = fakeGate(true);
    const unregister = registerSwitchGate(modal.gate);
    void switchLook(fixed("relay-dark"));
    await tick();
    void switchForEnvironment({ ...DEFAULT_ENV, reducedMotion: true });
    cancelSwitches();
    await tick();
    expect(appliedAppearanceStore.getState().effective.motion).toBe("reduced");
    expect(lookOnScreen()).toBe("sky-light");
    unregister();
  });

  it("S6: a commit is never lost, even when the fallback scrim animation rejects", async () => {
    fonts.open();
    scrimRejects = true;
    await switchLook(fixed("relay-dark"), { commit: true });
    expect(lookOnScreen()).toBe("relay-dark");
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "relay-dark" });
  });

  it("P-6: previewing the stored choice leaves no preview", async () => {
    await switchLook({
      selection: { kind: "fixed", look: "sky-light" },
      schemePreference: DEFAULT_APPEARANCE.schemePreference,
    });
    expect(appearanceStore.getState().preview).toBeNull();
  });
});

describe("the picker's card schedule with the real switch (P-1, P-2, P-3)", () => {
  /** A manual clock for the schedule; the switch keeps its own timers. */
  function manualClock() {
    let now = 0;
    const timers: Array<{ at: number; callback: () => void; live: boolean }> = [];
    return {
      now: () => now,
      setTimer(callback: () => void, ms: number) {
        const timer = { at: now + ms, callback, live: true };
        timers.push(timer);
        return () => {
          timer.live = false;
        };
      },
      advance(ms: number) {
        now += ms;
        for (const timer of [...timers]) {
          if (timer.live && timer.at <= now) {
            timer.live = false;
            timer.callback();
          }
        }
      },
    };
  }

  function pickerLike() {
    const clock = manualClock();
    const launched: string[] = [];
    const schedule = createCardSchedule({
      now: clock.now,
      setTimer: clock.setTimer,
      launch(next) {
        launched.push(JSON.stringify(next.selection));
        void switchLook({ selection: next.selection, schemePreference: next.schemePreference });
      },
    });
    return { clock, launched, schedule };
  }

  const relay = fixed("relay-dark");
  const lateReport = { startedAt: 600, finished: Promise.resolve() };

  it("an accent report after the fallback, then commit(): one launch, no preview after Settle", async () => {
    const { clock, launched, schedule } = pickerLike();
    schedule.card("relay", 1, relay, null);
    clock.advance(249);
    expect(launched).toHaveLength(0);
    clock.advance(1); // the 250 ms fallback
    expect(launched).toHaveLength(1);
    schedule.accent("relay", 1, lateReport);
    clock.advance(1_000);
    // commit(): the picker cancels its schedule, commits and picks.
    schedule.cancel();
    const committed = commitSwitch(relay);
    appearanceStore.getState().pick(relay);
    schedule.accent("relay", 1, lateReport);
    clock.advance(1_000);
    fonts.open();
    await committed;
    await tick();
    expect(launched).toHaveLength(1);
    expect(appearanceStore.getState().preview).toBeNull();
    expect(appearanceStore.getState().committed.selection).toEqual(relay.selection);
  });

  it("an accent report after the fallback, then leaving: one launch, no preview, the old look stays", async () => {
    const { clock, launched, schedule } = pickerLike();
    schedule.card("relay", 1, relay, null);
    clock.advance(250);
    expect(launched).toHaveLength(1);
    // Leaving: the picker cancels its schedule and rolls back.
    schedule.cancel();
    rollbackInstantly();
    schedule.accent("relay", 1, null);
    clock.advance(1_000);
    fonts.open();
    await tick();
    await tick();
    expect(launched).toHaveLength(1);
    expect(appearanceStore.getState().preview).toBeNull();
    expect(lookOnScreen()).toBe("sky-light");
  });

  it("a report from a superseded play never releases the newer input", () => {
    const { clock, launched, schedule } = pickerLike();
    schedule.card("sky", 1, fixed("sky-dark"), null);
    schedule.card("sky", 2, fixed("sky-dark"), null);
    schedule.accent("sky", 1, null);
    clock.advance(150);
    expect(launched).toHaveLength(0);
    schedule.accent("sky", 2, { startedAt: 40, finished: Promise.resolve() });
    clock.advance(69);
    expect(launched).toHaveLength(0);
    clock.advance(1);
    expect(launched).toHaveLength(1);
    clock.advance(1_000);
    expect(launched).toHaveLength(1);
  });

  it("without an accent the switch starts at the debounce end, exactly once", () => {
    const { clock, launched, schedule } = pickerLike();
    schedule.card("lens", 1, fixed("lens-dark"), null);
    schedule.accent("lens", 1, null);
    clock.advance(149);
    expect(launched).toHaveLength(0);
    clock.advance(1);
    expect(launched).toHaveLength(1);
    schedule.accent("lens", 1, null);
    clock.advance(1_000);
    expect(launched).toHaveLength(1);
  });
});

describe("a re-apply owed to the store survives cancels", () => {
  it("fuzz seed 2847: a store commit made while busy reaches the screen after its re-apply is cancelled", async () => {
    const modal = fakeGate(false);
    const unregister = registerSwitchGate(modal.gate);
    void switchLook(fixed("lens-dark"));
    await tick();
    modal.set(true);
    // A commit lands in the store while the switch is busy (the provider asks for a re-apply).
    appearanceStore.getState().pick(fixed("relay-dark"));
    void reapplyAppearance();
    fonts.open();
    cancelSwitches();
    await tick();
    await tick();
    cancelSwitches();
    await tick();
    modal.set(false);
    await tick();
    await tick();
    expect(lookOnScreen()).toBe("relay-dark");
    expect(switchStatusStore.getState().phase).toBe("idle");
    unregister();
  });
});

/**
 * A view transition in a window that renders no frames: `ready` never
 * settles and the update never runs until the transition is skipped.
 */
function stalledTransition(update: () => void, onSkip: () => void) {
  let rejectReady: (reason: unknown) => void = () => undefined;
  let finish: () => void = () => undefined;
  let runUpdate: () => void = () => undefined;
  const ready = new Promise<void>((_, reject) => {
    rejectReady = reject;
  });
  const finished = new Promise<void>((resolve) => {
    finish = resolve;
  });
  const updateCallbackDone = new Promise<void>((resolve) => {
    runUpdate = () => {
      update();
      resolve();
    };
  });
  return {
    ready,
    finished,
    updateCallbackDone,
    skipTransition: () => {
      onSkip();
      runUpdate();
      rejectReady(new Error("AbortError"));
      finish();
    },
  };
}

describe("view transitions in windows that render no frames", () => {
  let supported = false;
  beforeEach(() => {
    supported = FEATURES.viewTransitions;
    FEATURES.viewTransitions = true;
  });
  afterEach(() => {
    FEATURES.viewTransitions = supported;
  });

  it("an unfocused window applies the switch at once, without a view transition", async () => {
    const start = vi.fn();
    Object.assign(document, { hasFocus: () => false, startViewTransition: start });
    fonts.open();
    await switchLook(fixed("night-dark"), { commit: true });
    expect(start).not.toHaveBeenCalled();
    expect(lookOnScreen()).toBe("night-dark");
    expect(switchStatusStore.getState().phase).toBe("idle");
  });

  it("a view transition that gets no frame is skipped after the bound, and the switch lands", async () => {
    vi.useFakeTimers();
    const skip = vi.fn();
    let startedAt: number | null = null;
    Object.assign(document, {
      hasFocus: () => true,
      startViewTransition: (update: () => void) => {
        startedAt = Date.now();
        return stalledTransition(update, skip);
      },
    });
    fonts.open();
    let done = false;
    void switchLook(fixed("night-dark"), { commit: true }).then(() => {
      done = true;
    });
    for (let waited = 0; startedAt === null && waited < 2_000; waited += 1) await vi.advanceTimersByTimeAsync(1);
    expect(startedAt).not.toBeNull();
    await vi.advanceTimersByTimeAsync((startedAt ?? 0) + VIEW_TRANSITION_BOUND_MS - 1 - Date.now());
    expect(skip).not.toHaveBeenCalled();
    expect(lookOnScreen()).toBe("sky-light");
    await vi.advanceTimersByTimeAsync(1);
    expect(skip).toHaveBeenCalledTimes(1);
    expect(lookOnScreen()).toBe("night-dark");
    expect(done).toBe(true);
    expect(switchStatusStore.getState().phase).toBe("idle");
  });
});
