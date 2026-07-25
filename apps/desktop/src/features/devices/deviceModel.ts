import type {
  AccountSnapshot,
  DeviceSnapshot,
} from "../../bridge/backend";

export interface DevicesProjection {
  accountId: string;
  localDeviceId: string;
  localDeviceGeneration: number;
  isAdmin: boolean;
  manifestId: string;
  devices: readonly DeviceSnapshot[];
}

export interface DeviceTarget {
  deviceId: string;
  deviceGeneration: number;
}

const statusOrder: Record<DeviceSnapshot["status"], number> = {
  active: 0,
  inactive: 1,
  conflict: 2,
  revoked: 3,
};

export function projectReadyDevices(
  account: AccountSnapshot,
): DevicesProjection | null {
  if (account.state !== "ready" || account.backupPending) return null;
  return {
    accountId: account.accountId,
    localDeviceId: account.deviceId,
    localDeviceGeneration: account.deviceGeneration,
    isAdmin: account.isAdmin,
    manifestId: account.devices.manifestId,
    devices: account.devices.items,
  };
}

export function deviceTargetKey(target: DeviceTarget): string {
  return `${target.deviceId}:${target.deviceGeneration}`;
}

export function sameDeviceTarget(
  left: DeviceTarget,
  right: DeviceTarget,
): boolean {
  return deviceTargetKey(left) === deviceTargetKey(right);
}

export function findProjectedDevice(
  projection: DevicesProjection,
  target: DeviceTarget,
): DeviceSnapshot | null {
  return (
    projection.devices.find(
      (device) =>
        device.deviceId === target.deviceId &&
        device.deviceGeneration === target.deviceGeneration,
    ) ?? null
  );
}

export function orderedDevices(
  devices: readonly DeviceSnapshot[],
): DeviceSnapshot[] {
  return [...devices].sort(
    (left, right) =>
      Number(right.isLocal) - Number(left.isLocal) ||
      statusOrder[left.status] - statusOrder[right.status] ||
      left.deviceId.localeCompare(right.deviceId) ||
      left.deviceGeneration - right.deviceGeneration,
  );
}

export function deviceStateCounts(
  devices: readonly DeviceSnapshot[],
): Record<DeviceSnapshot["status"], number> {
  return devices.reduce(
    (counts, device) => {
      counts[device.status] += 1;
      return counts;
    },
    { active: 0, inactive: 0, conflict: 0, revoked: 0 },
  );
}

export function deviceOrbitProjection(
  devices: readonly DeviceSnapshot[],
  maxOrbitItems = 6,
): {
  orbitDevices: DeviceSnapshot[];
  hiddenCount: number;
} {
  const remote = orderedDevices(devices).filter((device) => !device.isLocal);
  if (remote.length <= maxOrbitItems) {
    return { orbitDevices: remote, hiddenCount: 0 };
  }
  const visibleDeviceCount = Math.max(0, maxOrbitItems - 1);
  return {
    orbitDevices: remote.slice(0, visibleDeviceCount),
    hiddenCount: remote.length - visibleDeviceCount,
  };
}
