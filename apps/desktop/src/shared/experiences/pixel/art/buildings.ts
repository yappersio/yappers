import { BLINK, LANDMARK_SPRITES, LIT, type LandmarkSprite } from "./sprites";
import type { PixelBuildingId } from "../buildingCatalog";
import type { BarBuilding } from "../buildingAssignment";
import { CITY_LANDMARKS } from "./cityLandmarks";

export { assignBuildings, type BarBuilding } from "../buildingAssignment";
export { PIXEL_BUILDING_IDS, isPixelBuildingId, type PixelBuildingId } from "../buildingCatalog";

const WATER_TOWER: LandmarkSprite = {
  palette: { A: "#8e9aa5", D: "#3b6a91", G: "#5c8fb8", H: "#fffdf4", J: "#3f5a6d", L: "#8fc3ea", W: "#f7f2e4", Z: BLINK, a: "#56697a", k: "#1b2530", w: "#cfc6b2" },
  lit: { Z: LIT.blink },
  rows: [
    "....Z....", "...kak...", "..kLGDk..",
    ".kLGGGDk.", "kLGGGGDDk", "kHWWWWWwk",
    "kLGGGGDDk", "kLGGGGDDk", "kDDDDDDDk",
    ".kkkkkkk.", "..A.a.a..", "..J.a.J..",
    "..AJJJa..", ".AJJaJJa.", ".AAAAAAA.",
    ".A..a..a.", ".k..k..k.",
  ],
};

const SKYSCRAPER: LandmarkSprite = {
  palette: { A: "#8e9aa5", D: "#3b6a91", G: "#5c8fb8", I: "#cfd6dc", L: "#8fc3ea", U: "#ffd66e", Z: BLINK, a: "#56697a", k: "#1b2530" },
  lit: { Z: LIT.blink },
  rows: [
    "...kZk...", "...kak...", "...kak...",
    "..kIAak..", ".kLGGGDk.", ".kLUGkDk.",
    ".kLGGGDk.", "kLLGGGDDk", "kLUGkGUDk",
    "kLGGGGGDk", "kLkGUGkDk", "kLGGGGGDk",
    "kLUGkGUDk", "kLGGGGGDk", "kLkGUGkDk",
    "kLGGGGGDk", "kLUGkGUDk", "kLGGGGGDk",
    "kLGGkGGDk", "kLGGkGGDk", ".kkk.kkk.",
  ],
};

const WINDMILL: LandmarkSprite = {
  palette: { F: "#e08a66", H: "#fffdf4", J: "#3f5a6d", T: "#c0603f", W: "#f7f2e4", k: "#1b2530", t: "#8e3f2a", w: "#cfc6b2" },
  rows: [
    ".tH......t.", "..tH....tH.", "...tHkktH..",
    "...ktTtH...", "...kFJtk...", "...Wtkt....",
    "..WtHWWt...", ".WtkHWwWt..", ".tkHWWWwWt.",
    "..kHWkWwk..", "..kHWWWwk..", ".kHWWWWWwk.",
    ".kHWWkWWwk.", ".kHWWkWWwk.", "kHHWWWWWwwk",
    ".kkkkkkkkk.",
  ],
};

const TV_TOWER: LandmarkSprite = {
  palette: { A: "#8e9aa5", I: "#cfd6dc", J: "#3f5a6d", U: "#ffd66e", Z: BLINK, a: "#56697a", k: "#1b2530" },
  lit: { Z: LIT.blink },
  rows: [
    "....Z....", "....I....", "....A....",
    "...kak...", "..kIAak..", ".kIAAAak.",
    "kIAAAAAak", ".kUkUkUk.", "kaaaaaaak",
    ".kaJJJak.", "..kkakk..", "...IAa...",
    "...IAa...", "...IAa...", "...IAa...",
    "..kIAak..", ".kIAAAak.", "kIAAAAAak",
    ".kkkkkkk.",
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
