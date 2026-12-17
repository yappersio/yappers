import { assertNativeCounter } from "../../bridge/sessionBinding";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { invoke } from "@tauri-apps/api/core";
import { appearanceStore } from "../../state/appearance/appearanceStore";
import { APPEARANCE_STORAGE_KEY, parseAppearance } from "../../state/appearance/appearanceSchema";
import {
  notificationPreferencesStore, NOTIFICATION_PREFERENCES_STORAGE_KEY, parseNotificationPreferences,
} from "../../app/notifications/notificationPreferences";
import { notificationLevelsStore, NOTIFICATION_LEVELS_STORAGE_KEY, parseNotificationLevels } from "../../app/notifications/notificationLevels";
import {
  uiSoundPreferencesStore, UI_SOUND_PREFERENCES_STORAGE_KEY, parseUISoundPreferences,
} from "../../app/sounds/uiSoundPreferences";
import { lockPreferencesStore, LOCK_PREFERENCES_STORAGE_KEY, parseLockPreferences } from "../lock/lockPreferences";
import { linkPolicyStore, LINK_POLICY_STORAGE_KEY, parseLinkPolicy, readLinkPolicy } from "../messageBody/linkPolicyStore";
import { storageKey } from "../../state/layout/storageAdapter";
import { isLocale } from "../../i18n/locale";
import { writeLocalePreference, type LocalePreference } from "../../i18n/localePreference";
import { commandErrorCode, confirmRestoreBackup, type BackupMergeResult, type RestoreBackupSearch } from "../../bridge/backend";
import { openViaAndroidPicker, saveViaAndroidPicker } from "../../mobile/androidAttachmentActions";
import { accountStorage, deviceStorage, VOICE_SHORTCUT_KEY } from "../../shared/storage/scopedStorage";
import { restoreCopyIdentity } from "../restore/restoreModel";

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
  const storedLevels = accountStorage.getItem(NOTIFICATION_LEVELS_STORAGE_KEY);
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
    { key: "link-policy", value: JSON.stringify({ version: 1, trusted: { [accountId]: links.policy.trusted[accountId] ?? [] } }) },
  ];
  // Optional persisted UI choices are preserved as explicit null when absent. Storage
  // failure refuses export instead of quietly asserting no stored preferences.
  for (const [key, value] of [
    ["voice-shortcut", deviceStorage.getItem(VOICE_SHORTCUT_KEY)],
    ["go-live", accountStorage.getItem("hub.screenShare.goLive.v1")],
    ["ui-layout", accountStorage.getItem(storageKey(accountId))],
  ] as const) {
    documents.push({ key, value: value === null ? "null" : JSON.stringify(JSON.parse(value)) });
  }
  for (const document of documents) {
    if (new TextEncoder().encode(document.value).byteLength > 512 * 1024) throw { code: "account_export_preferences_invalid" };
  }
  return { accountId, language, theme: appearance.committed.schemePreference, documents,
    spaces: Array.from(spaces, ([spaceId, notification]) => ({ spaceId, notification })).sort((a, b) => a.spaceId.localeCompare(b.spaceId)) };
}
function isStaged(value: unknown): value is { destination: string; durable: boolean } {
  return typeof value === "object" && value !== null && "destination" in value && typeof value.destination === "string";
}

export async function exportAccountBackup(accountId: string, language: LocalePreference, rootPassword: string, filterName: string): Promise<AccountExportResult> {
  try {
    const input = captureAccountPreferences(accountId, language);
    const save = () => invoke<unknown>("export_account_backup", { input, rootPassword: rootPassword.length === 0 ? null : rootPassword, filterName });
    // Android: the system picker chooses the document first; the result names it (#pickers).
    const result = !isMobileRuntime() ? await save() : await saveViaAndroidPicker("yappers-account-backup.yabk",
      "application/octet-stream", async () => { const staged = await save(); return isStaged(staged) ? staged : null; })
      .then((saved) => saved === null ? null : { ...saved.receipt, destination: saved.name });
    if (result === null) return { kind: "cancelled" };
    if (typeof result !== "object" || result === null || !("destination" in result) || !("durable" in result)
      || typeof result.destination !== "string" || result.destination.length === 0 || typeof result.durable !== "boolean") throw { code: "account_export_write_failed" };
    return { kind: "saved", destination: result.destination, durable: result.durable };
  } catch (error) { return { kind: "failed", code: commandErrorCode(error) }; }
}

