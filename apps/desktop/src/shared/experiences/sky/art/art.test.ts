import { describe, expect, it } from "vitest";

import { colorOnTokenRatio, parseLookTokens } from "../../../theme/contrastPairs";
import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { derivePlace } from "../../../ui/art/placeModel";
import { SKY_PALETTES } from "../palettes";
import { renderAvatar } from "./renderAvatar";
import { renderEmpty } from "./renderEmpty";
import { SKY_MOODS, placeFraming, placeMood, placeVariation, renderPlace, sceneColours, type SkyMood } from "./renderPlace";
import { renderThumb } from "./renderThumb";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const LOOKS = ["sky-light", "sky-dark"] as const satisfies readonly LookId[];
const SEEDS = Array.from({ length: 24 }, (_, index) => `space-${index}-${(index * 7919).toString(36)}`);

/** Every element the SVG opens (its node count). */
function elements(svg: string): string[] {
  return [...svg.matchAll(/<([a-zA-Z][\w-]*)/g)].map((match) => match[1]);
}

/** A generated place of `mood`, drawn exactly as the mockup draws it or with `variation`'s bits. */
function placeOf(mood: SkyMood, variation: { mirrored: boolean; reseeded: boolean } = { mirrored: false, reseeded: false }) {
  for (let index = 0; index < 1_000; index += 1) {
    const model = derivePlace({ kind: "generated", seed: `probe-${index}`, variant: 0 });
    const own = placeVariation(model);
    if (placeMood(model) === mood && own.mirrored === variation.mirrored && own.reseeded === variation.reseeded) return model;
  }
  throw new Error(`no probe seed lands on ${mood}`);
}

/** Every literal colour the SVG paints with. */
function colours(svg: string): string[] {
  return [...svg.matchAll(/(?:fill|stroke|stop-color)="(#[0-9a-f]{3,6})"/gi)].map((match) => match[1].toLowerCase());
}

