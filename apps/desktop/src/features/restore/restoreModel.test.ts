import { describe, expect, it } from "vitest";

import type { DeviceSnapshot } from "../../bridge/backend";

import { countedDevices, preselectedDevices, restoreStepHolds, unusedDevices } from "./restoreModel";

function device(id: string, extra: Partial<DeviceSnapshot> = {}): DeviceSnapshot {
  return { deviceId: id, deviceGeneration: 1, status: "active", isLocal: false, irohEndpointId: null, name: null, platform: null,
    addedAtMs: null, lastActiveAtMs: null, ...extra };
}

describe("the restore step (#32/#34)", () => {
  it("holds the person while the search is in its foreground window, found, waiting for an unlock or installed", () => {
    expect(restoreStepHolds(null)).toBe(false);
    expect(restoreStepHolds({ kind: "none" })).toBe(false);
    expect(restoreStepHolds({ kind: "searching", untilMs: 1, foreground: true })).toBe(true);
    expect(restoreStepHolds({ kind: "searching", untilMs: 1, foreground: false })).toBe(false);
    expect(restoreStepHolds({ kind: "found", version: "3" })).toBe(true);
    expect(restoreStepHolds({ kind: "needs_unlock" })).toBe(true);
    expect(restoreStepHolds({ kind: "ended", installed: false })).toBe(false);
    expect(restoreStepHolds({ kind: "confirm_install", holderAccount: "a", holderName: null, version: "3", foundAtMs: 1 })).toBe(false);
  });

  it("pre-selects the unused devices, and the strip names the unused ones still on the account", () => {
    expect([...preselectedDevices([
      { deviceId: "a", deviceGeneration: 1, name: null, platform: null, lastSeenMs: null, unused: true, inactive: false },
      { deviceId: "b", deviceGeneration: 1, name: null, platform: null, lastSeenMs: 5, unused: false, inactive: false },
    ])]).toEqual(["a"]);
    const devices = [device("local", { isLocal: true, unused: true }), device("old", { unused: true }),
      device("gone", { unused: true, status: "revoked" }), device("used")];
    expect(unusedDevices(devices).map((entry) => entry.deviceId)).toEqual(["old"]);
    expect(countedDevices(devices)).toBe(3);
  });
});
