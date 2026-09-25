import { describe, expect, it } from "vitest";

import { ambientMode, ambientPaused, holdAmbient, registerAmbientLoop, type AmbientLayer } from "./ambientPolicy";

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
