import { describe, expect, it } from "vitest";

import { colorOnTokenRatio, parseLookTokens } from "../../../theme/contrastPairs";
import type { LookId } from "../../../theme/experiences";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { derivePlace, placeKey } from "../../../ui/art/placeModel";
import { fnv1a32 } from "../../../ui/art/seed";
import { LENS_PALETTES, LENS_PERSON_SKIES } from "../palettes";
import { LENS_EMPTY_COLOURS, renderEmpty } from "./renderEmpty";
import { personScene, renderAvatar } from "./renderAvatar";
import { lensSceneOf, placeFramings, renderPlace, sceneSvg } from "./renderPlace";
import { renderThumb } from "./renderThumb";
import { CATALOG_FRAMINGS, PERSON_SCENES, SCENE_FRAMINGS, frameBox, mirrorFramings } from "./scenes";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const LOOKS = ["lens-light", "lens-dark"] as const satisfies readonly LookId[];
const PLACES = Array.from({ length: 30 }, (_, index) => derivePlace({ kind: "generated", seed: `space-${index}`, variant: 0 }));

function elementCount(svg: string): number {
  return (svg.match(/<[a-zA-Z]/g) ?? []).length;
}

/** Every literal colour an SVG paints with. */
function paints(svg: string): string[] {
  return [...svg.matchAll(/(?:fill|stroke|stop-color)="([^"]+)"/g)].map((match) => match[1]);
}

describe("Aperture place scenes", () => {
  it("is deterministic per place and draws the mockup's three scenes across places", () => {
    const [first] = PLACES;
    expect(renderPlace(first, "lens-light", { w: 1440, h: 900 })).toBe(
      renderPlace(derivePlace({ kind: "generated", seed: "space-0", variant: 0 }), "lens-light", { w: 1440, h: 900 }),
    );
    expect(new Set(PLACES.map((model) => lensSceneOf(model.key).kind))).toEqual(new Set(["fjord", "night", "kiln"]));
    expect(new Set(PLACES.map((model) => lensSceneOf(model.key).mirrored))).toEqual(new Set([true, false]));
  });

  it("draws each scene in the mockup's colours", () => {
    const of = (kind: "fjord" | "night" | "kiln") => PLACES.find((model) => lensSceneOf(model.key).kind === kind)!;
    expect(renderPlace(of("fjord"), "lens-light", { w: 1600, h: 900 })).toContain('stop-color="#4C85D6"');
    expect(renderPlace(of("night"), "lens-light", { w: 1600, h: 900 })).toContain('fill="#F6ECCB"');
    expect(renderPlace(of("kiln"), "lens-light", { w: 1600, h: 900 })).toContain('fill="#7A3E2A"');
  });

  it("stays inside the element budget of 11.6, draws no words and names its definitions after the place", () => {
    for (const model of PLACES) {
      const svg = renderPlace(model, "lens-light", { w: 1440, h: 900 });
      expect(elementCount(svg)).toBeLessThanOrEqual(1_200);
      expect(svg).not.toMatch(/<(?:text|tspan|foreignObject)\b/);
      const ids = [...svg.matchAll(/ id="([^"]+)"/g)].map((match) => match[1]);
      for (const id of ids) expect(id.startsWith(lensSceneOf(model.key).id)).toBe(true);
      for (const [, ref] of svg.matchAll(/url\(#([^)]+)\)/g)) expect(ids).toContain(ref);
    }
  });

  it("crops a region exactly when asked, and fills the box otherwise", () => {
    const key = PLACES[0].key;
    expect(sceneSvg(key, { w: 30, h: 30 }, { x: 100, y: 50, w: 200, h: 200 })).toMatch(
      /^<svg [^>]*width="30" height="30" viewBox="100\.0 50\.0 200\.0 200\.0" preserveAspectRatio="none"/,
    );
    expect(renderThumb(PLACES[0], "lens-light", 96)).toMatch(/^<svg [^>]*width="96" height="96"/);
  });

  it("frames each place as the mockup frames it: artworks by id, scenes by kind, mirrored with them", () => {
    expect(placeFramings({ kind: "catalog", id: "city-copenhagen" })).toEqual(CATALOG_FRAMINGS);
    for (const model of PLACES.slice(0, 8)) {
      const ref = { kind: "generated" as const, seed: model.key.split(":")[1], variant: 0 as const };
      const scene = lensSceneOf(placeKey(ref));
      const expected = scene.mirrored ? mirrorFramings(SCENE_FRAMINGS[scene.kind]) : SCENE_FRAMINGS[scene.kind];
      expect(placeFramings(ref)).toEqual(expected);
    }
  });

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
