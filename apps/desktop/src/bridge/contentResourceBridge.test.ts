import { describe, expect, it } from "vitest";
import { parseContentResourceImpact } from "./contentResourceBridge";
import { parseNativeSessionBinding } from "./sessionBinding";
import type { ContentResourcePolicyInput } from "./backend";
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1, sessionId: "1", networkGeneration: "0" };
const input = { binding, expectedRevision: 7 } as ContentResourcePolicyInput;
const result = { binding, policyRevision: 7, capturedAtMs: 100, releaseCount: 2, releaseBytes: 1024, remainingCount: 3, remainingBytes: 2000 };
describe("resource IPC binding and impact", () => {
  it("accepts a zero network generation without weakening the positive session/device binding", () => {
    expect(parseNativeSessionBinding(binding)).toEqual(binding);
    expect(parseContentResourceImpact(result, input)).toEqual(result);
  });
  it.each(["accountId", "localDeviceId", "localDeviceGeneration", "sessionId", "networkGeneration"] as const)("rejects mismatched %s", (field) => {
    const value = field === "localDeviceGeneration" ? 2 : field.endsWith("Id") && field !== "sessionId" ? "c".repeat(64) : "2";
    expect(() => parseContentResourceImpact({ ...result, binding: { ...binding, [field]: value } }, input)).toThrow();
  });
  it("rejects stale revision, unknown fields and invalid estimate values", () => {
    for (const change of [{ policyRevision: 8 }, { releaseCount: -1 }, { releaseBytes: Number.MAX_SAFE_INTEGER + 1 }, { diskBytesFreed: 1024 }]) {
      expect(() => parseContentResourceImpact({ ...result, ...change }, input)).toThrow();
    }
    for (const change of [{ sessionId: "0" }, { sessionId: "01" }, { networkGeneration: "18446744073709551616" }, { localDeviceGeneration: 0 }]) {
      expect(() => parseNativeSessionBinding({ ...binding, ...change })).toThrow();
    }
  });
});
