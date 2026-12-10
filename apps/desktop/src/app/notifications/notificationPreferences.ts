// This device's notification preferences (plan slice T5): whether desktop notifications and sounds
// are on, the sounds' volume, whether a notification shows the message text, Do Not Disturb, and
// which Spaces and channels the device has muted. Kept in the open account's storage, like the
// appearance document and the Space art: one strict JSON document in `hub.notifications.v1`, read
// synchronously when this module loads and written on every change. Nothing is synced. The appearance document itself stays frozen
// at version 1 and is mirrored by `public/boot-appearance.js`, so these preferences are a sibling
// document with the same kind of store, not new fields on that one.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  MAX_TIMED_MUTES,
  channelMuteUntilKey,
  chatMuteKey,
  listMuteActive,
  nextMuteEnd,
  parseMutedUntil,
  spaceMuteKey,
  sweepEnded,
  timedMuteActive,
  type MutedUntil,
} from "./muteUntil";
import { accountStorage } from "../../shared/storage/scopedStorage";
import {
  saveAccountNoticePolicy,
  type AccountNoticePolicy,
} from "../../bridge/accountNoticeBridge";

const NOTIFICATION_PREFERENCES_VERSION = 1;
export const NOTIFICATION_PREFERENCES_STORAGE_KEY = "hub.notifications.v1";
const NOTIFICATION_PREFERENCES_MAX_BYTES = 65_536;
/** At most this many muted Spaces and channels; a mute past the cap is not stored. The Spaces
 * cap matches the wake signal's `MAX_WAKE_MUTED_SPACES`. */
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
  /** When the timed mutes end (`muteUntil.ts`); a mute without an entry lasts until turned off. */
  mutedUntil: MutedUntil;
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
  mutedUntil: {},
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
  "mutedUntil",
] as const;

/** The key a muted channel is stored under: channel ids are only unique within their Space. */
export function channelMuteKey(spaceId: string, channelId: string): string {
  return `${spaceId}/${channelId}`;
}

export function isSpaceMuted(
  preferences: NotificationPreferences,
  spaceId: string,
  now: number = Date.now(),
): boolean {
  return listMuteActive(
    preferences.mutedSpaces,
    preferences.mutedUntil,
    spaceId,
    spaceMuteKey(spaceId),
    now,
  );
}

export function isChannelMuted(
  preferences: NotificationPreferences,
  spaceId: string,
  channelId: string,
  now: number = Date.now(),
): boolean {
  const key = channelMuteKey(spaceId, channelId);
  return listMuteActive(
    preferences.mutedChannels,
    preferences.mutedUntil,
    key,
    channelMuteUntilKey(key),
    now,
  );
}

/** Whether a direct chat or group chat (`dm:<peer>`, `group:<id>`) is muted for a while. */
export function isChatMutedTimed(
  preferences: NotificationPreferences,
  chatKey: string,
  now: number = Date.now(),
): boolean {
  return timedMuteActive(preferences.mutedUntil, chatMuteKey(chatKey), now);
}

/** The Spaces whose mute is in force at `now`. */
export function activeMutedSpaces(preferences: NotificationPreferences, now: number): string[] {
  return preferences.mutedSpaces.filter((id) => isSpaceMuted(preferences, id, now));
}

/** The channels (as `channelMuteKey`) whose mute is in force at `now`. */
export function activeMutedChannels(preferences: NotificationPreferences, now: number): string[] {
  return preferences.mutedChannels.filter((key) => {
    const [spaceId = "", channelId = ""] = key.split("/");
    return isChannelMuted(preferences, spaceId, channelId, now);
  });
}

/** The direct chats whose timed mute is in force at `now`, as `dm:<peer>` and `group:<id>`. */
export function activeTimedChatMutes(preferences: NotificationPreferences, now: number): string[] {
  return Object.keys(preferences.mutedUntil)
    .filter((key) => key.startsWith("chat:") && preferences.mutedUntil[key]! > now)
    .map((key) => key.slice("chat:".length));
}

/** The preferences without the timed mutes that ended by `now`; the same object if none did. */
export function sweepEndedMutes(
  preferences: NotificationPreferences,
  now: number,
): NotificationPreferences {
  const { until, ended } = sweepEnded(preferences.mutedUntil, now);
  if (ended.length === 0) return preferences;
  const spaces = new Set(ended.filter((key) => key.startsWith("space:")).map((key) => key.slice(6)));
  const channels = new Set(
    ended.filter((key) => key.startsWith("channel:")).map((key) => key.slice(8)),
  );
  return {
    ...preferences,
    mutedSpaces: preferences.mutedSpaces.filter((id) => !spaces.has(id)),
    mutedChannels: preferences.mutedChannels.filter((key) => !channels.has(key)),
    mutedUntil: until,
  };
}

