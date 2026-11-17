import { openUrl } from "@tauri-apps/plugin-opener";

import { requestAndroidNative } from "./androidNative";
import { isIosRuntime } from "./iosRuntime";

/** The system privacy page a refused microphone or camera opens. */
export type AppSettingsPage = "microphone" | "camera";

/** The platform whose settings `openAppSettings` reaches. */
export type AppSettingsPlatform = "ios" | "android" | "windows" | "macos" | "linux";

/** Which platform this webview runs on, from its user agent (iOS also has a native marker). */
export function appSettingsPlatform(
  userAgent: string = globalThis.navigator?.userAgent ?? "",
): AppSettingsPlatform {
  if (isIosRuntime(userAgent)) return "ios";
  if (/Android/iu.test(userAgent)) return "android";
  if (/Windows/iu.test(userAgent)) return "windows";
  if (/Macintosh|Mac OS X/iu.test(userAgent)) return "macos";
  return "linux";
}

/**
 * The OS privacy page for `page` on `platform`, exactly as the opener allow-list names it, or
 * `null` where the platform has no standard page (Linux), so the link is hidden there.
 */
export function privacySettingsUrl(
  platform: AppSettingsPlatform,
  page: AppSettingsPage,
): string | null {
  switch (platform) {
    case "windows":
      return page === "microphone"
        ? "ms-settings:privacy-microphone"
        : "ms-settings:privacy-webcam";
    case "macos":
      return page === "microphone"
        ? "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        : "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera";
    case "ios":
    case "android":
    case "linux":
      return null;
  }
}

/** Whether this platform has a Settings page to offer: false on Linux hides the link. */
export function canOpenAppSettings(platform: AppSettingsPlatform = appSettingsPlatform()): boolean {
  return platform !== "linux";
}

/**
 * Whether a refused permission can only be granted in the system Settings now (owner,
 * 2026-10-25): iOS asks once, and after a refusal a retry asks for nothing; the desktop's OS
 * privacy page is the way back too, while Linux has no page and keeps the retry.
 */
export function refusalNeedsSettings(
  error: string | null,
  platform: AppSettingsPlatform = appSettingsPlatform(),
): boolean {
  return error === "permission_denied" && canOpenAppSettings(platform);
}

/**
 * Opens this app's settings page on a phone, or the OS privacy page for `page` on Windows and
 * macOS; best effort, never an app error. Linux has no standard page, so it does nothing.
 */
export function openAppSettings(page: AppSettingsPage = "microphone"): void {
  const platform = appSettingsPlatform();
  if (platform === "ios" || platform === "android") {
    void requestAndroidNative("app.settings").catch(() => undefined);
    return;
  }
  const url = privacySettingsUrl(platform, page);
  if (url !== null) void openUrl(url).catch(() => undefined);
}