export interface ImportedHistory {
  parts: number;
  entries: number;
  imported: number;
  refused: number;
  incomplete: boolean;
}

export type AccountBackupImportResult =
  | { kind: "skipped"; replacementId: string }
  | { kind: "incomplete"; history: ImportedHistory; finishId: string; ciphertextHash: string; reload: boolean }
  | { kind: "cancelled" }
  | {
      kind: "imported";
      contacts: number;
      waiting: number;
      failed: number;
      spaces: number;
      blocks: number;
      /** Signed records that could not be checked here yet; they stay out. */
      left: number;
      /** The file was older than the newest known backup: settings were kept. */
      older: boolean;
      /** Native settings that did not apply (an unreachable custom relay, for example). */
      skipped: number;
      /** Settings were written; they apply after a reload. */
      reload: boolean;
    }
  | { kind: "failed"; code: string };

type InstalledRestore = Extract<RestoreBackupSearch, { kind: "installed" }>;
type RestoreInstallResult =
  | { kind: "cancelled" }
  | { kind: "incomplete"; history: ImportedHistory }
  | { kind: "finished"; reload: boolean; delivery: InstalledRestore };

const activeImports = new Map<string, "settings" | { identity: string; result: Promise<RestoreInstallResult> }>();

async function runSettingsImport(accountId: string, action: () => Promise<AccountBackupImportResult>): Promise<AccountBackupImportResult> {
  if (activeImports.has(accountId)) return { kind: "failed", code: "account_import_file_changed" };
  activeImports.set(accountId, "settings");
  try {
    return await action();
  } catch (error) {
    return { kind: "failed", code: commandErrorCode(error) };
  } finally {
    activeImports.delete(accountId);
  }
}

interface ImportResponse {
  owner: string;
  finishId: string;
  history: ImportedHistory;
  ciphertextHash: string;
  versionRelation: string;
  contacts: number;
  contactsWaiting: number;
  contactsFailed: number;
  omittedPreferences: number;
  omittedMetadata: number;
  blocks: number;
  spaces: number;
  recordsLeft: number;
  lanesLeft: number;
  preferences: { language: string; theme: string; documents: { key: string; value: string }[] } | null;
  settingsSkipped: string[];
}

function isImportId(id: unknown): id is string {
  return typeof id === "string" && /^\d{1,20}:\d{1,20}$/.test(id);
}

function validHistory(value: unknown): value is ImportedHistory {
  if (!value || typeof value !== "object") return false;
  const history = value as ImportedHistory;
  return [history.parts, history.entries, history.imported, history.refused].every(backupCount)
    && history.parts <= history.entries && (history.parts === 0) === (history.entries === 0)
    && history.imported <= history.entries - history.refused
    && typeof history.incomplete === "boolean" && (!history.refused || history.incomplete);
}

function readImportResponse(accountId: string, value: unknown): ImportResponse {
  if (typeof value !== "object" || value === null) throw { code: "account_import_invalid" };
  const response = value as Record<string, unknown>;
  const counts = [response.contactsWaiting, response.contactsFailed, response.omittedPreferences, response.omittedMetadata, response.contacts, response.blocks, response.spaces, response.recordsLeft, response.lanesLeft];
  if (response.owner !== accountId || !isImportId(response.finishId) || !validHistory(response.history)
    || typeof response.ciphertextHash !== "string" || !/^[0-9a-f]{64}$/.test(response.ciphertextHash)
    || typeof response.versionRelation !== "string" || !["unknown", "newer", "current", "older"].includes(response.versionRelation)
    || !Array.isArray(response.settingsSkipped) || !response.settingsSkipped.every(key => typeof key === "string")
    || !counts.every(backupCount)) {
    throw { code: "account_import_invalid" };
  }
  const preferences = response.preferences as ImportResponse["preferences"];
  if (preferences !== null && (typeof preferences !== "object" || response.versionRelation === "older"
    || typeof preferences.language !== "string" || typeof preferences.theme !== "string"
    || !Array.isArray(preferences.documents) || !preferences.documents.every(item =>
      item && typeof item.key === "string" && typeof item.value === "string"))) {
    throw { code: "account_import_invalid" };
  }
  return value as ImportResponse;
}

