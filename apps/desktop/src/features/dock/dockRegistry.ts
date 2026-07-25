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
  kind: "device";
  ref: Extract<PersistedEntityRef, { kind: "device" }>;
  device: Pick<
    DeviceSnapshot,
    "deviceId" | "deviceGeneration" | "status" | "isLocal"
  >;
  target: { kind: "route"; route: "devices" };
}

export interface ContactDockTarget {
  kind: "contact";
  ref: Extract<PersistedEntityRef, { kind: "contact" }>;
  contact: Pick<ContactSnapshot, "accountId" | "profile">;
  target: { kind: "intent"; intent: "open-message" };
}

export type DockEntityTarget = ContactDockTarget | DeviceDockTarget;

export function deriveDockEntityTargets({
  contacts,
  devices,
}: {
  contacts: readonly ContactSnapshot[];
  devices: readonly DeviceSnapshot[];
}): Map<string, DockEntityTarget> {
  const targets = new Map<string, DockEntityTarget>();
  for (const contact of contacts) {
    if (contact.state !== "accepted") continue;
    const ref: ContactDockTarget["ref"] = {
      kind: "contact",
      accountId: contact.accountId,
    };
    targets.set(entityRefKey(ref), {
      kind: "contact",
      ref,
      contact: {
        accountId: contact.accountId,
        profile: contact.profile,
      },
      target: { kind: "intent", intent: "open-message" },
    });
  }
  for (const device of devices) {
      const ref: DeviceDockTarget["ref"] = {
        kind: "device",
        deviceId: device.deviceId,
        deviceGeneration: device.deviceGeneration,
      };
      targets.set(entityRefKey(ref), {
          kind: "device",
          ref,
          device: {
            deviceId: device.deviceId,
            deviceGeneration: device.deviceGeneration,
            status: device.status,
            isLocal: device.isLocal,
          },
          target: { kind: "route", route: "devices" },
      });
  }
  return targets;
}
