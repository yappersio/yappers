// This device's first-run onboarding choices (decision 2026-11-27): the Home
// window was dismissed, and each dock hint stopped after its button was
// pressed or its condition became false. One strict JSON document in the
// account's storage, read synchronously when this module loads and written on
// every change; nothing is synced and nothing reaches the backend.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { accountStorage } from "../../../shared/storage/scopedStorage";

const FIRST_RUN_VERSION = 1;
export const FIRST_RUN_STORAGE_KEY = "hub.first-run.v1";
const FIRST_RUN_MAX_BYTES = 512;

export interface FirstRunPreferences {
  version: 1;
  /** The Home "Create your first Space" window never opens by itself again. */
  welcomeDismissed: boolean;
  /** The dock's create-Space hint stopped for good. */
  spacesPulseStopped: boolean;
  /** The People entry's first-friend hint stopped for good. */
  friendsPulseStopped: boolean;
}

export const DEFAULT_FIRST_RUN_PREFERENCES: FirstRunPreferences = {
  version: FIRST_RUN_VERSION,
  welcomeDismissed: false,
  spacesPulseStopped: false,
  friendsPulseStopped: false,
};

const DOCUMENT_KEYS = [
  "version",
  "welcomeDismissed",
  "spacesPulseStopped",
  "friendsPulseStopped",
] as const;

/** Strict parse: an unknown or missing key, or a wrong type, makes the document invalid (`null`). */
export function parseFirstRunPreferences(input: unknown): FirstRunPreferences | null {
  if (typeof input !== "object" || input === null || Array.isArray(input)) return null;
  const record = input as Record<string, unknown>;
  const keys = Object.keys(record);
  if (keys.length !== DOCUMENT_KEYS.length || !DOCUMENT_KEYS.every((key) => keys.includes(key))) {
    return null;
  }
  const { version, welcomeDismissed, spacesPulseStopped, friendsPulseStopped } = record;
  if (
    version !== FIRST_RUN_VERSION ||
    typeof welcomeDismissed !== "boolean" ||
    typeof spacesPulseStopped !== "boolean" ||
    typeof friendsPulseStopped !== "boolean"
  ) {
    return null;
  }
  return {
    version: FIRST_RUN_VERSION,
    welcomeDismissed,
    spacesPulseStopped,
    friendsPulseStopped,
  };
}

/** The stored preferences, or the defaults; synchronous and never throws. */
export function readFirstRunPreferences(storage: Pick<Storage, "getItem"> | null): FirstRunPreferences {
  if (storage === null) return DEFAULT_FIRST_RUN_PREFERENCES;
  try {
    const serialized = storage.getItem(FIRST_RUN_STORAGE_KEY);
    if (serialized === null || serialized.length > FIRST_RUN_MAX_BYTES) {
      return DEFAULT_FIRST_RUN_PREFERENCES;
    }
    return parseFirstRunPreferences(JSON.parse(serialized)) ?? DEFAULT_FIRST_RUN_PREFERENCES;
  } catch {
    return DEFAULT_FIRST_RUN_PREFERENCES;
  }
}

/** Writes the preferences; false when storage refused them (the caller keeps them in memory). */
function writeFirstRunPreferences(
  preferences: FirstRunPreferences,
  storage: Pick<Storage, "setItem"> | null,
): boolean {
  if (storage === null) return false;
  try {
    storage.setItem(FIRST_RUN_STORAGE_KEY, JSON.stringify(preferences));
    return true;
  } catch {
    return false;
  }
}

export interface FirstRunPreferencesState {
  preferences: FirstRunPreferences;
  /** True after a write failed; the in-memory choices stay in use. */
  saveFailed: boolean;
  dismissWelcome(): void;
  stopSpacesPulse(): void;
  stopFriendsPulse(): void;
}

export type FirstRunPreferencesStore = StoreApi<FirstRunPreferencesState>;

export function createFirstRunPreferencesStore(
  getStorage: () => Pick<Storage, "getItem" | "setItem"> | null,
): FirstRunPreferencesStore {
  return createStore<FirstRunPreferencesState>()((set, get) => {
    const write = (patch: Partial<Pick<FirstRunPreferences,
      "welcomeDismissed" | "spacesPulseStopped" | "friendsPulseStopped">>) => {
      const current = get().preferences;
      const next: FirstRunPreferences = {
        ...current,
        welcomeDismissed: patch.welcomeDismissed ?? current.welcomeDismissed,
        spacesPulseStopped: patch.spacesPulseStopped ?? current.spacesPulseStopped,
        friendsPulseStopped: patch.friendsPulseStopped ?? current.friendsPulseStopped,
      };
      if (DOCUMENT_KEYS.every((key) => next[key] === current[key])) return;
      const storage = getStorage();
      const saved = writeFirstRunPreferences(next, storage);
      set({ preferences: next, saveFailed: storage !== null && !saved });
    };
    return {
      preferences: readFirstRunPreferences(getStorage()),
      saveFailed: false,
      dismissWelcome: () => write({ welcomeDismissed: true }),
      stopSpacesPulse: () => write({ spacesPulseStopped: true }),
      stopFriendsPulse: () => write({ friendsPulseStopped: true }),
    };
  });
}

export const firstRunPreferencesStore: FirstRunPreferencesStore =
  createFirstRunPreferencesStore(() => accountStorage);

export function useFirstRunPreferences<Selected>(
  selector: (state: FirstRunPreferencesState) => Selected,
): Selected {
  return useStore(firstRunPreferencesStore, selector);
}
