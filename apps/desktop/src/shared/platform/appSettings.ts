import { requestAndroidNative } from "./androidNative";
import { isIosRuntime } from "./iosRuntime";

/**
 * Whether a refused permission can only be granted in the system Settings now (owner,
 * 2026-10-25): iOS asks once, and after a refusal a retry asks for nothing, so the way back is
 * this app's page in Settings.
 */
export function refusalNeedsSettings(error: string | null): boolean {
  return error === "permission_denied" && isIosRuntime();
}

/** Opens this app's page in the system Settings (iOS); best effort, never an app error. */
export function openAppSettings(): void {
  void requestAndroidNative("app.settings").catch(() => undefined);
}
