// Settings > Storage: the validated wire shape of the host's local storage
// snapshot and the three actions the file browser offers. The host owns every
// rule; this module checks the shape before the screen sees it.

import { invoke } from "@tauri-apps/api/core";

import type { NativeSessionBinding } from "./sessionBinding";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

export const STORAGE_KINDS = [
  "attachments",
  "stickers",
  "avatars_covers",
  "yapp_state",
  "caches",
] as const;
export type StorageKind = (typeof STORAGE_KINDS)[number];

export interface StorageScopeUsage {
  key: string;
  name: string;
  files: number;
  bytes: number;
}
export interface StorageKindUsage {
  kind: StorageKind;
  files: number;
  bytes: number;
}
export interface StorageFile {
  key: string;
  scopeKey: string;
  kind: StorageKind;
  chat: string;
  name: string;
  mediaType: string;
  bytes: number;
  dateMs: number;
  ownUpload: boolean;
  lastKnownHolder: boolean;
  unshared: boolean;
  removable: boolean;
  canDelete: boolean;
  needsConfirmation: boolean;
}
export const STORAGE_YAPP_CONTEXTS = ["dm", "channel", "room"] as const;
export type StorageYappContext = (typeof STORAGE_YAPP_CONTEXTS)[number];
/** One Yapp's data on this device. `bytes` (state plus webview storage) is what "Delete data" frees. */
export interface StorageYapp {
  instance: string;
  name: string;
  iconHash: string | null;
  context: StorageYappContext;
  scopeKey: string;
  chat: string;
  bytes: number;
  stateBytes: number;
  webStorageBytes: number;
  /** Its share of the bundle this device holds; the bundle stays with its message. */
  bundleBytes: number;
  createdAtMs: number;
  lastOpenedAtMs: number | null;
  /** This device hosts it: the automatic cleanup never touches it. */
  hosted: boolean;
}
/** What the automatic Yapp data cleanup did since the app started. */
export interface YappCleanupSummary {
  lastPassAtMs: number | null;
  freedBytes: number;
  cleaned: number;
}
export interface StorageSnapshot {
  capturedAtMs: number;
  totalBytes: number;
  partial: boolean;
  byScope: StorageScopeUsage[];
  byKind: StorageKindUsage[];
  files: StorageFile[];
  yapps: StorageYapp[];
  unsharedScopes: string[];
  yappCleanup: YappCleanupSummary;
}

const HEX_ID = /^[0-9a-f]{32}$|^[0-9a-f]{64}$/;

function text(value: unknown, field: string): string {
  if (typeof value !== "string") throw new Error(`${field} is invalid`);
  return value;
}

function optionalCount(value: unknown, field: string): number | null {
  if (value === null) return null;
  assertSafeCount(value, field);
  return value;
}

export function parseStorageSnapshot(value: unknown): StorageSnapshot {
  const dto = record(value, "Storage snapshot");
  exactKeys(dto, ["capturedAtMs", "totalBytes", "partial", "byScope", "byKind", "files", "yapps", "unsharedScopes", "yappCleanup"], "Storage snapshot");
  assertSafeCount(dto.capturedAtMs, "Storage captured time");
  assertSafeCount(dto.totalBytes, "Storage total bytes");
  assertBoolean(dto.partial, "Storage partial");
  const byScope = array(dto.byScope, "Storage usage by chat").map((entry) => {
    const row = record(entry, "Storage chat usage");
    exactKeys(row, ["key", "name", "files", "bytes"], "Storage chat usage");
    assertSafeCount(row.files, "Storage chat file count");
    assertSafeCount(row.bytes, "Storage chat bytes");
    return { key: text(row.key, "Storage chat key"), name: text(row.name, "Storage chat name"), files: row.files, bytes: row.bytes };
  });
  const byKind = array(dto.byKind, "Storage usage by kind").map((entry) => {
    const row = record(entry, "Storage kind usage");
    exactKeys(row, ["kind", "files", "bytes"], "Storage kind usage");
    assertClosedValue(row.kind, STORAGE_KINDS, "Storage kind");
    assertSafeCount(row.files, "Storage kind file count");
    assertSafeCount(row.bytes, "Storage kind bytes");
    return { kind: row.kind, files: row.files, bytes: row.bytes };
  });
  const files = array(dto.files, "Storage files").map((entry) => {
    const row = record(entry, "Storage file");
    exactKeys(row, ["key", "scopeKey", "kind", "chat", "name", "mediaType", "bytes", "dateMs", "ownUpload", "lastKnownHolder", "unshared", "removable", "canDelete", "needsConfirmation"], "Storage file");
    assertClosedValue(row.kind, STORAGE_KINDS, "Storage file kind");
    assertSafeCount(row.bytes, "Storage file bytes");
    assertSafeCount(row.dateMs, "Storage file date");
    for (const field of ["ownUpload", "lastKnownHolder", "unshared", "removable", "canDelete", "needsConfirmation"] as const) {
      assertBoolean(row[field], `Storage file ${field}`);
    }
    return {
      key: text(row.key, "Storage file key"), scopeKey: text(row.scopeKey, "Storage file scope"), kind: row.kind,
      chat: text(row.chat, "Storage file chat"), name: text(row.name, "Storage file name"),
      mediaType: text(row.mediaType, "Storage file media type"), bytes: row.bytes, dateMs: row.dateMs,
      ownUpload: row.ownUpload === true, lastKnownHolder: row.lastKnownHolder === true,
      unshared: row.unshared === true, removable: row.removable === true,
      canDelete: row.canDelete === true, needsConfirmation: row.needsConfirmation === true,
    } satisfies StorageFile;
  });
  const yapps = array(dto.yapps, "Storage Yapps").map((entry) => {
    const row = record(entry, "Storage Yapp");
    exactKeys(row, ["instance", "name", "iconHash", "context", "scopeKey", "chat", "bytes", "stateBytes",
      "webStorageBytes", "bundleBytes", "createdAtMs", "lastOpenedAtMs", "hosted"], "Storage Yapp");
    assertClosedValue(row.context, STORAGE_YAPP_CONTEXTS, "Storage Yapp context");
    for (const field of ["bytes", "stateBytes", "webStorageBytes", "bundleBytes", "createdAtMs"] as const) {
      assertSafeCount(row[field], `Storage Yapp ${field}`);
    }
    assertBoolean(row.hosted, "Storage Yapp hosted");
    const instance = text(row.instance, "Storage Yapp instance");
    if (!HEX_ID.test(instance)) throw new Error("Storage Yapp instance is invalid");
    const iconHash = row.iconHash === null ? null : text(row.iconHash, "Storage Yapp icon");
    if (iconHash !== null && !HEX_ID.test(iconHash)) throw new Error("Storage Yapp icon is invalid");
    return {
      instance, name: text(row.name, "Storage Yapp name"), iconHash, context: row.context,
      scopeKey: text(row.scopeKey, "Storage Yapp scope"), chat: text(row.chat, "Storage Yapp chat"),
      bytes: row.bytes as number, stateBytes: row.stateBytes as number,
      webStorageBytes: row.webStorageBytes as number, bundleBytes: row.bundleBytes as number,
      createdAtMs: row.createdAtMs as number,
      lastOpenedAtMs: optionalCount(row.lastOpenedAtMs, "Storage Yapp opened time"),
      hosted: row.hosted === true,
    } satisfies StorageYapp;
  });
  const cleanup = record(dto.yappCleanup, "Storage Yapp cleanup");
  exactKeys(cleanup, ["lastPassAtMs", "freedBytes", "cleaned"], "Storage Yapp cleanup");
  assertSafeCount(cleanup.freedBytes, "Storage Yapp cleanup freed bytes");
  assertSafeCount(cleanup.cleaned, "Storage Yapp cleanup count");
  const yappCleanup: YappCleanupSummary = {
    lastPassAtMs: optionalCount(cleanup.lastPassAtMs, "Storage Yapp cleanup time"),
    freedBytes: cleanup.freedBytes, cleaned: cleanup.cleaned,
  };
  return {
    capturedAtMs: dto.capturedAtMs, totalBytes: dto.totalBytes, partial: dto.partial,
    byScope, byKind, files, yapps, yappCleanup,
    unsharedScopes: array(dto.unsharedScopes, "Storage unshared scopes").map((entry, index) =>
      text(entry, `Storage unshared scope ${index}`)),
  };
}

