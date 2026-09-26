import { describe, expect, it } from "vitest";

import type { PortalContext, PortalRequest } from "../../../theme/themePack";
import type { LayerAnimation } from "../../../ui/motion/choreograph";
import {
  IRIS_END_MS,
  IRIS_KEYS,
  SKY_HANDOFF_TIMING,
  SKY_QUICK_TIMING,
  SKY_TIMING,
  destinationZoom,
  glowOpacity,
  hermite,
  irisCentre,
  irisQ,
  irisRadius,
  raysOpacity,
  sampleRange,
  titleCard,
  veilX,
  worldZoom,
} from "./curves";
import { handoffPhaseA, handoffPhaseB } from "./handoff";
import { quickPhaseA, quickPhaseB } from "./quickPortal";
import { fullPhaseA, fullPhaseB, portalGeometry, type IrisScene } from "./spacePortal";

// ---------------------------------------------------------------------------
// The sampled curves (the mockup's renderPortal).

describe("Open Sky portal curves", () => {
  it("passes the iris through the mockup's keys and only ever opens", () => {
    for (const key of IRIS_KEYS) expect(irisRadius(key.t)).toBeCloseTo(key.v, 6);
    const samples = sampleRange(0, 1, irisRadius, 101);
    for (let index = 1; index < samples.length; index += 1) {
      expect(samples[index]).toBeGreaterThanOrEqual(samples[index - 1]);
    }
    expect(hermite(IRIS_KEYS, 2)).toBe(1_500);
  });

  it("times the iris like the mockup: q runs from 110 ms and completes at 924 ms", () => {
    expect(irisQ(110)).toBe(0);
    expect(irisQ(924)).toBe(1);
    // The mockup's #portal still: p 0.47 of 1100 ms, an iris of about 380 px.
    expect(irisRadius(irisQ(517))).toBeGreaterThan(370);
    expect(irisRadius(irisQ(517))).toBeLessThan(390);
  });

  it("glides the centre from the window to the focal point over the first half", () => {
    const origin = { x: 100, y: 30 };
    const focus = { x: 720, y: 486 };
    expect(irisCentre(0, origin, focus)).toEqual(origin);
    expect(irisCentre(0.5, origin, focus)).toEqual(focus);
    expect(irisCentre(0.9, origin, focus)).toEqual(focus);
  });

  it("rides the veil in from off-screen and drifts it on", () => {
    expect(veilX(0)).toBe(-2_640);
    expect(veilX(462)).toBeCloseTo(-1_100, 6);
    expect(veilX(1_100)).toBeCloseTo(-950, 6);
  });

  it("zooms the old world to 1.12 and settles the new one from 1.22", () => {
    expect(worldZoom(0)).toBe(1);
    expect(worldZoom(682)).toBeCloseTo(1.12, 6);
    expect(destinationZoom(0)).toBeCloseTo(1.22, 6);
    expect(destinationZoom(1)).toBeCloseTo(1, 6);
  });

  it("fades the rays, the glow and the title card in and out while the iris lingers", () => {
    expect(raysOpacity(0)).toBe(0);
    expect(Math.max(...sampleRange(0, 1, raysOpacity, 101))).toBeCloseTo(0.85, 2);
    expect(raysOpacity(0.95)).toBe(0);
    expect(glowOpacity(0)).toBe(0);
    expect(glowOpacity(0.5)).toBe(1);
    expect(glowOpacity(0.96)).toBe(0);
    expect(titleCard(0.1).opacity).toBe(0);
    expect(titleCard(0.5).opacity).toBe(1);
    expect(titleCard(0.9).opacity).toBe(0);
  });
});

// ---------------------------------------------------------------------------
// The phases (design-system 5.3.1): every A layer ends by the iris's
// completion and holds; the last B frame is `duration`; only transform and
// opacity move; phase B never fades a covering layer back in.

function element(name: string): HTMLElement {
  return { name, querySelectorAll: () => [] } as unknown as HTMLElement;
}

function fakeContext(): PortalContext {
  const rect = { x: 0, y: 0, width: 0, height: 0 } as DOMRect;
  return {
    root: element("root"),
    keep: element("keep"),
    world: {
      slotA: () => element("slotA"),
      slotB: () => element("slotB"),
      swap: () => undefined,
      pause: () => undefined,
      resume: () => undefined,
      bitmap: () => null,
    },
    regions: {
      nav: { parts: [element("nav-surface"), element("nav-header"), element("nav-content")], rect },
      stage: { parts: [element("stage")], rect },
      context: { parts: [element("context")], rect },
      chrome: element("chrome"),
    },
    worker: {} as PortalContext["worker"],
    textures: {} as PortalContext["textures"],
    look: "sky-light",
    reducedMotion: false,
    viewport: { w: 1_440, h: 900, dpr: 1 },
  };
}

