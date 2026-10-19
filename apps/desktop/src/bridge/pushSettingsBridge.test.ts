import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { effectivePushSetting, getPushSettings, parsePushSettings, setPushSettings } from "./pushSettingsBridge";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
const unsupported = { enabled: true, explicit: null, defaultReason: "none", state: "unsupported",
  reason: "no native push", attempts: null, revision: 2 };
beforeEach(() => vi.mocked(invoke).mockReset());
describe("push setting contract", () => {
  it("keeps desktop off and gives an explicit mobile choice precedence over privacy", () => {
    for (const privacy of [false, true]) for (const choice of [null, false, true]) {
      expect(effectivePushSetting(choice, false, privacy)).toBe(false);
      expect(effectivePushSetting(choice, true, privacy)).toBe(choice ?? !privacy);
    }
  });
  it("accepts unsupported and unregister-pending snapshots without token fields", () => {
    expect(parsePushSettings(unsupported)).toEqual(unsupported);
    const pending = { ...unsupported, enabled: false, explicit: false, state: "pending", reason: null };
    expect(parsePushSettings(pending)).toEqual(pending);
  });
  it("refuses unknown fields, inconsistent defaults, reasons and retry counts", () => {
    for (const value of [{ ...unsupported, token: "private" }, { ...unsupported, enabled: false },
      { ...unsupported, reason: null }, { ...unsupported, attempts: 2 },
      { ...unsupported, state: "failed", reason: null, attempts: 9 }, { ...unsupported, revision: -1 }]) {
      expect(() => parsePushSettings(value)).toThrow();
    }
  });
  it("uses the exact get/set command names and one boolean argument", async () => {
    vi.mocked(invoke).mockResolvedValue(unsupported);
    expect(await getPushSettings()).toEqual(unsupported);
    expect(invoke).toHaveBeenLastCalledWith("push_settings_get");
    vi.mocked(invoke).mockResolvedValue({ ...unsupported, explicit: true });
    await setPushSettings(true);
    expect(invoke).toHaveBeenLastCalledWith("push_settings_set", { enabled: true });
    expect(() => setPushSettings("yes" as unknown as boolean)).toThrow();
  });
});
