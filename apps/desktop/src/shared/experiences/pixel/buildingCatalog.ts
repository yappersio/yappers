/** Stable picker and assignment order, available without loading the sprite library. */
export const PIXEL_BUILDING_IDS = [
  "lattice-tower", "round-tower", "clock-tower", "lighthouse", "radio-mast",
  "suspension-bridge", "ferris-wheel", "observatory", "wind-turbines", "kiln",
  "water-tower", "skyscraper", "windmill", "tv-tower",
  "harbour-crane", "castle-keep", "pagoda", "domed-mosque", "cathedral", "stadium",
  "dam", "rocket-pad", "radio-telescope", "oil-rig", "train-station", "pyramid",
  "aqueduct", "cable-car", "coastal-beacon", "campsite",
] as const;

export type PixelBuildingId = (typeof PIXEL_BUILDING_IDS)[number];

const knownIds: ReadonlySet<string> = new Set(PIXEL_BUILDING_IDS);

export function isPixelBuildingId(value: unknown): value is PixelBuildingId {
  return typeof value === "string" && knownIds.has(value);
}