type PreferenceDocuments = { key: string; value: string }[];

/** Where an imported document goes: the open account's storage, or the device's own keys. */
type PreferenceStorage = Pick<Storage, "getItem" | "setItem">;

interface StoredDocument {
  storage: PreferenceStorage;
  storageKey: string;
  value: unknown;
}

/**
 * The settings documents of a backup where their owners read them at startup, each checked by
 * its owner's own strict parser first; an unreadable one is left out.
 */
function storedDocuments(accountId: string, documents: PreferenceDocuments, storage: Storage): StoredDocument[] {
  const stored: StoredDocument[] = [];
  const keep = (storageKey: string, value: unknown, target: PreferenceStorage = accountStorage) => {
    if (value !== null) stored.push({ storage: target, storageKey, value });
  };
  for (const { key, value } of documents) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(value);
    } catch {
      continue;
    }
    if (parsed === null) continue;
    switch (key) {
      case "appearance": keep(APPEARANCE_STORAGE_KEY, parseAppearance(parsed)); break;
      case "notifications": keep(NOTIFICATION_PREFERENCES_STORAGE_KEY, parseNotificationPreferences(parsed)); break;
      case "notification-levels": keep(NOTIFICATION_LEVELS_STORAGE_KEY, parseNotificationLevels(parsed)); break;
      case "interface-sounds": keep(UI_SOUND_PREFERENCES_STORAGE_KEY, parseUISoundPreferences(parsed)); break;
      case "idle-lock": keep(LOCK_PREFERENCES_STORAGE_KEY, parseLockPreferences(parsed)); break;
      case "link-policy": {
        // The backup carries the trusted hosts of this account only; the rest stay as they are.
        const document = parseLinkPolicy(parsed);
        if (document === null) break;
        const current = readLinkPolicy(storage);
        keep(LINK_POLICY_STORAGE_KEY, {
          ...current, trusted: { ...current.trusted, [accountId]: document.trusted[accountId] ?? [] },
        });
        break;
      }
      case "voice-shortcut": keep(VOICE_SHORTCUT_KEY, parsed, deviceStorage); break;
      case "go-live": keep("hub.screenShare.goLive.v1", parsed); break;
      case "ui-layout": keep(storageKey(accountId), parsed); break;
      default: break;
    }
  }
  return stored;
}

/**
 * Writes the imported settings documents where their owners read them at startup, and the
 * language. `fillOnly` (a merge of a friend's copy) writes only the documents this device has not
 * set, and keeps the language. Returns how many it wrote.
 */
function installImportedPreferences(accountId: string, preferences: NonNullable<ImportResponse["preferences"]>, fillOnly = false): number {
  const documents = storedDocuments(accountId, preferences.documents, accountStorage)
    .filter((document) => !fillOnly || document.storage.getItem(document.storageKey) === null);
  for (const { storage, storageKey: key, value } of documents) storage.setItem(key, JSON.stringify(value));
  let written = documents.length;
  if (!fillOnly && (preferences.language === "system" || isLocale(preferences.language))) {
    writeLocalePreference(preferences.language);
    written += 1;
  }
  return written;
}

/** How many of a friend's copy's settings documents this device has not set: what a merge fills. */
export function unsetPreferenceDocuments(accountId: string, documents: PreferenceDocuments): number {
  try {
    return storedDocuments(accountId, documents, accountStorage)
      .filter((document) => document.storage.getItem(document.storageKey) === null).length;
  } catch {
    return 0;
  }
}

/**
 * A merged friend's copy: the settings documents this device has not set go where their owners
 * read them. Returns every setting the merge filled, and whether a reload applies them.
 */
export function completeBackupMerge(accountId: string, merged: BackupMergeResult): { settings: number; reload: boolean } {
  let written = 0;
  try {
    written = installImportedPreferences(accountId, merged.preferences, true);
  } catch {
    // Without storage the webview's settings stay as they are; nothing else is lost.
  }
  return { settings: merged.settings + written, reload: written > 0 };
}

