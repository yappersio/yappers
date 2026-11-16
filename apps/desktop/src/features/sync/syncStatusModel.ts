// Which rows a sync status shows, and what the logo's own mark says. Pure
// logic only: the popover, the phone sheet and the logo all read this.
import type { SyncConnectionMode, SyncStatus } from "../../bridge/syncStatusBridge";

export type SyncLogoState = "idle" | "syncing" | "attention";

export type SyncStatusRow =
  | { kind: "connection"; mode: SyncConnectionMode }
  | { kind: "devices"; total: number; syncingWith: string | null }
  | { kind: "spaces"; total: number; catchingUp: number; recordsToFetch: number | null }
  | { kind: "messages"; waiting: number; checkedAtMs: number | null }
  | { kind: "files"; uploads: number; downloads: number; fraction: number | null }
  | { kind: "backup"; lastBackupAtMs: number | null; holdingFor: number }
  | { kind: "call"; people: number };

/** The share of all running file bytes done, or null while none is known. */
export function syncFileFraction(files: NonNullable<SyncStatus["files"]>): number | null {
  if (files.totalBytes <= 0) return null;
  return Math.min(1, Math.max(0, files.transferredBytes / files.totalBytes));
}

/** Only the rows that apply, in the order the popover shows them. */
export function syncStatusRows(status: SyncStatus): SyncStatusRow[] {
  const rows: SyncStatusRow[] = [
    { kind: "connection", mode: status.connection },
    {
      kind: "devices",
      total: status.devices.total,
      syncingWith: status.devices.syncingWith,
    },
  ];
  if (status.spaces.total > 0 || status.spaces.catchingUp > 0) {
    rows.push({
      kind: "spaces",
      total: status.spaces.total,
      catchingUp: status.spaces.catchingUp,
      recordsToFetch: status.spaces.recordsToFetch,
    });
  }
  if (status.messages.waiting > 0 || status.messages.checkedAtMs !== null) {
    rows.push({
      kind: "messages",
      waiting: status.messages.waiting,
      checkedAtMs: status.messages.checkedAtMs,
    });
  }
  if (status.files !== null) {
    rows.push({
      kind: "files",
      uploads: status.files.uploads,
      downloads: status.files.downloads,
      fraction: syncFileFraction(status.files),
    });
  }
  if (status.backup !== null) {
    rows.push({
      kind: "backup",
      lastBackupAtMs: status.backup.lastBackupAtMs,
      holdingFor: status.backup.holdingFor,
    });
  }
  if (status.call !== null) {
    rows.push({ kind: "call", people: status.call.people });
  }
  return rows;
}

/** The logo's quiet mark: nothing while idle, a ring while syncing, a dot for a problem. */
export function syncLogoState(
  status: SyncStatus | null,
  failed = false,
): SyncLogoState {
  if (status === null || failed) return "idle";
  if (status.connection === "offline") return "attention";
  const working =
    status.devices.syncingWith !== null ||
    status.spaces.catchingUp > 0 ||
    status.messages.waiting > 0 ||
    status.files !== null ||
    status.call !== null;
  return working ? "syncing" : "idle";
}
