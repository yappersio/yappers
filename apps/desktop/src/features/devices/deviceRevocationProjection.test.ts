import { describe, expect, it } from "vitest";
import { deviceRevocationProjection } from "./deviceRevocationProjection";
import type { DevicesProjection } from "./deviceModel";
import type { CurrentDeviceRevocation } from "../../bridge/deviceRevocationBridge";
const projection: DevicesProjection = { accountId: "a", localDeviceId: "b", localDeviceGeneration: 2, isAdmin: true,
  manifestId: "old", devices: [1, 2].map((deviceGeneration) => ({ deviceId: "b", deviceGeneration,
    isLocal: deviceGeneration === 2, status: "active", irohEndpointId: null, name: null, platform: null,
    addedAtMs: null, lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false })) };
const proof: CurrentDeviceRevocation = { accountId: "a", localDeviceId: "b", localDeviceGeneration: 2,
  sessionId: "1", networkGeneration: "2", revoked: true, reason: "device_revoked" };
describe("fresh local revocation overlay", () => {
  it("supersedes a stale active/admin projection for exactly this generation without mutating it", () => {
    const value = deviceRevocationProjection(projection, proof);
    expect(value.revoked).toBe(true); expect(value.projection?.isAdmin).toBe(false);
    expect(value.projection?.devices.map((device) => device.status)).toEqual(["active", "revoked"]);
    expect(projection.isAdmin).toBe(true); expect(projection.devices[1]!.status).toBe("active");
  });
  it.each([{ localDeviceGeneration: 1 }, { localDeviceId: "other" }, { accountId: "other" }, { revoked: false }])(
    "does not affect another identity/generation or an unproved status %j", (change) => {
      const value = deviceRevocationProjection(projection, { ...proof, ...change });
      expect(value.revoked).toBe(false); expect(value.projection).toBe(projection);
    });
});
