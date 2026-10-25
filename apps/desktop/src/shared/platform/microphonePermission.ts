import { requestAndroidNative } from "./androidNative";

/** The phone's microphone grant: given, or whether the system can still ask for it. */
export interface MicrophonePermission { permissionGranted: boolean; canRequest: boolean; }

function accept(value: unknown): MicrophonePermission {
  if (typeof value !== "object" || value === null || !["permissionGranted", "canRequest"].every(key => typeof (value as Record<string, unknown>)[key] === "boolean")) throw new Error("microphone_native_failed");
  return value as MicrophonePermission;
}
export async function microphonePermission() { return accept(await requestAndroidNative("microphone.status")); }
/** Asks while the system still can; otherwise answers with the standing grant. */
export async function requestMicrophonePermission() { return accept(await requestAndroidNative("microphone.permission")); }
