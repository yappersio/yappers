// #32/#34: the pure rules of the restore step and the unused-device strip.

import type { DeviceSnapshot, OwnDeviceReview, RestoreBackupSearch } from "../../bridge/backend";

/** Whether the backup search holds the person on the restore step: right after a restore from the words. */
export function restoreStepHolds(status: RestoreBackupSearch | null): boolean {
  if (status === null) return false;
  switch (status.kind) {
    case "searching":
      return status.foreground;
    case "found":
    case "needs_unlock":
    case "installed":
      return true;
    default:
      return false;
  }
}

export type RestorePhase = "idle" | "backup" | "devices" | "done";

/** How often the restore step reads the search's state while it shows. */
export const RESTORE_STEP_POLL_MS = 2_000;

/**
 * G7-03: how often the restore owner reads the search's state on its own, or null for never. Every
 * change of the search publishes an account invalidation, which reads it too; this only keeps the
 * restore step's progress fresh while it shows a search still running.
 */
export function restorePollMs(phase: RestorePhase, status: RestoreBackupSearch | null): number | null {
  if (phase !== "backup" || status === null) return null;
  switch (status.kind) {
    case "searching":
    case "found":
    case "needs_unlock":
      return RESTORE_STEP_POLL_MS;
    default:
      return null;
  }
}

/**
 * G1-01: runs `read` one at a time. A call while one runs gets one more run after it, never a
 * second at once, so an older answer can never land after a newer one. A failed run ends quietly.
 */
export function coalescedReads(read: () => Promise<void>): () => Promise<void> {
  let running: Promise<void> | null = null;
  let again = false;
  return () => {
    if (running !== null) {
      again = true;
      return running;
    }
    running = (async () => {
      try {
        do {
          again = false;
          try {
            await read();
          } catch {
            // The next call or invalidation reads again.
          }
        } while (again);
      } finally {
        running = null;
      }
    })();
    return running;
  };
}

/** The devices the review step pre-selects for removal: the unused ones. */
export function preselectedDevices(devices: readonly OwnDeviceReview[]): Set<string> {
  return new Set(devices.filter((device) => device.unused).map((device) => device.deviceId));
}

/** The account's other devices the strip names: unused, not removed. */
export function unusedDevices(devices: readonly DeviceSnapshot[]): DeviceSnapshot[] {
  return devices.filter((device) => !device.isLocal && device.status !== "revoked" && device.unused === true);
}

/** The devices the Settings summary counts: every one not removed. */
export function countedDevices(devices: readonly DeviceSnapshot[]): number {
  return devices.filter((device) => device.status !== "revoked").length;
}
