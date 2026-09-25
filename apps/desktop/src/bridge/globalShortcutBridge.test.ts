import { register, unregister, type ShortcutEvent } from "@tauri-apps/plugin-global-shortcut";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { registerGlobalShortcut, unregisterGlobalShortcut } from "./globalShortcutBridge";

vi.mock("@tauri-apps/plugin-global-shortcut", () => ({
  register: vi.fn(),
  unregister: vi.fn(),
}));

beforeEach(() => {
  vi.mocked(register).mockReset().mockResolvedValue(undefined);
  vi.mocked(unregister).mockReset().mockResolvedValue(undefined);
});

describe("registerGlobalShortcut", () => {
  it("registers the accelerator and hands on presses and releases", async () => {
    const states: string[] = [];
    await registerGlobalShortcut("Control+KeyV", (state) => states.push(state));
    expect(register).toHaveBeenCalledWith("Control+KeyV", expect.any(Function));
    const handler = vi.mocked(register).mock.calls[0]?.[1];
    const event = (state: ShortcutEvent["state"]): ShortcutEvent => ({
      shortcut: "control+KeyV",
      id: 1,
      state,
    });
    handler?.(event("Pressed"));
    handler?.(event("Released"));
    expect(states).toEqual(["pressed", "released"]);
  });

  it("releases a registration this app left behind before registering again", async () => {
    vi.mocked(unregister).mockRejectedValue("not registered");
    await registerGlobalShortcut("F8", () => {});
    expect(unregister).toHaveBeenCalledWith("F8");
    expect(register).toHaveBeenCalledWith("F8", expect.any(Function));
  });

  it("rejects when the key cannot be registered", async () => {
    vi.mocked(register).mockRejectedValue("HotKey already registered");
    await expect(registerGlobalShortcut("F8", () => {})).rejects.toBe("HotKey already registered");
  });
});

describe("unregisterGlobalShortcut", () => {
  it("unregisters the accelerator", async () => {
    await unregisterGlobalShortcut("F8");
    expect(unregister).toHaveBeenCalledWith("F8");
  });
});
