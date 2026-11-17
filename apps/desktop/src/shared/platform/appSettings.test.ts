import { afterEach, describe, expect, it, vi } from "vitest";

import {
  appSettingsPlatform,
  canOpenAppSettings,
  privacySettingsUrl,
  refusalNeedsSettings,
} from "./appSettings";

describe("privacySettingsUrl", () => {
  it("opens the Windows privacy pages", () => {
    expect(privacySettingsUrl("windows", "microphone")).toBe("ms-settings:privacy-microphone");
    expect(privacySettingsUrl("windows", "camera")).toBe("ms-settings:privacy-webcam");
  });

  it("opens the macOS privacy panes", () => {
    expect(privacySettingsUrl("macos", "microphone")).toBe(
      "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
    );
    expect(privacySettingsUrl("macos", "camera")).toBe(
      "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
    );
  });

  it("has no standard page on Linux, and phones use their app page", () => {
    expect(privacySettingsUrl("linux", "microphone")).toBeNull();
    expect(privacySettingsUrl("linux", "camera")).toBeNull();
    expect(privacySettingsUrl("ios", "microphone")).toBeNull();
    expect(privacySettingsUrl("android", "camera")).toBeNull();
  });
});

describe("appSettingsPlatform", () => {
  it("reads the platform from the webview's user agent", () => {
    expect(appSettingsPlatform("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")).toBe("windows");
    expect(appSettingsPlatform("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)")).toBe("macos");
    expect(appSettingsPlatform("Mozilla/5.0 (X11; Linux x86_64)")).toBe("linux");
    expect(appSettingsPlatform("Mozilla/5.0 (Linux; Android 14; Pixel 8)")).toBe("android");
    expect(appSettingsPlatform("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)")).toBe("ios");
  });
});

describe("refusalNeedsSettings", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("sends a refused microphone to the app's Settings page on iOS", () => {
    vi.stubGlobal("__YAPPERS_IOS__", true);
    expect(refusalNeedsSettings("permission_denied")).toBe(true);
    expect(refusalNeedsSettings("device_busy")).toBe(false);
    expect(refusalNeedsSettings(null)).toBe(false);
  });

  it("sends a refused desktop microphone to the OS privacy page", () => {
    expect(refusalNeedsSettings("permission_denied", "windows")).toBe(true);
    expect(refusalNeedsSettings("permission_denied", "macos")).toBe(true);
    expect(refusalNeedsSettings("permission_denied", "android")).toBe(true);
  });

  it("keeps the retry on Linux, where there is no page to open", () => {
    expect(refusalNeedsSettings("permission_denied", "linux")).toBe(false);
    expect(canOpenAppSettings("linux")).toBe(false);
    expect(canOpenAppSettings("windows")).toBe(true);
    expect(canOpenAppSettings("macos")).toBe(true);
    expect(canOpenAppSettings("ios")).toBe(true);
    expect(canOpenAppSettings("android")).toBe(true);
  });
});
