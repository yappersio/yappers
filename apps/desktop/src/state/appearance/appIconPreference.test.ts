import { describe, expect, it } from "vitest";

import { APP_ICON_MATCH_KEY, type DeviceKey } from "../../shared/storage/scopedStorage";
import { createAppIconPreferenceStore, readAppIconMatch } from "./appIconPreference";

function memory(initial: Record<string, string> = {}) {
  const values = new Map(Object.entries(initial));
  return {
    values,
    getItem(key: DeviceKey): string | null {
      return values.get(key) ?? null;
    },
    setItem(key: DeviceKey, value: string): void {
      values.set(key, value);
    },
  };
}

describe("app icon preference", () => {
  it("is off by default and for any value but an explicit true", () => {
    expect(readAppIconMatch(memory())).toBe(false);
    expect(readAppIconMatch(memory({ [APP_ICON_MATCH_KEY]: "false" }))).toBe(false);
    expect(readAppIconMatch(memory({ [APP_ICON_MATCH_KEY]: "1" }))).toBe(false);
    expect(readAppIconMatch(memory({ [APP_ICON_MATCH_KEY]: "true" }))).toBe(true);
  });

  it("stores the choice as a device setting and updates the store", () => {
    const storage = memory();
    const store = createAppIconPreferenceStore(() => storage);
    expect(store.getState().match).toBe(false);
    store.getState().setMatch(true);
    expect(store.getState().match).toBe(true);
    expect(storage.values.get(APP_ICON_MATCH_KEY)).toBe("true");
    expect(createAppIconPreferenceStore(() => storage).getState().match).toBe(true);
    store.getState().setMatch(false);
    expect(storage.values.get(APP_ICON_MATCH_KEY)).toBe("false");
  });

  it("keeps the in-memory choice when storage refuses it", () => {
    const store = createAppIconPreferenceStore(() => ({
      getItem: () => null,
      setItem: () => {
        throw new Error("quota");
      },
    }));
    store.getState().setMatch(true);
    expect(store.getState().match).toBe(true);
  });
});