const REQUEST: PortalRequest = {
  kind: "space",
  from: { place: { kind: "artwork", id: "tokyo" }, label: "Tokyo Crew", origin: { x: 83, y: 9, width: 42, height: 42 } as DOMRect },
  to: { place: { kind: "artwork", id: "istanbul" }, label: "Istanbul" },
  navigate: () => undefined,
  arrivalKey: "space:istanbul",
};

function fakeScene(ctx: PortalContext, full: boolean, veil: boolean): IrisScene {
  const layer = (name: string) => element(name) as HTMLDivElement;
  return {
    geometry: portalGeometry(REQUEST, ctx),
    layers: [],
    blurA: full ? layer("blurA") : null,
    veil: full || veil ? layer("veil") : null,
    lensFrame: layer("lensFrame"),
    lens: layer("lens"),
    lensContent: layer("lensContent"),
    glow: full ? layer("glow") : null,
    rim: layer("rim"),
    rays: full ? layer("rays") : null,
    title: full ? layer("title") : null,
    strip: layer("strip"),
    marker: layer("marker"),
    drifts: [],
  };
}

function end(layer: LayerAnimation): number {
  const timing = layer.timing;
  return (timing.delay ?? 0) + (typeof timing.duration === "number" ? timing.duration : 0);
}

function properties(layers: readonly LayerAnimation[]): Set<string> {
  const found = new Set<string>();
  for (const layer of layers) {
    const frames = Array.isArray(layer.keyframes) ? layer.keyframes : [layer.keyframes];
    for (const frame of frames) for (const key of Object.keys(frame)) found.add(key);
  }
  return found;
}

const DIRECTORS = [
  {
    name: "the full portal",
    timing: SKY_TIMING,
    irisEnd: IRIS_END_MS,
    a: (ctx: PortalContext) => fullPhaseA(fakeScene(ctx, true, false), ctx),
    b: (ctx: PortalContext) => fullPhaseB(fakeScene(ctx, true, false), ctx),
  },
  {
    name: "the quick portal",
    timing: SKY_QUICK_TIMING,
    irisEnd: SKY_QUICK_TIMING.revealAt,
    a: (ctx: PortalContext) => quickPhaseA(fakeScene(ctx, false, false), ctx),
    b: (ctx: PortalContext) => quickPhaseB(fakeScene(ctx, false, false), ctx),
  },
  {
    name: "the handoff",
    timing: SKY_HANDOFF_TIMING,
    irisEnd: SKY_HANDOFF_TIMING.revealAt,
    a: (ctx: PortalContext) => handoffPhaseA(fakeScene(ctx, false, true), ctx, element("cue")),
    b: (ctx: PortalContext) => handoffPhaseB(fakeScene(ctx, false, true), ctx),
  },
];

describe.each(DIRECTORS)("Open Sky phases: $name", ({ timing, irisEnd, a, b }) => {
  it("ends every phase-A layer by the iris's completion and resolves cover at coverAt", () => {
    const layers = a(fakeContext());
    for (const layer of layers) expect(end(layer)).toBeLessThanOrEqual(irisEnd);
    const marker = layers.find((layer) => (layer.element as unknown as { name: string }).name === "marker");
    expect(marker === undefined ? null : end(marker)).toBe(timing.coverAt);
    expect(timing.coverAt).toBeLessThanOrEqual(timing.revealAt);
  });

  it("ends phase B exactly at duration", () => {
    const layers = b(fakeContext());
    expect(Math.max(...layers.map(end))).toBe(timing.duration - timing.revealAt);
  });

  it("hides the cover at once in phase B and never brings a layer back", () => {
    const layers = b(fakeContext());
    const names = layers.map((layer) => (layer.element as unknown as { name: string }).name);
    for (const kept of ["rim", "glow", "rays", "title"]) expect(names).not.toContain(kept);
    for (const layer of layers) {
      const name = (layer.element as unknown as { name: string }).name;
      if (!["blurA", "veil", "lensFrame", "strip", "slotA"].includes(name)) continue;
      const frames = Array.isArray(layer.keyframes) ? layer.keyframes : [layer.keyframes];
      for (const frame of frames) expect(frame.opacity).toBe(0);
    }
  });

  it("animates transform and opacity only", () => {
    const ctx = fakeContext();
    for (const key of properties([...a(ctx), ...b(ctx)])) {
      expect(["transform", "opacity", "offset", "easing"]).toContain(key);
    }
  });
});
