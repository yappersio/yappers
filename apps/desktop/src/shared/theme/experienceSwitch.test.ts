import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { APPEARANCE_STORAGE_KEY, DEFAULT_APPEARANCE, type AppearanceDocument } from "../../state/appearance/appearanceSchema";
import { appearanceStore, createAppearanceStore, currentDocument } from "../../state/appearance/appearanceStore";
import { appliedAppearanceStore, applyAppearanceToDocument, DEFAULT_ENV } from "./applyAppearance";
import { createCardSchedule } from "./ExperiencePicker";
import {
  cancelSwitches,
  commitPickedLook,
  commitSwitch,
  reapplyAppearance,
  registerSwitchGate,
  rollbackInstantly,
  setAppearanceEnv,
  setSwitchAnnouncer,
  switchForEnvironment,
  FRAME_PROBE_MS,
  switchLook,
  switchStatusStore,
  VIEW_TRANSITION_BOUND_MS,
  warmExperience,
  type SwitchGate,
} from "./experienceSwitch";
import { applyPickerInput, PREPARE_LIMIT_MS } from "./experiencePickerModel";
import { EXPERIENCE_IDS, type LookId } from "./experiences";
import { FEATURES } from "./featureSupport";
import { FONT_SAMPLE, loadPackKits, packFonts } from "./packRegistry";
import { STALL_BEAT_MS } from "./stallWatch";
import { accountStorage } from "../storage/scopedStorage";

// The open account's slot, mirrored before the stores load: the appearance store keeps its
// document in that account's part of the page's storage.
const SLOT = vi.hoisted(() => {
  const slot = "0123456789abcdef";
  const mirror = { getItem: (key: string) => (key === "yappers.active-slot.v1" ? slot : null) };
  Object.defineProperty(globalThis, "localStorage", { value: mirror, configurable: true });
  return slot;
});
const STORED_APPEARANCE_KEY = `a.${SLOT}.${APPEARANCE_STORAGE_KEY}`;

const styleLoader = vi.hoisted(() => ({
  ready: (_id: string): boolean => true,
  load: (_id: string): Promise<void> => Promise.resolve(),
}));

vi.mock("./experienceStyles", () => ({
  loadExperienceStyles: (id: string) => styleLoader.load(id),
  isExperienceStyleReady: (id: string) => styleLoader.ready(id),
  ensureCommonStyles: () => Promise.resolve(),
}));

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
/** Runs when the classes on <html> change, i.e. inside the view transition's update callback. */
let onClassChange: (() => void) | null = null;
/** What the switch asked of the root's view-transition pseudo-elements. */
interface RootAnimation {
  pseudo: string;
  props: string[];
  duration: number;
}
let rootAnimations: RootAnimation[] = [];
/** Frame callbacks the fake window holds until a test runs a frame. */
let frameCallbacks: FrameRequestCallback[] = [];
/** The root animation refuses transforms (an engine that cannot parse the standard set). */
let elementAttributes: Record<string, string>[] = [];

function fakeElement(): Record<string, unknown> {
  const attributes: Record<string, string> = {};
  elementAttributes.push(attributes);
  const dataAttribute = (key: string) => `data-${key.replace(/[A-Z]/gu, (letter) => `-${letter.toLowerCase()}`)}`;
  const dataset = new Proxy<Record<string, string>>({}, {
    get: (_target, key) => typeof key === "string" ? attributes[dataAttribute(key)] : undefined,
    set: (_target, key, value) => {
      if (typeof key !== "string") return false;
      attributes[dataAttribute(key)] = String(value);
      return true;
    },
    deleteProperty: (_target, key) => {
      if (typeof key !== "string") return false;
      delete attributes[dataAttribute(key)];
      return true;
    },
    ownKeys: () => Object.keys(attributes).filter((key) => key.startsWith("data-")).map((key) =>
      key.slice(5).replace(/-([a-z])/gu, (_match, letter: string) => letter.toUpperCase()),
    ),
    getOwnPropertyDescriptor: (_target, key) => typeof key === "string" && dataAttribute(key) in attributes
      ? { configurable: true, enumerable: true, writable: true, value: attributes[dataAttribute(key)] }
      : undefined,
  });
  return {
    dataset,
    attributes,
    get className() { return attributes.class ?? ""; },
    set className(value: string) { attributes.class = String(value); },
    style: {},
    getAttribute: (name: string) => attributes[name.toLowerCase()] ?? null,
    setAttribute: (name: string, value: string) => { attributes[name.toLowerCase()] = String(value); },
    removeAttribute: (name: string) => { delete attributes[name.toLowerCase()]; },
    remove: () => undefined,
    append: () => undefined,
    animate: () => ({ finished: scrimRejects ? Promise.reject(new Error("AbortError")) : Promise.resolve() }),
  };
}

