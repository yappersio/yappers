import { describe, expect, it } from "vitest";

import { memoryStorage } from "../notifications/notificationFixtures";
import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  NOTIFICATION_PREFERENCES_STORAGE_KEY,
  parseNotificationPreferences,
  readNotificationPreferences,
} from "../notifications/notificationPreferences";
import {
  DEFAULT_UI_SOUND_PREFERENCES,
  UI_SOUND_PREFERENCES_STORAGE_KEY,
  createUISoundPreferencesStore,
  parseUISoundPreferences,
  readUISoundPreferences,
  type UISoundPreferences,
} from "./uiSoundPreferences";

const stored: UISoundPreferences = { version: 1, uiSounds: false, clickSounds: true, volume: 35 };

function setup(initial: Record<string, string> = {}) {
  const memory = memoryStorage(initial);
  const store = createUISoundPreferencesStore(() => memory.storage);
  return { store, memory };
}

function saved(memory: ReturnType<typeof memoryStorage>): unknown {
  return JSON.parse(memory.items.get(UI_SOUND_PREFERENCES_STORAGE_KEY)!);
}

describe("the interface sound preferences document", () => {
  it("starts with the cues on at a moderate volume and click sounds off", () => {
    expect(DEFAULT_UI_SOUND_PREFERENCES).toEqual({
      version: 1,
      uiSounds: true,
      clickSounds: false,
      volume: 70,
    });
  });

  it("round trips a valid document", () => {
    expect(parseUISoundPreferences(JSON.parse(JSON.stringify(stored)))).toEqual(stored);
  });

  it("rejects unknown keys, missing keys and wrong types", () => {
    expect(parseUISoundPreferences({ ...stored, extra: 1 })).toBeNull();
    const { clickSounds: _clickSounds, ...withoutClicks } = stored;
    expect(parseUISoundPreferences(withoutClicks)).toBeNull();
    expect(parseUISoundPreferences({ ...stored, uiSounds: "yes" })).toBeNull();
    expect(parseUISoundPreferences({ ...stored, clickSounds: 1 })).toBeNull();
    expect(parseUISoundPreferences({ ...stored, version: 2 })).toBeNull();
    expect(parseUISoundPreferences(null)).toBeNull();
    expect(parseUISoundPreferences([])).toBeNull();
    expect(parseUISoundPreferences("nope")).toBeNull();
  });

  it("takes only whole volumes from 0 to 100", () => {
    expect(parseUISoundPreferences({ ...stored, volume: 0 })?.volume).toBe(0);
    expect(parseUISoundPreferences({ ...stored, volume: 100 })?.volume).toBe(100);
    expect(parseUISoundPreferences({ ...stored, volume: 101 })).toBeNull();
    expect(parseUISoundPreferences({ ...stored, volume: -1 })).toBeNull();
    expect(parseUISoundPreferences({ ...stored, volume: 12.5 })).toBeNull();
    expect(parseUISoundPreferences({ ...stored, volume: Number.NaN })).toBeNull();
  });

  it("reads the defaults from no storage, an empty one, a broken one and an oversized one", () => {
    expect(readUISoundPreferences(null)).toEqual(DEFAULT_UI_SOUND_PREFERENCES);
    expect(readUISoundPreferences(memoryStorage().storage)).toEqual(DEFAULT_UI_SOUND_PREFERENCES);
    const broken = memoryStorage({ [UI_SOUND_PREFERENCES_STORAGE_KEY]: "{not json" });
    expect(readUISoundPreferences(broken.storage)).toEqual(DEFAULT_UI_SOUND_PREFERENCES);
    const invalid = memoryStorage({ [UI_SOUND_PREFERENCES_STORAGE_KEY]: JSON.stringify({ uiSounds: 1 }) });
    expect(readUISoundPreferences(invalid.storage)).toEqual(DEFAULT_UI_SOUND_PREFERENCES);
    const oversized = memoryStorage({ [UI_SOUND_PREFERENCES_STORAGE_KEY]: `"${"x".repeat(2_000)}"` });
    expect(readUISoundPreferences(oversized.storage)).toEqual(DEFAULT_UI_SOUND_PREFERENCES);
    const throwing = {
      getItem: () => {
        throw new Error("blocked");
      },
    } as unknown as Storage;
    expect(readUISoundPreferences(throwing)).toEqual(DEFAULT_UI_SOUND_PREFERENCES);
  });
});

