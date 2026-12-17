import { describe, expect, it } from "vitest";

import {
  hideRemovedDevicesKey,
  parseHideRemovedDevices,
  readHideRemovedDevices,
  setHideRemovedDevices,
  type DeviceListPreferenceStorage,
} from "./deviceListPreferences";

function memoryStorage(initial: Record<string, string> = {}): DeviceListPreferenceStorage & { values: Map<string, string> } {
  const values = new Map(Object.entries(initial));
  return {
    values,
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => { values.set(key, value); },
  };
}

describe("Hide removed devices preference", () => {
  it("is on by default and remembers off per account", () => {
    const storage = memoryStorage();
    expect(parseHideRemovedDevices(null)).toBe(true);
    expect(readHideRemovedDevices("default-account", storage)).toBe(true);

    setHideRemovedDevices("first-account", false, storage);
    expect(storage.values.get(hideRemovedDevicesKey("first-account"))).toBe("off");
    expect(readHideRemovedDevices("first-account", storage)).toBe(false);

    setHideRemovedDevices("second-account", true, storage);
    expect(readHideRemovedDevices("second-account", storage)).toBe(true);
  });

  it("keeps the explicit choice when storage cannot be written", () => {
    const broken: DeviceListPreferenceStorage = {
      getItem: () => { throw new Error("storage unavailable"); },
      setItem: () => { throw new Error("storage unavailable"); },
    };
    expect(readHideRemovedDevices("broken-account", broken)).toBe(true);
    setHideRemovedDevices("broken-account", false, broken);
    expect(readHideRemovedDevices("broken-account", broken)).toBe(false);
  });
});