describe("Open Sky places", () => {
  it.each(LOOKS)("draws the same world for the same place in %s, and many worlds for many places", (look) => {
    const first = renderPlace(derivePlace({ kind: "generated", seed: SEEDS[0], variant: 0 }), look, { w: 1440, h: 900 });
    const again = renderPlace(derivePlace({ kind: "generated", seed: SEEDS[0], variant: 0 }), look, { w: 1440, h: 900 });
    expect(again).toBe(first);
    const worlds = new Set(
      SEEDS.map((seed) => renderPlace(derivePlace({ kind: "generated", seed, variant: 0 }), look, { w: 1440, h: 900 })),
    );
    expect(worlds.size).toBeGreaterThanOrEqual(8);
  });

  it("gives places every one of the mockup's moods", () => {
    const moods = new Set(SEEDS.map((seed) => placeMood(derivePlace({ kind: "generated", seed, variant: 0 }))));
    expect([...moods].sort()).toEqual([...SKY_MOODS].sort());
  });

  it("draws Night Owls, Aurora Lab and Harbor Makers as the mockup does", () => {
    const night = renderPlace(placeOf("night"), "sky-light", { w: 1440, h: 900 });
    expect(night).toContain('stop-color="#101a45"');
    expect(night).toContain('fill="#fff4d6" mask=');
    expect(night).toContain('fill="#ffd27a"');
    const aurora = renderPlace(placeOf("aurora"), "sky-light", { w: 1440, h: 900 });
    expect(aurora).toContain('stop-color="#0b2f3d"');
    expect(aurora).toContain("mix-blend-mode:screen");
    expect(aurora).toContain('fill="#ffcf73"');
    const golden = renderPlace(placeOf("golden"), "sky-light", { w: 1440, h: 900 });
    expect(golden).toContain('<circle cx="560" cy="470" r="44" fill="#fff4d2"/>');
    expect(golden).toContain('fill="url(#pier)"');
  });

  it("frames each window on the place's sky feature and mirrors it with the place", () => {
    expect(placeFraming(placeOf("night")).window).toEqual([0.73, 0.24, 5.5]);
    expect(placeFraming(placeOf("golden")).peek).toEqual([0.5, 0.5, 1.3]);
    const mirrored = placeFraming(placeOf("night", { mirrored: true, reseeded: false })).window;
    expect(mirrored[0]).toBeCloseTo(0.27);
    expect(renderPlace(placeOf("night", { mirrored: true, reseeded: false }), "sky-light", { w: 800, h: 450 })).toContain(
      'transform="matrix(-1 0 0 1 1600 0)"',
    );
  });

  it("turns golden hour and day to night in the dusk look, keeping night and the aurora", () => {
    const golden = placeOf("golden");
    expect(renderPlace(golden, "sky-dark", { w: 1440, h: 900 })).toContain('stop-color="#101a45"');
    expect(renderPlace(golden, "sky-dark", { w: 1440, h: 900 })).not.toContain('fill="#fff4d2"');
    const aurora = placeOf("aurora");
    expect(renderPlace(aurora, "sky-dark", { w: 1440, h: 900 })).toBe(renderPlace(aurora, "sky-light", { w: 1440, h: 900 }));
  });

  it.each(LOOKS)("keeps worlds under 1,200 elements and thumbnails under 400 in %s", (look) => {
    for (const seed of SEEDS) {
      for (const variant of [0, 1, 2, 3] as const) {
        const model = derivePlace({ kind: "generated", seed, variant });
        expect(elements(renderPlace(model, look, { w: 1440, h: 900 })).length).toBeLessThanOrEqual(1_200);
        expect(elements(renderThumb(model, look, 256)).length).toBeLessThanOrEqual(400);
      }
    }
  });

  it.each(LOOKS)("paints only with the look's art palette and draws no words in %s", (look) => {
    const palette = sceneColours(look);
    for (const seed of SEEDS.slice(0, 8)) {
      const model = derivePlace({ kind: "generated", seed, variant: 0 });
      for (const svg of [renderPlace(model, look, { w: 1440, h: 900 }), renderThumb(model, look, 256)]) {
        for (const colour of colours(svg)) expect(palette).toContain(colour);
        expect(elements(svg)).not.toContain("text");
      }
    }
  });
});

describe("Open Sky avatars", () => {
  it("colours a person by their account id, the same in every look", () => {
    const light = renderAvatar("account-1", "DA", "sky-light", 96);
    expect(renderAvatar("account-1", "DA", "sky-light", 96)).toBe(light);
    expect(renderAvatar("account-1", "DA", "sky-dark", 96)).toBe(light);
    const people = SKY_PALETTES["sky-light"].people;
    const used = new Set(SEEDS.map((seed) => people.findIndex((person) => renderAvatar(seed, "AB", "sky-light", 96).includes(person.a))));
    expect(used.size).toBeGreaterThan(6);
  });

  it("escapes the initials it sets", () => {
    expect(renderAvatar("x", "<&", "sky-light", 32)).toContain("&lt;&amp;");
  });
});

describe("Open Sky empty-state art", () => {
  it.each(LOOKS)("draws every kind within 300 elements and without words in %s", (look) => {
    for (const kind of EMPTY_ART_KINDS as readonly EmptyArtKind[]) {
      for (const size of ["inline", "panel", "page"] as const) {
        const svg = renderEmpty(kind, look, size);
        expect(elements(svg).length).toBeLessThanOrEqual(300);
        expect(elements(svg)).not.toContain("text");
        expect(renderEmpty(kind, look, size)).toBe(svg);
      }
    }
  });
});

describe("Open Sky palettes", () => {
  it.each(LOOKS)("keeps every Space accent at 4.5:1 on the reading surface in %s", (look) => {
    const url = new URL(`../../../../styles/tokens/looks/${look}.css`, import.meta.url);
    const tokens = parseLookTokens(readFileSync(url, "utf8"));
    for (const accent of SKY_PALETTES[look].spaceAccents) {
      expect(colorOnTokenRatio(accent, "surface-reading", tokens)).toBeGreaterThanOrEqual(4.5);
    }
  });
});
