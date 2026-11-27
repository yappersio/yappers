import { describe, expect, it } from "vitest";

import type { LayerAnimation } from "../../../ui/motion/choreograph";
import { BAND_LAG, BAND_SLANT, BAND_W, HC_REF, JUMP_MS, JUMP_REVEAL_AT, QUICK_MS, QUICK_REVEAL_AT, SLASHES, WC_REF } from "./curves";
import { windowTransforms, type JumpGeometry, type JumpLayers, type SlidingWindow } from "./layers";
import { quickPhaseA, quickPhaseB } from "./quickPortal";
import { jumpPhaseA, jumpPhaseB } from "./spacePortal";

/** A stand-in element: the phases only pass elements through to their animations. */
function fake(name: string): HTMLElement {
  return { name } as unknown as HTMLElement;
}

function fakeWindow(name: string, side: "left" | "right"): SlidingWindow {
  return { window: fake(`${name}.window`), content: fake(`${name}.content`), side, ...windowTransforms() };
}

function fakeLayers(): JumpLayers {
  const pair = (name: string) => ({ outer: fake(`${name}.outer`), inner: fake(`${name}.inner`) });
  return {
    stage: fake("stage"),
    scrim: fake("scrim"),
    vignette: fake("vignette"),
    src: fakeWindow("src", "left"),
    depart: fake("depart"),
    departClip: pair("departClip"),
    srcColour: fake("srcColour") as HTMLCanvasElement,
    srcDuo: fake("srcDuo"),
    srcSprite: fake("srcSprite") as HTMLCanvasElement,
    dduo: fakeWindow("dduo", "right"),
    dduoZoom: fake("dduoZoom"),
    dstSprite: fake("dstSprite") as HTMLCanvasElement,
    dcol: fakeWindow("dcol", "right"),
    dcolZoom: fake("dcolZoom"),
    dcolClip: pair("dcolClip"),
    bandGroup: fake("bandGroup"),
    blocks: [0, 1, 2, 3].map((index) => fake(`block${index}`)),
    slashes: SLASHES.map((_, index) => fake(`slash${index}`)),
    scan: fakeWindow("scan", "left"),
    hud: fake("hud"),
    route: fake("route"),
    routeDot: fake("routeDot"),
    routeTravel: 100,
    prog: fake("prog"),
    fill: pair("fill"),
    paintLate: () => undefined,
  };
}

/** The reference window: the covered area right of the 96 px door column, under the 40 px title bar. */
const GEOMETRY: JumpGeometry = {
  area: { x: 96, y: 40, w: WC_REF, h: HC_REF },
  kx: 1,
  ky: 1,
  card: { x: 12, y: 12, w: 264, h: 156 },
  dpr: 1,
};

type Frame = Record<string, string | number | null | undefined>;

/**
 * The value `property` of `element` rests at after both phases, as a held
 * choreography leaves it: the last animation of phase B that sets it, else
 * the last of phase A, else null (the element's own style).
 */
function restingValue(element: Element, property: string, phases: ReadonlyArray<readonly LayerAnimation[]>): string | number | null {
  for (const phase of [...phases].reverse()) {
    const animations = phase.filter((animation) => animation.element === element);
    for (const animation of [...animations].reverse()) {
      const frames = animation.keyframes as Frame[];
      const last = frames[frames.length - 1];
      const value = last?.[property];
      if (value !== undefined && value !== null) return value;
    }
  }
  return null;
}

function translateX(transform: string | number | null): number {
  const match = /translateX\((-?[\d.e+-]+)px\)/.exec(String(transform));
  if (match === null) throw new Error(`no translateX in ${String(transform)}`);
  return Number.parseFloat(match[1]);
}

/**
 * Every layer that can cover the new UI must rest transparent or outside
 * the area. Windows reach half the band's slant past their edge (at the top
 * or the bottom); the band group reaches from its edge over the band, the
 * colour lag and the lime scan edge.
 */
