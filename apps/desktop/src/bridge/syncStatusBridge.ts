// The content-free sync status: counts, device names and times only, from
// `sync_status` and the `sync-status-changed` event. No message, Space name or
// member ever crosses this bridge.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { BridgeValidationError } from "./commandErrors";
import {
  assertClosedValue,
  assertSafeCount,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

export const SYNC_STATUS_CHANGED_EVENT = "sync-status-changed";

export type SyncConnectionMode = "online_direct" | "online_servers" | "offline";

export interface SyncStatus {
  accountId: string;
  sessionId: number;
  connection: SyncConnectionMode;
  devices: { total: number; syncingWith: string | null };
  spaces: { total: number; catchingUp: number; recordsToFetch: number | null };
  messages: { waiting: number; checkedAtMs: number | null };
  files: {
    uploads: number;
    downloads: number;
    transferredBytes: number;
    totalBytes: number;
  } | null;
  backup: { lastBackupAtMs: number | null; holdingFor: number } | null;
  call: { people: number } | null;
}

/** A device name: one line, bounded, with no control characters. */
function deviceName(value: unknown): string {
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new BridgeValidationError("Sync device name is invalid");
  }
  if ([...value].length > 128 || /[\u0000-\u001f\u007f]/u.test(value)) {
    throw new BridgeValidationError("Sync device name is invalid");
  }
  return value;
}

function time(value: unknown, field: string): number | null {
  if (value === null) return null;
  assertSafeCount(value, field);
  if (value === 0) throw new BridgeValidationError(`${field} is invalid`);
  return value;
}

function countOrNull(value: unknown, field: string): number | null {
  if (value === null) return null;
  assertSafeCount(value, field);
  return value;
}

export function parseSyncStatus(value: unknown): SyncStatus {
  const status = record(value, "Sync status");
  exactKeys(
    status,
    ["accountId", "sessionId", "connection", "devices", "spaces", "messages", "files", "backup", "call"],
    "Sync status",
  );
  if (typeof status.accountId !== "string" || !/^[0-9a-f]{64}$/u.test(status.accountId)) {
    throw new BridgeValidationError("Sync account is invalid");
  }
  assertSafeCount(status.sessionId, "Sync session");
  assertClosedValue(
    status.connection,
    ["online_direct", "online_servers", "offline"] as const,
    "Sync connection",
  );

  const devices = record(status.devices, "Sync devices");
  exactKeys(devices, ["total", "syncingWith"], "Sync devices");
  assertSafeCount(devices.total, "Sync device count", U32_MAX);
  if (devices.total === 0) throw new BridgeValidationError("Sync device count is invalid");
  const syncingWith = devices.syncingWith === null ? null : deviceName(devices.syncingWith);

  const spaces = record(status.spaces, "Sync Spaces");
  exactKeys(spaces, ["total", "catchingUp", "recordsToFetch"], "Sync Spaces");
  assertSafeCount(spaces.total, "Sync Space count", U32_MAX);
  assertSafeCount(spaces.catchingUp, "Sync catching-up count", U32_MAX);
  const recordsToFetch = countOrNull(spaces.recordsToFetch, "Sync record count");

  const messages = record(status.messages, "Sync messages");
  exactKeys(messages, ["waiting", "checkedAtMs"], "Sync messages");
  assertSafeCount(messages.waiting, "Sync waiting count", U32_MAX);
  const checkedAtMs = time(messages.checkedAtMs, "Sync mailbox check");

  let files: SyncStatus["files"] = null;
  if (status.files !== null) {
    const row = record(status.files, "Sync files");
    exactKeys(row, ["uploads", "downloads", "transferredBytes", "totalBytes"], "Sync files");
    assertSafeCount(row.uploads, "Sync upload count", U32_MAX);
    assertSafeCount(row.downloads, "Sync download count", U32_MAX);
    assertSafeCount(row.transferredBytes, "Sync transferred bytes");
    assertSafeCount(row.totalBytes, "Sync total bytes");
    if (row.transferredBytes > row.totalBytes) {
      throw new BridgeValidationError("Sync file bytes disagree");
    }
    if (row.uploads + row.downloads === 0) throw new BridgeValidationError("Sync files are empty");
    files = {
      uploads: row.uploads,
      downloads: row.downloads,
      transferredBytes: row.transferredBytes,
      totalBytes: row.totalBytes,
    };
  }

  let backup: SyncStatus["backup"] = null;
  if (status.backup !== null) {
    const row = record(status.backup, "Sync backup");
    exactKeys(row, ["lastBackupAtMs", "holdingFor"], "Sync backup");
    const lastBackupAtMs = time(row.lastBackupAtMs, "Sync backup time");
    assertSafeCount(row.holdingFor, "Sync held backup count", U32_MAX);
    if (lastBackupAtMs === null && row.holdingFor === 0) {
      throw new BridgeValidationError("Sync backup row is empty");
    }
    backup = { lastBackupAtMs, holdingFor: row.holdingFor };
  }

  let call: SyncStatus["call"] = null;
  if (status.call !== null) {
    const row = record(status.call, "Sync call");
    exactKeys(row, ["people"], "Sync call");
    assertSafeCount(row.people, "Sync call people", U32_MAX);
    if (row.people === 0) throw new BridgeValidationError("Sync call is empty");
    call = { people: row.people };
  }

  return {
    accountId: status.accountId,
    sessionId: status.sessionId,
    connection: status.connection,
    devices: { total: devices.total, syncingWith },
    spaces: { total: spaces.total, catchingUp: spaces.catchingUp, recordsToFetch },
    messages: { waiting: messages.waiting, checkedAtMs },
    files,
    backup,
    call,
  };
}

export async function readSyncStatus(): Promise<SyncStatus> {
  return parseSyncStatus(await invoke<unknown>("sync_status"));
}

export function listenSyncStatusChanged(handler: (status: SyncStatus) => void): Promise<UnlistenFn> {
  return listen<unknown>(SYNC_STATUS_CHANGED_EVENT, (event) => {
    try {
      handler(parseSyncStatus(event.payload));
    } catch (error) {
      if (error instanceof BridgeValidationError) {
        console.error("Sync status event dropped", error);
        return;
      }
      throw error;
    }
  });
}
