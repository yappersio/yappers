// The phone's Lock settings (`src-tauri/src/lock_settings_commands.rs`): the biometric unlock and
// whether an incoming call asks for the phone's unlock. Every change takes the app password; the
// biometric key itself never reaches the webview. Refusals are `{ code }` (`app_password_wrong`,
// `app_password_throttled`, `app_password_not_set`, `biometric_cancelled`, `biometric_lockout`,
// `biometric_invalidated`, `biometric_unavailable`, `biometric_failed`).

import { invoke } from "@tauri-apps/api/core";

import type { AppLockStatus } from "./appLockBridge";
import { assertBoolean, exactKeys, record } from "./scopedValidation";

export interface LockSettingsStatus {
  biometricAvailable: boolean;
  biometricEnabled: boolean;
  biometricOffered: boolean;
  callsRequireUnlock: boolean;
}

/** The native prompt's words, in the reader's language. */
export interface BiometricPromptCopy {
  title: string;
  usePassword: string;
}

const KEYS = ["biometricAvailable", "biometricEnabled", "biometricOffered", "callsRequireUnlock"] as const;

export async function lockSettingsStatus(): Promise<LockSettingsStatus> {
  const value = record(await invoke<unknown>("lock_settings_status"), "Lock settings");
  exactKeys(value, [...KEYS], "Lock settings");
  for (const key of KEYS) assertBoolean(value[key], key);
  return value as unknown as LockSettingsStatus;
}

export async function setCallsRequireUnlock(enabled: boolean, password: string): Promise<void> {
  await invoke("set_lock_calls_require_unlock", { enabled, password });
}

export async function enableBiometricUnlock(password: string, copy: BiometricPromptCopy): Promise<void> {
  await invoke("biometric_unlock_enable", { password, copy });
}

export async function disableBiometricUnlock(password: string): Promise<void> {
  await invoke("biometric_unlock_disable", { password });
}

export async function unlockWithBiometric(copy: BiometricPromptCopy): Promise<AppLockStatus> {
  return invoke<AppLockStatus>("app_unlock_biometric", { copy });
}
