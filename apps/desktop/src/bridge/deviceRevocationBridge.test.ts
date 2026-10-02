import { describe, expect, it } from "vitest";
import { parseDeviceRevocation } from "./deviceRevocationBridge";
const status = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1,
  sessionId: "1", networkGeneration: "0", revoked: true, reason: "device_revoked" };
describe("current device revocation bridge", () => {
  it("accepts only an exact typed proof reason", () => expect(parseDeviceRevocation(status)).toEqual(status));
  it.each([{ reason: null }, { reason: "network_error" }, { revoked: false }, { localDeviceGeneration: 0 },
    { deviceName: "invented" }, { sessionId: "0" }, { networkGeneration: -1 }])("rejects inconsistent or malformed status %j", (change) => {
      expect(() => parseDeviceRevocation({ ...status, ...change })).toThrow();
    });
  it("accepts a fresh negative without claiming active authority", () => {
    expect(parseDeviceRevocation({ ...status, revoked: false, reason: null }).revoked).toBe(false);
  });
});
