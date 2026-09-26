import { describe, expect, it } from "vitest";

import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { derivePlace } from "../../../ui/art/placeModel";
import { fnv1a32 } from "../../../ui/art/seed";
import { RELAY_DARK_PALETTE } from "../palettes";
import { RELAY_EMPTY_COLOURS, renderEmpty } from "./renderEmpty";
import { identiconCells, renderAvatar } from "./renderAvatar";
import { RELAY_PLACE_COLOURS, renderPlace } from "./renderPlace";
import { renderThumb } from "./renderThumb";

const LOOK = "relay-dark" as const;
const SEEDS = Array.from({ length: 24 }, (_, index) => `space-${index}`);
const PLACES = SEEDS.flatMap((seed) => ([0, 1, 2, 3] as const).map((variant) => derivePlace({ kind: "generated", seed, variant })));

function elementCount(svg: string): number {
  return (svg.match(/<[a-zA-Z]/g) ?? []).length;
}

/** Every colour an SVG paints with (fills, strokes and gradient stops). */
function paints(svg: string): string[] {
  return [...svg.matchAll(/(?:fill|stroke|stop-color)="([^"]+)"/g)].map((match) => match[1]);
}

function isReference(paint: string): boolean {
  return paint === "none" || paint.startsWith("url(#");
}

describe("Relay place art", () => {
  it("is deterministic per place and differs between places", () => {
    const [first, second] = PLACES;
    expect(renderPlace(first, LOOK, { w: 1344, h: 860 })).toBe(renderPlace(derivePlace({ kind: "generated", seed: "space-0", variant: 0 }), LOOK, { w: 1344, h: 860 }));
    expect(renderPlace(first, LOOK, { w: 1344, h: 860 })).not.toBe(renderPlace(second, LOOK, { w: 1344, h: 860 }));
  });

  it("covers both poster kinds across the archetypes", () => {
    const kinds = new Set(PLACES.map((model) => (renderThumb(model, LOOK, 256).includes("stroke-opacity=\".07\"") ? "field" : "night")));
    expect(kinds).toEqual(new Set(["field", "night"]));
  });

  it("stays inside the element budget of 11.6 and draws no words", () => {
    for (const model of PLACES) {
      const svg = renderPlace(model, LOOK, { w: 1440, h: 900 });
      expect(elementCount(svg)).toBeLessThanOrEqual(1_200);
      expect(svg).not.toMatch(/<(?:text|tspan|foreignObject)\b/);
    }
  });

  it("paints only with the pack's poster colours", () => {
    for (const model of PLACES) {
      for (const paint of paints(renderThumb(model, LOOK, 256))) {
        if (!isReference(paint)) expect(RELAY_PLACE_COLOURS).toContain(paint);
      }
    }
  });

  it("sizes the root to the requested box and crops the poster to fill it", () => {
    const svg = renderThumb(PLACES[0], LOOK, 96);
    expect(svg).toMatch(/^<svg [^>]*width="96" height="96"/);
    expect(svg).toContain('preserveAspectRatio="xMidYMid slice"');
  });

  it("names its definitions after the place, so posters inlined together never collide", () => {
    const ids = (svg: string) => [...svg.matchAll(/ id="([^"]+)"/g)].map((match) => match[1]);
    const night = PLACES.filter((model) => ids(renderThumb(model, LOOK, 64)).length > 0);
    expect(night.length).toBeGreaterThan(1);
    const [a, b] = night.map((model) => ids(renderThumb(model, LOOK, 64)));
    for (const id of a) expect(b).not.toContain(id);
    for (const svg of night.map((model) => renderThumb(model, LOOK, 64))) {
      for (const [, ref] of svg.matchAll(/url\(#([^)]+)\)/g)) expect(ids(svg)).toContain(ref);
    }
  });

  it("draws the concept's Night Shift and Field Lab posters for the mockup world's places", () => {
    // The preview's Relay world seeds these two places (e2e/preview/fixtures/mockups.mjs).
    const nightShift = renderPlace(derivePlace({ kind: "generated", seed: "relay-nsh", variant: 1 }), LOOK, { w: 1600, h: 900 });
    expect(nightShift).toContain('stop-color="#2b1152"');
    expect(nightShift).toContain('fill="#c7b8ff"');
    expect(nightShift).toContain('fill="#ff2e7e"');
    expect(nightShift).toContain('fill="#ffe1ec"');
    const fieldLab = renderPlace(derivePlace({ kind: "generated", seed: "relay-flb", variant: 0 }), LOOK, { w: 1600, h: 900 });
    expect(fieldLab).toContain('fill="#1a1c17"');
    expect(fieldLab).toContain('stroke="#e7e2d2"');
    expect(fieldLab).toContain('stroke="#ff5a1f"');
  });
});

describe("Relay identicons", () => {
  it("mirrors a 3 x 5 pattern into the 7 x 7 grid with a margin", () => {
    for (const seed of SEEDS) {
      const cells = identiconCells(seed);
      const key = new Set(cells.map(([x, y]) => `${x},${y}`));
      for (const [x, y] of cells) {
        expect(x).toBeGreaterThanOrEqual(1);
        expect(x).toBeLessThanOrEqual(5);
        expect(y).toBeGreaterThanOrEqual(1);
        expect(y).toBeLessThanOrEqual(5);
        if (x !== 3) expect(key.has(`${6 - x},${y}`)).toBe(true);
      }
      expect(cells.length).toBeGreaterThanOrEqual(3);
    }
  });

  it("uses the person's colour on its tile, deterministically", () => {
    for (const seed of SEEDS) {
      const svg = renderAvatar(seed, "AB", LOOK, 64);
      const person = RELAY_DARK_PALETTE.people[fnv1a32(seed) % RELAY_DARK_PALETTE.people.length];
      expect(paints(svg)).toEqual([person.a, person.ink]);
      expect(svg).toBe(renderAvatar(seed, "CD", LOOK, 64));
      expect(svg).not.toMatch(/<text\b/);
    }
  });
});

describe("Relay empty-state art", () => {
  it("renders every kind at every size, in the pack's colours, without words", () => {
    for (const kind of EMPTY_ART_KINDS) {
      for (const size of ["inline", "panel", "page"] as const) {
        const svg = renderEmpty(kind, LOOK, size);
        expect(svg).not.toMatch(/<(?:text|tspan)\b/);
        expect(elementCount(svg)).toBeLessThanOrEqual(150);
        for (const paint of paints(svg)) {
          if (!isReference(paint)) expect(RELAY_EMPTY_COLOURS).toContain(paint);
        }
      }
    }
  });

  it("gives the kinds of one family different details", () => {
    const pictures = new Set(EMPTY_ART_KINDS.map((kind) => renderEmpty(kind, LOOK, "panel")));
    expect(pictures.size).toBeGreaterThanOrEqual(16);
  });
});
