import { openUrl } from "@tauri-apps/plugin-opener";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { isOpenableUrl, openExternalUrl } from "./linkOpenerBridge";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

beforeEach(() => {
  vi.mocked(openUrl).mockReset();
});

describe("isOpenableUrl", () => {
  it("accepts http and https addresses, whatever the case of the scheme", () => {
    expect(isOpenableUrl("https://example.com/a?b=1#c")).toBe(true);
    expect(isOpenableUrl("http://example.com")).toBe(true);
    expect(isOpenableUrl("HTTPS://EXAMPLE.COM")).toBe(true);
  });

  it("refuses every other scheme, a bare host and anything with a space", () => {
    for (const url of [
      "javascript:alert(1)",
      "file:///C:/Windows/notepad.exe",
      "ftp://example.com",
      "data:text/html,hi",
      "mailto:a@b.example",
      "example.com",
      "https://",
      "https://example.com/a b",
      "",
    ]) {
      expect(isOpenableUrl(url), url).toBe(false);
    }
  });
});

describe("openExternalUrl", () => {
  it("hands an http or https address to the opener plugin", async () => {
    vi.mocked(openUrl).mockResolvedValue(undefined);
    await openExternalUrl("https://example.com/x");
    expect(openUrl).toHaveBeenCalledWith("https://example.com/x");
  });

  it("rejects, without asking the plugin, for any other scheme", async () => {
    await expect(openExternalUrl("javascript:alert(1)")).rejects.toThrow("url is invalid");
    expect(openUrl).not.toHaveBeenCalled();
  });

  it("hands on the plugin's own refusal", async () => {
    vi.mocked(openUrl).mockRejectedValue(new Error("not allowed"));
    await expect(openExternalUrl("https://example.com")).rejects.toThrow("not allowed");
  });
});
