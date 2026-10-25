import { afterEach, describe, expect, it, vi } from "vitest";

import { refusalNeedsSettings } from "./appSettings";

describe("refusalNeedsSettings", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("sends a refused microphone on iOS to the app's Settings page", () => {
    vi.stubGlobal("__YAPPERS_IOS__", true);
    expect(refusalNeedsSettings("permission_denied")).toBe(true);
    expect(refusalNeedsSettings("device_busy")).toBe(false);
    expect(refusalNeedsSettings(null)).toBe(false);
  });

  it("keeps the retry elsewhere, where the platform can ask again", () => {
    expect(refusalNeedsSettings("permission_denied")).toBe(false);
  });
});