function uncovered(layers: JumpLayers, phases: ReadonlyArray<readonly LayerAnimation[]>): string[] {
  const { w } = GEOMETRY.area;
  const slant = BAND_SLANT * GEOMETRY.ky;
  const failures: string[] = [];
  const transparent = (element: Element) => restingValue(element, "opacity", phases) === 0;
  const opaque: Array<[string, Element]> = [
    ["scrim", layers.scrim],
    ["vignette", layers.vignette],
    ["hud", layers.hud],
    ["prog", layers.prog],
    ...layers.blocks.map((block, index): [string, Element] => [`block ${index}`, block]),
  ];
  for (const [name, element] of opaque) {
    // Layers a phase never shows keep their built opacity 0.
    const animated = phases.some((phase) => phase.some((animation) => animation.element === element));
    if (animated && !transparent(element)) failures.push(name);
  }
  const windows: Array<[string, SlidingWindow]> = [
    ["src", layers.src],
    ["scan", layers.scan],
    ["dduo", layers.dduo],
    ["dcol", layers.dcol],
  ];
  for (const [name, window] of windows) {
    const animated = phases.some((phase) => phase.some((animation) => animation.element === window.window));
    if (!animated || transparent(window.window)) continue;
    const edge = translateX(restingValue(window.window, "transform", phases));
    const outside = window.side === "left" ? edge + slant / 2 <= 0 : edge - slant / 2 >= w;
    if (!outside) failures.push(`${name} window at ${edge.toFixed(1)}`);
  }
  const band = translateX(restingValue(layers.bandGroup, "transform", phases));
  const reach = (BAND_W + BAND_LAG + 32) * GEOMETRY.kx + slant / 2;
  if (band + reach > 0 && band - slant / 2 < w) failures.push(`band at ${band.toFixed(1)}`);
  layers.slashes.forEach((slash, index) => {
    const value = restingValue(slash, "transform", phases);
    if (value === null) return;
    const x = translateX(value);
    if (x + SLASHES[index].w * GEOMETRY.kx > 0 && x < w) failures.push(`slash ${index} at ${x.toFixed(1)}`);
  });
  return failures;
}

function regionsShown(regions: readonly Element[], phases: ReadonlyArray<readonly LayerAnimation[]>): boolean {
  return regions.every((region) => {
    const opacity = restingValue(region, "opacity", phases);
    const transform = restingValue(region, "transform", phases);
    return (opacity === null || opacity === 1) && (transform === null || transform === "none");
  });
}

function lastFrame(animations: readonly LayerAnimation[]): number {
  return Math.max(
    ...animations.map(({ timing }) => (typeof timing.duration === "number" ? timing.duration : 0) + (timing.delay ?? 0)),
  );
}

describe("Relay jump phases as built", () => {
  const regions = [fake("nav"), fake("stage-region"), fake("context")];

  it("leaves nothing covering the new UI after the full jump", () => {
    const layers = fakeLayers();
    const phases = [jumpPhaseA(layers, GEOMETRY), jumpPhaseB(layers, GEOMETRY, regions, true)];
    expect(uncovered(layers, phases)).toEqual([]);
    expect(regionsShown(regions, phases)).toBe(true);
    expect(lastFrame(phases[0])).toBeLessThanOrEqual(JUMP_REVEAL_AT);
    expect(lastFrame(phases[1])).toBeCloseTo(JUMP_MS - JUMP_REVEAL_AT, 5);
  });

  it("keeps the route dot still under reduced motion, so the line shows whole at once", () => {
    const layers = fakeLayers();
    expect(jumpPhaseA(layers, GEOMETRY).some((animation) => animation.element === layers.routeDot)).toBe(true);
    expect(jumpPhaseA(layers, GEOMETRY, true).some((animation) => animation.element === layers.routeDot)).toBe(false);
  });

  it("leaves nothing covering the new UI after the handoff (no card to collapse into)", () => {
    const layers = fakeLayers();
    const phases = [jumpPhaseA(layers, GEOMETRY), jumpPhaseB(layers, GEOMETRY, regions, false)];
    expect(uncovered(layers, phases)).toEqual([]);
    expect(restingValue(layers.dcol.window, "opacity", phases)).toBe(0);
    expect(regionsShown(regions, phases)).toBe(true);
  });

  it("leaves nothing covering the new UI after the quick jump, the lime duotone gone at once", () => {
    const layers = fakeLayers();
    const phaseB = quickPhaseB(layers, GEOMETRY, regions);
    const phases = [quickPhaseA(layers, GEOMETRY), phaseB];
    expect(uncovered(layers, phases)).toEqual([]);
    expect(regionsShown(regions, phases)).toBe(true);
    // The lime window is transparent from phase B's first frame (steps, backwards fill).
    const lime = phaseB.find((animation) => animation.element === layers.dduo.window);
    expect(lime?.timing.fill).toBe("backwards");
    expect((lime?.keyframes as Frame[])[0].opacity).toBe(0);
    expect(lastFrame(phases[0])).toBeLessThanOrEqual(QUICK_REVEAL_AT);
    expect(lastFrame(phaseB)).toBeLessThanOrEqual(QUICK_MS - QUICK_REVEAL_AT);
  });

  it("holds the arriving colour over the whole area at the quick jump's hold", () => {
    const layers = fakeLayers();
    const phases = [quickPhaseA(layers, GEOMETRY)];
    const edge = translateX(restingValue(layers.dcol.window, "transform", phases));
    expect(edge - (BAND_SLANT * GEOMETRY.ky) / 2).toBeLessThan(0);
  });
});
