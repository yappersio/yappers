import { invoke } from "@tauri-apps/api/core";
import { appearanceStore } from "../../state/appearance/appearanceStore";
import { notificationPreferencesStore } from "../../app/notifications/notificationPreferences";
import { notificationLevelsStore, NOTIFICATION_LEVELS_STORAGE_KEY, parseNotificationLevels } from "../../app/notifications/notificationLevels";
import { uiSoundPreferencesStore } from "../../app/sounds/uiSoundPreferences";
import { lockPreferencesStore } from "../lock/lockPreferences";
import { linkPolicyStore } from "../messageBody/linkPolicyStore";
import { storageKey } from "../../state/layout/storageAdapter";
import type { LocalePreference } from "../../i18n/localePreference";
import { commandErrorCode } from "../../bridge/backend";

export interface CapturedAccountPreferences {
  accountId: string;
  language: string;
  theme: string;
  documents: { key: string; value: string }[];
  spaces: { spaceId: string; notification: number }[];
}
export type AccountExportResult =
  | { kind: "cancelled" }
  | { kind: "saved"; destination: string; durable: boolean }
  | { kind: "failed"; code: string };

/** Captures implemented preference owners explicitly. No message/archive/cache keys are read. */
export function captureAccountPreferences(accountId: string, language: LocalePreference): CapturedAccountPreferences {
  const appearance = appearanceStore.getState();
  const notifications = notificationPreferencesStore.getState();
  const sounds = uiSoundPreferencesStore.getState();
  const lock = lockPreferencesStore.getState();
  const links = linkPolicyStore.getState();
  if ([appearance, notifications, sounds, lock, links].some(state => state.saveFailed)) {
    throw { code: "account_export_preferences_unavailable" };
  }
  const levels = notificationLevelsStore.getState().levels;
  // This owner has no saveFailed flag. Refuse a failed read/write instead of
  // exporting the empty/default map that its tolerant reader can expose.
  const storedLevels = window.localStorage.getItem(NOTIFICATION_LEVELS_STORAGE_KEY);
  if (storedLevels !== null && new TextEncoder().encode(storedLevels).byteLength > 65_536) {
    throw { code: "account_export_preferences_unavailable" };
  }
  const parsedLevels = storedLevels === null ? { levels: {} as Readonly<Record<string, string>> } : parseNotificationLevels(JSON.parse(storedLevels));
  if (parsedLevels === null || Object.keys(parsedLevels.levels).length !== Object.keys(levels).length
    || Object.entries(levels).some(([space, level]) => parsedLevels.levels[space] !== level)) {
    throw { code: "account_export_preferences_unavailable" };
  }
  const spaces = new Map<string, number>();
  for (const [spaceId, level] of Object.entries(levels)) spaces.set(spaceId, level === "all" ? 1 : 2);
  for (const spaceId of notifications.preferences.mutedSpaces) spaces.set(spaceId, 3);
  const documents = [
    { key: "appearance", value: JSON.stringify(appearance.committed) },
    { key: "notifications", value: JSON.stringify(notifications.preferences) },
    { key: "notification-levels", value: JSON.stringify({ version: 1, levels }) },
    { key: "interface-sounds", value: JSON.stringify(sounds.preferences) },
    { key: "idle-lock", value: JSON.stringify(lock.preferences) },
    { key: "link-policy", value: JSON.stringify({ version: 1, previews: links.policy.previews, trusted: { [accountId]: links.policy.trusted[accountId] ?? [] } }) },
  ];
  // Optional persisted UI choices are preserved as explicit null when absent. Storage
  // failure refuses export instead of quietly asserting no stored preferences.
  for (const [key, storage] of [
    ["voice-shortcut", "hub.voice.pushToTalkShortcut.v1"],
    ["go-live", "hub.screenShare.goLive.v1"],
    ["ui-layout", storageKey(accountId)],
  ] as const) {
    const value = window.localStorage.getItem(storage);
    documents.push({ key, value: value === null ? "null" : JSON.stringify(JSON.parse(value)) });
  }
  for (const document of documents) {
    if (new TextEncoder().encode(document.value).byteLength > 512 * 1024) throw { code: "account_export_preferences_invalid" };
  }
  return { accountId, language, theme: appearance.committed.schemePreference, documents,
    spaces: Array.from(spaces, ([spaceId, notification]) => ({ spaceId, notification })).sort((a, b) => a.spaceId.localeCompare(b.spaceId)) };
}
export async function exportAccountBackup(accountId: string, language: LocalePreference, rootPassword: string): Promise<AccountExportResult> {
  try {
    const input = captureAccountPreferences(accountId, language);
    const result = await invoke<unknown>("export_account_backup", { input, rootPassword: rootPassword.length === 0 ? null : rootPassword });
    if (result === null) return { kind: "cancelled" };
    if (typeof result !== "object" || result === null || !("destination" in result) || !("durable" in result)
      || typeof result.destination !== "string" || result.destination.length === 0 || typeof result.durable !== "boolean") throw { code: "account_export_write_failed" };
    return { kind: "saved", destination: result.destination, durable: result.durable };
  } catch (error) { return { kind: "failed", code: commandErrorCode(error) }; }
}