function installDom(): void {
  elementAttributes = [];
  const classes = new Set<string>();
  const root = {
    classList: {
      add: (...names: string[]) => {
        onClassChange?.();
        names.forEach((name) => classes.add(name));
      },
      remove: (name: string) => classes.delete(name),
      [Symbol.iterator]: () => classes.values(),
    },
    dataset: {},
    style: { setProperty: () => undefined, removeProperty: () => "" },
    ownerDocument: null as unknown,
    animate(keyframes: Record<string, unknown>, options: { pseudoElement: string; duration: number }) {
      const props = Object.keys(keyframes);
      rootAnimations.push({ pseudo: options.pseudoElement, props, duration: options.duration });
      return { ready: Promise.resolve(), startTime: 0 };
    },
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
      requestAnimationFrame: (callback: FrameRequestCallback) => frameCallbacks.push(callback),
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

// A switch prepares by importing its pack's kits: real file reads that no fake clock advances, and slow
// in a full run on a busy machine. The tests that drive the clock by hand would otherwise reach their
// assertions while a pack is still loading, so every pack is loaded before the first test, one after
// the other (the packs' load order matters, see the relay pack).
beforeAll(async () => {
  for (const experience of EXPERIENCE_IDS) await loadPackKits(experience);
}, 120_000);

const fixed = (look: LookId) => ({ selection: { kind: "fixed", look } as const, schemePreference: "dark" as const });
const lookOnScreen = () => appliedAppearanceStore.getState().effective.look;
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
/** Runs the frame callbacks the fake window holds (the switch's next-frame cleanup). */
function runFrame(): void {
  const callbacks = frameCallbacks;
  frameCallbacks = [];
  for (const callback of callbacks) callback(0);
}

describe("essential theme readiness", () => {
  it("keeps the old look and stored choice beyond the optional preparation budget", async () => {
    vi.useFakeTimers();
    fonts.open();
    let ready = false;
    let release = () => {};
    const pending = new Promise<void>((resolve) => { release = resolve; });
    styleLoader.ready = (id) => id !== "relay" || ready;
    styleLoader.load = (id) => id === "relay" ? pending : Promise.resolve();
    const finished = switchLook(fixed("relay-dark"), { commit: true });
    await vi.advanceTimersByTimeAsync(PREPARE_LIMIT_MS + 100);
    expect(lookOnScreen()).toBe("sky-light");
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "sky-light" });
    ready = true;
    release();
    await vi.advanceTimersByTimeAsync(2_000);
    await finished;
    expect(lookOnScreen()).toBe("relay-dark");
  });

  it("a failed committed load preserves the old choice, settles, and retries", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    fonts.open();
    let ready = false;
    let attempts = 0;
    const stored = new Map<string, string>();
    const storage = {
      getItem: (key: string) => stored.get(key) ?? null,
      setItem: (key: string, value: string) => { stored.set(key, value); },
    } as Storage;
    Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true });
    const before = JSON.stringify(appearanceStore.getState().committed);
    storage.setItem(STORED_APPEARANCE_KEY, before);
    styleLoader.ready = (id) => id !== "relay" || ready;
    styleLoader.load = async () => {
      attempts += 1;
      if (attempts === 1) throw new Error("Styles unavailable");
      ready = true;
    };
    await expect(switchLook(fixed("relay-dark"), { commit: true })).rejects.toThrow("Styles unavailable");
    expect(lookOnScreen()).toBe("sky-light");
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "sky-light" });
    expect(storage.getItem(STORED_APPEARANCE_KEY)).toBe(before);
    expect(switchStatusStore.getState().phase).toBe("idle");
    await switchLook(fixed("relay-dark"), { commit: true });
    expect(attempts).toBe(2);
    expect(lookOnScreen()).toBe("relay-dark");
  });

  it("a hidden window also waits for essential assets", async () => {
    fonts.open();
    Reflect.set(document, "visibilityState", "hidden");
    let ready = false;
    let release = () => {};
    const pending = new Promise<void>((resolve) => { release = resolve; });
    styleLoader.ready = (id) => id !== "relay" || ready;
    styleLoader.load = () => pending;
    const finished = switchLook(fixed("relay-dark"), { commit: true });
    await tick();
    expect(lookOnScreen()).toBe("sky-light");
    ready = true;
    release();
    await finished;
    expect(lookOnScreen()).toBe("relay-dark");
  });

  it("an environment retarget waits for the new experience too", async () => {
    fonts.open();
    const ready = new Set(["sky"]);
    let releaseDay = () => {};
    let releaseNight = () => {};
    const day = new Promise<void>((resolve) => { releaseDay = resolve; });
    const night = new Promise<void>((resolve) => { releaseNight = resolve; });
    styleLoader.ready = (id) => ready.has(id);
    styleLoader.load = (id) => id === "lens" ? day : night;
    const finished = switchLook({
      selection: { kind: "auto", day: "lens-light", night: "relay-dark" },
      schemePreference: "system",
    }, { commit: true });
    await tick();
    setAppearanceEnv({ ...DEFAULT_ENV, prefersDark: true });
    ready.add("lens");
    releaseDay();
    await tick();
    expect(lookOnScreen()).toBe("sky-light");
    ready.add("relay");
    releaseNight();
    await finished;
    expect(lookOnScreen()).toBe("relay-dark");
  });

  it("rollback waits when the committed OS target has never loaded", async () => {
    fonts.open();
    const committed = { ...appearanceStore.getState().committed,
      selection: { kind: "auto", day: "sky-light", night: "relay-dark" } as const };
    appearanceStore.setState({ committed, preview: null });
    setAppearanceEnv({ ...DEFAULT_ENV, prefersDark: true });
    let ready = false;
    let release = () => {};
    const pending = new Promise<void>((resolve) => { release = resolve; });
    styleLoader.ready = (id) => id !== "relay" || ready;
    styleLoader.load = () => pending;
    rollbackInstantly();
    await tick();
    expect(lookOnScreen()).toBe("sky-light");
    ready = true;
    release();
    await tick();
    await tick();
    expect(lookOnScreen()).toBe("relay-dark");
    expect(appearanceStore.getState().committed).toBe(committed);
  });
});

