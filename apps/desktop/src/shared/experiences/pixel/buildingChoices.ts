// The building a person chose for a Space on Pixel City's bar (owner 2026-10-03): a device-local
// choice per account, in its own versioned key, read tolerantly (a value that is not a building
// of today's library, or a broken document, falls back to the automatic building) and never
// synced. No other stored shape changes.

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { isPixelBuildingId, type PixelBuildingId } from "./buildingCatalog";

export const PIXEL_BUILDING_STORAGE_PREFIX = "hub.pixel-buildings.v1:";
/** A Space id is short; a key longer than this is not one. */
const MAX_SPACE_ID_LENGTH = 200;
/** More choices than this is not a document this app wrote. */
const MAX_CHOICES = 1_000;

type Choices = Readonly<Record<string, PixelBuildingId>>;
type ChoiceStorage = Pick<Storage, "getItem" | "setItem">;

/** The choices in a stored value: every valid entry, nothing else. */
export function parseBuildingChoices(serialized: string | null): Choices {
  const choices: Record<string, PixelBuildingId> = Object.create(null);
  if (serialized === null || serialized.length > 256 * 1024) return choices;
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
  /** Reads `accountId`'s choices (once per account switch). */
  activate(accountId: string): void;
  /** Sets (or with `null` clears, back to automatic) a Space's building; `false` when it was not kept. */
  choose(accountId: string, spaceId: string, building: PixelBuildingId | null): boolean;
}

export function createBuildingChoicesStore(storage: () => ChoiceStorage | null) {
  return createStore<BuildingChoicesState>()((set, get) => ({
    accountId: null,
    choices: {},
    activate(accountId) {
      if (get().accountId === accountId) return;
      let serialized: string | null = null;
      try {
        serialized = storage()?.getItem(`${PIXEL_BUILDING_STORAGE_PREFIX}${accountId}`) ?? null;
      } catch {
        serialized = null;
      }
      set({ accountId, choices: parseBuildingChoices(serialized) });
    },
    choose(accountId, spaceId, building) {
      const current = get();
      if (current.accountId !== accountId || spaceId.length === 0 || spaceId.length > MAX_SPACE_ID_LENGTH) return false;
      const next: Record<string, PixelBuildingId> = Object.assign(Object.create(null), current.choices);
      if (building === null) delete next[spaceId];
      else next[spaceId] = building;
      try {
        const target = storage();
        if (target === null) return false;
        target.setItem(`${PIXEL_BUILDING_STORAGE_PREFIX}${accountId}`, JSON.stringify(next));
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
