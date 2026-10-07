// What a Space notifies of on this device (P-PRESENCE-SCALE section 4): All messages, Only
// mentions, or Nothing, as Discord's levels. "Nothing" is the Space's mute
// (`notificationPreferences.ts`); the other two, once chosen, live in their own device-local
// document, `hub.notification-levels.v1`, beside the preferences document, which stays as it is.
// A Space nobody chose a level for notifies of mentions only once it has
// `LARGE_SPACE_MEMBERS` members or more, of every message below; its member count comes from the
// member list's paging (`scopedMemberPaging.ts`) or, for a Space whose list never loaded, from one
// empty page asked for it. The unread dot lights for every message whatever the level: the level
// decides only what notifies.

import { createStore, type StoreApi } from "zustand/vanilla";

import { scopedSpaceMembersPage } from "../../bridge/scopedSpacesBridge";
import { scopedMemberPaging } from "../../features/scopedSpaces/scopedMemberPaging";
import {
  isSpaceMuted,
  notificationPreferencesStore,
  type NotificationPreferences,
  type NotificationPreferencesStore,
} from "./notificationPreferences";

export type NotificationLevel = "all" | "mentions" | "nothing";

export const NOTIFICATION_LEVELS: readonly NotificationLevel[] = ["all", "mentions", "nothing"];

/** From this many members a Space nobody chose a level for notifies of mentions only (D3). */
export const LARGE_SPACE_MEMBERS = 100;

export const NOTIFICATION_LEVELS_STORAGE_KEY = "hub.notification-levels.v1";
/** At most this many chosen levels; a choice past the cap is not stored. */
export const MAX_CHOSEN_LEVELS = 256;
const MAX_SPACE_KEY_LENGTH = 200;
const NOTIFICATION_LEVELS_MAX_BYTES = 65_536;

type ChosenLevel = Exclude<NotificationLevel, "nothing">;

interface NotificationLevelsDocument {
  version: 1;
  levels: Readonly<Record<string, ChosenLevel>>;
}

/** Strict parse: anything but the exact document is invalid (`null`), and the caller starts empty. */
export function parseNotificationLevels(input: unknown): NotificationLevelsDocument | null {
  if (typeof input !== "object" || input === null || Array.isArray(input)) return null;
  const record = input as Record<string, unknown>;
  const keys = Object.keys(record);
  if (keys.length !== 2 || record.version !== 1) return null;
  const levels = record.levels;
  if (typeof levels !== "object" || levels === null || Array.isArray(levels)) return null;
  const entries = Object.entries(levels as Record<string, unknown>);
  if (entries.length > MAX_CHOSEN_LEVELS) return null;
  const parsed: Record<string, ChosenLevel> = {};
  for (const [spaceId, level] of entries) {
    if (spaceId.length === 0 || spaceId.length > MAX_SPACE_KEY_LENGTH) return null;
    if (level !== "all" && level !== "mentions") return null;
    parsed[spaceId] = level;
  }
  return { version: 1, levels: parsed };
}

function readLevels(storage: Storage | null): Readonly<Record<string, ChosenLevel>> {
  if (storage === null) return {};
  try {
    const serialized = storage.getItem(NOTIFICATION_LEVELS_STORAGE_KEY);
    if (serialized === null || serialized.length > NOTIFICATION_LEVELS_MAX_BYTES) return {};
    return parseNotificationLevels(JSON.parse(serialized))?.levels ?? {};
  } catch {
    return {};
  }
}

function writeLevels(levels: Readonly<Record<string, ChosenLevel>>, storage: Storage | null): void {
  if (storage === null) return;
  try {
    storage.setItem(NOTIFICATION_LEVELS_STORAGE_KEY, JSON.stringify({ version: 1, levels }));
  } catch {
    // The choice holds in memory until the app restarts.
  }
}

export interface NotificationLevelsState {
  /** The levels chosen per Space, "Nothing" aside (that is the mute). */
  levels: Readonly<Record<string, ChosenLevel>>;
  /** Member counts learned from an empty page, for Spaces whose member list never loaded. */
  totals: Readonly<Record<string, number>>;
}

export type NotificationLevelsStore = StoreApi<NotificationLevelsState>;

export function createNotificationLevelsStore(getStorage: () => Storage | null): NotificationLevelsStore {
  return createStore<NotificationLevelsState>()(() => ({ levels: readLevels(getStorage()), totals: {} }));
}

export const notificationLevelsStore = createNotificationLevelsStore(() => {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
});

/** The Space's member count as this device knows it, `null` while unknown. */
function memberTotal(state: NotificationLevelsState, spaceId: string): number | null {
  return scopedMemberPaging.getState().pages[spaceId]?.total ?? state.totals[spaceId] ?? null;
}

/** The level `spaceId` notifies at (pure over its inputs; see the module doc). */
export function spaceNotificationLevel(
  preferences: NotificationPreferences,
  state: NotificationLevelsState,
  spaceId: string,
): NotificationLevel {
  if (isSpaceMuted(preferences, spaceId)) return "nothing";
  const chosen = state.levels[spaceId];
  if (chosen !== undefined) return chosen;
  const total = memberTotal(state, spaceId);
  return total !== null && total >= LARGE_SPACE_MEMBERS ? "mentions" : "all";
}

/** Chooses `level` for `spaceId`: "Nothing" mutes the Space, the others unmute it. */
export function setSpaceNotificationLevel(
  spaceId: string,
  level: NotificationLevel,
  store: NotificationLevelsStore = notificationLevelsStore,
  preferences: NotificationPreferencesStore = notificationPreferencesStore,
  getStorage: () => Storage | null = () => (typeof window === "undefined" ? null : window.localStorage),
): void {
  preferences.getState().setSpaceMuted(spaceId, level === "nothing");
  const current = store.getState().levels;
  const next: Record<string, ChosenLevel> = { ...current };
  if (level === "nothing") delete next[spaceId];
  else {
    if (current[spaceId] === undefined && Object.keys(current).length >= MAX_CHOSEN_LEVELS) return;
    next[spaceId] = level;
  }
  store.setState({ levels: next });
  writeLevels(next, getStorage());
}

/**
 * Learns `spaceId`'s member count when nothing chose its level and this device does not know it,
 * from one empty page; the next message of the Space then notifies at the right default.
 */
export async function learnSpaceMemberTotal(
  spaceId: string,
  store: NotificationLevelsStore = notificationLevelsStore,
): Promise<void> {
  const state = store.getState();
  if (state.levels[spaceId] !== undefined || memberTotal(state, spaceId) !== null) return;
  try {
    const page = await scopedSpaceMembersPage(spaceId, null, 0);
    store.setState((current) => ({ totals: { ...current.totals, [spaceId]: page.total } }));
  } catch {
    // Unknown stays "All messages" until the member list loads.
  }
}
