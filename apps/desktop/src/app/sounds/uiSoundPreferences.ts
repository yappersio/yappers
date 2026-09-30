// This device's interface-sound choices (test round 1, T47): whether the short cues that answer
// the person's own actions play, how loud, and whether every button click taps. Device-local like
// the notification preferences, and a document of its own, so neither reads the other's: one
// strict JSON document in `hub.interface-sounds.v1`, read synchronously when this module loads
// and written on every change. Nothing is stored per account or synced.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

const UI_SOUND_PREFERENCES_VERSION = 1;
export const UI_SOUND_PREFERENCES_STORAGE_KEY = "hub.interface-sounds.v1";
const UI_SOUND_PREFERENCES_MAX_BYTES = 1_024;

export interface UISoundPreferences {
  version: 1;
  /** The cues that answer the person's own actions: a call joined, an item created or deleted. */
  uiSounds: boolean;
  /** A tap on every button click; heard only while the cues are on. */
  clickSounds: boolean;
  /** The cues' volume, a whole number from 0 to 100. */
  volume: number;
}

export const DEFAULT_UI_SOUND_PREFERENCES: UISoundPreferences = {
  version: UI_SOUND_PREFERENCES_VERSION,
  uiSounds: true,
  clickSounds: false,
  volume: 70,
};

const DOCUMENT_KEYS = ["version", "uiSounds", "clickSounds", "volume"] as const;

/** Strict parse: an unknown or missing key, or a wrong type, makes the document invalid (`null`). */
export function parseUISoundPreferences(input: unknown): UISoundPreferences | null {
  if (typeof input !== "object" || input === null || Array.isArray(input)) return null;
  const record = input as Record<string, unknown>;
  const keys = Object.keys(record);
  if (keys.length !== DOCUMENT_KEYS.length || !DOCUMENT_KEYS.every((key) => keys.includes(key))) {
    return null;
  }
  const { version, uiSounds, clickSounds, volume } = record;
  if (
    version !== UI_SOUND_PREFERENCES_VERSION ||
    typeof uiSounds !== "boolean" ||
    typeof clickSounds !== "boolean" ||
    typeof volume !== "number" ||
    !Number.isInteger(volume) ||
    volume < 0 ||
    volume > 100
  ) {
    return null;
  }
  return { version: UI_SOUND_PREFERENCES_VERSION, uiSounds, clickSounds, volume };
}

/** The stored preferences, or the defaults; synchronous and never throws. */
export function readUISoundPreferences(storage: Storage | null): UISoundPreferences {
  if (storage === null) return DEFAULT_UI_SOUND_PREFERENCES;
  try {
    const serialized = storage.getItem(UI_SOUND_PREFERENCES_STORAGE_KEY);
    if (serialized === null || serialized.length > UI_SOUND_PREFERENCES_MAX_BYTES) {
      return DEFAULT_UI_SOUND_PREFERENCES;
    }
    return parseUISoundPreferences(JSON.parse(serialized)) ?? DEFAULT_UI_SOUND_PREFERENCES;
  } catch {
    return DEFAULT_UI_SOUND_PREFERENCES;
  }
}

/** Writes the preferences; false when storage refused them (the caller keeps them in memory). */
function writeUISoundPreferences(
  preferences: UISoundPreferences,
  storage: Storage | null,
): boolean {
  if (storage === null) return false;
  try {
    storage.setItem(UI_SOUND_PREFERENCES_STORAGE_KEY, JSON.stringify(preferences));
    return true;
  } catch {
    return false;
  }
}

export type UISoundSettingsPatch = Partial<
  Pick<UISoundPreferences, "uiSounds" | "clickSounds" | "volume">
>;

export interface UISoundPreferencesState {
  preferences: UISoundPreferences;
  /**
   * True after a write failed; the in-memory preferences stay in use. Never set without storage:
   * there nothing is expected to persist, so nothing failed.
   */
  saveFailed: boolean;
  update(patch: UISoundSettingsPatch): void;
}

export type UISoundPreferencesStore = StoreApi<UISoundPreferencesState>;

export function createUISoundPreferencesStore(
  getStorage: () => Storage | null,
): UISoundPreferencesStore {
  return createStore<UISoundPreferencesState>()((set, get) => ({
    preferences: readUISoundPreferences(getStorage()),
    saveFailed: false,
    update(patch) {
      const current = get().preferences;
      const volume =
        patch.volume === undefined || !Number.isFinite(patch.volume)
          ? current.volume
          : Math.min(100, Math.max(0, Math.round(patch.volume)));
      const next: UISoundPreferences = {
        ...current,
        uiSounds: patch.uiSounds ?? current.uiSounds,
        clickSounds: patch.clickSounds ?? current.clickSounds,
        volume,
      };
      if (DOCUMENT_KEYS.every((key) => next[key] === current[key])) return;
      const storage = getStorage();
      const saved = writeUISoundPreferences(next, storage);
      set({ preferences: next, saveFailed: storage !== null && !saved });
    },
  }));
}

export const uiSoundPreferencesStore: UISoundPreferencesStore = createUISoundPreferencesStore(
  () => {
    try {
      return typeof window === "undefined" ? null : window.localStorage;
    } catch {
      return null;
    }
  },
);

export function useUISoundPreferences<Selected>(
  selector: (state: UISoundPreferencesState) => Selected,
): Selected {
  return useStore(uiSoundPreferencesStore, selector);
}
