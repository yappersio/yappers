import { describe, expect, it } from "vitest";

import { colorOnTokenRatio, parseLookTokens } from "../../../theme/contrastPairs";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { derivePlace } from "../../../ui/art/placeModel";
import { fnv1a32 } from "../../../ui/art/seed";
import { HORIZON_ACCENTS, HORIZON_PEOPLE, personPalette } from "../palettes";
import { renderAvatar } from "./renderAvatar";
import { renderEmpty } from "./renderEmpty";
import { HORIZON_MOODS, placeMood, renderPlace, renderScene } from "./renderPlace";
import { renderThumb } from "./renderThumb";

const seeds = Array.from({ length: 40 }, (_, index) => `space-${index}`);

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

/** Elements in an SVG string (every opening tag). */
function elements(svg: string): number {
  return (svg.match(/<[a-zA-Z]/g) ?? []).length;
}

describe("Horizon art (design-system 11.6 to 11.8)", () => {
  it("draws the same world for the same place, and different worlds for different places", () => {
    const model = derivePlace({ kind: "generated", seed: "space-3", variant: 0 });
    const again = derivePlace({ kind: "generated", seed: "space-3", variant: 0 });
    const size = { w: 1440, h: 900 };
    expect(renderPlace(model, "horizon-dark", size)).toBe(renderPlace(again, "horizon-dark", size));
    const other = derivePlace({ kind: "generated", seed: "space-4", variant: 0 });
    expect(renderPlace(other, "horizon-dark", size)).not.toBe(renderPlace(model, "horizon-dark", size));
  });

  it("gives every mood to some place, from the place's own seed", () => {
    const moods = new Set<string>();
    for (let index = 0; index < 400; index += 1) {
      const model = derivePlace({ kind: "generated", seed: `mood-${index}`, variant: 0 });
      moods.add(placeMood(model));
    }
    expect([...moods].sort()).toEqual([...HORIZON_MOODS].sort());
  });

  it("keeps worlds within 1,200 elements and lenses within 1,200 at any size", () => {
    for (const seed of seeds) {
      for (const variant of [0, 1, 2, 3] as const) {
        const model = derivePlace({ kind: "generated", seed, variant });
        expect(elements(renderPlace(model, "horizon-dark", { w: 1920, h: 1080 }))).toBeLessThanOrEqual(1_200);
        expect(elements(renderThumb(model, "horizon-dark", 64))).toBeLessThanOrEqual(1_200);
      }
    }
  });

  it("frames a region of the world by its view box and sizes a lens to its box", () => {
    const model = derivePlace({ kind: "generated", seed: "space-1", variant: 1 });
    const scene = renderScene(model, "horizon-dark", { width: 1440, height: 900 }, { top: -96, h: 1060 });
    // At the mockup's size the scene box is the window's: the region starts 96 px above it.
    expect(scene).toContain('viewBox="400 210 1440 1060"');
    expect(renderThumb(model, "horizon-dark", 58)).toMatch(/width="58" height="58"/);
  });

  it("draws no words into worlds, lenses or empty states", () => {
    const model = derivePlace({ kind: "generated", seed: "space-1", variant: 0 });
    expect(renderPlace(model, "horizon-dark", { w: 1440, h: 900 })).not.toMatch(/<text/);
    expect(renderThumb(model, "horizon-dark", 58)).not.toMatch(/<text/);
    for (const kind of EMPTY_ART_KINDS) {
      for (const size of ["inline", "panel", "page"] as const) {
        const svg = renderEmpty(kind, "horizon-dark", size);
        expect(svg).not.toMatch(/<text/);
        expect(elements(svg)).toBeLessThanOrEqual(300);
      }
    }
  });

  it("sizes empty-state art to its box", () => {
    expect(renderEmpty("no-spaces", "horizon-dark", "inline")).toMatch(/width="48" height="48"/);
    expect(renderEmpty("error", "horizon-dark", "page")).toMatch(/width="200" height="200"/);
  });

  it("paints avatars from the person gradients with the initials only", () => {
    for (const seed of seeds) {
      const svg = renderAvatar(seed, "AD", "horizon-dark", 36);
      const person = personPalette(fnv1a32(seed));
      expect(HORIZON_PEOPLE).toContain(person);
      expect(svg).toContain(`stop-color="${person.a}"`);
      expect(svg).toContain(`stop-color="${person.b}"`);
      expect(svg.match(/<text/g)).toHaveLength(1);
      expect(svg).toContain(">AD</text>");
    }
    expect(renderAvatar("x", "<&>", "horizon-dark", 24)).toContain("&lt;&amp;&gt;");
  });

  it("keeps every Space accent readable as text on the smoked glass's solid twin (7.8)", () => {
    const url = new URL("../../../../styles/tokens/looks/horizon-dark.css", import.meta.url);
    const tokens = parseLookTokens(readFileSync(url, "utf8"));
    for (const accent of HORIZON_ACCENTS) {
      expect(colorOnTokenRatio(accent, "surface-reading-solid", tokens)).toBeGreaterThanOrEqual(4.5);
    }
  });
});
