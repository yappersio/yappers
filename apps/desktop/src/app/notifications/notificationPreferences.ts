// This device's notification preferences (plan slice T5): whether desktop notifications and sounds
// are on, the sounds' volume, whether a notification shows the message text, Do Not Disturb, and
// which Spaces and channels the device has muted. Device-local, like the appearance document and
// the Space art: one strict JSON document in `hub.notifications.v1`, read synchronously when this
// module loads and written on every change. Nothing is stored per account or synced (a mute names
// Space and channel ids, which no two accounts share). The appearance document itself stays frozen
// at version 1 and is mirrored by `public/boot-appearance.js`, so these preferences are a sibling
// document with the same kind of store, not new fields on that one.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

const NOTIFICATION_PREFERENCES_VERSION = 1;
export const NOTIFICATION_PREFERENCES_STORAGE_KEY = "hub.notifications.v1";
const NOTIFICATION_PREFERENCES_MAX_BYTES = 65_536;
/** At most this many muted Spaces and channels; a mute past the cap is not stored. */
export const MAX_MUTED_SPACES = 256;
export const MAX_MUTED_CHANNELS = 512;
const MAX_MUTE_KEY_LENGTH = 200;

export interface NotificationPreferences {
  version: 1;
  /** System notifications for new messages, mentions and friend requests. */
  desktop: boolean;
  /** The look's short sounds. */
  sounds: boolean;
  /** The sounds' volume, a whole number from 0 to 100. */
  volume: number;
  /** Whether a notification carries the message text; off, it only says there is a new message. */
  showContent: boolean;
  /** Silences every notification and sound on this device. */
  doNotDisturb: boolean;
  /** Ids of the muted Spaces. */
  mutedSpaces: readonly string[];
  /** The muted channels, each as `channelMuteKey`. */
  mutedChannels: readonly string[];
  /** Plays UI sounds for the user's own actions (join call, create item, delete, etc.). */
  uiSounds: boolean;
  /** Plays a tap sound when buttons are clicked; UI sounds must be on. */
  clickSounds: boolean;
}

export const DEFAULT_NOTIFICATION_PREFERENCES: NotificationPreferences = {
  version: NOTIFICATION_PREFERENCES_VERSION,
  desktop: true,
  sounds: true,
  volume: 70,
  showContent: true,
  doNotDisturb: false,
  mutedSpaces: [],
  mutedChannels: [],
  uiSounds: true,
  clickSounds: false,
};

const DOCUMENT_KEYS = [
  "version",
  "desktop",
  "sounds",
  "volume",
  "showContent",
  "doNotDisturb",
  "mutedSpaces",
  "mutedChannels",
  "uiSounds",
  "clickSounds",
] as const;

/** The key a muted channel is stored under: channel ids are only unique within their Space. */
export function channelMuteKey(spaceId: string, channelId: string): string {
  return `${spaceId}/${channelId}`;
}

export function isSpaceMuted(preferences: NotificationPreferences, spaceId: string): boolean {
  return preferences.mutedSpaces.includes(spaceId);
}

export function isChannelMuted(
  preferences: NotificationPreferences,
  spaceId: string,
  channelId: string,
): boolean {
  return preferences.mutedChannels.includes(channelMuteKey(spaceId, channelId));
}

/** Whether the sounds can be heard at all: switched on and not turned down to nothing. */
export function soundsAudible(preferences: NotificationPreferences): boolean {
  return preferences.sounds && preferences.volume > 0;
}

/**
 * Strict parse: unknown keys, wrong types, an oversized or duplicated mute list make the whole
 * document invalid (`null`); the caller replaces it with the defaults.
 */
export function parseNotificationPreferences(input: unknown): NotificationPreferences | null {
  if (!isRecord(input) || !hasExactKeys(input, DOCUMENT_KEYS)) return null;
  const mutedSpaces = parseMuteList(input.mutedSpaces, MAX_MUTED_SPACES);
  const mutedChannels = parseMuteList(input.mutedChannels, MAX_MUTED_CHANNELS);
  if (
    input.version !== NOTIFICATION_PREFERENCES_VERSION ||
    typeof input.desktop !== "boolean" ||
    typeof input.sounds !== "boolean" ||
    typeof input.volume !== "number" ||
    !Number.isInteger(input.volume) ||
    input.volume < 0 ||
    input.volume > 100 ||
    typeof input.showContent !== "boolean" ||
    typeof input.doNotDisturb !== "boolean" ||
    typeof input.uiSounds !== "boolean" ||
    typeof input.clickSounds !== "boolean" ||
    mutedSpaces === null ||
    mutedChannels === null
  ) {
    return null;
  }
  return {
    version: NOTIFICATION_PREFERENCES_VERSION,
    desktop: input.desktop,
    sounds: input.sounds,
    volume: input.volume,
    showContent: input.showContent,
    doNotDisturb: input.doNotDisturb,
    mutedSpaces,
    mutedChannels,
    uiSounds: input.uiSounds,
    clickSounds: input.clickSounds,
  };
}

