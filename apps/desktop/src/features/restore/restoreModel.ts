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
