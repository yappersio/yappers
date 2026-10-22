import { describe, expect, it } from "vitest";

import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { fnv1a32 } from "../../../ui/art/seed";
import { RELAY_DARK_PALETTE } from "../palettes";
import { RELAY_EMPTY_COLOURS, renderEmpty } from "./renderEmpty";
import { identiconCells, renderAvatar } from "./renderAvatar";

const LOOK = "relay-dark" as const;
const SEEDS = Array.from({ length: 24 }, (_, index) => `space-${index}`);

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
