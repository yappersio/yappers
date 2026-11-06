// #32/#34: the pure rules of the restore step and the unused-device strip.

import type { DeviceSnapshot, OwnDeviceReview, RestoreAskPhase, RestoreBackupSearch } from "../../bridge/backend";
import { friendCodeToLookUp } from "../people/friendCodePreview";
import { parseInviteInput } from "../shortCodes/shortCode";

/**
 * Whether the backup search holds the person on the restore step: right after a restore from the words.
 * An installed copy holds once: `continuedVersion` is the installed version the person already went on
 * from in this window session (#65: a reload must not walk them through the step again).
 */
export function restoreStepHolds(status: RestoreBackupSearch | null, continuedVersion: string | null = null): boolean {
  if (status === null) return false;
  switch (status.kind) {
    case "searching":
      return status.foreground;
    case "found":
    case "needs_unlock":
      return true;
    case "installed":
      return status.version !== continuedVersion;
    default:
      return false;
  }
}

export type RestorePhase = "idle" | "backup" | "devices" | "done";

/** How often the restore step reads the search's state while it shows. */
export const RESTORE_STEP_POLL_MS = 2_000;
/** #59: how often the search's state is read while a direct ask of a friend runs. */
export const RESTORE_ASK_POLL_MS = 1_000;

/**
 * G7-03: how often the restore owner reads the search's state on its own, or null for never. Every
 * change of the search publishes an account invalidation, which reads it too; this only keeps the
 * restore step's progress fresh while it shows a search still running.
 */
export function restorePollMs(phase: RestorePhase, status: RestoreBackupSearch | null, asking = false): number | null {
  // #59: a direct ask's phases come only from these reads.
  if (asking) return RESTORE_ASK_POLL_MS;
  if (phase !== "backup" || status === null) return null;
  switch (status.kind) {
    case "searching":
    case "found":
    case "needs_unlock":
    case "asking":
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

/**
 * #59: whether "Get your backup from a trusted friend" opens by itself: on a device restored from
 * the recovery words, until the person dismissed or finished it, while no copy is found, installing
 * or installed.
 */
export function askOffersItself(available: boolean, dismissed: boolean, status: RestoreBackupSearch | null): boolean {
  if (!available || dismissed || status === null) return false;
  switch (status.kind) {
    case "none":
    case "searching":
      return true;
    case "ended":
      return !status.installed;
    default:
      return false;
  }
}

/** #59: the ask's phase to show: the search's own while it reads `asking`, else still connecting. */
export function askPhase(status: RestoreBackupSearch | null): RestoreAskPhase {
  return status?.kind === "asking" ? status.phase : "connecting";
}

/**
 * #59: the friend code the ask sends for what the field holds (a short code in its displayed form,
 * or a permanent code), or null for text that is no friend code.
 */
export function askCode(text: string): string | null {
  return friendCodeToLookUp(parseInviteInput(text));
}

/** #59: the one line Settings shows for the search, or null when there is nothing to say. */
export type SearchSummary = "searching" | "restoring" | "waiting" | "restored" | "not_found";

export function searchSummary(status: RestoreBackupSearch | null): SearchSummary | null {
  if (status === null) return null;
  switch (status.kind) {
    case "searching":
      return "searching";
    case "found":
    case "asking":
      return "restoring";
    case "needs_unlock":
    case "confirm_install":
      return "waiting";
    case "installed":
      return "restored";
    case "ended":
      return status.installed ? "restored" : "not_found";
    case "none":
      return "not_found";
  }
}
