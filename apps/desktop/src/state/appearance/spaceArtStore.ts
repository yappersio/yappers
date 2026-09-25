// Device-local place choices (design-system 11.2, owner decision D14): a map
// of Space id to `PlaceRef` in `hub.space-art.v1`, with the reserved key
// `home` for the Home place. At most 512 entries; invalid entries are
// dropped on read. Nothing here is synced or stored per account.

import { useMemo } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

export type PlaceRef =
  | { kind: "artwork"; id: "tokyo" | "istanbul" }
  | { kind: "generated"; seed: string; variant: 0 | 1 | 2 | 3 };

export const SPACE_ART_STORAGE_KEY = "hub.space-art.v1";
export const SPACE_ART_MAX_ENTRIES = 512;
/** The reserved key of the Home place inside the Space art map. */
export const HOME_PLACE_KEY = "home";

export const DEFAULT_HOME_PLACE: PlaceRef = { kind: "artwork", id: "istanbul" };
export const ONBOARDING_PLACE: PlaceRef = { kind: "artwork", id: "tokyo" };

/** A Space's default place: its generated scene, variant 0. */
export function defaultSpacePlace(spaceId: string): PlaceRef {
  return { kind: "generated", seed: spaceId, variant: 0 };
}

export function placesEqual(a: PlaceRef, b: PlaceRef): boolean {
  if (a.kind === "artwork") return b.kind === "artwork" && a.id === b.id;
  return b.kind === "generated" && a.seed === b.seed && a.variant === b.variant;
}

export function parsePlaceRef(input: unknown): PlaceRef | null {
  if (typeof input !== "object" || input === null || Array.isArray(input)) return null;
  const record = input as Record<string, unknown>;
  const keys = Object.keys(record);
  if (record.kind === "artwork" && keys.length === 2) {
    return record.id === "tokyo" || record.id === "istanbul"
      ? { kind: "artwork", id: record.id }
      : null;
  }
  if (
    record.kind === "generated" &&
    keys.length === 3 &&
    typeof record.seed === "string" &&
    record.seed.length > 0 &&
    (record.variant === 0 || record.variant === 1 || record.variant === 2 || record.variant === 3)
  ) {
    return { kind: "generated", seed: record.seed, variant: record.variant };
  }
  return null;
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

/** The Space's device-local place, or its default generated scene. */
export function useSpaceArt(spaceId: string): PlaceRef {
  const override = useStore(spaceArtStore, (state) => state.entries[spaceId]);
  return useMemo(() => override ?? defaultSpacePlace(spaceId), [override, spaceId]);
}

/** Stores (or with `null` clears) the device-local place of a Space. */
export function setSpaceArt(spaceId: string, ref: PlaceRef | null): void {
  if (spaceId === HOME_PLACE_KEY) return;
  spaceArtStore.getState().set(spaceId, ref);
}

/** The Home place: the device-local choice or the Istanbul artwork. */
export function useHomePlace(): PlaceRef {
  const override = useStore(spaceArtStore, (state) => state.entries[HOME_PLACE_KEY]);
  return override ?? DEFAULT_HOME_PLACE;
}

export function setHomePlace(ref: PlaceRef | null): void {
  spaceArtStore.getState().set(HOME_PLACE_KEY, ref);
}
