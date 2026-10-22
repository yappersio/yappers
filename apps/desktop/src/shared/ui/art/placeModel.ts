// A place's identity beyond its picture (design-system 11.4): its cache key,
// the landmark a look's decorations draw for it (Pixel City's sprites) and
// its coordinates where known. Pure and deterministic. The landmark follows a
// weighted archetype drawn from the place's key, as the place library always
// picked it.
// No landmark is tied to a religion: a Space's place is a city, never a house
// of worship (owner, THEME2).

import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import { CATALOG_REVISION, catalogImage } from "./catalogModel";
import { pick, pickWeighted, subRandom } from "./seed";

export type Archetype = "harbor" | "old-city" | "highrise" | "hillside" | "fjord" | "desert" | "lakeside" | "plateau";

export const LANDMARK_KINDS = [
  "lattice-tower",
  "round-tower",
  "clock-tower",
  "lighthouse",
  "radio-mast",
  "suspension-bridge",
  "ferris-wheel",
  "observatory",
  "wind-turbines",
  "kiln",
] as const;
export type LandmarkKind = (typeof LANDMARK_KINDS)[number];

export const ARCHETYPE_WEIGHTS: Readonly<Record<Archetype, number>> = {
  harbor: 18,
  "old-city": 18,
  highrise: 16,
  hillside: 12,
  fjord: 10,
  desert: 8,
  lakeside: 10,
  plateau: 8,
};

/** The landmarks each archetype chooses from (design-system 11.5). */
export const ARCHETYPE_LANDMARKS: Readonly<Record<Archetype, readonly LandmarkKind[]>> = {
  highrise: ["lattice-tower", "radio-mast"],
  "old-city": ["round-tower", "clock-tower"],
  hillside: ["round-tower", "clock-tower", "observatory"],
  harbor: ["lighthouse", "suspension-bridge", "ferris-wheel"],
  fjord: ["lighthouse", "suspension-bridge", "wind-turbines"],
  plateau: ["radio-mast", "observatory", "wind-turbines"],
  lakeside: ["ferris-wheel", "suspension-bridge", "lighthouse"],
  desert: ["observatory", "kiln"],
};

/** Asset revision invalidates old resident/persistent derived pictures without changing the local choice id. */
export function placeKey(ref: PlaceRef): string {
  return `catalog:${ref.id}@${CATALOG_REVISION}`;
}

/** The archetype a place's key draws, weighted by `ARCHETYPE_WEIGHTS`. */
export function placeArchetype(ref: PlaceRef): Archetype {
  return pickWeighted(subRandom(placeKey(ref), "archetype"), ARCHETYPE_WEIGHTS);
}

/** The landmark a look's decorations draw for the place: one of its archetype's pool. */
export function placeLandmark(ref: PlaceRef): LandmarkKind {
  return pick(subRandom(placeKey(ref), "landmark"), ARCHETYPE_LANDMARKS[placeArchetype(ref)]);
}

/** Where the place is on the globe: known for Istanbul (Horizon's globe beacon), else null. */
export function placeCoordinates(ref: PlaceRef): { latitude: number; longitude: number } | null {
  return catalogImage(ref.id).name === "istanbul" ? { latitude: 41.0086, longitude: 28.9802 } : null;
}
