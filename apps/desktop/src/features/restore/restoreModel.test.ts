import { describe, expect, it } from "vitest";

import type { DeviceSnapshot } from "../../bridge/backend";

import {
  coalescedReads, preselectedDevices, RESTORE_STEP_POLL_MS, restorePollMs, restoreStepHolds, unusedDevices,
} from "./restoreModel";

function device(id: string, extra: Partial<DeviceSnapshot> = {}): DeviceSnapshot {
  return { deviceId: id, deviceGeneration: 1, status: "active", isLocal: false, irohEndpointId: null, name: null, platform: null,
    addedAtMs: null, lastActiveAtMs: null, unused: false, inactive: false, ...extra };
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
    expect(restoreStepHolds({ kind: "confirm_install", holderAccount: null, holderName: null, version: "3", foundAtMs: 1 })).toBe(false);
  });

  it("pre-selects the unused devices, and the strip names the unused ones still on the account", () => {
    expect([...preselectedDevices([
      { deviceId: "a", deviceGeneration: 1, name: null, platform: null, lastSeenMs: null, unused: true, inactive: false },
      { deviceId: "b", deviceGeneration: 1, name: null, platform: null, lastSeenMs: 5, unused: false, inactive: false },
    ])]).toEqual(["a"]);
    const devices = [device("local", { isLocal: true, unused: true }), device("old", { unused: true }),
      device("gone", { unused: true, status: "revoked" }), device("used")];
    expect(unusedDevices(devices).map((entry) => entry.deviceId)).toEqual(["old"]);
  });

  it("reads on its own only while the step shows a running search (G7-03)", () => {
    const searching = { kind: "searching", untilMs: 1, foreground: true } as const;
    expect(restorePollMs("backup", searching)).toBe(RESTORE_STEP_POLL_MS);
    expect(restorePollMs("backup", { kind: "found", version: "3" })).toBe(RESTORE_STEP_POLL_MS);
    expect(restorePollMs("backup", { kind: "needs_unlock" })).toBe(RESTORE_STEP_POLL_MS);
    expect(restorePollMs("idle", searching)).toBeNull();
    expect(restorePollMs("done", searching)).toBeNull();
    expect(restorePollMs("backup", null)).toBeNull();
    expect(restorePollMs("idle", { kind: "none" })).toBeNull();
    expect(restorePollMs("backup", { kind: "ended", installed: true })).toBeNull();
    expect(restorePollMs("backup", { kind: "installed", version: "3", contacts: 1, contactsWaiting: 0, contactsFailed: 0, spaces: 0, recordsLeft: 0, ciphertextHash: null,
      preferences: null, settingsSkipped: [] })).toBeNull();
  });

  it("never overlaps reads: calls during one run get exactly one more run after it (G1-01)", async () => {
    const releases: (() => void)[] = [];
    let running = 0, maxRunning = 0, runs = 0;
    const read = coalescedReads(() => {
      runs += 1; running += 1; maxRunning = Math.max(maxRunning, running);
      return new Promise<void>((resolve) => releases.push(() => { running -= 1; resolve(); }));
    });
    const first = read();
    const second = read();
    const third = read();
    expect(runs).toBe(1);
    releases.shift()!();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(runs).toBe(2);
    releases.shift()!();
    await Promise.all([first, second, third]);
    expect(runs).toBe(2);
    expect(maxRunning).toBe(1);
    const fourth = read();
    expect(runs).toBe(3);
    releases.shift()!();
    await fourth;
  });

  it("keeps reading after a failed run", async () => {
    let runs = 0;
    const read = coalescedReads(async () => { runs += 1; if (runs === 1) throw new Error("locked"); });
    await read();
    await read();
    expect(runs).toBe(2);
  });
});
