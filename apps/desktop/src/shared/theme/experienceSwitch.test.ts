import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { DEFAULT_APPEARANCE, type AppearanceDocument } from "../../state/appearance/appearanceSchema";
import { appearanceStore, currentDocument } from "../../state/appearance/appearanceStore";
import { appliedAppearanceStore, applyAppearanceToDocument, DEFAULT_ENV } from "./applyAppearance";
import {
  cancelSwitches,
  commitSwitch,
  reapplyAppearance,
  rollbackInstantly,
  setAppearanceEnv,
  setSwitchAnnouncer,
  switchLook,
  switchStatusStore,
} from "./experienceSwitch";
import type { LookId } from "./experiences";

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

function fakeElement(): Record<string, unknown> {
  return {
    dataset: {},
    style: {},
    setAttribute: () => undefined,
    remove: () => undefined,
    append: () => undefined,
    animate: () => ({ finished: Promise.resolve() }),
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
    documentElement: root,
    body: fakeElement(),
    getElementById: () => null,
    createElement: () => fakeElement(),
    fonts: { load: () => fonts.promise },
  };
  root.ownerDocument = document;
  Object.assign(globalThis, {
    document,
    window: { document, setTimeout, clearTimeout, innerWidth: 1440, innerHeight: 900, devicePixelRatio: 1 },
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
