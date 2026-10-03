// The bar's buildings as the switcher assigned them, for what is drawn inside it (each landmark,
// the Space's peek card): the peek shows the very building the bar does.

import { createContext, useContext, useMemo, useRef } from "react";
import { useStore } from "zustand";

import type { SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import { assignBuildings, buildingSprite, type BarBuilding } from "../art/buildings";
import { SCAFFOLD, type LandmarkSprite } from "../art/sprites";
import { buildingChoicesStore, useBuildingChoices } from "../buildingChoices";

export const BarBuildingsContext = createContext<ReadonlyMap<string, BarBuilding> | null>(null);

/** The buildings of `spaces` (bar order) for `accountId`, with its choices. */
export function useBarBuildings(accountId: string, spaces: readonly SwitcherSpaceItem[]): ReadonlyMap<string, BarBuilding> {
  const choices = useBuildingChoices(accountId);
  const key = spaces.map((space) => `${space.spaceId}|${JSON.stringify(space.place)}`).join(",");
  // `key` stands for `spaces`: a new array with the same Spaces and places keeps the assignment.
  const latest = useRef(spaces);
  latest.current = spaces;
  return useMemo(() => assignBuildings(latest.current, choices), [key, choices]);
}

/**
 * A Space's sprite: the bar's building (inside the switcher), else its building alone with the
 * active account's choices (a peek shown elsewhere); a scaffold while it syncs.
 */
export function useSpaceBuildingSprite(item: SwitcherSpaceItem): LandmarkSprite {
  const bar = useContext(BarBuildingsContext);
  const choices = useStore(buildingChoicesStore, (state) => state.choices);
  if (item.syncing !== null) return SCAFFOLD;
  const building = bar?.get(item.spaceId) ?? assignBuildings([item], choices).get(item.spaceId);
  return building === undefined ? SCAFFOLD : buildingSprite(building);
}
