import { BLINK, LANDMARK_SPRITES, LIT, type LandmarkSprite } from "./sprites";
import type { PixelBuildingId } from "../buildingCatalog";
import type { BarBuilding } from "../buildingAssignment";
import { CITY_LANDMARKS } from "./cityLandmarks";

export { assignBuildings, type BarBuilding } from "../buildingAssignment";
export { PIXEL_BUILDING_IDS, isPixelBuildingId, type PixelBuildingId } from "../buildingCatalog";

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

/** The full skyline library (secular, like the landmark library), used by pickers and peeks. */
export const PIXEL_BUILDINGS = {
  ...LANDMARK_SPRITES,
  "water-tower": WATER_TOWER,
  skyscraper: SKYSCRAPER,
  windmill: WINDMILL,
  "tv-tower": TV_TOWER,
  ...CITY_LANDMARKS,
} as const satisfies Readonly<Record<PixelBuildingId, LandmarkSprite>>;

export function buildingSprite(building: BarBuilding): LandmarkSprite {
  return PIXEL_BUILDINGS[building.id];
}
