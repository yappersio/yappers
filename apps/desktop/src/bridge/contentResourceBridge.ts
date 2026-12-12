import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import type { ContentResourcePolicyInput, ContentResourceSettings } from "./backend";
import { parseNativeSessionBinding, nativeSessionKey, type NativeSessionBinding } from "./sessionBinding";
import { assertBoolean, assertClosedValue, assertSafeCount, exactKeys, record } from "./scopedValidation";
const CONDITIONS = ["require_allowed", "allow_unknown", "allow_constrained"] as const;
const SIGNALS = ["allowed", "constrained", "unknown"] as const;
const DECISIONS = ["allowed", "disabled", "paused", "bandwidth_limit", "network_constrained", "battery_constrained", "serve_concurrency_limit"] as const;
export interface ContentResourceImpact {
  binding: NativeSessionBinding; policyRevision: number; capturedAtMs: number;
  releaseCount: number; releaseBytes: number; remainingCount: number; remainingBytes: number;
}
export function parseContentResourceSettings(value: unknown): ContentResourceSettings {
  const row = record(value, "Content resource settings");
  exactKeys(row, ["binding", "revision", "policyRevision", "enabled", "paused", "maxDiskBytes", "maxContentCount",
    "maxServeConcurrency", "maxUploadBytesPerSecond", "networkCondition", "batteryCondition",
    "networkSignal", "batterySignal", "ciphertextBytes", "freeDiskBytes", "contentCount", "ownCiphertextBytes", "ownContentCount", "receivedCiphertextBytes", "receivedContentCount", "decision"], "Content resource settings");
  const binding = parseNativeSessionBinding(row.binding);
  for (const field of ["revision", "policyRevision", "maxDiskBytes", "maxContentCount", "maxServeConcurrency",
    "maxUploadBytesPerSecond", "ciphertextBytes", "freeDiskBytes", "contentCount", "ownCiphertextBytes", "ownContentCount", "receivedCiphertextBytes", "receivedContentCount"]) assertSafeCount(row[field], field);
  assertBoolean(row.enabled, "Content enabled"); assertBoolean(row.paused, "Content paused");
  assertClosedValue(row.networkCondition, CONDITIONS, "Network condition"); assertClosedValue(row.batteryCondition, CONDITIONS, "Battery condition");
  assertClosedValue(row.networkSignal, SIGNALS, "Network signal"); assertClosedValue(row.batterySignal, SIGNALS, "Battery signal");
  assertClosedValue(row.decision, DECISIONS, "Content decision");
  return { ...row, binding } as unknown as ContentResourceSettings;
}
export function validateContentResourceInput(input: ContentResourcePolicyInput) {
  parseNativeSessionBinding(input.binding);
  for (const field of ["expectedRevision", "maxDiskBytes", "maxContentCount", "maxServeConcurrency", "maxUploadBytesPerSecond"] as const) assertSafeCount(input[field], field);
  assertBoolean(input.enabled, "Content enabled"); assertBoolean(input.paused, "Content paused");
  assertClosedValue(input.networkCondition, CONDITIONS, "Network condition"); assertClosedValue(input.batteryCondition, CONDITIONS, "Battery condition");
}
export function parseContentResourceImpact(value: unknown, input: ContentResourcePolicyInput): ContentResourceImpact {
  const row = record(value, "Content impact");
  exactKeys(row, ["binding", "policyRevision", "capturedAtMs", "releaseCount", "releaseBytes", "remainingCount", "remainingBytes"], "Content impact");
  const binding = parseNativeSessionBinding(row.binding);
  if (nativeSessionKey(binding) !== nativeSessionKey(input.binding) || row.policyRevision !== input.expectedRevision) throw new BridgeValidationError("Content impact owner changed");
  for (const key of ["policyRevision", "capturedAtMs", "releaseCount", "releaseBytes", "remainingCount", "remainingBytes"]) assertSafeCount(row[key], key);
  return { ...row, binding } as unknown as ContentResourceImpact;
}
export async function previewContentResourceSettings(settings: ContentResourcePolicyInput) {
  validateContentResourceInput(settings);
  return parseContentResourceImpact(await invoke("preview_content_resource_settings", { settings }), settings);
}