/**
 * The preferences without the mutes of Spaces and groups that are no longer in the directory
 * (`known`: every Space id and group id the account holds): their list entries, their channels'
 * entries and their timed ends. The same object when nothing was left over.
 */
export function pruneMissingMutes(
  preferences: NotificationPreferences,
  known: ReadonlySet<string>,
): NotificationPreferences {
  const spaceOf = (key: string): string => key.split("/")[0] ?? "";
  const mutedSpaces = preferences.mutedSpaces.filter((id) => known.has(id));
  const mutedChannels = preferences.mutedChannels.filter((key) => known.has(spaceOf(key)));
  const keepEnd = (key: string): boolean => {
    if (key.startsWith("space:")) return known.has(key.slice("space:".length));
    if (key.startsWith("channel:")) return known.has(spaceOf(key.slice("channel:".length)));
    if (key.startsWith("chat:group:")) return known.has(key.slice("chat:group:".length));
    return true;
  };
  const kept = Object.entries(preferences.mutedUntil).filter(([key]) => keepEnd(key));
  if (
    mutedSpaces.length === preferences.mutedSpaces.length &&
    mutedChannels.length === preferences.mutedChannels.length &&
    kept.length === Object.keys(preferences.mutedUntil).length
  ) {
    return preferences;
  }
  return { ...preferences, mutedSpaces, mutedChannels, mutedUntil: Object.fromEntries(kept) };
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
  const mutedUntil = parseMutedUntil(input.mutedUntil);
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
    mutedSpaces === null ||
    mutedChannels === null ||
    mutedUntil === null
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
    mutedUntil,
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
  Pick<NotificationPreferences, "desktop" | "sounds" | "volume" | "showContent" | "doNotDisturb">
>;

export interface NotificationPreferencesState {
  preferences: NotificationPreferences;
  /**
   * True after a write failed; the in-memory preferences stay in use. Never set without storage:
   * there nothing is expected to persist, so nothing failed.
   */
  saveFailed: boolean;
  /**
   * Counts the mutes refused because a list was full: the one place a person is told a mute did
   * not stick (`NotificationOwner` shows it), whichever screen asked.
   */
  muteRefusals: number;
  update(patch: NotificationSettingsPatch): void;
  /** `endsAt` (epoch ms) makes the mute end by itself; without it a mute lasts until turned off. */
  setSpaceMuted(spaceId: string, muted: boolean, endsAt?: number): void;
  setChannelMuted(spaceId: string, channelId: string, muted: boolean, endsAt?: number): void;
  /** Mutes a direct or group chat until `endsAt`, or clears its timed mute with `null`. */
  setChatMutedUntil(chatKey: string, endsAt: number | null): void;
  /** Drops the mutes of Spaces and groups that are not in `known` any more. */
  pruneMissing(known: ReadonlySet<string>): void;
}

export type NotificationPreferencesStore = StoreApi<NotificationPreferencesState>;

function withMute(
  list: readonly string[],
  key: string,
  muted: boolean,
  max: number,
): readonly string[] | null {
  const present = list.includes(key);
  if (muted === present) return list;
  if (!muted) return list.filter((entry) => entry !== key);
  return list.length >= max || key.length === 0 || key.length > MAX_MUTE_KEY_LENGTH
    ? null
    : [...list, key];
}

/** `until` with `key` set to `endsAt`, or removed when there is none; null past the timed cap. */
function withEnd(until: MutedUntil, key: string, endsAt: number | null): MutedUntil | null {
  const rest = Object.fromEntries(Object.entries(until).filter(([entry]) => entry !== key));
  if (endsAt === null) return rest;
  return Object.keys(rest).length >= MAX_TIMED_MUTES ? null : { ...rest, [key]: endsAt };
}

/** The longest a timer may wait (a browser caps it near 24.8 days; a timed mute is at most 24 h). */
const MAX_TIMER_MS = 2_147_483_647;

/** What the active account's light runtime may notice, from these preferences. */
export function accountNoticePolicy(
  preferences: NotificationPreferences,
  now: number = Date.now(),
): AccountNoticePolicy {
  return {
    policy:
      preferences.desktop && !preferences.doNotDisturb ? "direct" : "none",
    showContent: preferences.showContent,
    // The end time travels with the mute: a light runtime of this account reads it after the
    // page is gone, so the mute must expire without the page saving it again.
    mutedUntil: Object.fromEntries(
      Object.entries(preferences.mutedUntil)
        .filter(([key, until]) => key.startsWith("chat:") && until > now)
        .map(([key, until]) => [key.slice("chat:".length), until]),
    ),
  };
}

export function createNotificationPreferencesStore(
  getStorage: () => Storage | null,
  saveNoticePolicy: (
    policy: AccountNoticePolicy,
  ) => Promise<void> = saveAccountNoticePolicy,
): NotificationPreferencesStore {
  return createStore<NotificationPreferencesState>()((set, get) => {
    // The account's settings file only changes when the derived policy does; a volume or sound
    // change never rewrites it.
    let savedNoticePolicy: string | null = null;
    const saveNoticePolicyNow = (preferences: NotificationPreferences) => {
      const policy = accountNoticePolicy(preferences);
      const serialized = JSON.stringify(policy);
      if (serialized === savedNoticePolicy) return;
      savedNoticePolicy = serialized;
      void saveNoticePolicy(policy).catch(() => {
        if (savedNoticePolicy === serialized) savedNoticePolicy = null;
      });
    };
    // One timer, set for the earliest end among the timed mutes; when it fires the ended mutes
    // leave the lists and the store changes, which re-renders what shows them and re-pushes the
    // background policy.
    let timer: ReturnType<typeof setTimeout> | undefined;
    const arm = (preferences: NotificationPreferences) => {
      clearTimeout(timer);
      timer = undefined;
      const next = nextMuteEnd(preferences.mutedUntil);
      if (next === null) return;
      timer = setTimeout(
        () => {
          timer = undefined;
          const current = get().preferences;
          const swept = sweepEndedMutes(current, Date.now());
          if (swept === current) arm(current);
          else commit(swept);
        },
        Math.min(MAX_TIMER_MS, Math.max(0, next - Date.now())),
      );
    };
    const commit = (preferences: NotificationPreferences) => {
      const storage = getStorage();
      const saved = writeNotificationPreferences(preferences, storage);
      set({ preferences, saveFailed: storage !== null && !saved });
      arm(preferences);
      saveNoticePolicyNow(preferences);
    };
    const refuse = () => set({ muteRefusals: get().muteRefusals + 1 });
    const initial = sweepEndedMutes(readNotificationPreferences(getStorage()), Date.now());
    queueMicrotask(() => arm(get().preferences));
    return {
      preferences: initial,
      saveFailed: false,
      muteRefusals: 0,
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
        };
        if (DOCUMENT_KEYS.every((key) => next[key] === current[key])) return;
        commit(next);
      },
      setSpaceMuted(spaceId, muted, endsAt) {
        const current = get().preferences;
        const mutedSpaces = withMute(current.mutedSpaces, spaceId, muted, MAX_MUTED_SPACES);
        const mutedUntil = withEnd(
          current.mutedUntil,
          spaceMuteKey(spaceId),
          muted ? (endsAt ?? null) : null,
        );
        if (mutedSpaces === null || mutedUntil === null) return refuse();
        if (mutedSpaces === current.mutedSpaces && sameEnds(mutedUntil, current.mutedUntil)) return;
        commit({ ...current, mutedSpaces, mutedUntil });
      },
      setChannelMuted(spaceId, channelId, muted, endsAt) {
        const current = get().preferences;
        const key = channelMuteKey(spaceId, channelId);
        const mutedChannels = withMute(current.mutedChannels, key, muted, MAX_MUTED_CHANNELS);
        const mutedUntil = withEnd(
          current.mutedUntil,
          channelMuteUntilKey(key),
          muted ? (endsAt ?? null) : null,
        );
        if (mutedChannels === null || mutedUntil === null) return refuse();
        if (mutedChannels === current.mutedChannels && sameEnds(mutedUntil, current.mutedUntil)) {
          return;
        }
        commit({ ...current, mutedChannels, mutedUntil });
      },
      setChatMutedUntil(chatKey, endsAt) {
        const current = get().preferences;
        const mutedUntil = withEnd(current.mutedUntil, chatMuteKey(chatKey), endsAt);
        if (mutedUntil === null) return refuse();
        if (sameEnds(mutedUntil, current.mutedUntil)) return;
        commit({ ...current, mutedUntil });
      },
      pruneMissing(known) {
        const current = get().preferences;
        const pruned = pruneMissingMutes(current, known);
        if (pruned !== current) commit(pruned);
      },
    };
  });
}

function sameEnds(left: MutedUntil, right: MutedUntil): boolean {
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every((key) => left[key] === right[key]);
}

export const notificationPreferencesStore = createNotificationPreferencesStore(() => accountStorage);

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