/** Write the delivered preferences and await the native acknowledgement before reporting success. */
async function finishDeliveredImport(
  accountId: string, ciphertextHash: string, preferences: ImportResponse["preferences"], current: () => boolean, finishId?: string,
): Promise<boolean | null> {
  if (!current()) return null;
  const reload = preferences !== null && installImportedPreferences(accountId, preferences) > 0;
  await invoke("finish_account_backup_import", { accountId, ciphertextHash, ...(finishId === undefined ? {} : { finishId }) });
  return current() ? reload : null;
}

async function completeImport(accountId: string, value: unknown, current: () => boolean): Promise<AccountBackupImportResult> {
  if (!current()) return { kind: "cancelled" };
  if (value && typeof value === "object" && "replacementId" in value) {
    if (!("owner" in value) || value.owner !== accountId || !isImportId(value.replacementId) || "finishId" in value) {
      throw { code: "account_import_invalid" };
    }
    return { kind: "skipped", replacementId: value.replacementId };
  }
  const response = readImportResponse(accountId, value);
  const { history, finishId, ciphertextHash } = response;
  if (history.incomplete) {
    const reload = response.preferences !== null && installImportedPreferences(accountId, response.preferences) > 0;
    return { kind: "incomplete", history, finishId, ciphertextHash, reload };
  }
  const reload = await finishDeliveredImport(accountId, ciphertextHash, response.preferences, current, finishId);
  if (reload === null) return { kind: "cancelled" };
  return {
    kind: "imported", contacts: response.contacts, waiting: response.contactsWaiting, failed: response.contactsFailed, spaces: response.spaces, blocks: response.blocks,
    left: response.recordsLeft + response.lanesLeft, older: response.versionRelation === "older",
    skipped: response.settingsSkipped.length + response.omittedPreferences + response.omittedMetadata, reload,
  };
}

function rootPasswordArgument(rootPassword: string): string | null {
  return rootPassword.length === 0 ? null : rootPassword;
}

/** Picks a backup file and adopts it into this account; settings come back from the newest one. */
export function importAccountBackup(accountId: string, rootPassword: string, filterName: string, current: () => boolean = () => true): Promise<AccountBackupImportResult> {
  return runSettingsImport(accountId, async () => {
    if (!current()) return { kind: "cancelled" };
    const path = isMobileRuntime() ? await openViaAndroidPicker() : undefined;
    if (path === null || !current()) return { kind: "cancelled" };
    const result = await invoke<unknown>("import_account_backup", { accountId, rootPassword: rootPasswordArgument(rootPassword), filterName, ...(path ? { path } : {}) });
    if (result === null) return { kind: "cancelled" };
    return completeImport(accountId, result, current);
  });
}

/** Explicitly release the encrypted remainder after displaying the admission counts. */
export function discardIncompleteHistory(
  accountId: string, partial: Extract<AccountBackupImportResult, { kind: "incomplete" }>,
): Promise<AccountBackupImportResult> {
  return runSettingsImport(accountId, async () => {
    await invoke("finish_account_backup_import", {
      accountId, ciphertextHash: partial.ciphertextHash, finishId: partial.finishId, discardIncomplete: true,
    });
    return { kind: "cancelled" };
  });
}

export function resumeAccountBackupImport(
  accountId: string, rootPassword: string, replacementId?: string, current: () => boolean = () => true,
): Promise<AccountBackupImportResult> {
  return runSettingsImport(accountId, async () => {
    if (!current()) return { kind: "cancelled" };
    const result = await invoke<unknown>("resume_account_backup_import", {
      accountId, rootPassword: rootPasswordArgument(rootPassword), ...(replacementId ? { replacementId } : {}),
    });
    return completeImport(accountId, result, current);
  });
}

export type RestoreBackupStageResult =
  | { kind: "cancelled" }
  | { kind: "staged" }
  | { kind: "kept_newest" }
  | { kind: "older"; selectionId: string; fileName: string; modifiedAtMs: number | null }
  | { kind: "failed"; code: string };