beforeEach(() => {
  styleLoader.ready = () => true;
  styleLoader.load = () => Promise.resolve();
  installDom();
  fonts = fontGate();
  setAppearanceEnv(DEFAULT_ENV);
  const start: AppearanceDocument = { ...DEFAULT_APPEARANCE, selection: { kind: "fixed", look: "sky-light" } };
  appearanceStore.setState({ committed: start, preview: null, saveFailed: false });
  applyAppearanceToDocument(start, DEFAULT_ENV);
});

afterEach(async () => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  scrimRejects = false;
  onClassChange = null;
  rootAnimations = [];
  frameCallbacks = [];
  cancelSwitches();
  fonts.open();
  await tick();
  setSwitchAnnouncer(null);
  removeDom();
});

describe("theme swap transitions", () => {
  it("marks the document as switching only while the new tokens are applied", async () => {
    let duringApply: string | undefined;
    onClassChange = () => {
      duringApply = document.documentElement.dataset.hubSwitching;
    };
    await switchLook(fixed("relay-dark"), { commit: true });
    expect(duringApply).toBe("");
    // The attribute survives the frame the swapped tokens render in; the next frame
    // removes it, so no token transition can start from the swap.
    runFrame();
    expect(document.documentElement.dataset.hubSwitching).toBe("");
    runFrame();
    expect(document.documentElement.dataset.hubSwitching).toBeUndefined();
    onClassChange = null;
  });
});

