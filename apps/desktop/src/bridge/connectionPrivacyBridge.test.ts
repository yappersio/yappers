import { describe, expect, it, vi } from "vitest";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";
import { getConnectionPrivacy, parseConnectionPrivacy, setConnectionPrivacy } from "./connectionPrivacyBridge";

const standard = { connectionPrivacy: "standard", configured: false, readFailed: false, applies: true, linkPreviewsDefault: true };

describe("the connection privacy boundary", () => {
  it("rejects incomplete, unknown and mistyped payloads", () => {
    expect(parseConnectionPrivacy(standard)).toEqual(standard);
    const failedRead = { ...standard, connectionPrivacy: "private", linkPreviewsDefault: false, readFailed: true };
    expect(parseConnectionPrivacy(failedRead)).toEqual(failedRead);
    expect(() => parseConnectionPrivacy({ ...failedRead, configured: true })).toThrow();
    expect(() => parseConnectionPrivacy({ ...standard, readFailed: true })).toThrow();
    for (const value of [null, {}, { ...standard, extra: true }, { ...standard, connectionPrivacy: "direct" }, { ...standard, applies: "yes" }, { ...standard, linkPreviewsDefault: false }]) {
      expect(() => parseConnectionPrivacy(value)).toThrow();
    }
  });
  it("uses the per-device get/set commands", async () => {
    vi.mocked(invoke).mockResolvedValue(standard);
    expect(await getConnectionPrivacy()).toEqual(standard);
    expect(invoke).toHaveBeenLastCalledWith("connection_privacy_get");
    const privateChoice = { ...standard, connectionPrivacy: "private", configured: true, linkPreviewsDefault: false };
    vi.mocked(invoke).mockResolvedValue(privateChoice);
    expect(await setConnectionPrivacy("private")).toEqual(privateChoice);
    expect(invoke).toHaveBeenLastCalledWith("connection_privacy_set", { choice: "private" });
  });
});