/** During a restore: picks the backup file to import once the restore finishes. */
export async function stageRestoreAccountBackup(accountId: string, filterName: string): Promise<RestoreBackupStageResult> {
  try {
    const path = isMobileRuntime() ? await openViaAndroidPicker() : undefined;
    if (path === null) return { kind: "cancelled" };
    const result = await invoke<unknown>("stage_restore_account_backup", { accountId, filterName, ...(path ? { path } : {}) });
    if (result === null) return { kind: "cancelled" };
    if (typeof result !== "object") throw { code: "account_import_invalid" };
    const response = result as Record<string, unknown>;
    if (response.kind === "staged" && typeof response.versionCounter === "string" && /^\d{1,20}$/.test(response.versionCounter)) {
      return { kind: "staged" };
    }
    if (response.kind === "older" && typeof response.selectionId === "string" && /^\d{1,20}:\d{1,20}$/.test(response.selectionId)
      && typeof response.fileName === "string" && response.fileName.length <= 1024
      && (response.modifiedAtMs === null || (typeof response.modifiedAtMs === "number" && Number.isSafeInteger(response.modifiedAtMs)
        && response.modifiedAtMs >= 0 && response.modifiedAtMs <= 8_640_000_000_000_000))) {
      return { kind: "older", selectionId: response.selectionId, fileName: response.fileName, modifiedAtMs: response.modifiedAtMs as number | null };
    }
    throw { code: "account_import_invalid" };
  } catch (error) { return { kind: "failed", code: commandErrorCode(error) }; }
}

/** Confirms only the exact locally warned choice; cancellation keeps default newest selection. */
export async function resolveRestoreAccountBackupSelection(selectionId: string, useOlder: boolean): Promise<RestoreBackupStageResult> {
  try {
    const result = await invoke<unknown>("resolve_restore_account_backup_selection", { selectionId, useOlder });
    if (!useOlder && result === null) return { kind: "kept_newest" };
    if (useOlder && typeof result === "string" && /^\d{1,20}$/.test(result)) return { kind: "staged" };
    throw { code: "account_import_invalid" };
  } catch (error) { return { kind: "failed", code: commandErrorCode(error) }; }
}

export interface BackupBuddyStatus {
  accountId: string;
  trusted: boolean;
  trustsBack: boolean;
  /** When this friend last proved it holds the newest backup. */
  verifiedAtMs: number | null;
  /** The size of the copy kept here for this friend. */
  holdingBytes: number | null;
}

export interface AccountBackupStatus {
  importPending: boolean;
  ownBackup: { versionCounter: string; createdAtMs: number; bytes: number } | null;
  buddies: BackupBuddyStatus[];
  /** "Protect my trusted friends: keep and send backups", on by default. */
  enabled: boolean;
  /** A due backup waits for the account key to be unlocked. */
  waitingForUnlock: boolean;
  /** The friends whose backup this device keeps, and the bytes they take. */
  heldForOthers: number;
  heldBytes: number;
  /** No buddy proved it holds the newest backup lately. */
  unverified: boolean;
}

/** What one trust change did; `alreadyKnown` is an honest no-op for the UI. */
export type BackupTrustChange = "recorded" | "alreadyKnown" | "stale";

export interface SetBackupBuddiesResult {
  status: AccountBackupStatus;
  outcome: BackupTrustChange;
}

function backupCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function readStatus(value: unknown): AccountBackupStatus {
  if (typeof value !== "object" || value === null) throw { code: "backup_status_unavailable" };
  const status = value as Record<string, unknown>;
  if (typeof status.importPending !== "boolean" || !Array.isArray(status.buddies) || typeof status.unverified !== "boolean"
    || typeof status.enabled !== "boolean" || typeof status.waitingForUnlock !== "boolean"
    || !backupCount(status.heldForOthers) || !backupCount(status.heldBytes)
    || status.buddies.length > 65_536) {
    throw { code: "backup_status_unavailable" };
  }
  if (status.ownBackup !== null) {
    if (typeof status.ownBackup !== "object"
      || Array.isArray(status.ownBackup)) throw { code: "backup_status_unavailable" };
    const own = status.ownBackup as Record<string, unknown>;
    try { assertNativeCounter(own.versionCounter, "Backup version"); }
    catch { throw { code: "backup_status_unavailable" }; }
    if (!backupCount(own.createdAtMs) || !backupCount(own.bytes)) {
      throw { code: "backup_status_unavailable" };
    }
  }
  for (const buddy of status.buddies as unknown[]) {
    if (typeof buddy !== "object" || buddy === null) throw { code: "backup_status_unavailable" };
    const entry = buddy as Record<string, unknown>;
    if (typeof entry.accountId !== "string" || typeof entry.trusted !== "boolean"
      || typeof entry.trustsBack !== "boolean"
      || (entry.verifiedAtMs !== null && !backupCount(entry.verifiedAtMs))
      || (entry.holdingBytes !== null && !backupCount(entry.holdingBytes))) {
      throw { code: "backup_status_unavailable" };
    }
  }
  return value as AccountBackupStatus;
}

