// Pixel City's buildings on the Space bar (owner 2026-10-03): every Space stands as one
// building on the skyline. The library is the landmark sprites plus four more city buildings in
// the same art (secular, like the landmark library). A Space's building is the person's choice
// on this device (`buildingChoices.ts`), else an automatic one: the landmark of an artwork
// place (Tokyo's lattice tower, Istanbul's Galata), else one spread over the whole library by
// the Space's id, stepped on so neighbours on the bar rarely repeat.

import { derivePlace } from "../../../ui/art/placeModel";
import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { BLINK, LANDMARK_SPRITES, LIT, landmarkSprite, type LandmarkSprite } from "./sprites";

const WATER_TOWER: LandmarkSprite = {
  palette: { T: "#7fa7c4", t: "#4e7591", W: "#f7f2e4", A: "#56697a", a: "#8e9aa5", R: "#c8442b" },
  rows: [
    "....R....", "...tTt...", "..tTTTt..", ".tTTTTTt.", ".tWWWWWt.", ".tTTTTTt.", ".tTTTTTt.", "..aaaaa..", "..A...A..",
    "..AaaaA..", "..A...A..", ".aA...Aa.", ".A.a.a.A.", ".A..a..A.", ".A.a.a.A.", "aA.....Aa", "A.......A",
  ],
};

const SKYSCRAPER: LandmarkSprite = {
  palette: { G: "#5c8fb8", g: "#3b6a91", Y: "#ffd66e", k: "#1b2530", R: BLINK },
  lit: { R: LIT.blink },
  rows: [
    "....R....", "....k....", "....k....", "...kkk...", "..gGGGg..", "..gYGYg..", "..gGGGg..", "..gGYGg..", ".gGGGGGg.",
    ".gYGGYGg.", ".gGGGGGg.", ".gGYGGYg.", ".gGGGGGg.", ".gYGYGGg.", ".gGGGGGg.", ".gGGYGYg.", ".gGGGGGg.", ".gYGGGYg.",
    ".gGGGGGg.", "ggGGkGGgg", "ggGGkGGgg",
  ],
};

const WINDMILL: LandmarkSprite = {
  palette: { W: "#f7f2e4", w: "#cfc6b2", B: "#bf5f3f", b: "#8e3f2a", S: "#e6ddc6", k: "#1b2530" },
  rows: [
    "S.........S", ".S.......S.", "..S.....S..", "...S...S...", "....SkS....", "....kbk....", "...SbBbS...", "..S.bBb.S..",
    ".S..wWw..S.", "S...wWw...S", "...wWWWw...", "...wWkWw...", "..wWWWWWw..", "..wWWWWWw..", ".wWWWkWWWw.", "wwwwwwwwwww",
  ],
};

const TV_TOWER: LandmarkSprite = {
  palette: { A: "#8e9aa5", a: "#56697a", S: "#cfd6dc", R: BLINK, Y: "#ffd66e", k: "#1b2530" },
  lit: { R: LIT.blink },
  rows: [
    "....R....", "....A....", "....A....", "....a....", "....A....", "...aSa...", "..SSSSS..", ".SkYkYkS.", "..SSSSS..",
    "...aSa...", "....A....", "....a....", "....A....", "....A....", "....a....", "...aAa...", "...AaA...", "..aAAAa..",
    ".aAAAAAa.",
  ],
};

/** Every building of the bar, by id: the landmark library, then the city's own four. */
export const PIXEL_BUILDINGS = {
  ...LANDMARK_SPRITES,
  "water-tower": WATER_TOWER,
  skyscraper: SKYSCRAPER,
  windmill: WINDMILL,
  "tv-tower": TV_TOWER,
} as const satisfies Readonly<Record<string, LandmarkSprite>>;
export type PixelBuildingId = keyof typeof PIXEL_BUILDINGS;
export const PIXEL_BUILDING_IDS = Object.keys(PIXEL_BUILDINGS) as PixelBuildingId[];

export function isPixelBuildingId(value: unknown): value is PixelBuildingId {
  return typeof value === "string" && Object.hasOwn(PIXEL_BUILDINGS, value);
}

/** A stable hash of a Space id (FNV-1a), for spreading the automatic buildings. */
function hashOf(text: string): number {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash;
}

/** The sprite an artwork place keeps (its own landmark); `null` for a generated place. */
function artworkSprite(model: ReturnType<typeof derivePlace>): LandmarkSprite | null {
  return model.artwork === null ? null : landmarkSprite(model);
}

export interface BarSpace {
  spaceId: string;
  place: PlaceRef;
}

/** What one Space stands as: a library building, or its artwork place's own landmark. */
export type BarBuilding = { kind: "building"; id: PixelBuildingId } | { kind: "artwork"; sprite: LandmarkSprite };

/**
 * The buildings of the bar's Spaces, in bar order: the person's choice, else the automatic
 * one. Automatic buildings avoid the two buildings before them, so neighbours rarely repeat.
 */
export function assignBuildings(
  spaces: readonly BarSpace[],
  chosen: Readonly<Record<string, PixelBuildingId>>,
): Map<string, BarBuilding> {
  const result = new Map<string, BarBuilding>();
  const recent: (PixelBuildingId | null)[] = [];
  for (const space of spaces) {
    const own = chosen[space.spaceId];
    if (own !== undefined) {
      result.set(space.spaceId, { kind: "building", id: own });
      recent.push(own);
      continue;
    }
    const artwork = artworkSprite(derivePlace(space.place));
    if (artwork !== null) {
      result.set(space.spaceId, { kind: "artwork", sprite: artwork });
      recent.push(null);
      continue;
    }
    const avoid = new Set(recent.slice(-2));
    let index = hashOf(space.spaceId) % PIXEL_BUILDING_IDS.length;
    for (let step = 0; step < PIXEL_BUILDING_IDS.length && avoid.has(PIXEL_BUILDING_IDS[index]); step += 1) {
      index = (index + 1) % PIXEL_BUILDING_IDS.length;
    }
    const id = PIXEL_BUILDING_IDS[index];
    result.set(space.spaceId, { kind: "building", id });
    recent.push(id);
  }
  return result;
}

export function buildingSprite(building: BarBuilding): LandmarkSprite {
  return building.kind === "artwork" ? building.sprite : PIXEL_BUILDINGS[building.id];
}
