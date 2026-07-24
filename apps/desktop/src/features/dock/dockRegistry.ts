import type {
  ContactSnapshot,
  DeviceSnapshot,
} from "../../bridge/backend";
import {
  entityRefKey,
  type PersistedEntityRef,
} from "../../shared/entities/EntityRef";

export const dockSystemTargets = [
  { kind: "home", target: { kind: "route", route: "home" } },
  { kind: "people", target: { kind: "route", route: "people" } },
  { kind: "messages", target: { kind: "route", route: "messages" } },
  { kind: "devices", target: { kind: "route", route: "devices" } },
  { kind: "settings", target: { kind: "route", route: "settings" } },
  {
    kind: "activity",
    target: { kind: "utility", utility: "network-activity" },
  },
] as const;

export interface DeviceDockTarget {
  ref: Extract<PersistedEntityRef, { kind: "device" }>;
  device: Pick<
    DeviceSnapshot,
    "deviceId" | "deviceGeneration" | "status" | "isLocal"
  >;
  target: { kind: "route"; route: "devices" };
}

export function deriveDeviceDockTargets({
  contacts: _contacts,
  devices,
}: {
  contacts: readonly ContactSnapshot[];
  devices: readonly DeviceSnapshot[];
}): Map<string, DeviceDockTarget> {
  return new Map(
    devices.map((device) => {
      const ref: DeviceDockTarget["ref"] = {
        kind: "device",
        deviceId: device.deviceId,
        deviceGeneration: device.deviceGeneration,
      };
      return [
        entityRefKey(ref),
        {
          ref,
          device: {
            deviceId: device.deviceId,
            deviceGeneration: device.deviceGeneration,
            status: device.status,
            isLocal: device.isLocal,
          },
          target: { kind: "route", route: "devices" },
        },
      ];
    }),
  );
}
