import { fnv1a32 } from "../../ui/art/seed";
import { PIXEL_BUILDING_IDS, type PixelBuildingId } from "./buildingCatalog";

export type BarBuilding = { kind: "building"; id: PixelBuildingId };

/** Keep saved choices; newcomers balance current Spaces, then departed reservations. */
export function assignBuildings(
  spaces: readonly { spaceId: string }[],
  chosen: Readonly<Record<string, PixelBuildingId>>,
  automatic: Readonly<Record<string, PixelBuildingId>> = {},
): Map<string, BarBuilding> {
  const result = new Map<string, BarBuilding>();
  const current = new Map(PIXEL_BUILDING_IDS.map((id) => [id, 0]));
  const history = new Map(current);
  for (const id of Object.values(automatic)) history.set(id, history.get(id)! + 1);
  for (const [spaceId, id] of Object.entries(chosen)) {
    if (id !== automatic[spaceId]) history.set(id, history.get(id)! + 1);
  }
  for (const { spaceId } of spaces) {
    const id = automatic[spaceId];
    if (id !== undefined) {
      result.set(spaceId, { kind: "building", id });
      current.set(id, current.get(id)! + 1);
    }
    const manual = chosen[spaceId];
    // Reserve both so clearing an override still restores the remembered automatic choice.
    if (manual !== undefined && manual !== id) current.set(manual, current.get(manual)! + 1);
  }
  // Sorting only newcomers makes an initial allocation independent of dock order.
  const newcomers = spaces.filter(({ spaceId }) => !result.has(spaceId))
    .sort((a, b) => a.spaceId < b.spaceId ? -1 : a.spaceId > b.spaceId ? 1 : 0);
  for (const { spaceId } of newcomers) {
    const start = fnv1a32(spaceId) % PIXEL_BUILDING_IDS.length;
    let id = PIXEL_BUILDING_IDS[start];
    for (let offset = 1; offset < PIXEL_BUILDING_IDS.length; offset += 1) {
      const candidate = PIXEL_BUILDING_IDS[(start + offset) % PIXEL_BUILDING_IDS.length];
      if (current.get(candidate)! < current.get(id)!
        || (current.get(candidate) === current.get(id)
          && history.get(candidate)! < history.get(id)!)) {
        id = candidate;
      }
    }
    result.set(spaceId, { kind: "building", id });
    current.set(id, current.get(id)! + 1);
    history.set(id, history.get(id)! + 1);
  }
  return result;
}
