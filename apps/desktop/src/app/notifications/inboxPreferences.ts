import { createStore } from "zustand/vanilla";
import {
  DEFAULT_INBOX_PREFERENCES,
  INBOX_CATEGORIES,
  type InboxCategory,
  type InboxPreferences,
} from "./inboxRegistry";
import { accountStorage } from "../../shared/storage/scopedStorage";
const KEY = "hub.notification-categories.v1";
let extensions: Record<string, unknown> = {};
function read(): InboxPreferences {
  try {
    const raw = accountStorage.getItem(KEY);
    if (!raw || raw.length > 4096) return DEFAULT_INBOX_PREFERENCES;
    const value = JSON.parse(raw);
    if (value.version !== 1 || !value.categories) return DEFAULT_INBOX_PREFERENCES;
    extensions =
      value.ext && typeof value.ext === "object" && !Array.isArray(value.ext) ? value.ext : {};
    return {
      categories: Object.fromEntries(
        INBOX_CATEGORIES.map((category) => [
          category,
          category === "security" || value.categories[category] !== false,
        ]),
      ) as Record<InboxCategory, boolean>,
      reactions: value.reactions === true,
      voice: value.voice === true,
    };
  } catch {
    return DEFAULT_INBOX_PREFERENCES;
  }
}
export const inboxPreferencesStore = createStore<{
  preferences: InboxPreferences;
  saveFailed: boolean;
}>(() => ({ preferences: read(), saveFailed: false }));
export function updateInboxPreferences(
  patch:
    | { category: InboxCategory; enabled: boolean }
    | { optIn: "reactions" | "voice"; enabled: boolean },
) {
  const before = inboxPreferencesStore.getState().preferences;
  if ("category" in patch && patch.category === "security") return;
  const preferences =
    "category" in patch
      ? { ...before, categories: { ...before.categories, [patch.category]: patch.enabled } }
      : { ...before, [patch.optIn]: patch.enabled };
  let saveFailed = false;
  try {
    accountStorage.setItem(KEY, JSON.stringify({ version: 1, ...preferences, ext: extensions }));
  } catch {
    saveFailed = true;
  }
  inboxPreferencesStore.setState({ preferences, saveFailed });
}
