import type {
  DeviceRevokeResponse,
  DeviceSnapshot,
} from "../../bridge/backend";
import type { DeviceTarget } from "./deviceModel";

/**
 * What the revoke section of a device's panel says, and whether it offers the
 * button: `revoke` offers it; every other note explains why it does not.
 */
export type RevokeNote =
  | "revoke"
  | "local"
  | "revoked"
  | "unavailable"
  | "needs-admin";

export function revokeNote(
  device: DeviceSnapshot,
  isAdmin: boolean,
): RevokeNote {
  if (device.isLocal) return "local";
  if (device.status === "revoked") return "revoked";
  if (device.status !== "active") return "unavailable";
  return isAdmin ? "revoke" : "needs-admin";
}

export function canRevokeDevice(
  device: DeviceSnapshot,
  isAdmin: boolean,
): boolean {
  return revokeNote(device, isAdmin) === "revoke";
}

export function revokeResponseMatchesTarget(
  response: DeviceRevokeResponse,
  target: DeviceTarget,
): boolean {
  return (
    response.deviceId === target.deviceId &&
    response.deviceGeneration === target.deviceGeneration
  );
}

export function revokeProjectionDegraded(
  response: DeviceRevokeResponse,
  freshSnapshotFailed: boolean,
): boolean {
  return (
    response.viewRefreshDegraded ||
    response.snapshotRefreshFailed ||
    freshSnapshotFailed
  );
}
