import { describe, expect, it } from "vitest";
import { compareVersions, parseAndroidRelease, updateError } from "./updateModel";
describe("update release decisions", () => {
  it("orders numeric versions and SemVer prereleases without downgrades", () => {
    const versions = ["0.1.0-alpha", "0.1.0-alpha.2", "0.1.0-alpha.10", "0.1.0-beta", "0.1.0", "0.1.1", "0.10.0", "1.0.0"];
    for (let i = 1; i < versions.length; i++) {
      expect(compareVersions(versions[i]!, versions[i - 1]!)).toBe(1);
      expect(compareVersions(versions[i - 1]!, versions[i]!)).toBe(-1);
    }
    expect(compareVersions("0.1.0+one", "0.1.0+two")).toBe(0);
    for (const v of ["v1.0.0", "1.0", "01.0.0", "1.0.0-01"]) expect(() => compareVersions(v, "1.0.0")).toThrow();
  });
  it("validates Android entries and allows HTTP only for explicitly enabled local fixtures", () => {
    const entry = { version: "0.1.1", notes: "Fixes", url: "https://example.com/app.apk", sha256: "ab".repeat(32) };
    expect(parseAndroidRelease({ android: entry })).toEqual(entry);
    expect(parseAndroidRelease({ version: "0.1.1", platforms: {} })).toBeNull();
    for (const change of [{ sha256: "bad" }, { notes: 1 }, { version: "wat" }, { url: "http://evil.example/app.apk" }, { url: "file:///app.apk" }, { url: "https://user:password@example.com/app.apk" }]) expect(() => parseAndroidRelease({ android: { ...entry, ...change } }, true)).toThrow();
    const local = { android: { ...entry, url: "http://10.0.2.2:8787/app.apk" } };
    expect(() => parseAndroidRelease(local)).toThrow();
    expect(parseAndroidRelease(local, true)?.version).toBe("0.1.1");
  });
  it("preserves explicit codes and does not guess from updater prose", () => {
    for (const code of ["update_offline", "update_signature", "update_disk", "update_busy", "future_update_error"]) {
      expect(updateError(code)).toBe(code);
      expect(updateError({ code })).toBe(code);
    }
    for (const prose of ["error sending request", "Signature verification failed", "No space left on disk"]) {
      expect(updateError(prose)).toBe("backend_unavailable");
      expect(updateError(new Error(prose))).toBe("backend_unavailable");
    }
    try { parseAndroidRelease({ android: {} }); } catch (error) {
      expect(updateError(error)).toBe("update_invalid");
    }
  });
});
