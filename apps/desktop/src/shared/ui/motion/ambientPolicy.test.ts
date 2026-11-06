import { afterEach, describe, expect, it, vi } from "vitest";

import {
  SCROLL_HOLD_MS,
  ambientMode,
  ambientPaused,
  holdAmbient,
  registerAmbientLoop,
  type AmbientLayer,
} from "./ambientPolicy";

const LAYERS: AmbientLayer[] = ["drift", "decor", "transient", "beacon", "scene"];

describe("ambientMode (design-system 5.4)", () => {
  it("runs every loop with ambient on", () => {
    for (const layer of LAYERS) expect(ambientMode(layer, { ambient: "on", reducedMotion: false })).toBe("run");
  });

  it("keeps only slowed beacons with ambient low, hiding birds and trails", () => {
    expect(LAYERS.map((layer) => ambientMode(layer, { ambient: "low", reducedMotion: false }))).toEqual([
      "static",
      "static",
      "hidden",
      "slow",
      "static",
    ]);
  });

  it("stops every loop with ambient off or reduced motion", () => {
    for (const settings of [
      { ambient: "off", reducedMotion: false },
      { ambient: "on", reducedMotion: true },
    ] as const) {
      expect(LAYERS.map((layer) => ambientMode(layer, settings))).toEqual([
        "static",
        "static",
        "hidden",
        "static",
        "static",
      ]);
    }
  });
});

describe("ambient pauses", () => {
  it("pauses for a hidden window, a long blur, idleness and holds", () => {
    const idle = { hidden: false, unfocused: false, idle: false, holds: 0 };
    expect(ambientPaused(idle)).toBe(false);
    expect(ambientPaused({ ...idle, hidden: true })).toBe(true);
    expect(ambientPaused({ ...idle, unfocused: true })).toBe(true);
    expect(ambientPaused({ ...idle, idle: true })).toBe(true);
    expect(ambientPaused({ ...idle, holds: 1 })).toBe(true);
  });

  it("pauses registered loops in place while a portal or switch holds them", () => {
    const states: boolean[] = [];
    const unregister = registerAmbientLoop({ setPaused: (paused) => states.push(paused) });
    const releaseA = holdAmbient();
    const releaseB = holdAmbient();
    releaseA();
    releaseA();
    expect(states).toEqual([false, true]);
    releaseB();
    expect(states).toEqual([false, true, false]);
    unregister();
    holdAmbient()();
    expect(states).toEqual([false, true, false]);
  });
});

describe("ambient holds while the reader scrolls or the shell moves", () => {
  function fakeDocument() {
    let observed: (() => void) | null = null;
    const doc = Object.assign(new EventTarget(), {
      visibilityState: "visible",
      busy: false,
      hasFocus: () => true,
      documentElement: {},
      querySelector: () => (doc.busy ? {} : null),
      move(busy: boolean) {
        doc.busy = busy;
        observed?.();
      },
    });
    class Observer {
      constructor(callback: () => void) { observed = callback; }
      observe() {}
      disconnect() { observed = null; }
    }
    return { doc, Observer };
  }

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("pauses every loop during a scroll and SCROLL_HOLD_MS after it, and while a dock motion runs", async () => {
    vi.useFakeTimers();
    const { doc, Observer } = fakeDocument();
    vi.stubGlobal("window", Object.assign(new EventTarget(), { setTimeout, clearTimeout }));
    vi.stubGlobal("document", doc);
    vi.stubGlobal("MutationObserver", Observer);
    const states: boolean[] = [];
    const unregister = registerAmbientLoop({ setPaused: (paused) => states.push(paused) });
    doc.dispatchEvent(new Event("scroll"));
    doc.dispatchEvent(new Event("scroll"));
    expect(states).toEqual([false, true]);
    await vi.advanceTimersByTimeAsync(SCROLL_HOLD_MS - 1);
    doc.dispatchEvent(new Event("scroll"));
    await vi.advanceTimersByTimeAsync(SCROLL_HOLD_MS - 1);
    expect(states).toEqual([false, true]);
    await vi.advanceTimersByTimeAsync(1);
    expect(states).toEqual([false, true, false]);
    doc.move(true);
    doc.move(true);
    expect(states).toEqual([false, true, false, true]);
    doc.move(false);
    expect(states).toEqual([false, true, false, true, false]);
    unregister();
  });
});
