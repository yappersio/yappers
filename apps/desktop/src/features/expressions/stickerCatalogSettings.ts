import { create } from "zustand";

import { accountStorage } from "../../shared/storage/scopedStorage";

/** The account-scoped sticker catalog preferences. */
export const STICKER_CATALOG_SETTINGS_KEY = "hub.stickerCatalog.v1";
/** A daily check, never more: opening the app again inside the day does nothing. */
export const AUTO_UPDATE_INTERVAL_MS = 24 * 60 * 60 * 1000;

export interface StickerCatalogPreferences {
  version: 1;
  /** Off by default: the catalog is never fetched until the person asks. */
  autoUpdate: boolean;
  /** The last automatic attempt, successful or not; null before the first. */
  lastCheckedAt: number | null;
}

const EMPTY: StickerCatalogPreferences = { version: 1, autoUpdate: false, lastCheckedAt: null };

/** A stored document, or the safe default; any other version starts off. */
export function parseStickerCatalogPreferences(raw: string | null): StickerCatalogPreferences {
  if (raw === null) return { ...EMPTY };
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return { ...EMPTY };
    const body = parsed as Record<string, unknown>;
    if (body.version !== 1 || typeof body.autoUpdate !== "boolean") return { ...EMPTY };
    return {
      version: 1,
      autoUpdate: body.autoUpdate,
      lastCheckedAt: typeof body.lastCheckedAt === "number" ? body.lastCheckedAt : null,
    };
  } catch {
    return { ...EMPTY };
  }
}

function read(): StickerCatalogPreferences {
  try {
    return parseStickerCatalogPreferences(accountStorage.getItem(STICKER_CATALOG_SETTINGS_KEY));
  } catch {
    return { ...EMPTY };
  }
}

function write(preferences: StickerCatalogPreferences): void {
  try {
    accountStorage.setItem(STICKER_CATALOG_SETTINGS_KEY, JSON.stringify(preferences));
  } catch {
    // A full or blocked store keeps this session's choice; the next start asks again.
  }
}

/** Whether an automatically enabled check is due now. */
export function autoUpdateDue(preferences: StickerCatalogPreferences, now: number): boolean {
  if (!preferences.autoUpdate) return false;
  return preferences.lastCheckedAt === null
    || now - preferences.lastCheckedAt >= AUTO_UPDATE_INTERVAL_MS;
}

interface StickerCatalogSettingsState {
  preferences: StickerCatalogPreferences;
  reload(): void;
  setAutoUpdate(value: boolean): void;
  recordCheck(at: number): void;
}

/** The person's catalog choice, kept in the account's own storage. */
export const useStickerCatalogSettings = create<StickerCatalogSettingsState>((set, get) => {
  const commit = (preferences: StickerCatalogPreferences) => {
    write(preferences);
    set({ preferences });
  };
  return {
    preferences: read(),
    reload() {
      set({ preferences: read() });
    },
    setAutoUpdate(value) {
      commit({ ...get().preferences, autoUpdate: value });
    },
    recordCheck(at) {
      commit({ ...get().preferences, lastCheckedAt: at });
    },
  };
});
