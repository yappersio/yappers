import { beforeEach, describe, expect, it, vi } from "vitest";

const updater = vi.hoisted(() => ({ check: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => true,
  invoke: async () => ({ version: "0.0.4", endpoint: "", insecure: false, configured: true, installRestarts: false, previousError: null }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: updater.check }));
vi.mock("../../shared/platform/mobileRuntime", () => ({ isAndroidRuntime: () => false }));
vi.mock("../../shared/platform/iosRuntime", () => ({ isIosRuntime: () => false }));

import { checkForUpdates, dismissUpdate, updateStore } from "./updateStore";

const found = (version: string) => ({ version, body: "Fixes", close: async () => undefined });

describe("automatic update checks", () => {
  beforeEach(() => {
    updater.check.mockReset();
    updateStore.setState(updateStore.getInitialState(), true);
  });

  it("opens the dialog once for a release, also after a failed check", async () => {
    updater.check.mockResolvedValue(found("0.0.5"));
    await checkForUpdates();
    expect(updateStore.getState().open).toBe(true);
    dismissUpdate();

    updater.check.mockRejectedValueOnce(new Error("offline"));
    await checkForUpdates();
    expect(updateStore.getState()).toMatchObject({ phase: "available", open: false, release: { version: "0.0.5" } });

    await checkForUpdates();
    expect(updateStore.getState().open).toBe(false);

    updater.check.mockResolvedValue(found("0.0.6"));
    await checkForUpdates();
    expect(updateStore.getState()).toMatchObject({ open: true, release: { version: "0.0.6" } });
  });

  it("leaves an open dialog alone", async () => {
    updater.check.mockResolvedValue(found("0.0.5"));
    await checkForUpdates();
    const shown = updateStore.getState();
    await checkForUpdates();
    expect(updateStore.getState()).toBe(shown);
    expect(updater.check).toHaveBeenCalledTimes(1);
  });
});
