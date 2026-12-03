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
export interface StorageYapp {
  instance: string;
  name: string;
  scopeKey: string;
  chat: string;
  bytes: number;
  updatedAtMs: number;
  declaredQuotaBytes: number | null;
  effectiveQuotaBytes: number;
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
}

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
  exactKeys(dto, ["capturedAtMs", "totalBytes", "partial", "byScope", "byKind", "files", "yapps", "unsharedScopes"], "Storage snapshot");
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
    exactKeys(row, ["instance", "name", "scopeKey", "chat", "bytes", "updatedAtMs", "declaredQuotaBytes", "effectiveQuotaBytes"], "Storage Yapp");
    assertSafeCount(row.bytes, "Storage Yapp bytes");
    assertSafeCount(row.updatedAtMs, "Storage Yapp updated time");
    assertSafeCount(row.effectiveQuotaBytes, "Storage Yapp quota");
    return {
      instance: text(row.instance, "Storage Yapp instance"), name: text(row.name, "Storage Yapp name"),
      scopeKey: text(row.scopeKey, "Storage Yapp scope"), chat: text(row.chat, "Storage Yapp chat"),
      bytes: row.bytes, updatedAtMs: row.updatedAtMs,
      declaredQuotaBytes: optionalCount(row.declaredQuotaBytes, "Storage Yapp declared quota"),
      effectiveQuotaBytes: row.effectiveQuotaBytes,
    } satisfies StorageYapp;
  });
  return {
    capturedAtMs: dto.capturedAtMs, totalBytes: dto.totalBytes, partial: dto.partial,
    byScope, byKind, files, yapps,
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
