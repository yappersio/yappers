import { describe, expect, it } from "vitest";

import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { LANDMARK_KINDS } from "../../../ui/art/landmarks";
import { derivePlace } from "../../../ui/art/placeModel";
import { SPRITE_SKIN, TILE_COLOURS } from "../palettes";
import { barArtGrid, horizonY } from "../decor/skyline";
import { gridPixels, spriteSize, type Sprite } from "./pixelArt";
import { renderEmpty } from "./renderEmpty";
import { avatarSprite, renderAvatar } from "./renderAvatar";
import { renderPlace, sceneGrid } from "./renderPlace";
import { renderThumb } from "./renderThumb";
import { AVATAR_ROWS, CLOUD_ROWS, CRANE, DOOR, HOME_DOME, LANDMARK_SPRITES, SCAFFOLD, landmarkSprite } from "./sprites";

const SEEDS = Array.from({ length: 16 }, (_, index) => `space-${index}`);
const PLACES = SEEDS.flatMap((seed) => ([0, 1, 2, 3] as const).map((variant) => derivePlace({ kind: "generated", seed, variant })));

function elementCount(svg: string): number {
  return (svg.match(/<[a-zA-Z]/g) ?? []).length;
}

function rectangular(rows: readonly string[]): boolean {
  return rows.every((row) => row.length === rows[0].length);
}

describe("Pixel City sprites", () => {
  it("draws every landmark kind, and every sprite is a rectangle whose cells all have colours", () => {
    const sprites: Sprite[] = [...LANDMARK_KINDS.map((kind) => LANDMARK_SPRITES[kind]), HOME_DOME, CRANE, DOOR, SCAFFOLD];
    for (const sprite of sprites) {
      expect(rectangular(sprite.rows)).toBe(true);
      const size = spriteSize(sprite);
      expect(size.w).toBeLessThanOrEqual(26);
      expect(size.h).toBeLessThanOrEqual(26);
      for (const row of sprite.rows) for (const char of row) if (char !== ".") expect(sprite.palette[char]).toBeDefined();
    }
    for (const rows of [...Object.values(AVATAR_ROWS), ...Object.values(CLOUD_ROWS)]) expect(rectangular(rows)).toBe(true);
  });

  it("does not reuse retired-image landmarks for catalog images", () => {
    const istanbul=derivePlace({ kind:"catalog",id:"city-istanbul" });expect(landmarkSprite(istanbul)).toBe(LANDMARK_SPRITES[istanbul.landmark.kind]);
    const copenhagen=derivePlace({ kind:"catalog",id:"city-copenhagen" });expect(landmarkSprite(copenhagen)).toBe(LANDMARK_SPRITES[copenhagen.landmark.kind]);
  });
});

describe("Pixel City avatars (owner decision D18)", () => {
  const seeds = Array.from({ length: 200 }, (_, index) => `account-${index}`);

  it("gives every sprite of a look the one skin tone, whatever the seed", () => {
    for (const look of ["pixel-light", "pixel-dark"] as const) {
      for (const seed of seeds) {
        const { palette } = avatarSprite(seed, look);
        expect(palette.S).toBe(SPRITE_SKIN[look].skin);
        expect(palette.s).toBe(SPRITE_SKIN[look].shade);
      }
    }
  });

  it("varies by the non-identity traits: hair, top and tile", () => {
    const sprites = seeds.map((seed) => avatarSprite(seed, "pixel-light"));
    expect(new Set(sprites.map((sprite) => sprite.palette.H)).size).toBeGreaterThan(3);
    expect(new Set(sprites.map((sprite) => sprite.palette.T)).size).toBeGreaterThan(5);
    expect(new Set(sprites.map((sprite) => sprite.palette["."])).size).toBe(TILE_COLOURS["pixel-light"].length);
    expect(new Set(sprites.map((sprite) => sprite.rows.join("/"))).size).toBeGreaterThan(20);
  });

  it("is deterministic, 12 x 12 cells, notched, and draws no initials", () => {
    const svg = renderAvatar("account-1", "AB", "pixel-light", 36);
    expect(renderAvatar("account-1", "AB", "pixel-light", 36)).toBe(svg);
    expect(svg).toContain('viewBox="0 0 12 12"');
    expect(svg).toContain('width="36"');
    expect(svg).toContain('shape-rendering="crispEdges"');
    expect(svg).toContain("M1 0H11V1H12V11H11V12H1V11H0V1H1Z");
    expect(svg).not.toMatch(/<text\b/);
  });
});

describe("Pixel City places", () => {
  it("is deterministic per place and differs between places", () => {
    const [first, second] = PLACES;
    const again = derivePlace({ kind: "generated", seed: "space-0", variant: 0 });
    expect(renderPlace(first, "pixel-light", { w: 1440, h: 816 })).toBe(renderPlace(again, "pixel-light", { w: 1440, h: 816 }));
    expect(renderPlace(first, "pixel-light", { w: 1440, h: 816 })).not.toBe(renderPlace(second, "pixel-light", { w: 1440, h: 816 }));
  });

  it("draws one cell per 24 px of the area (60 x 34 for the 1440 x 816 stage), every cell painted", () => {
    for (const model of PLACES) {
      const grid = sceneGrid(model, "pixel-light", 60, 34);
      expect(grid.cells.every((cell) => cell !== null)).toBe(true);
      expect(renderPlace(model, "pixel-light", { w: 1440, h: 816 })).toContain('viewBox="0 0 60 34"');
    }
  });

  it("draws the night city under a night sky", () => {
    const model = PLACES[0];
    const day = sceneGrid(model, "pixel-light", 60, 34);
    const night = sceneGrid(model, "pixel-dark", 60, 34);
    expect(night.get(0, 0)).not.toBe(day.get(0, 0));
    expect(["#0c1a33", "#1b1036"]).toContain(night.get(0, 0));
  });

  it("keeps thumbnails and empty art small and wordless", () => {
    for (const model of PLACES.slice(0, 8)) {
      const svg = renderThumb(model, "pixel-light", 256);
      expect(elementCount(svg)).toBeLessThanOrEqual(1_200);
      expect(svg).not.toMatch(/<text\b/);
    }
    for (const kind of EMPTY_ART_KINDS) {
      for (const look of ["pixel-light", "pixel-dark"] as const) {
        const svg = renderEmpty(kind, look, "page");
        expect(elementCount(svg)).toBeLessThanOrEqual(300);
        expect(svg).not.toMatch(/<text\b/);
      }
    }
  });

  it("writes a grid's cells as opaque RGBA bytes", () => {
    const grid = sceneGrid(PLACES[0], "pixel-light", 4, 4);
    const bytes = gridPixels(grid);
    expect(bytes.length).toBe(4 * 4 * 4);
    expect(bytes[3]).toBe(255);
  });
});

describe("the skyline bar", () => {
  it("curves the horizon from 60 px at the centre to 64 px at the edges (the fisheye)", () => {
    expect(horizonY(720, 1440)).toBe(60);
    expect(horizonY(44, 1440)).toBe(64);
    expect(horizonY(316, 1440)).toBe(62);
    expect(horizonY(412, 1440)).toBe(60);
  });

  it("draws its cities in 2 px cells over the lower 44 px, one per device-pixel unit", () => {
    const grid = barArtGrid(1440, 2, "pixel-light");
    expect(grid.w).toBe(720);
    expect(grid.h).toBe(22);
    expect(grid.get(0, 21)).not.toBeNull();
    const scaled = barArtGrid(1440, 2.4, "pixel-light");
    expect(scaled.w).toBe(600);
  });
});
