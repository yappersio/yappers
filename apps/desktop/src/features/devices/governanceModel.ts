import type {
  DeviceRevokeResponse,
  DeviceSnapshot,
} from "../../bridge/backend";
import type { DeviceTarget } from "./deviceModel";

export function canRevokeDevice(
  device: DeviceSnapshot,
  isAdmin: boolean,
): boolean {
  return isAdmin && !device.isLocal && device.status === "active";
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

export function revokeCommittedDegraded(
  response: DeviceRevokeResponse,
  freshSnapshotFailed: boolean,
): boolean {
  return (
    response.viewRefreshDegraded ||
    response.networkRefreshFailed ||
    response.snapshotRefreshFailed ||
    freshSnapshotFailed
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
