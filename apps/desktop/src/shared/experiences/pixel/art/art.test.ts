import { describe, expect, it } from "vitest";

import { PIXEL_BUILDINGS } from "./buildings";
import { EMPTY_ART_KINDS } from "../../../ui/art/emptyArtKinds";
import { placeLandmark } from "../../../ui/art/placeModel";
import { SPRITE_SKIN, TILE_COLOURS } from "../palettes";
import { barArtGrid, horizonY } from "../decor/skyline";
import { spriteSize } from "./pixelArt";
import { renderEmpty } from "./renderEmpty";
import { avatarSprite, renderAvatar } from "./renderAvatar";
import { AVATAR_ROWS, CLOUD_ROWS, CRANE, DOOR, HOME_DOME, LANDMARK_SPRITES, SCAFFOLD, landmarkSprite } from "./sprites";
import type { LandmarkSprite } from "./sprites";

function elementCount(svg: string): number {
  return (svg.match(/<[a-zA-Z]/g) ?? []).length;
}

function rectangular(rows: readonly string[]): boolean {
  return rows.every((row) => row.length === rows[0].length);
}

describe("Pixel City sprites", () => {
  it("draws every landmark kind, and every sprite is a rectangle whose cells all have colours", () => {
    const sprites: LandmarkSprite[] = [...Object.values(PIXEL_BUILDINGS), HOME_DOME, CRANE,
      DOOR, SCAFFOLD];
    for (const sprite of sprites) {
      expect(rectangular(sprite.rows)).toBe(true);
      const size = spriteSize(sprite);
      expect(size.w).toBeLessThanOrEqual(26);
      expect(size.h).toBeLessThanOrEqual(26);
      for (const row of sprite.rows) for (const char of row) if (char !== ".") {
        const colour = sprite.palette[char];
        expect(colour).toBeDefined();
        expect(colour).toMatch(/^(#[0-9a-f]{6}|blink|twinkle)$/i);
        if (colour === "blink" || colour === "twinkle") {
          expect(sprite.lit?.[char]).toMatch(/^#[0-9a-f]{6}$/i);
        }
      }
    }
    for (const rows of [...Object.values(AVATAR_ROWS), ...Object.values(CLOUD_ROWS)]) expect(rectangular(rows)).toBe(true);
  });

  it("draws the sprite of the landmark each catalog place's key picks", () => {
    for (const id of ["pixel-istanbul", "pixel-copenhagen"] as const) {
      const place = { kind: "catalog", id } as const;
      expect(landmarkSprite(place)).toBe(LANDMARK_SPRITES[placeLandmark(place)]);
    }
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

describe("Pixel City empty art", () => {
  it("keeps empty art small and wordless", () => {
    for (const kind of EMPTY_ART_KINDS) {
      for (const look of ["pixel-light", "pixel-dark"] as const) {
        const svg = renderEmpty(kind, look, "page");
        expect(elementCount(svg)).toBeLessThanOrEqual(300);
        expect(svg).not.toMatch(/<text/);
      }
    }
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
