import { describe, expect, it } from "vitest";

import type { DeviceSnapshot } from "../../../bridge/backend";
import type { CommandCopy, CommandProviderContext } from "../types";
import { devicesProvider } from "./devices";

const LOCAL_ID = "a".repeat(64);
const OTHER_ID = "3fa9c2b1".padEnd(64, "0");

function device(deviceId: string, isLocal: boolean, deviceGeneration = 1): DeviceSnapshot {
  return {
    deviceId,
    deviceGeneration,
    status: "active",
    isLocal,
    irohEndpointId: null,
    name: null,
    platform: null,
    addedAtMs: null,
    lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
  };
}

const context: CommandProviderContext = {
  sourceRevision: 5,
  accountId: "account-a",
  contacts: [],
  devices: [device(OTHER_ID, false, 2), device(LOCAL_ID, true)],
  deviceName: (item) => (item.isLocal ? "This device" : `Device ${item.deviceId.slice(0, 7)}`),
  recentActivity: [],
  providerActivity: [],
  spaces: [],
  channels: [],
  voice: null,
  appearance: {
    current: "sky",
    names: {
      sky: "Open Sky",
      night: "Night Transit",
      lens: "Aperture",
      horizon: "Horizon",
      pixel: "Pixel City",
      relay: "Relay", terminal: "Threshold",
    },
  },
};

const copy = {
  deviceSubtitle: (item: DeviceSnapshot) =>
    `${item.isLocal ? "This device" : "Account device"} - ${item.status}`,
} as unknown as CommandCopy;

describe("devices in the palette", () => {
  it("titles a device with the name every other list gives it, not the start of its id", () => {
    const results = devicesProvider.collect(context, copy);
    expect(results.map((result) => result.title).sort()).toEqual(["Device 3fa9c2b", "This device"]);
    expect(results.every((result) => result.title.length < 16)).toBe(true);
  });

  it("still finds a device by its id and key version, and opens exactly that one", () => {
    const results = devicesProvider.collect(context, copy);
    const other = results.find((result) => result.title === "Device 3fa9c2b");
    expect(other?.id).toBe(`device:${OTHER_ID}:2`);
    expect(other?.keywords).toEqual(expect.arrayContaining([OTHER_ID, "2", "active"]));
    expect(other?.intent).toEqual({ kind: "open-device", deviceId: OTHER_ID, deviceGeneration: 2 });
    expect(other?.subtitle).toBe("Account device - active");
    expect(other?.group).toBe("devices");
  });
});
