// Device-local buildings per account: explicit choices and remembered automatic allocations
// use separate keys so clearing a choice restores the Space's original automatic building.

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { isPixelBuildingId, type PixelBuildingId } from "./buildingCatalog";
import type { BarBuilding } from "./buildingAssignment";
import { ART_CHOICE_LIMIT as MAX_CHOICES, ART_DOCUMENT_LENGTH as MAX_DOCUMENT_LENGTH,
  ART_SEED_LENGTH as MAX_SPACE_ID_LENGTH, retainArtChoices } from "../../ui/art/choiceRetention";

export const PIXEL_BUILDING_STORAGE_PREFIX = "hub.pixel-buildings.v1:";
export const PIXEL_AUTOMATIC_STORAGE_PREFIX = "hub.pixel-buildings.automatic.v1:";
type Choices = Readonly<Record<string, PixelBuildingId>>;
type ChoiceStorage = Pick<Storage, "getItem" | "setItem">;

/** The choices in a stored value: every valid entry, nothing else. */
export function parseBuildingChoices(serialized: string | null): Choices {
  const choices: Record<string, PixelBuildingId> = Object.create(null);
  if (serialized === null || serialized.length > MAX_DOCUMENT_LENGTH) return choices;
  let input: unknown;
  try {
    input = JSON.parse(serialized);
  } catch {
    return choices;
  }
  if (typeof input !== "object" || input === null || Array.isArray(input)) return choices;
  for (const [spaceId, value] of Object.entries(input).slice(0, MAX_CHOICES)) {
    if (spaceId.length > 0 && spaceId.length <= MAX_SPACE_ID_LENGTH && isPixelBuildingId(value)) choices[spaceId] = value;
  }
  return choices;
}

export interface BuildingChoicesState {
  accountId: string | null;
  choices: Choices;
  automatic: Choices;
  /** Reads `accountId`'s choices (once per account switch). */
  activate(accountId: string): void;
  /** Sets (or with `null` clears, back to automatic) a Space's building; `false` when it was not kept. */
  choose(accountId: string, spaceId: string, building: PixelBuildingId | null): boolean;
  remember(accountId: string, buildings: ReadonlyMap<string, BarBuilding>): void;
}

export function createBuildingChoicesStore(storage: () => ChoiceStorage | null) {
  return createStore<BuildingChoicesState>()((set, get) => ({
    accountId: null,
    choices: {},
    automatic: {},
    activate(accountId) {
      if (get().accountId === accountId) return;
      let serialized: string | null = null;
      let automatic: string | null = null;
      try {
        serialized = storage()?.getItem(`${PIXEL_BUILDING_STORAGE_PREFIX}${accountId}`) ?? null;
        automatic = storage()?.getItem(`${PIXEL_AUTOMATIC_STORAGE_PREFIX}${accountId}`) ?? null;
      } catch {
        serialized = null;
      }
      set({ accountId, choices: parseBuildingChoices(serialized),
        automatic: parseBuildingChoices(automatic) });
    },
    remember(accountId, buildings) {
      const current = get();
      if (current.accountId !== accountId) return;
      if ([...buildings].every(([id, building]) => current.automatic[id] === building.id)) return;
      const next = retainArtChoices([...buildings].map(([id, building]) => [id, building.id]),
        current.automatic);
      try {
        storage()?.setItem(`${PIXEL_AUTOMATIC_STORAGE_PREFIX}${accountId}`, JSON.stringify(next));
      } catch {
        // Keep this session stable even when device storage is full.
      }
      set({ automatic: next });
    },
    choose(accountId, spaceId, building) {
      const current = get();
      if (current.accountId !== accountId || spaceId.length === 0 || spaceId.length > MAX_SPACE_ID_LENGTH) return false;
      const next: Record<string, PixelBuildingId> = Object.assign(Object.create(null), current.choices);
      if (building === null) delete next[spaceId];
      else next[spaceId] = building;
      const serialized = JSON.stringify(next);
      if (Object.keys(next).length > MAX_CHOICES || serialized.length > MAX_DOCUMENT_LENGTH) return false;
      try {
        const target = storage();
        if (target === null) return false;
        target.setItem(`${PIXEL_BUILDING_STORAGE_PREFIX}${accountId}`, serialized);
      } catch {
        return false;
      }
      set({ choices: next });
      return true;
    },
  }));
}

export const buildingChoicesStore = createBuildingChoicesStore(() =>
  typeof window === "undefined" ? null : window.localStorage,
);

const NO_CHOICES: Choices = {};

/** The account's choices, read for it on first use. */
export function useBuildingChoices(accountId: string): Choices {
  useEffect(() => buildingChoicesStore.getState().activate(accountId), [accountId]);
  return useStore(buildingChoicesStore, (current) => (current.accountId === accountId ? current.choices : NO_CHOICES));
}