function parseMuteList(value: unknown, max: number): string[] | null {
  if (!Array.isArray(value) || value.length > max) return null;
  const keys = new Set<string>();
  for (const key of value) {
    if (typeof key !== "string" || key.length === 0 || key.length > MAX_MUTE_KEY_LENGTH) {
      return null;
    }
    keys.add(key);
  }
  return keys.size === value.length ? [...keys] : null;
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

/** The stored preferences, or the defaults; synchronous and never throws. */
export function readNotificationPreferences(storage: Storage | null): NotificationPreferences {
  if (storage === null) return DEFAULT_NOTIFICATION_PREFERENCES;
  try {
    const serialized = storage.getItem(NOTIFICATION_PREFERENCES_STORAGE_KEY);
    if (serialized === null || byteLength(serialized) > NOTIFICATION_PREFERENCES_MAX_BYTES) {
      return DEFAULT_NOTIFICATION_PREFERENCES;
    }
    return parseNotificationPreferences(JSON.parse(serialized)) ?? DEFAULT_NOTIFICATION_PREFERENCES;
  } catch {
    return DEFAULT_NOTIFICATION_PREFERENCES;
  }
}

/** Writes the preferences; false when storage refused them (the caller keeps them in memory). */
function writeNotificationPreferences(
  preferences: NotificationPreferences,
  storage: Storage | null,
): boolean {
  if (storage === null) return false;
  const serialized = JSON.stringify(preferences);
  if (byteLength(serialized) > NOTIFICATION_PREFERENCES_MAX_BYTES) return false;
  try {
    storage.setItem(NOTIFICATION_PREFERENCES_STORAGE_KEY, serialized);
    return true;
  } catch {
    return false;
  }
}

export type NotificationSettingsPatch = Partial<
  Pick<
    NotificationPreferences,
    "desktop" | "sounds" | "volume" | "showContent" | "doNotDisturb" | "uiSounds" | "clickSounds"
  >
>;

export interface NotificationPreferencesState {
  preferences: NotificationPreferences;
  /**
   * True after a write failed; the in-memory preferences stay in use. Never set without storage:
   * there nothing is expected to persist, so nothing failed.
   */
  saveFailed: boolean;
  update(patch: NotificationSettingsPatch): void;
  setSpaceMuted(spaceId: string, muted: boolean): void;
  setChannelMuted(spaceId: string, channelId: string, muted: boolean): void;
}

export type NotificationPreferencesStore = StoreApi<NotificationPreferencesState>;

function withMute(
  list: readonly string[],
  key: string,
  muted: boolean,
  max: number,
): readonly string[] | null {
  const present = list.includes(key);
  if (muted === present) return null;
  if (!muted) return list.filter((entry) => entry !== key);
  return list.length >= max || key.length === 0 || key.length > MAX_MUTE_KEY_LENGTH
    ? null
    : [...list, key];
}

export function createNotificationPreferencesStore(
  getStorage: () => Storage | null,
): NotificationPreferencesStore {
  return createStore<NotificationPreferencesState>()((set, get) => {
    const commit = (preferences: NotificationPreferences) => {
      const storage = getStorage();
      const saved = writeNotificationPreferences(preferences, storage);
      set({ preferences, saveFailed: storage !== null && !saved });
    };
    return {
      preferences: readNotificationPreferences(getStorage()),
      saveFailed: false,
      update(patch) {
        const current = get().preferences;
        const volume =
          patch.volume === undefined || !Number.isFinite(patch.volume)
            ? current.volume
            : Math.min(100, Math.max(0, Math.round(patch.volume)));
        const next: NotificationPreferences = {
          ...current,
          desktop: patch.desktop ?? current.desktop,
          sounds: patch.sounds ?? current.sounds,
          volume,
          showContent: patch.showContent ?? current.showContent,
          doNotDisturb: patch.doNotDisturb ?? current.doNotDisturb,
          uiSounds: patch.uiSounds ?? current.uiSounds,
          clickSounds: patch.clickSounds ?? current.clickSounds,
        };
        if (DOCUMENT_KEYS.every((key) => next[key] === current[key])) return;
        commit(next);
      },
      setSpaceMuted(spaceId, muted) {
        const current = get().preferences;
        const mutedSpaces = withMute(current.mutedSpaces, spaceId, muted, MAX_MUTED_SPACES);
        if (mutedSpaces !== null) commit({ ...current, mutedSpaces });
      },
      setChannelMuted(spaceId, channelId, muted) {
        const current = get().preferences;
        const mutedChannels = withMute(
          current.mutedChannels,
          channelMuteKey(spaceId, channelId),
          muted,
          MAX_MUTED_CHANNELS,
        );
        if (mutedChannels !== null) commit({ ...current, mutedChannels });
      },
    };
  });
}

export const notificationPreferencesStore = createNotificationPreferencesStore(() => {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
});

export function useNotificationPreferences<Selected>(
  selector: (state: NotificationPreferencesState) => Selected,
): Selected {
  return useStore(notificationPreferencesStore, selector);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasExactKeys(record: Record<string, unknown>, keys: readonly string[]): boolean {
  const own = Object.keys(record);
  return own.length === keys.length && keys.every((key) => own.includes(key));
}