export async function loadAccountBackupStatus(): Promise<AccountBackupStatus> {
  return readStatus(await invoke<unknown>("account_backup_status"));
}

function readTrustChange(value: unknown): BackupTrustChange {
  if (value === "recorded" || value === "alreadyKnown" || value === "stale") return value;
  throw { code: "backup_status_unavailable" };
}

function readSetResult(value: unknown): SetBackupBuddiesResult {
  if (typeof value !== "object" || value === null) throw { code: "backup_status_unavailable" };
  const result = value as Record<string, unknown>;
  return { status: readStatus(result.status), outcome: readTrustChange(result.outcome) };
}

/** Trusts or stops trusting friends with this account's backup; the root signs each change. */
export async function setBackupBuddies(accountId: string, peerAccountIds: string[], trusted: boolean, rootPassword: string): Promise<SetBackupBuddiesResult> {
  return readSetResult(await invoke<unknown>("set_backup_buddies", {
    accountId, peerAccountIds, trusted, rootPassword: rootPasswordArgument(rootPassword),
  }));
}

/** Turns backups to trusted friends on or off; turning off revokes nobody by itself. */
export async function setBackupFriendsEnabled(enabled: boolean): Promise<AccountBackupStatus> {
  return readStatus(await invoke<unknown>("set_backup_friends_enabled", { enabled }));
}

/** Keeps the current settings documents in the backend, for the backups it makes on its own. */
export async function persistBackupPreferences(accountId: string, language: LocalePreference): Promise<void> {
  await invoke("persist_backup_preferences", { input: captureAccountPreferences(accountId, language) });
}

/** Seals a fresh backup for the trusted friends, without a file. */
export async function backUpToBuddies(accountId: string, language: LocalePreference, rootPassword: string): Promise<AccountBackupStatus> {
  const input = captureAccountPreferences(accountId, language);
  return readStatus(await invoke<unknown>("back_up_to_buddies", { input, rootPassword: rootPasswordArgument(rootPassword) }));
}

/** One apply and acknowledgement at a time per account, including across a remount. */
export function completeRestoreBackupInstall(
  accountId: string, installed: InstalledRestore, rootPassword?: string, current: () => boolean = () => true,
): Promise<RestoreInstallResult> {
  const { key } = installed;
  if (key === null || key.owner !== accountId || !current()) return Promise.resolve({ kind: "cancelled" });
  const identity = restoreCopyIdentity(key);
  const running = activeImports.get(accountId);
  if (running !== undefined) {
    if (running !== "settings" && running.identity === identity) return running.result;
    return Promise.reject({ code: "account_import_selection_changed" });
  }
  const result = (async (): Promise<RestoreInstallResult> => {
    const delivery = await confirmRestoreBackup({ kind: "apply", key }, rootPassword);
    if (!current()) return { kind: "cancelled" };
    if (delivery.kind === "changed") throw { code: "account_import_selection_changed" };
    if (delivery.kind !== "installed") throw { code: "account_import_failed" };
    if (delivery.history?.incomplete) return { kind: "incomplete", history: delivery.history };
    const reload = await finishDeliveredImport(accountId, key.ciphertextHash, delivery.preferences, current);
    return reload === null ? { kind: "cancelled" } : { kind: "finished", reload, delivery };
  })().finally(() => activeImports.delete(accountId));
  activeImports.set(accountId, { identity, result });
  return result;
}