describe("experience switch requests", () => {
  it("T61: Pixel, night look on and off, another picked look survives Home rollback and restart", async () => {
    const items = new Map<string, string>();
    const storage: Storage = {
      get length() { return items.size; },
      key: (index) => [...items.keys()][index] ?? null,
      getItem: (key) => items.get(key) ?? null,
      setItem: (key, value) => { items.set(key, value); },
      removeItem: (key) => { items.delete(key); },
      clear: () => items.clear(),
    };
    Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true });
    fonts.open();
    const choice = { selection: { kind: "fixed", look: "pixel-light" } as const, schemePreference: "light" as const };
    await commitPickedLook(choice);
    const on = applyPickerInput(choice, { kind: "dayNight", on: true }, "settings", false);
    await switchLook(on);
    const off = applyPickerInput(on, { kind: "dayNight", on: false }, "settings", true);
    await switchLook(off);
    const picked = applyPickerInput(off, { kind: "card", experience: "lens" }, "settings", false);
    await commitPickedLook(picked);
    rollbackInstantly();
    await reapplyAppearance();
    expect(lookOnScreen()).toBe("lens-light");
    expect(appearanceStore.getState().preview).toBeNull();
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "lens-light" });
    expect(items.has(STORED_APPEARANCE_KEY)).toBe(true);
    const reopened = createAppearanceStore({ storage: () => accountStorage, now: () => 1 });
    expect(reopened.getState().committed.selection).toEqual({ kind: "fixed", look: "lens-light" });
  });

  it("a picked Settings look keeps unrelated rendering previews reversible through navigation", async () => {
    appearanceStore.getState().previewPatch({ material: "solid", ambient: "off" });
    fonts.open();
    await commitPickedLook(fixed("relay-dark"));
    expect(appearanceStore.getState().committed).toMatchObject({ material: "glass", ambient: "on" });
    expect(appearanceStore.getState().preview).toMatchObject({ material: "solid", ambient: "off" });
    rollbackInstantly();
    await reapplyAppearance();
    expect(currentDocument(appearanceStore.getState())).toMatchObject({
      selection: { kind: "fixed", look: "relay-dark" }, material: "glass", ambient: "on",
    });
  });

  it("a preview switch applies its patch after Prepare and leaves a preview", async () => {
    const done = switchLook(fixed("relay-dark"));
    await tick();
    expect(switchStatusStore.getState().phase).toBe("preparing");
    expect(lookOnScreen()).toBe("sky-light");
    const shield = elementAttributes.find((attributes) => attributes["data-part"] === "shield")!;
    expect(shield["data-scope"]).toBe("switch");
    expect(shield.class.split(/\s+/u).sort()).toEqual([
      "hub-has-part", "hub-has-scope", "hub-part-shield", "hub-scope-switch",
    ]);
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

  it("D1: Continue after the preview applied, then the picker unmounts: the choice is stored once", async () => {
    const announced: LookId[] = [];
    setSwitchAnnouncer((look) => announced.push(look));
    let committed: Promise<void> | null = null;
    // Continue lands while the switch still animates, after its preview reached the store.
    onClassChange = () => {
      onClassChange = null;
      queueMicrotask(() => {
        committed = commitSwitch(fixed("relay-dark"));
        rollbackInstantly(); // the picker unmounts right after Continue
      });
    };
    // commitPreview, then pick: two committed documents, written once.
    let writes = 0;
    const unsubscribe = appearanceStore.subscribe((next, previous) => {
      if (next.committed !== previous.committed) writes += 1;
    });
    const preview = switchLook(fixed("relay-dark"));
    fonts.open();
    await preview;
    expect(committed).not.toBeNull();
    await committed;
    const state = appearanceStore.getState();
    expect(state.committed.selection).toEqual({ kind: "fixed", look: "relay-dark" });
    expect(state.committed.pickedAt).not.toBeNull();
    expect(state.preview).toBeNull();
    expect(lookOnScreen()).toBe("relay-dark");
    expect(writes).toBe(2);
    unsubscribe();
    expect(announced).toEqual(["relay-dark"]);
  });

  it("D1: committing a different choice than the running preview cancels the preview", async () => {
    void switchLook(fixed("relay-dark"));
    await tick();
    const committed = commitSwitch(fixed("lens-dark"));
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
    // commit(): the picker cancels its schedule; the ready switch stores the choice.
    schedule.cancel();
    const committed = commitSwitch(relay);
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

interface TransitionScript {
  /** Fake time from `startViewTransition` to the update callback (the old state's capture). */
  captureMs: number;
  /** Fake time from the end of the update callback to `ready`. */
  readyMs: number;
  /** Fake time from `ready` to `finished`; null: the frames stop and it never finishes. */
  animationMs: number | null;
}

/**
 * View transitions that run like the browser's: the update callback after a
 * capture frame, `ready` after it, `finished` after the animations; a skip
 * still runs the update, rejects `ready` and finishes at once.
 */
function scriptedTransitions(script: TransitionScript) {
  const calls = { started: 0, skipped: 0 };
  Object.assign(document, {
    hasFocus: () => true,
    startViewTransition(update: () => void | Promise<void>) {
      calls.started += 1;
      let skipped = false;
      let updated = false;
      let resolveReady: () => void = () => undefined;
      let rejectReady: (reason: unknown) => void = () => undefined;
      let finish: () => void = () => undefined;
      let resolveUpdate: () => void = () => undefined;
      let rejectUpdate: (error: unknown) => void = () => undefined;
      const ready = new Promise<void>((resolve, reject) => {
        resolveReady = resolve;
        rejectReady = reject;
      });
      const finished = new Promise<void>((resolve) => {
        finish = resolve;
      });
      const updateCallbackDone = new Promise<void>((resolve, reject) => {
        resolveUpdate = resolve;
        rejectUpdate = reject;
      });
      const runUpdate = () => {
        if (updated) return updateCallbackDone;
        updated = true;
        void Promise.resolve().then(update).then(resolveUpdate, rejectUpdate);
        return updateCallbackDone;
      };
      setTimeout(() => {
        if (skipped) return;
        void runUpdate().then(() => {
          setTimeout(() => {
            if (skipped) return;
            resolveReady();
            if (script.animationMs !== null) setTimeout(finish, script.animationMs);
          }, script.readyMs);
        }, rejectReady);
      }, script.captureMs);
      return {
        ready,
        finished,
        updateCallbackDone,
        skipTransition() {
          if (skipped) return;
          skipped = true;
          calls.skipped += 1;
          runUpdate();
          rejectReady(new Error("AbortError"));
          finish();
        },
      };
    },
  });
  return calls;
}

/**
 * Makes the main thread busy for as long as a test says: the monotonic clock
 * jumps and no timer runs meanwhile, as in a long task. Call it after
 * `vi.useFakeTimers()`.
 */
function mainThreadBlocker(): (ms: number) => void {
  let offset = 0;
  const now = performance.now.bind(performance);
  vi.spyOn(performance, "now").mockImplementation(() => now() + offset);
  return (ms) => {
    offset += ms;
  };
}

/** The switch's crossfade: the old look out and the new one in, opacity only, together. */
const STANDARD_ROOT = [
  ["::view-transition-old(root)", "opacity", 240],
  ["::view-transition-new(root)", "opacity", 240],
];
const rootShape = () =>
  rootAnimations.map((animation) => [animation.pseudo, animation.props.join("+"), animation.duration]);

/** Runs the switch on view transitions for a suite, restoring the detected support after each test. */
function withViewTransitions() {
  let supported = false;
  beforeEach(() => {
    supported = FEATURES.viewTransitions;
    FEATURES.viewTransitions = true;
  });
  afterEach(() => {
    FEATURES.viewTransitions = supported;
  });
}

describe("essential readiness inside the transition callback", () => {
  withViewTransitions();

  it("a late environment retarget cannot apply before its stylesheet is ready", async () => {
    vi.useFakeTimers();
    fonts.open();
    let ready = false;
    let release = () => {};
    const pending = new Promise<void>((resolve) => { release = resolve; });
    styleLoader.ready = (id) => id !== "relay" || ready;
    styleLoader.load = () => pending;
    const calls = scriptedTransitions({ captureMs: 100, readyMs: 20, animationMs: 50 });
    const finished = track(switchLook({
      selection: { kind: "auto", day: "lens-light", night: "relay-dark" },
      schemePreference: "system",
    }, { commit: true }));
    await vi.advanceTimersByTimeAsync(10);
    expect(calls.started).toBe(1);
    setAppearanceEnv({ ...DEFAULT_ENV, prefersDark: true });
    await vi.advanceTimersByTimeAsync(500);
    expect(lookOnScreen()).toBe("sky-light");
    expect(finished.done).toBe(false);
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "sky-light" });
    ready = true;
    release();
    await vi.advanceTimersByTimeAsync(600);
    expect(finished.done).toBe(true);
    expect(lookOnScreen()).toBe("relay-dark");
  });
});

describe("view transitions in windows that render no frames", () => {
  withViewTransitions();

  it("a view transition that gets no frame is skipped after the bound, and the switch lands", async () => {
    vi.useFakeTimers();
    const mark = vi.spyOn(performance, "mark");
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
    await vi.advanceTimersByTimeAsync(STALL_BEAT_MS + 1);
    expect(skip).toHaveBeenCalledTimes(1);
    expect(mark).toHaveBeenCalledWith(
      "hub:switch:instant",
      expect.objectContaining({ detail: expect.objectContaining({ reason: "stalled" }) }),
    );
    expect(lookOnScreen()).toBe("night-dark");
    expect(done).toBe(true);
    expect(switchStatusStore.getState().phase).toBe("idle");
  });

  it("an unfocused window that shows no frame applies the switch at once, and says why", async () => {
    vi.useFakeTimers();
    const mark = vi.spyOn(performance, "mark");
    const calls = scriptedTransitions({ captureMs: 20, readyMs: 20, animationMs: 600 });
    Object.assign(document, { hasFocus: () => false });
    fonts.open();
    const done = track(switchLook(fixed("night-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(FRAME_PROBE_MS - 1);
    expect(lookOnScreen()).toBe("sky-light");
    await vi.advanceTimersByTimeAsync(1);
    expect(lookOnScreen()).toBe("night-dark");
    await vi.advanceTimersByTimeAsync(10);
    expect(done.done).toBe(true);
    expect(calls.started).toBe(0);
    expect(rootAnimations).toEqual([]);
    expect(mark).toHaveBeenCalledWith(
      "hub:switch:instant",
      expect.objectContaining({ detail: expect.objectContaining({ reason: "unfocused" }) }),
    );
    expect(switchStatusStore.getState().phase).toBe("idle");
  });

  it("an unfocused window that shows a frame still gets the standard transition", async () => {
    vi.useFakeTimers();
    const calls = scriptedTransitions({ captureMs: 20, readyMs: 20, animationMs: 600 });
    Object.assign(document, { hasFocus: () => false });
    fonts.open();
    const done = track(switchLook(fixed("night-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(5);
    expect(calls.started).toBe(0);
    // The window presents a frame: the probe passes.
    frameCallbacks.splice(0).forEach((callback) => callback(0));
    await vi.advanceTimersByTimeAsync(20 + 20 + 1);
    expect(calls.started).toBe(1);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    await vi.advanceTimersByTimeAsync(600);
    expect(done.done).toBe(true);
    expect(lookOnScreen()).toBe("night-dark");
  });

  it("a window that hides while the switch waits applies it at once", async () => {
    vi.useFakeTimers();
    const calls = scriptedTransitions({ captureMs: 20, readyMs: 20, animationMs: 600 });
    fonts.open();
    const modal = fakeGate(true);
    const unregister = registerSwitchGate(modal.gate);
    const done = track(switchLook(fixed("night-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(50);
    Object.assign(document, { visibilityState: "hidden" });
    modal.set(false);
    await vi.advanceTimersByTimeAsync(50);
    expect(done.done).toBe(true);
    expect(lookOnScreen()).toBe("night-dark");
    expect(calls.started).toBe(0);
    unregister();
  });
});

describe("which animation a switch plays", () => {
  withViewTransitions();

  it("a late preparation costs only the wait: the crossfade still plays", async () => {
    vi.useFakeTimers();
    scriptedTransitions({ captureMs: 40, readyMs: 40, animationMs: 700 });
    // The faces never arrive: Prepare gives up at its limit.
    const done = track(switchLook(fixed("relay-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(PREPARE_LIMIT_MS - 1);
    expect(switchStatusStore.getState().phase).toBe("preparing");
    expect(rootAnimations).toEqual([]);
    await vi.advanceTimersByTimeAsync(1 + 40 + 40 + 1);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    await vi.advanceTimersByTimeAsync(700);
    expect(done.done).toBe(true);
    expect(lookOnScreen()).toBe("relay-dark");
    expect(switchStatusStore.getState().phase).toBe("idle");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("an in-time preparation plays the same crossfade", async () => {
    vi.useFakeTimers();
    scriptedTransitions({ captureMs: 40, readyMs: 40, animationMs: 700 });
    fonts.open();
    const done = track(switchLook(fixed("relay-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(40 + 40 + 1);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    await vi.advanceTimersByTimeAsync(700);
    expect(done.done).toBe(true);
  });

  it("reduced motion swaps at once, with no transition, and says why", async () => {
    vi.useFakeTimers();
    const mark = vi.spyOn(performance, "mark");
    setAppearanceEnv({ ...DEFAULT_ENV, reducedMotion: true });
    const calls = scriptedTransitions({ captureMs: 40, readyMs: 40, animationMs: 200 });
    fonts.open();
    const done = track(switchLook(fixed("relay-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(10);
    expect(done.done).toBe(true);
    expect(lookOnScreen()).toBe("relay-dark");
    expect(calls.started).toBe(0);
    expect(rootAnimations).toEqual([]);
    expect(mark).toHaveBeenCalledWith(
      "hub:switch:instant",
      expect.objectContaining({ detail: expect.objectContaining({ reason: "reduced" }) }),
    );
  });

  it("two switches in a row each play the standard animation, the second after the first settles", async () => {
    vi.useFakeTimers();
    const calls = scriptedTransitions({ captureMs: 40, readyMs: 40, animationMs: 500 });
    fonts.open();
    const first = track(switchLook(fixed("night-dark"), { commit: true }));
    const second = track(switchLook(fixed("relay-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(40 + 40 + 1);
    expect(calls.started).toBe(1);
    expect(second.done).toBe(false);
    await vi.advanceTimersByTimeAsync(500);
    expect(first.done).toBe(true);
    await vi.advanceTimersByTimeAsync(40 + 40 + 500 + 10);
    expect(calls.started).toBe(2);
    expect(second.done).toBe(true);
    expect(rootShape()).toEqual([...STANDARD_ROOT, ...STANDARD_ROOT]);
    expect(lookOnScreen()).toBe("relay-dark");
  });
});

describe("the bound is on silence, never on work", () => {
  withViewTransitions();

  it("a 9 s update callback and a slow frame after it are never skipped", async () => {
    vi.useFakeTimers();
    const block = mainThreadBlocker();
    // The capture and the frame after the callback alone take longer than the bound.
    const calls = scriptedTransitions({ captureMs: 1_500, readyMs: 1_000, animationMs: 800 });
    // The callback burns 9 s of the main thread: no timer runs meanwhile.
    onClassChange = () => block(9_000);
    fonts.open();
    const done = track(switchLook(fixed("horizon-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(1_500 + 1_000 + 1);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    await vi.advanceTimersByTimeAsync(800);
    expect(calls.skipped).toBe(0);
    expect(done.done).toBe(true);
    expect(lookOnScreen()).toBe("horizon-dark");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("a main thread busy before the update callback is not silence either", async () => {
    vi.useFakeTimers();
    const block = mainThreadBlocker();
    const calls = scriptedTransitions({ captureMs: 300, readyMs: 100, animationMs: 800 });
    // The old state's capture keeps the thread for 5 s, so the timers only run after it.
    const scripted = document.startViewTransition;
    Object.assign(document, {
      startViewTransition: (update: () => void) => {
        block(5_000);
        return scripted.call(document, update);
      },
    });
    fonts.open();
    const done = track(switchLook(fixed("horizon-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(300 + 100 + 1);
    expect(calls.skipped).toBe(0);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    await vi.advanceTimersByTimeAsync(800);
    expect(done.done).toBe(true);
    expect(calls.skipped).toBe(0);
  });

  it("a frame that takes longer than the bound after a slow callback is still waited for", async () => {
    vi.useFakeTimers();
    const block = mainThreadBlocker();
    const wait = VIEW_TRANSITION_BOUND_MS + 3_000;
    const calls = scriptedTransitions({ captureMs: 100, readyMs: wait, animationMs: 800 });
    // A 4 s callback earns the frame after it 4 s more than the bound: the machine is slow, not silent.
    onClassChange = () => block(4_000);
    fonts.open();
    const done = track(switchLook(fixed("horizon-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(100 + wait + 1);
    expect(calls.skipped).toBe(0);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    await vi.advanceTimersByTimeAsync(800);
    expect(done.done).toBe(true);
  });

  it("animations that never finish are skipped once their time and the bound have passed", async () => {
    vi.useFakeTimers();
    const calls = scriptedTransitions({ captureMs: 100, readyMs: 100, animationMs: null });
    fonts.open();
    const done = track(switchLook(fixed("horizon-dark"), { commit: true }));
    await vi.advanceTimersByTimeAsync(100 + 100 + 1);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    // `ready` came at 200 ms; the animations may take 600 ms more, then the bound.
    await vi.advanceTimersByTimeAsync(VIEW_TRANSITION_BOUND_MS + 600 - 300);
    expect(calls.skipped).toBe(0);
    await vi.advanceTimersByTimeAsync(STALL_BEAT_MS + 300);
    expect(calls.skipped).toBe(1);
    expect(done.done).toBe(true);
    expect(lookOnScreen()).toBe("horizon-dark");
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("a palette switch while something holds the gate", () => {
  withViewTransitions();

  /** What the palette does: the switch stores the choice only when it applies. */
  function paletteCommit(look: LookId) {
    const committed = track(commitSwitch(fixed(look)));
    return committed;
  }

  it("a Space portal running holds the switch: nothing applies, then the standard animation plays", async () => {
    vi.useFakeTimers();
    const calls = scriptedTransitions({ captureMs: 40, readyMs: 40, animationMs: 500 });
    fonts.open();
    const portal = fakeGate(true);
    const unregister = registerSwitchGate(portal.gate);
    const committed = paletteCommit("horizon-dark");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(lookOnScreen()).toBe("sky-light");
    expect(calls.started).toBe(0);
    expect(committed.done).toBe(false);
    // Neither the stored choice nor the screen changes while the portal holds the switch.
    expect(appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "sky-light" });
    portal.set(false);
    await vi.advanceTimersByTimeAsync(40 + 40 + 1);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    await vi.advanceTimersByTimeAsync(500);
    expect(committed.done).toBe(true);
    expect(lookOnScreen()).toBe("horizon-dark");
    expect(appearanceStore.getState().committed.pickedAt).not.toBeNull();
    expect(appearanceStore.getState().preview).toBeNull();
    unregister();
  });

  it("a modal that opens during Prepare holds it prepared, then the standard animation plays", async () => {
    vi.useFakeTimers();
    const calls = scriptedTransitions({ captureMs: 40, readyMs: 40, animationMs: 500 });
    const modal = fakeGate(false);
    const unregister = registerSwitchGate(modal.gate);
    const committed = paletteCommit("horizon-dark");
    await vi.advanceTimersByTimeAsync(10);
    expect(switchStatusStore.getState().phase).toBe("preparing");
    modal.set(true);
    fonts.open();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(lookOnScreen()).toBe("sky-light");
    expect(calls.started).toBe(0);
    modal.set(false);
    await vi.advanceTimersByTimeAsync(40 + 40 + 1);
    expect(rootShape()).toEqual(STANDARD_ROOT);
    await vi.advanceTimersByTimeAsync(500);
    expect(committed.done).toBe(true);
    expect(lookOnScreen()).toBe("horizon-dark");
    unregister();
  });

  it("the store's own re-apply, asked while the held switch waits, does not apply it at once", async () => {
    vi.useFakeTimers();
    const calls = scriptedTransitions({ captureMs: 40, readyMs: 40, animationMs: 500 });
    fonts.open();
    const portal = fakeGate(true);
    const unregister = registerSwitchGate(portal.gate);
    void paletteCommit("horizon-dark");
    // The environment changes while it waits (a display move): still nothing on screen.
    void switchForEnvironment({ ...DEFAULT_ENV, dpr: 2 });
    await vi.advanceTimersByTimeAsync(1_000);
    expect(lookOnScreen()).toBe("sky-light");
    expect(calls.started).toBe(0);
    portal.set(false);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(lookOnScreen()).toBe("horizon-dark");
    expect(calls.started).toBe(1);
    unregister();
  });
});

describe("warming the pack a click would switch to", () => {
  it("loads the pack's kits and starts its faces, and does it once for the kits however often it is asked", async () => {
    const load = vi.spyOn(document.fonts, "load");
    warmExperience("relay");
    expect(load.mock.calls).toEqual(packFonts("relay").map((font) => [font, FONT_SAMPLE]));
    const warmed = loadPackKits("relay");
    warmExperience("relay");
    // The same load answers the switch that follows: nothing is fetched twice.
    expect(loadPackKits("relay")).toBe(warmed);
    await warmed;
  });

  it("never throws or leaves a rejection behind for a face that fails to load", async () => {
    vi.spyOn(document.fonts, "load").mockRejectedValue(new Error("no such face"));
    expect(() => warmExperience("pixel")).not.toThrow();
    await tick();
  });
});
