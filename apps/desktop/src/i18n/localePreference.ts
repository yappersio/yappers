import { saveAccountNoticeLanguage } from "../bridge/accountNoticeBridge";
import { deviceStorage, LOCALE_KEY, type DeviceStorage } from "../shared/storage/scopedStorage";
import { isLocale, preferredLocale, type Locale } from "./locale";

/**
 * The user's chosen UI language, persisted per device. `"system"` defers to
 * the OS language list (see `preferredLocale`); any other value pins an
 * explicit locale regardless of what the OS reports.
 */
export type LocalePreference = "system" | Locale;

/**
 * Reads the persisted locale preference. Storage can be missing or throw
 * (private browsing, disabled storage, a cross-origin iframe, etc.), so
 * every access is wrapped in try/catch -- an absent key, an invalid stored
 * value, or a throwing storage all read back as `"system"` rather than
 * crashing the caller.
 */
export function readLocalePreference(
  getStorage: () => DeviceStorage = () => deviceStorage,
): LocalePreference {
  try {
    const stored = getStorage().getItem(LOCALE_KEY);
    if (stored === null || !isLocale(stored)) return "system";
    return stored;
  } catch {
    return "system";
  }
}

/**
 * Persists the locale preference. Writing `"system"` removes the stored
 * key entirely (so a future read falls back to the OS language list again)
 * rather than storing the literal string. Like `readLocalePreference`,
 * every storage access is wrapped in try/catch: losing the persisted
 * preference is acceptable, throwing out of this function is not.
 */
export function writeLocalePreference(
  preference: LocalePreference,
  getStorage: () => DeviceStorage = () => deviceStorage,
): void {
  try {
    const storage = getStorage();
    if (preference === "system") {
      storage.removeItem(LOCALE_KEY);
    } else {
      storage.setItem(LOCALE_KEY, preference);
    }
  } catch {
    // Storage unavailable or throwing. The in-memory preference still
    // applies for this session via React state; only persistence is lost.
  }
  // The active account's light notices follow the same choice; "system" stores none.
  void saveAccountNoticeLanguage(preference === "system" ? null : preference);
}

/**
 * Resolves a locale preference to an actual `Locale`: `"system"` defers to
 * the OS language list, anything else is already an explicit choice.
 */
export function resolveLocalePreference(
  preference: LocalePreference,
  languages: readonly string[] | undefined,
): Locale {
  return preference === "system" ? preferredLocale(languages) : preference;
}
