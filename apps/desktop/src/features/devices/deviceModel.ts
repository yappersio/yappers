import type {
  AccountSnapshot,
  DeviceSnapshot,
} from "../../bridge/backend";
import type { MessageCatalog } from "../../i18n/types";
import type { LinkEdge, LinkNode } from "../../shared/theme/decorSlots";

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
  pending: 1,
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

/** How many leading characters of its id name a device. */
const DEVICE_LABEL_LENGTH = 7;

/**
 * A device's fallback name: the first characters of its id, for a device whose machine name this
 * machine does not know. A hex id's start tells devices apart at a glance where the middle-cut id
 * (`shortId`) would not fit a narrow panel's title.
 */
export function deviceLabel(deviceId: string): string {
  return deviceId.slice(0, DEVICE_LABEL_LENGTH);
}

type NamedDevice = Pick<DeviceSnapshot, "deviceId" | "isLocal" | "name">;

/**
 * A device's name wherever the interface lists devices (the ledger and map, the inspector, Home,
 * People, the command palette): "This device" for the one in use, else its machine's name when
 * this machine knows it, else "Another device", numbered when the account has several such
 * devices. `devices` is the account's whole list, so the numbers are the same in every view and
 * the same device never reads two ways; an id is never shown.
 */
export function deviceDisplayName(
  device: NamedDevice,
  devices: readonly NamedDevice[],
  text: Pick<MessageCatalog["devices"], "localDevice" | "otherDevice">,
): string {
  if (device.isLocal) return text.localDevice;
  if (device.name != null) return device.name;
  const unnamed = [
    ...new Set(
      devices.filter((item) => !item.isLocal && item.name == null).map((item) => item.deviceId),
    ),
  ].sort();
  const index = unnamed.indexOf(device.deviceId);
  return text.otherDevice(unnamed.length > 1 && index >= 0 ? index + 1 : null);
}

export function deviceTargetKey(target: DeviceTarget): string {
  return `${target.deviceId}:${target.deviceGeneration}`;
}

/**
 * The selected device while the phone's one side panel is open; closing that panel returns to
 * the list, so a closed panel never leaves a stale device detail behind. Outside the phone's
 * overlay panel (docked desktop column, no panel host) the selection stays as it was.
 */
export function selectedDeviceAfterPanel(
  selected: DeviceTarget | null,
  mobile: boolean,
  panelOverlay: boolean,
  panelShown: boolean,
): DeviceTarget | null {
  return mobile && panelOverlay && !panelShown ? null : selected;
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
    { active: 0, pending: 0, inactive: 0, conflict: 0, revoked: 0 },
  );
}

/** This device's node id in every device link map. */
export const SELF_DEVICE_NODE_ID = "self";

/**
 * A device link map (the `LinkMap` slot on Home and Devices): this device
 * (`selfLabel`) at the centre and each of `devices` other than it around
 * it. Devices carry no transport-path telemetry (that exists for voice
 * links only), so no edge claims a path (`path: null`, drawn as a neutral
 * line and counted in no legend). Only actual observed online device subjects get an edge;
 * signed-in authority alone creates none.
 */
export function deviceLinkMap(
  devices: readonly DeviceSnapshot[],
  selfLabel: string,
  nameOf: (device: DeviceSnapshot) => string,
  online: ReadonlySet<string> = new Set(),
): { nodes: LinkNode[]; edges: LinkEdge[] } {
  const nodes: LinkNode[] = [{ id: SELF_DEVICE_NODE_ID, kind: "self", label: selfLabel }];
  const edges: LinkEdge[] = [];
  for (const device of devices) {
    if (device.isLocal) continue;
    const id = deviceTargetKey(device);
    const observedOnline = device.status === "active" && online.has(id);
    nodes.push({ id, kind: "device", label: nameOf(device), state: observedOnline ? "active" : "inactive" });
    if (observedOnline) edges.push({ from: SELF_DEVICE_NODE_ID, to: id, path: null, live: false, connected: true });
  }
  return { nodes, edges };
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