describe("the interface sound preferences store", () => {
  it("reads the stored document when it is created", () => {
    const { store } = setup({ [UI_SOUND_PREFERENCES_STORAGE_KEY]: JSON.stringify(stored) });
    expect(store.getState().preferences).toEqual(stored);
    expect(store.getState().saveFailed).toBe(false);
  });

  it("writes every change and a new store reads it back", () => {
    const { store, memory } = setup();
    store.getState().update({ uiSounds: false, clickSounds: true, volume: 40 });
    expect(saved(memory)).toEqual({ version: 1, uiSounds: false, clickSounds: true, volume: 40 });
    const again = createUISoundPreferencesStore(() => memory.storage);
    expect(again.getState().preferences).toEqual(store.getState().preferences);
  });

  it("rounds and clamps the volume, and ignores one that is not a number", () => {
    const { store } = setup();
    store.getState().update({ volume: 33.6 });
    expect(store.getState().preferences.volume).toBe(34);
    store.getState().update({ volume: 250 });
    expect(store.getState().preferences.volume).toBe(100);
    store.getState().update({ volume: -5 });
    expect(store.getState().preferences.volume).toBe(0);
    store.getState().update({ volume: Number.NaN });
    expect(store.getState().preferences.volume).toBe(0);
  });

  it("writes nothing when nothing changed", () => {
    const { store, memory } = setup();
    store.getState().update({ uiSounds: true, clickSounds: false, volume: 70 });
    store.getState().update({});
    expect(memory.items.size).toBe(0);
  });

  it("keeps the preferences in memory and says so when a write fails", () => {
    const { store, memory } = setup();
    memory.failWrites(true);
    store.getState().update({ uiSounds: false });
    expect(store.getState().preferences.uiSounds).toBe(false);
    expect(store.getState().saveFailed).toBe(true);
    memory.failWrites(false);
    store.getState().update({ uiSounds: true });
    expect(store.getState().saveFailed).toBe(false);
  });

  it("works without storage, and never calls that a failed save", () => {
    const store = createUISoundPreferencesStore(() => null);
    store.getState().update({ clickSounds: true });
    expect(store.getState().preferences.clickSounds).toBe(true);
    expect(store.getState().saveFailed).toBe(false);
  });
});

describe("beside the notification preferences", () => {
  it("keeps its own key, so neither document reads or writes the other", () => {
    expect(UI_SOUND_PREFERENCES_STORAGE_KEY).not.toBe(NOTIFICATION_PREFERENCES_STORAGE_KEY);
    const { store, memory } = setup();
    store.getState().update({ volume: 10 });
    expect([...memory.items.keys()]).toEqual([UI_SOUND_PREFERENCES_STORAGE_KEY]);
  });

  it("reads a notification document beside the interface sounds, untouched", () => {
    const before = {
      version: 1,
      desktop: false,
      sounds: true,
      volume: 35,
      showContent: false,
      doNotDisturb: true,
      mutedSpaces: ["space-1"],
      mutedChannels: ["space-1/general"],
      mutedUntil: {},
    };
    expect(parseNotificationPreferences(before)).toEqual(before);
    const memory = memoryStorage({ [NOTIFICATION_PREFERENCES_STORAGE_KEY]: JSON.stringify(before) });
    const read = readNotificationPreferences(memory.storage);
    expect(read).toEqual(before);
    expect(read).not.toEqual(DEFAULT_NOTIFICATION_PREFERENCES);
  });

  it("does not take a notification document for its own, or the other way round", () => {
    expect(parseUISoundPreferences(DEFAULT_NOTIFICATION_PREFERENCES)).toBeNull();
    expect(parseNotificationPreferences(DEFAULT_UI_SOUND_PREFERENCES)).toBeNull();
  });
});
