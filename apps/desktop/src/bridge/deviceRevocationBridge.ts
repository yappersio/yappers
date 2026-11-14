import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { matchesSessionIdentity, parseNativeSessionBinding, type NativeSessionBinding } from "./sessionBinding";
import { assertBoolean, exactKeys, record } from "./scopedValidation";
import type { SessionIdentity } from "../state/session/currentSession";
export interface CurrentDeviceRevocation extends NativeSessionBinding { revoked: boolean; reason: "device_revoked" | null }
export function parseDeviceRevocation(value: unknown): CurrentDeviceRevocation {
  const row = record(value, "Current device revocation");
  exactKeys(row, ["accountId", "localDeviceId", "localDeviceGeneration", "sessionId", "networkGeneration", "revoked", "reason"], "Current device revocation");
  const { revoked, reason, ...identity } = row;
  assertBoolean(revoked, "Current device revoked");
  if (reason !== (revoked ? "device_revoked" : null)) throw new BridgeValidationError("Device revocation reason is invalid");
  return { ...parseNativeSessionBinding(identity), revoked, reason: revoked ? "device_revoked" : null };
}
export async function currentDeviceRevocation(expected: SessionIdentity) {
  const status = parseDeviceRevocation(await invoke("current_device_revocation"));
  if (!matchesSessionIdentity(status, expected)) throw new BridgeValidationError("Revocation reader changed");
  return status;
}
/** A revoked device's "Set up this device again": the host keeps the old data aside and restarts
 * into onboarding. It never answers on success; a refusal rejects with its code. */
export async function resetRevokedDevice(): Promise<void> {
  await invoke<unknown>("reset_revoked_device");
}
export function listenDeviceRevocation(onEvent: (status: CurrentDeviceRevocation) => void) {
  return listen<unknown>("current-device-revoked", (event) => {
    let status: CurrentDeviceRevocation;
    try { status = parseDeviceRevocation(event.payload); } catch { return; }
    onEvent(status);
  });
}
