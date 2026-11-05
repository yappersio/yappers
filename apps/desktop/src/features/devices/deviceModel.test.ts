import { describe, expect, it } from "vitest";

import type {
  AccountSnapshot,
  DeviceSnapshot,
} from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { createUtilityStore } from "../../state/utility/utilityStore";
import { createTargetRequestCoordinator } from "../feedback/targetRequestCoordinator";
import {
  deviceDisplayName,
  deviceLabel,
  deviceLinkMap,
  deviceStateCounts,
  deviceOrbitProjection,
  findProjectedDevice,
  orderedDevices,
  projectReadyDevices,
} from "./deviceModel";

const devices: DeviceSnapshot[] = [
  device("b", 2, "inactive", false),
  device("c", 1, "conflict", false),
  device("a", 1, "active", true),
  device("d", 4, "revoked", false),
  device("e", 3, "active", false),
];

describe("Devices projection", () => {
  it("never reads ready-only fields from a non-ready account", () => {
    expect(
      projectReadyDevices({ state: "uninitialized", pairing: null }),
    ).toBeNull();
    expect(
      projectReadyDevices({
        state: "recovery_required",
        accountId: null,
        deviceId: null,
        deviceGeneration: null,
        backupPending: false,
      }),
    ).toBeNull();
  });

  it("keeps one canonical device array for every representation", () => {
    const projection = projectReadyDevices(readyAccount());
    expect(projection).not.toBeNull();
    expect(projection?.devices).toBe(readyAccountFixture.devices.items);
    expect(projection?.manifestId).toBe("manifest-7");
  });

  it("orders local then exact backend states without rewriting them", () => {
    const ordered = orderedDevices(devices);
    expect(
      ordered.map((candidate) => [
        candidate.deviceId,
        candidate.deviceGeneration,
        candidate.status,
      ]),
    ).toEqual([
      ["a", 1, "active"],
      ["e", 3, "active"],
      ["b", 2, "inactive"],
      ["c", 1, "conflict"],
      ["d", 4, "revoked"],
    ]);
    expect(deviceStateCounts(devices)).toEqual({
      active: 2,
      pending: 0,
      inactive: 1,
      conflict: 1,
      revoked: 1,
    });
  });

  it("caps the orbit at six items and replaces overflow with one summary", () => {
    const sixRemote = [
      device("a", 1, "active", true),
      ...["b", "c", "d", "e", "f", "g"].map((id, index) =>
        device(id, index + 2, "active", false),
      ),
    ];
    expect(deviceOrbitProjection(sixRemote)).toMatchObject({
      hiddenCount: 0,
      orbitDevices: expect.arrayContaining([
        expect.objectContaining({ deviceId: "g" }),
      ]),
    });
    const sevenRemote = [
      ...sixRemote,
      device("h", 8, "active", false),
    ];
    const projection = deviceOrbitProjection(sevenRemote);
    expect(projection.orbitDevices).toHaveLength(5);
    expect(projection.hiddenCount).toBe(2);
  });

  it("uses device id and generation together as identity", () => {
    const projection = projectReadyDevices(readyAccount());
    expect(projection).not.toBeNull();
    if (projection === null) return;
    expect(
      findProjectedDevice(projection, {
        deviceId: "a",
        deviceGeneration: 2,
      }),
    ).toBeNull();
    expect(
      findProjectedDevice(projection, {
        deviceId: "a",
        deviceGeneration: 1,
      })?.isLocal,
    ).toBe(true);
  });
});

describe("Device connection map", () => {
  it("draws an edge only for an exact sampled online generation", () => {
    const remote = device("remote", 2, "active", false);
    const key = `${remote.deviceId}:${remote.deviceGeneration}`;
    expect(deviceLinkMap([remote], "This device", value => value.deviceId).edges).toEqual([]);
    expect(deviceLinkMap([remote], "This device", value => value.deviceId, new Set([key])).edges)
      .toEqual([{ from: "self", to: key, path: null, live: false, connected: true }]);
    expect(deviceLinkMap([{ ...remote, deviceGeneration: 3 }], "This device", value => value.deviceId,
      new Set([key])).edges).toEqual([]);
  });
});

