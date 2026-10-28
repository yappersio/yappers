// Device-local place choices (design-system 11.2, owner decision D14): a map
// of Space id to `PlaceRef` in `hub.space-art.v1`, with the reserved key
// `home` for the Home place. At most 512 entries; invalid entries are
// dropped on read. Nothing here is synced or stored per account.

import { useMemo } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { expandedArtChoices } from "../../shared/ui/art/expandedArtChoices";
import { type LookId } from "../../shared/theme/experiences";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { LOOK_DEFAULT_IMAGE, isCatalogImageId, lookSet, seededCatalogImage, type CatalogImageId } from "../../shared/ui/art/catalogModel";

/** A place is one built-in catalog image; the tag keeps the stored shape. */
export type PlaceRef = { kind: "catalog"; id: CatalogImageId };

export const SPACE_ART_STORAGE_KEY = "hub.space-art.v1";
export const SPACE_ART_MAX_ENTRIES = 512;
/** The reserved key of the Home place inside the Space art map. */
export const HOME_PLACE_KEY = "home";

/** The look's own default picture: Home's place until one is chosen. */
export function lookDefaultPlace(look: LookId): PlaceRef {
  return { kind: "catalog", id: LOOK_DEFAULT_IMAGE[look] };
}

/**
 * Onboarding and the lock screen: Copenhagen in the look's own set; Open Sky, and a set without
 * cities (Aperture, Horizon), its own default picture (owner, 2026-10-24: each look's own art).
 */
export function onboardingPlace(look: LookId): PlaceRef {
  const id = `${lookSet(look)}-copenhagen`;
  return lookSet(look) !== "sky" && isCatalogImageId(id) ? { kind: "catalog", id } : lookDefaultPlace(look);
}

/**
 * A Space without a chosen place: a stable image from the look's own set; Open Sky's, one of its
 * abstracts (owner, 2026-10-24: never its city photographs).
 */
export function defaultSpacePlace(spaceId: string, look: LookId = "sky-light"): PlaceRef {
  return { kind: "catalog", id: seededCatalogImage(spaceId, look, lookSet(look) === "sky" ? "abstract" : undefined) };
}

/** The chosen place, any image in any look; without one, the look's default. */
export function placeForLook(place: PlaceRef | null, seed: string, look: LookId, home = false): PlaceRef {
  return place ?? (home ? lookDefaultPlace(look) : defaultSpacePlace(seed, look));
}

export function placesEqual(a: PlaceRef, b: PlaceRef): boolean {
  return a.id === b.id;
}

/** A stored place; anything else (a removed generated scene, a retired id) is dropped. */
export function parsePlaceRef(input: unknown): PlaceRef | null {
  if (typeof input !== "object" || input === null || Array.isArray(input)) return null;
  const record = input as Record<string, unknown>;
  if (record.kind !== "catalog" || Object.keys(record).length !== 2 || !isCatalogImageId(record.id)) return null;
  return { kind: "catalog", id: record.id };
}

/** Reads the map, dropping invalid entries and anything past the entry cap. */
export function parseSpaceArt(serialized: string | null): Record<string, PlaceRef> {
  if (serialized === null) return {};
  let input: unknown;
  try {
    input = JSON.parse(serialized);
  } catch {
    return {};
  }
  if (typeof input !== "object" || input === null || Array.isArray(input)) return {};
  const entries: Record<string, PlaceRef> = {};
  let count = 0;
  for (const [key, value] of Object.entries(input as Record<string, unknown>)) {
    if (count >= SPACE_ART_MAX_ENTRIES) break;
    const place = parsePlaceRef(value);
    if (key.length === 0 || place === null) continue;
    entries[key] = place;
    count += 1;
  }
  return entries;
}

export interface SpaceArtState {
  entries: Record<string, PlaceRef>;
  set(key: string, ref: PlaceRef | null): void;
}

export function createSpaceArtStore(getStorage: () => Storage | null): StoreApi<SpaceArtState> {
  const read = (): string | null => {
    try {
      return getStorage()?.getItem(SPACE_ART_STORAGE_KEY) ?? null;
    } catch {
      return null;
    }
  };
  return createStore<SpaceArtState>()((set, get) => ({
    entries: parseSpaceArt(read()),
    set(key, ref) {
      if (key.length === 0) return;
      const next = { ...get().entries };
      if (ref === null) {
        if (!(key in next)) return;
        delete next[key];
      } else {
        if (!(key in next) && Object.keys(next).length >= SPACE_ART_MAX_ENTRIES) return;
        next[key] = ref;
      }
      set({ entries: next });
      try {
        getStorage()?.setItem(SPACE_ART_STORAGE_KEY, JSON.stringify(next));
      } catch {
        // The in-memory choice stays for this session; nothing else depends on it.
      }
    },
  }));
}

export const spaceArtStore = createSpaceArtStore(() =>
  typeof window === "undefined" ? null : window.localStorage,
);

/** The Space's device-local place, or its default catalog image. */
export function useSpaceArt(spaceId: string): PlaceRef {
  const override = useStore(spaceArtStore, (state) => state.entries[spaceId]);
  const look=useStore(appliedAppearanceStore,(state)=>state.effective.look);
  const assigned = useStore(expandedArtChoices, (state) => state.sky?.[spaceId]);
  return useMemo(() => placeForLook(override??null,spaceId,look), [override, spaceId, look, assigned]);
}

/** Stores (or with `null` clears) the device-local place of a Space. */
export function setSpaceArt(spaceId: string, ref: PlaceRef | null): void {
  if (spaceId === HOME_PLACE_KEY) return;
  spaceArtStore.getState().set(spaceId, ref);
}

/** The Home place: the device-local choice or the look's default picture. */
export function useHomePlace(): PlaceRef {
  const override = useStore(spaceArtStore, (state) => state.entries[HOME_PLACE_KEY]);
  const look=useStore(appliedAppearanceStore,(state)=>state.effective.look);
  return placeForLook(override??null,HOME_PLACE_KEY,look,true);
}

export function setHomePlace(ref: PlaceRef | null): void {
  spaceArtStore.getState().set(HOME_PLACE_KEY, ref);
}
