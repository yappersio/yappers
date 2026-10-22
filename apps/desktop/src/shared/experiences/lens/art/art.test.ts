import { describe, expect, it } from "vitest";

import { colorOnTokenRatio, parseLookTokens } from "../../../theme/contrastPairs";
import type { LookId } from "../../../theme/experiences";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { fnv1a32 } from "../../../ui/art/seed";
import { LENS_PALETTES, LENS_PERSON_SKIES } from "../palettes";
import { LENS_EMPTY_COLOURS, renderEmpty } from "./renderEmpty";
import { personScene, renderAvatar } from "./renderAvatar";
import { PERSON_SCENES, frameBox } from "./scenes";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const LOOKS = ["lens-light", "lens-dark"] as const satisfies readonly LookId[];

function elementCount(svg: string): number {
  return (svg.match(/<[a-zA-Z]/g) ?? []).length;
}

/** Every literal colour an SVG paints with. */
function paints(svg: string): string[] {
  return [...svg.matchAll(/(?:fill|stroke|stop-color)="([^"]+)"/g)].map((match) => match[1]);
}

describe("Aperture framing", () => {
  it("frames a picture in a box like the mockup's frame(): focal point centred, the box always covered", () => {
    const box = frameBox(16 / 9, 30, 30, 102, [0.3, 0.56]);
    expect(box.W).toBe(102);
    expect(box.x).toBeCloseTo(15 - 0.3 * 102, 6);
    // A focal point at the edge clamps, so the picture still covers the box.
    const edge = frameBox(16 / 9, 30, 30, 102, [0, 0]);
    expect(edge.x).toBe(0);
    expect(edge.y).toBe(0);
    const small = frameBox(16 / 9, 200, 48, 50, [0.5, 0.5]);
    expect(small.W).toBe(200);
  });
});

describe("Aperture person scenes", () => {
  it("gives every account the scene its hash names, the same index as its colours", () => {
    for (let index = 0; index < 40; index += 1) {
      const seed = `account-${index}`;
      const scene = PERSON_SCENES[fnv1a32(seed) % PERSON_SCENES.length];
      expect(personScene(seed)).toBe(fnv1a32(seed) % PERSON_SCENES.length);
      expect(renderAvatar(seed, "AB", "lens-light", 64)).toContain(scene.body);
      expect(renderAvatar(seed, "AB", "lens-light", 64)).toBe(renderAvatar(seed, "CD", "lens-dark", 64));
    }
  });

  it("keeps the palette's person colours equal to each scene's sky", () => {
    expect(LENS_PERSON_SKIES).toHaveLength(PERSON_SCENES.length);
    PERSON_SCENES.forEach((scene, index) => {
      const [top, bottom] = LENS_PERSON_SKIES[index];
      const stops = paints(scene.body.slice(0, scene.body.indexOf("</linearGradient>")));
      expect(stops[0]).toBe(top);
      expect(stops[stops.length - 1]).toBe(bottom);
    });
  });

  it("draws no words", () => {
    for (const scene of PERSON_SCENES) expect(scene.body).not.toMatch(/<(?:text|tspan)\b/);
  });
});

describe("Aperture empty-state art", () => {
  it("renders every kind at every size, in the pack's colours, without words", () => {
    for (const kind of EMPTY_ART_KINDS) {
      for (const size of ["inline", "panel", "page"] as const) {
        const svg = renderEmpty(kind, "lens-light", size);
        expect(svg).not.toMatch(/<(?:text|tspan)\b/);
        expect(elementCount(svg)).toBeLessThanOrEqual(150);
        for (const paint of paints(svg)) {
          if (paint !== "none" && !paint.startsWith("url(#")) expect(LENS_EMPTY_COLOURS).toContain(paint);
        }
      }
    }
  });

  it("gives the kinds of one family different details", () => {
    expect(new Set(EMPTY_ART_KINDS.map((kind) => renderEmpty(kind, "lens-light", "panel"))).size).toBeGreaterThanOrEqual(15);
  });
});

describe("Aperture palettes", () => {
  it.each(LOOKS)("keeps every Space accent at 4.5:1 on the reading surface in %s", (look) => {
    const url = new URL(`../../../../styles/tokens/looks/${look}.css`, import.meta.url);
    const tokens = parseLookTokens(readFileSync(url, "utf8"));
    for (const accent of LENS_PALETTES[look].spaceAccents) {
      expect(colorOnTokenRatio(accent, "surface-reading", tokens)).toBeGreaterThanOrEqual(4.5);
    }
  });
});
