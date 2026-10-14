import { BridgeValidationError } from "./commandErrors";
import { assertSafeCount, assertScopedId, exactKeys, record, U32_MAX } from "./scopedValidation";
import type { SessionIdentity } from "../state/session/currentSession";
export interface NativeSessionBinding extends SessionIdentity { sessionId: string; networkGeneration: string }
export function assertNativeCounter(value: unknown, field: string, nonzero = false): asserts value is string {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]*)$/u.test(value) || value.length > 20 ||
    BigInt(value) > 18_446_744_073_709_551_615n || (nonzero && value === "0")) throw new BridgeValidationError(`${field} is invalid`);
}
export function parseNativeSessionBinding(value: unknown): NativeSessionBinding {
  const item = record(value, "Native session binding");
  exactKeys(item, ["accountId", "localDeviceId", "localDeviceGeneration", "sessionId", "networkGeneration"], "Native session binding");
  assertScopedId(item.accountId, "Binding account"); assertScopedId(item.localDeviceId, "Binding device");
  assertSafeCount(item.localDeviceGeneration, "Binding generation", U32_MAX);
  if (item.localDeviceGeneration === 0) throw new BridgeValidationError("Binding generation is zero");
  assertNativeCounter(item.sessionId, "Binding session", true); assertNativeCounter(item.networkGeneration, "Binding network generation");
  return { accountId: item.accountId, localDeviceId: item.localDeviceId, localDeviceGeneration: item.localDeviceGeneration,
    sessionId: item.sessionId, networkGeneration: item.networkGeneration };
}
export function matchesSessionIdentity(binding: SessionIdentity, expected: SessionIdentity): boolean {
  return binding.accountId === expected.accountId && binding.localDeviceId === expected.localDeviceId &&
    binding.localDeviceGeneration === expected.localDeviceGeneration;
}
export const nativeSessionKey = (binding: NativeSessionBinding) =>
  `${binding.accountId}:${binding.localDeviceId}:${binding.localDeviceGeneration}:${binding.sessionId}:${binding.networkGeneration}`;
