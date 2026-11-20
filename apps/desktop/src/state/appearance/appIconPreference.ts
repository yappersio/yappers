// The mobile "Match app icon to look" choice (lane app-icon, 2026-11-19),
// default off. It is a device setting, not an account document: the home
// screen has one icon whichever account is open. Desktop is automatic and
// never reads it.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { APP_ICON_MATCH_KEY, deviceStorage, type DeviceKey } from "../../shared/storage/scopedStorage";

/** The smallest storage surface the preference needs; tests pass a fake. */
export interface AppIconPreferenceStorage {
  getItem(key: DeviceKey): string | null;
  setItem(key: DeviceKey, value: string): void;
}

export interface AppIconPreferenceState {
  match: boolean;
  setMatch(match: boolean): void;
}

/** Reads the stored choice; anything but the explicit "true" is off. */
export function readAppIconMatch(storage: AppIconPreferenceStorage = deviceStorage): boolean {
  try {
    return storage.getItem(APP_ICON_MATCH_KEY) === "true";
  } catch {
    return false;
  }
}

export function createAppIconPreferenceStore(
  storage: () => AppIconPreferenceStorage = () => deviceStorage,
) {
  return createStore<AppIconPreferenceState>()((set) => ({
    match: readAppIconMatch(storage()),
    setMatch(match) {
      try {
        storage().setItem(APP_ICON_MATCH_KEY, match ? "true" : "false");
      } catch {
        // An unwritable store keeps the in-memory choice for this run.
      }
      set({ match });
    },
  }));
}

export const appIconPreferenceStore = createAppIconPreferenceStore();

export function useAppIconMatch(): boolean {
  return useStore(appIconPreferenceStore, (state) => state.match);
}
