import manifest from "../../src-tauri/Cargo.toml?raw";
import mobileCapability from "../../src-tauri/capabilities/mobile.json?raw";
import shell from "../../src-tauri/src/lib.rs?raw";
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
      "intent://example.com/#Intent;scheme=https;end",
      "yappers://friend/example",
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

it("mobile grants only scoped web URLs, without automatic link opening", () => {
  const sharedDependencies = manifest.split("[dependencies]")[1]?.split("\n[")[0];
  // Shared by desktop and mobile; optional only so the headless server build (no `gui`) skips it.
  expect(sharedDependencies).toContain('tauri-plugin-opener = { version = "=2.5.5", optional = true }');
  const capability = JSON.parse(mobileCapability);
  expect(capability.permissions.filter((permission: string | { identifier: string }) =>
    (typeof permission === "string" ? permission : permission.identifier).startsWith("opener:"),
  )).toEqual([{ identifier: "opener:allow-open-url", allow: [{ url: "http://*" }, { url: "https://*" }] }]);
  expect(shell).toContain("open_js_links_on_click(false)");
  expect(shell).not.toMatch(/#\[cfg\(not\(any\(target_os = "android", target_os = "ios"\)\)\)\]\s*let builder = builder\.plugin\(\s*tauri_plugin_opener/u);
});
