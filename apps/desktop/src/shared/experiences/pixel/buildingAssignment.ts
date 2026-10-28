import { fnv1a32 } from "../../ui/art/seed";
import { PIXEL_BUILDING_IDS, type PixelBuildingId } from "./buildingCatalog";

export type BarBuilding = { kind: "building"; id: PixelBuildingId };

/** Reserve saved choices first; new Spaces take a least-used building in seeded order. */
export function assignBuildings(
  spaces: readonly { spaceId: string }[],
  chosen: Readonly<Record<string, PixelBuildingId>>,
  automatic: Readonly<Record<string, PixelBuildingId>> = {},
): Map<string, BarBuilding> {
  const result = new Map<string, BarBuilding>();
  const counts = new Map(PIXEL_BUILDING_IDS.map((id) => [id, 0]));
  for (const id of Object.values(automatic)) counts.set(id, counts.get(id)! + 1);
  for (const [spaceId, id] of Object.entries(chosen)) {
    if (id !== automatic[spaceId]) counts.set(id, counts.get(id)! + 1);
  }
  for (const { spaceId } of spaces) {
    const id = automatic[spaceId];
    if (id === undefined) continue;
    result.set(spaceId, { kind: "building", id });
  }
  // Sorting only newcomers makes an initial allocation independent of dock order.
  const newcomers = spaces.filter(({ spaceId }) => !result.has(spaceId))
    .sort((a, b) => a.spaceId < b.spaceId ? -1 : a.spaceId > b.spaceId ? 1 : 0);
  for (const { spaceId } of newcomers) {
    const start = fnv1a32(spaceId) % PIXEL_BUILDING_IDS.length;
    const least = Math.min(...counts.values());
    let index = start;
    while (counts.get(PIXEL_BUILDING_IDS[index]) !== least) {
      index = (index + 1) % PIXEL_BUILDING_IDS.length;
    }
    const id = PIXEL_BUILDING_IDS[index];
    result.set(spaceId, { kind: "building", id });
    counts.set(id, least + 1);
  }
  return result;
}