describe("Device names", () => {
  it("names a device by the start of its id, and leaves a short id whole", () => {
    expect(deviceLabel("ed5c016a3f8b9c2d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5")).toBe("ed5c016");
    expect(deviceLabel("local")).toBe("local");
  });

  it("names a device alike in every list: This device, else Device and the start of its id", () => {
    const local = device("ed5c016a3f8b", 1, "active", true);
    const remote = device("3fa9c2b1d0e4", 2, "active", false);
    expect(deviceDisplayName(local, enCatalog.devices)).toBe("This device");
    expect(deviceDisplayName(remote, enCatalog.devices)).toBe("Device 3fa9c2b");
    expect(deviceDisplayName(local, trCatalog.devices)).toBe("Bu cihaz");
    expect(deviceDisplayName(remote, trCatalog.devices)).toBe("3fa9c2b cihaz\u{131}");
  });

  it("names another device by its machine when this machine knows it", () => {
    const remote = { ...device("3fa9c2b1d0e4", 2, "active", false), name: "Studio-Mac" };
    expect(deviceDisplayName(remote, enCatalog.devices)).toBe("Studio-Mac");
    expect(deviceDisplayName({ ...remote, isLocal: true }, enCatalog.devices)).toBe("This device");
  });

  it("does not name a device by its key version, which is a technical detail", () => {
    const first = device("3fa9c2b1d0e4", 1, "active", false);
    const second = device("3fa9c2b1d0e4", 2, "active", false);
    const named = (value: DeviceSnapshot) => deviceDisplayName(value, enCatalog.devices);
    expect(named(first)).toBe(named(second));
    expect(named(first)).not.toMatch(/generation|nesil/iu);
  });
});

describe("Device detail targeting", () => {
  it("retargets one inspector session by the exact device tuple", () => {
    const store = createUtilityStore();
    store.getState().openInspector({
      kind: "device-detail",
      target: { deviceId: "a", deviceGeneration: 1 },
      origin: "device-trigger",
    });
    const first = store.getState().inspector;
    expect(first.status).toBe("open");
    if (first.status !== "open") return;

    store.getState().openInspector({
      kind: "device-detail",
      target: { deviceId: "a", deviceGeneration: 2 },
      origin: "device-trigger",
    });
    const second = store.getState().inspector;
    expect(second.status).toBe("open");
    if (second.status !== "open") return;
    expect(second.sessionId).not.toBe(first.sessionId);
    expect(second.descriptor).toMatchObject({
      kind: "device-detail",
      target: { deviceId: "a", deviceGeneration: 2 },
    });
    expect(store.getState().closeInspector(first.sessionId)).toBe(false);
  });

  it("rejects a late async result after inspector retarget", async () => {
    const coordinator = createTargetRequestCoordinator();
    const first = { targetId: "a", generation: 1 };
    const second = { targetId: "b", generation: 2 };
    coordinator.activate(first);
    let resolveFirst: (value: string) => void = () => undefined;
    const firstResult = new Promise<string>((resolve) => {
      resolveFirst = resolve;
    });
    const accepted: string[] = [];
    const pending = coordinator.run(
      first,
      () => firstResult,
      (value) => accepted.push(value),
    );
    coordinator.activate(second);
    resolveFirst("stale");
    await pending;
    expect(accepted).toEqual([]);

    await coordinator.run(
      second,
      async () => "current",
      (value) => accepted.push(value),
    );
    expect(accepted).toEqual(["current"]);
  });
});

const readyAccountFixture = {
  state: "ready",
  accountId: "account",
  deviceId: "a",
  deviceGeneration: 1,
  profile: null,
  friendInvite: null,
  contacts: [],
  devices: {
    manifestId: "manifest-7",
    items: devices,
  },
  isAdmin: true,
  backupPending: false,
} satisfies AccountSnapshot;

function readyAccount(): AccountSnapshot {
  return readyAccountFixture;
}

function device(
  deviceId: string,
  deviceGeneration: number,
  status: DeviceSnapshot["status"],
  isLocal: boolean,
): DeviceSnapshot {
  return {
    deviceId,
    deviceGeneration,
    status,
    isLocal,
    irohEndpointId: null,
    name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, inactive: false,
  };
}
