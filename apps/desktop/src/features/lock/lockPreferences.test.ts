import { describe, expect, it } from "vitest";

import {
  createLockPreferencesStore,
  DEFAULT_LOCK_PREFERENCES,
  LOCK_PREFERENCES_STORAGE_KEY,
  parseLockPreferences,
  readLockPreferences,
} from "./lockPreferences";

/** A `Storage` in memory; `failWrites` makes every write throw (a full or blocked store). */
function memoryStorage(initial: Record<string, string> = {}, failWrites = false): Storage {
  const data = new Map(Object.entries(initial));
  return {
    get length() {
      return data.size;
    },
    clear: () => data.clear(),
    getItem: (key) => data.get(key) ?? null,
    key: (index) => [...data.keys()][index] ?? null,
    removeItem: (key) => void data.delete(key),
    setItem(key, value) {
      if (failWrites) throw new Error("quota");
      data.set(key, value);
    },
  };
}

describe("this device's lock choices", () => {
  it("defaults to locking after 15 minutes idle, and reads a stored choice back", () => {
    expect(DEFAULT_LOCK_PREFERENCES.idleMinutes).toBe(15);
    expect(readLockPreferences(memoryStorage())).toEqual(DEFAULT_LOCK_PREFERENCES);
    const stored = memoryStorage({
      [LOCK_PREFERENCES_STORAGE_KEY]: JSON.stringify({ version: 1, idleMinutes: 0 }),
    });
    expect(readLockPreferences(stored).idleMinutes).toBe(0);
  });

  it("falls back to the defaults for anything it does not know, without throwing", () => {
    const read = (value: string) =>
      readLockPreferences(memoryStorage({ [LOCK_PREFERENCES_STORAGE_KEY]: value }));
    expect(read("not json")).toEqual(DEFAULT_LOCK_PREFERENCES);
    expect(read(JSON.stringify({ version: 2, idleMinutes: 5 }))).toEqual(DEFAULT_LOCK_PREFERENCES);
    expect(read(JSON.stringify({ version: 1, idleMinutes: 7 }))).toEqual(DEFAULT_LOCK_PREFERENCES);
    expect(read(JSON.stringify({ version: 1, idleMinutes: "5" }))).toEqual(DEFAULT_LOCK_PREFERENCES);
    expect(read(JSON.stringify({ version: 1, idleMinutes: 5, extra: true }))).toEqual(
      DEFAULT_LOCK_PREFERENCES,
    );
    expect(read("[]")).toEqual(DEFAULT_LOCK_PREFERENCES);
    expect(read("x".repeat(5_000))).toEqual(DEFAULT_LOCK_PREFERENCES);
    expect(readLockPreferences(null)).toEqual(DEFAULT_LOCK_PREFERENCES);
    expect(parseLockPreferences(null)).toBeNull();
  });

  it("writes a change, and only a change to a choice on offer", () => {
    const storage = memoryStorage();
    const store = createLockPreferencesStore(() => storage);
    store.getState().setIdleMinutes(30);
    expect(store.getState().preferences.idleMinutes).toBe(30);
    expect(JSON.parse(storage.getItem(LOCK_PREFERENCES_STORAGE_KEY) ?? "null")).toEqual({
      version: 1,
      idleMinutes: 30,
    });
    store.getState().setIdleMinutes(10 as never);
    expect(store.getState().preferences.idleMinutes).toBe(30);
  });

  it("keeps the choice in memory and says so when storage refuses it", () => {
    const store = createLockPreferencesStore(() => memoryStorage({}, true));
    store.getState().setIdleMinutes(5);
    expect(store.getState().preferences.idleMinutes).toBe(5);
    expect(store.getState().saveFailed).toBe(true);
  });

  it("says nothing failed when there is no storage to write to", () => {
    const store = createLockPreferencesStore(() => null);
    store.getState().setIdleMinutes(5);
    expect(store.getState().preferences.idleMinutes).toBe(5);
    expect(store.getState().saveFailed).toBe(false);
  });
});
