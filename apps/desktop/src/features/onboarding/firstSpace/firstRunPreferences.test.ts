import { describe, expect, it } from "vitest";

import {
  createFirstRunPreferencesStore,
  DEFAULT_FIRST_RUN_PREFERENCES,
  FIRST_RUN_STORAGE_KEY,
  parseFirstRunPreferences,
  readFirstRunPreferences,
} from "./firstRunPreferences";

function memoryStorage(initial: Record<string, string> = {}) {
  const values = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
    refused: false,
    values,
  };
}

describe("first-run preferences", () => {
  it("starts with the welcome and both hints offered", () => {
    expect(readFirstRunPreferences(null)).toEqual(DEFAULT_FIRST_RUN_PREFERENCES);
    expect(DEFAULT_FIRST_RUN_PREFERENCES).toEqual({
      version: 1,
      welcomeDismissed: false,
      spacesPulseStopped: false,
      friendsPulseStopped: false,
    });
  });

  it("persists the dismissed welcome and each stopped hint", () => {
    const storage = memoryStorage();
    const store = createFirstRunPreferencesStore(() => storage);
    store.getState().dismissWelcome();
    store.getState().stopSpacesPulse();
    store.getState().stopFriendsPulse();
    expect(storage.values.get(FIRST_RUN_STORAGE_KEY)).toBe(JSON.stringify({
      version: 1,
      welcomeDismissed: true,
      spacesPulseStopped: true,
      friendsPulseStopped: true,
    }));
    expect(createFirstRunPreferencesStore(() => storage).getState().preferences).toEqual({
      version: 1,
      welcomeDismissed: true,
      spacesPulseStopped: true,
      friendsPulseStopped: true,
    });
  });

  it("ignores a malformed or foreign document", () => {
    expect(parseFirstRunPreferences({})).toBeNull();
    expect(parseFirstRunPreferences({ version: 2, welcomeDismissed: true, spacesPulseStopped: false, friendsPulseStopped: false })).toBeNull();
    expect(parseFirstRunPreferences({
      version: 1, welcomeDismissed: "yes", spacesPulseStopped: false, friendsPulseStopped: false,
    })).toBeNull();
    expect(readFirstRunPreferences(memoryStorage({ [FIRST_RUN_STORAGE_KEY]: "{nope" })))
      .toEqual(DEFAULT_FIRST_RUN_PREFERENCES);
  });

  it("keeps the choice in memory when the browser refuses the write", () => {
    const storage = memoryStorage();
    storage.setItem = () => {
      throw new Error("quota");
    };
    const store = createFirstRunPreferencesStore(() => storage);
    store.getState().dismissWelcome();
    expect(store.getState().preferences.welcomeDismissed).toBe(true);
    expect(store.getState().saveFailed).toBe(true);
  });
});