export async function storageSnapshot(): Promise<StorageSnapshot> {
  return parseStorageSnapshot(await invoke<unknown>("storage_snapshot"));
}

export interface StorageDeleteItem { key: string; name: string; mediaType: string; bytes: number }
export interface StorageDeleteResult { removed: number; failed: number }

export async function storageDelete(
  binding: NativeSessionBinding,
  items: readonly StorageDeleteItem[],
  confirmLastCopy: boolean,
): Promise<StorageDeleteResult> {
  const value = record(await invoke<unknown>("storage_delete", { binding, input: { items, confirmLastCopy } }), "Storage delete");
  exactKeys(value, ["removed", "failed"], "Storage delete");
  assertSafeCount(value.removed, "Storage removed count");
  assertSafeCount(value.failed, "Storage failed count");
  return { removed: value.removed, failed: value.failed };
}

export async function storageUnshare(kind: "file" | "chat", key: string, unshared: boolean): Promise<void> {
  await invoke("storage_unshare", { input: { kind, key, unshared } });
}

export interface StoragePruneInput {
  olderThanAgeMs: number | null;
  targetBytes: number | null;
  scopeKey: string | null;
  kind: StorageKind | null;
}
export interface StoragePruneResult { removed: number; failed: number; freedBytes: number }

export async function storagePrune(binding: NativeSessionBinding, input: StoragePruneInput): Promise<StoragePruneResult> {
  const value = record(await invoke<unknown>("storage_prune", { binding, input }), "Storage prune");
  exactKeys(value, ["removed", "failed", "freedBytes"], "Storage prune");
  assertSafeCount(value.removed, "Storage pruned count");
  assertSafeCount(value.failed, "Storage prune failed count");
  assertSafeCount(value.freedBytes, "Storage freed bytes");
  return { removed: value.removed, failed: value.failed, freedBytes: value.freedBytes };
}

export interface StorageYappDeleteResult { cleared: number; failed: number; freedBytes: number }

/**
 * Clears the local data of the listed Yapps on this device, or of every Yapp with `all`. The
 * messages stay; reopening a Yapp starts from its shared state again.
 */
export async function storageYappDelete(
  target: { instances: readonly string[] } | { all: true },
): Promise<StorageYappDeleteResult> {
  const input = "all" in target ? { instances: [], all: true } : { instances: [...target.instances], all: false };
  const value = record(await invoke<unknown>("storage_yapp_delete", { input }), "Storage Yapp delete");
  exactKeys(value, ["cleared", "failed", "freedBytes"], "Storage Yapp delete");
  assertSafeCount(value.cleared, "Storage Yapp cleared count");
  assertSafeCount(value.failed, "Storage Yapp failed count");
  assertSafeCount(value.freedBytes, "Storage Yapp freed bytes");
  return { cleared: value.cleared, failed: value.failed, freedBytes: value.freedBytes };
}
