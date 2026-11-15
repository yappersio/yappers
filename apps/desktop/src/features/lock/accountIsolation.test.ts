import { afterEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../test/scopedStorage";

const SLOT_A = "0123456789abcdef";
const SLOT_B = "fedcba9876543210";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("lock storage per account", () => {
  it("does not show account A's idle timeout or backdrop to account B", async () => {
    const local = useSlot(SLOT_A);
    vi.resetModules();
    const preferencesA = await import("./lockPreferences");
    const backgroundA = await import("./lockBackground");
    preferencesA.lockPreferencesStore.getState().setIdleMinutes(60);
    backgroundA.writeLockBackground("black");
    expect(preferencesA.lockPreferencesStore.getState().preferences.idleMinutes).toBe(60);
    expect(backgroundA.readLockBackground()).toBe("black");

    useSlot(SLOT_B, local);
    vi.resetModules();
    const preferencesB = await import("./lockPreferences");
    const backgroundB = await import("./lockBackground");
    expect(preferencesB.lockPreferencesStore.getState().preferences).toEqual(
      preferencesB.DEFAULT_LOCK_PREFERENCES,
    );
    expect(backgroundB.readLockBackground()).toBe("art");
  });
});
