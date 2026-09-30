// This device's lock choices (test round 1, T30): the idle timeout of the automatic lock. Device-local
// like the notification preferences: one strict JSON document in `hub.app-lock.v1`, read
// synchronously when this module loads and written on every change. Nothing is stored per account
// or synced; the app password itself lives in the backend.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  DEFAULT_IDLE_LOCK_MINUTES,
  isIdleLockMinutes,
  type IdleLockMinutes,
} from "./lockModel";

const LOCK_PREFERENCES_VERSION = 1;
export const LOCK_PREFERENCES_STORAGE_KEY = "hub.app-lock.v1";
const LOCK_PREFERENCES_MAX_BYTES = 1_024;

export interface LockPreferences {
  version: 1;
  /** Minutes without input before the app locks; 0 is off. */
  idleMinutes: IdleLockMinutes;
}

export const DEFAULT_LOCK_PREFERENCES: LockPreferences = {
  version: LOCK_PREFERENCES_VERSION,
  idleMinutes: DEFAULT_IDLE_LOCK_MINUTES,
};

/** Strict parse: an unknown key, a wrong type or an unoffered timeout makes the document invalid. */
export function parseLockPreferences(input: unknown): LockPreferences | null {
  if (typeof input !== "object" || input === null || Array.isArray(input)) return null;
  const record = input as Record<string, unknown>;
  const keys = Object.keys(record);
  if (keys.length !== 2 || !keys.includes("version") || !keys.includes("idleMinutes")) return null;
  if (record.version !== LOCK_PREFERENCES_VERSION || !isIdleLockMinutes(record.idleMinutes)) {
    return null;
  }
  return { version: LOCK_PREFERENCES_VERSION, idleMinutes: record.idleMinutes };
}

/** The stored preferences, or the defaults; synchronous and never throws. */
export function readLockPreferences(storage: Storage | null): LockPreferences {
  if (storage === null) return DEFAULT_LOCK_PREFERENCES;
  try {
    const serialized = storage.getItem(LOCK_PREFERENCES_STORAGE_KEY);
    if (serialized === null || serialized.length > LOCK_PREFERENCES_MAX_BYTES) {
      return DEFAULT_LOCK_PREFERENCES;
    }
    return parseLockPreferences(JSON.parse(serialized)) ?? DEFAULT_LOCK_PREFERENCES;
  } catch {
    return DEFAULT_LOCK_PREFERENCES;
  }
}

/** Writes the preferences; false when storage refused them (the caller keeps them in memory). */
function writeLockPreferences(preferences: LockPreferences, storage: Storage | null): boolean {
  if (storage === null) return false;
  try {
    storage.setItem(LOCK_PREFERENCES_STORAGE_KEY, JSON.stringify(preferences));
    return true;
  } catch {
    return false;
  }
}

export interface LockPreferencesState {
  preferences: LockPreferences;
  /** True after a write failed; the in-memory choice stays in use until Hub restarts. */
  saveFailed: boolean;
  setIdleMinutes(minutes: IdleLockMinutes): void;
}

export type LockPreferencesStore = StoreApi<LockPreferencesState>;

export function createLockPreferencesStore(getStorage: () => Storage | null): LockPreferencesStore {
  return createStore<LockPreferencesState>()((set, get) => ({
    preferences: readLockPreferences(getStorage()),
    saveFailed: false,
    setIdleMinutes(minutes) {
      if (!isIdleLockMinutes(minutes) || get().preferences.idleMinutes === minutes) return;
      const preferences: LockPreferences = { version: LOCK_PREFERENCES_VERSION, idleMinutes: minutes };
      const storage = getStorage();
      set({ preferences, saveFailed: storage !== null && !writeLockPreferences(preferences, storage) });
    },
  }));
}

export const lockPreferencesStore: LockPreferencesStore = createLockPreferencesStore(() => {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
});

export function useLockPreferences<Selected>(
  selector: (state: LockPreferencesState) => Selected,
): Selected {
  return useStore(lockPreferencesStore, selector);
}
