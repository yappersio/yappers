// Settings > Storage's "Free up space" (UF-2). Mirrors the two commands registered from
// `src-tauri/src/storage_compaction_commands.rs`, whose state methods live in
// `src-tauri/src/state/storage_compaction.rs`: the store file's size and what the last
// startup compaction did, and a request that the next start runs one. The request changes
// nothing now; the compaction runs behind the startup's "optimising storage" phase.

import { invoke } from "@tauri-apps/api/core";

import {
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

/** What the last startup compaction did (`CompactionOutcome` in `hub-store`). */
export const STORAGE_COMPACTION_OUTCOMES = [
  "started",
  "compacted",
  "too_large",
  "not_worth",
] as const;
export type StorageCompactionOutcome = (typeof STORAGE_COMPACTION_OUTCOMES)[number];

/** What `storage_compaction_status` answers. */
export interface StorageCompactionStatus {
  /** The store database file's size now. */
  fileBytes: number;
  /** A compaction waits for the next start. */
  requested: boolean;
  /** The last attempt: `started` means it never finished. */
  lastOutcome: StorageCompactionOutcome | null;
  /** When a compaction last finished. */
  lastCompactedAtMs: number | null;
}

/** The status the backend sent, checked; anything else is a validation error. */
export function parseStorageCompactionStatus(value: unknown): StorageCompactionStatus {
  const status = record(value, "Storage compaction status");
  exactKeys(
    status,
    ["fileBytes", "requested", "lastOutcome", "lastCompactedAtMs"],
    "Storage compaction status",
  );
  assertSafeCount(status.fileBytes, "Storage compaction status fileBytes");
  assertBoolean(status.requested, "Storage compaction status requested");
  const lastOutcome = status.lastOutcome;
  if (lastOutcome !== null) {
    assertClosedValue(
      lastOutcome,
      STORAGE_COMPACTION_OUTCOMES,
      "Storage compaction status lastOutcome",
    );
  }
  const lastCompactedAtMs = status.lastCompactedAtMs;
  if (lastCompactedAtMs !== null) {
    assertSafeCount(lastCompactedAtMs, "Storage compaction status lastCompactedAtMs");
  }
  return {
    fileBytes: status.fileBytes,
    requested: status.requested,
    lastOutcome,
    lastCompactedAtMs,
  };
}

/** The store file's size and what the last startup compaction did. */
export async function getStorageCompactionStatus(): Promise<StorageCompactionStatus> {
  return invoke<unknown>("storage_compaction_status").then(parseStorageCompactionStatus);
}

/** Asks for a compaction at the next start. Refused with `app_locked` while the app is locked. */
export async function requestStorageCompaction(): Promise<void> {
  await invoke<unknown>("request_storage_compaction");
}
