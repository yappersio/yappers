import { describe, expect, it, vi } from "vitest";

import { GENERAL, OTHER_SPACE, SPACE, memoryStorage } from "./notificationFixtures";
import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  MAX_MUTED_CHANNELS,
  MAX_MUTED_SPACES,
  NOTIFICATION_PREFERENCES_STORAGE_KEY,
  accountNoticePolicy,
  channelMuteKey,
  createNotificationPreferencesStore,
  isChannelMuted,
  isSpaceMuted,
  parseNotificationPreferences,
  readNotificationPreferences,
  soundsAudible,
  type NotificationPreferences,
} from "./notificationPreferences";

const stored: NotificationPreferences = {
  version: 1,
  desktop: false,
  sounds: true,
  volume: 35,
  showContent: false,
  doNotDisturb: true,
  mutedSpaces: [SPACE],
  mutedChannels: [channelMuteKey(SPACE, GENERAL)],
  mutedUntil: {},
};

function setup(initial: Record<string, string> = {}) {
  const memory = memoryStorage(initial);
  const store = createNotificationPreferencesStore(() => memory.storage);
  return { store, memory };
}

function saved(memory: ReturnType<typeof memoryStorage>): unknown {
  return JSON.parse(memory.items.get(NOTIFICATION_PREFERENCES_STORAGE_KEY)!);
}

describe("the notification preferences document", () => {
  it("round trips a valid document", () => {
    expect(parseNotificationPreferences(JSON.parse(JSON.stringify(stored)))).toEqual(stored);
  });

  it("rejects unknown keys, missing keys and wrong types", () => {
    expect(parseNotificationPreferences({ ...stored, extra: 1 })).toBeNull();
    const { desktop: _desktop, ...withoutDesktop } = stored;
    expect(parseNotificationPreferences(withoutDesktop)).toBeNull();
    expect(parseNotificationPreferences({ ...stored, sounds: "yes" })).toBeNull();
    expect(parseNotificationPreferences({ ...stored, version: 2 })).toBeNull();
    expect(parseNotificationPreferences(null)).toBeNull();
    expect(parseNotificationPreferences([])).toBeNull();
    expect(parseNotificationPreferences("nope")).toBeNull();
  });

  it("takes only whole volumes from 0 to 100", () => {
    expect(parseNotificationPreferences({ ...stored, volume: 0 })?.volume).toBe(0);
    expect(parseNotificationPreferences({ ...stored, volume: 100 })?.volume).toBe(100);
    expect(parseNotificationPreferences({ ...stored, volume: 101 })).toBeNull();
    expect(parseNotificationPreferences({ ...stored, volume: -1 })).toBeNull();
    expect(parseNotificationPreferences({ ...stored, volume: 12.5 })).toBeNull();
    expect(parseNotificationPreferences({ ...stored, volume: Number.NaN })).toBeNull();
  });

  it("rejects duplicated, empty, non-string and oversized mute lists", () => {
    expect(parseNotificationPreferences({ ...stored, mutedSpaces: [SPACE, SPACE] })).toBeNull();
    expect(parseNotificationPreferences({ ...stored, mutedSpaces: [""] })).toBeNull();
    expect(parseNotificationPreferences({ ...stored, mutedSpaces: [1] })).toBeNull();
    expect(parseNotificationPreferences({ ...stored, mutedChannels: "x" })).toBeNull();
    const many = Array.from({ length: MAX_MUTED_SPACES + 1 }, (_, index) => `space-${index}`);
    expect(parseNotificationPreferences({ ...stored, mutedSpaces: many })).toBeNull();
    expect(parseNotificationPreferences({ ...stored, mutedSpaces: many.slice(0, MAX_MUTED_SPACES) })).not.toBeNull();
  });

  it("reads the defaults from no storage, an empty one, a broken one and an oversized one", () => {
    expect(readNotificationPreferences(null)).toEqual(DEFAULT_NOTIFICATION_PREFERENCES);
    expect(readNotificationPreferences(memoryStorage().storage)).toEqual(DEFAULT_NOTIFICATION_PREFERENCES);
    const broken = memoryStorage({ [NOTIFICATION_PREFERENCES_STORAGE_KEY]: "{not json" });
    expect(readNotificationPreferences(broken.storage)).toEqual(DEFAULT_NOTIFICATION_PREFERENCES);
    const invalid = memoryStorage({ [NOTIFICATION_PREFERENCES_STORAGE_KEY]: JSON.stringify({ desktop: 1 }) });
    expect(readNotificationPreferences(invalid.storage)).toEqual(DEFAULT_NOTIFICATION_PREFERENCES);
    const oversized = memoryStorage({ [NOTIFICATION_PREFERENCES_STORAGE_KEY]: `"${"x".repeat(70_000)}"` });
    expect(readNotificationPreferences(oversized.storage)).toEqual(DEFAULT_NOTIFICATION_PREFERENCES);
    const throwing = {
      getItem: () => {
        throw new Error("blocked");
      },
    } as unknown as Storage;
    expect(readNotificationPreferences(throwing)).toEqual(DEFAULT_NOTIFICATION_PREFERENCES);
  });

  it("starts on: notifications and sounds at a moderate volume, showing content, no mutes", () => {
    expect(DEFAULT_NOTIFICATION_PREFERENCES).toEqual({
      version: 1,
      desktop: true,
      sounds: true,
      volume: 70,
      showContent: true,
      doNotDisturb: false,
      mutedSpaces: [],
      mutedChannels: [],
      mutedUntil: {},
    });
  });
});

describe("the mute and sound helpers", () => {
  it("knows a muted Space and a muted channel; a channel is only muted in its own Space", () => {
    expect(isSpaceMuted(stored, SPACE)).toBe(true);
    expect(isSpaceMuted(stored, OTHER_SPACE)).toBe(false);
    expect(isChannelMuted(stored, SPACE, GENERAL)).toBe(true);
    expect(isChannelMuted(stored, OTHER_SPACE, GENERAL)).toBe(false);
  });

  it("hears the sounds only while on and above zero", () => {
    expect(soundsAudible(DEFAULT_NOTIFICATION_PREFERENCES)).toBe(true);
    expect(soundsAudible({ ...DEFAULT_NOTIFICATION_PREFERENCES, sounds: false })).toBe(false);
    expect(soundsAudible({ ...DEFAULT_NOTIFICATION_PREFERENCES, volume: 0 })).toBe(false);
  });
});

describe("the notification preferences store", () => {
  it("reads the stored document when it is created", () => {
    const { store } = setup({ [NOTIFICATION_PREFERENCES_STORAGE_KEY]: JSON.stringify(stored) });
    expect(store.getState().preferences).toEqual(stored);
    expect(store.getState().saveFailed).toBe(false);
  });

  it("writes every change and a new store reads it back", () => {
    const { store, memory } = setup();
    store.getState().update({ desktop: false, volume: 40, doNotDisturb: true });
    expect(saved(memory)).toMatchObject({ desktop: false, volume: 40, doNotDisturb: true });
    const again = createNotificationPreferencesStore(() => memory.storage);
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

  it("saves the account notice policy only when the derived policy changes", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const store = createNotificationPreferencesStore(
      () => memoryStorage().storage,
      save,
    );
    store.getState().update({ desktop: false });
    await Promise.resolve();
    expect(save).toHaveBeenCalledWith({
      policy: "none",
      showContent: true,
      mutedUntil: {},
    });

    save.mockClear();
    store.getState().update({ volume: 10 });
    await Promise.resolve();
    expect(save).not.toHaveBeenCalled();

    const until = Date.now() + 60_000;
    store.getState().setChatMutedUntil("dm:peer", until);
    await Promise.resolve();
    expect(save).toHaveBeenCalledWith({
      policy: "none",
      showContent: true,
      mutedUntil: { "dm:peer": until },
    });
  });

  it("derives direct notices from desktop notifications and Do Not Disturb", () => {
    expect(accountNoticePolicy(DEFAULT_NOTIFICATION_PREFERENCES)).toMatchObject({
      policy: "direct",
      mutedUntil: {},
    });
    expect(
      accountNoticePolicy({
        ...DEFAULT_NOTIFICATION_PREFERENCES,
        doNotDisturb: true,
      }).policy,
    ).toBe("none");
    expect(
      accountNoticePolicy({
        ...DEFAULT_NOTIFICATION_PREFERENCES,
        desktop: false,
      }).policy,
    ).toBe("none");
  });

  it("writes nothing when nothing changed", () => {
    const { store, memory } = setup();
    store.getState().update({ desktop: true, volume: 70 });
    expect(memory.items.size).toBe(0);
    store.getState().setSpaceMuted(SPACE, false);
    store.getState().setChannelMuted(SPACE, GENERAL, false);
    expect(memory.items.size).toBe(0);
  });

  it("mutes and unmutes a Space and a channel", () => {
    const { store, memory } = setup();
    store.getState().setSpaceMuted(SPACE, true);
    store.getState().setChannelMuted(SPACE, GENERAL, true);
    expect(store.getState().preferences.mutedSpaces).toEqual([SPACE]);
    expect(store.getState().preferences.mutedChannels).toEqual([channelMuteKey(SPACE, GENERAL)]);
    expect(saved(memory)).toMatchObject({ mutedSpaces: [SPACE], mutedChannels: [`${SPACE}/${GENERAL}`] });
    store.getState().setSpaceMuted(SPACE, true);
    expect(store.getState().preferences.mutedSpaces).toEqual([SPACE]);
    store.getState().setSpaceMuted(SPACE, false);
    store.getState().setChannelMuted(SPACE, GENERAL, false);
    expect(store.getState().preferences.mutedSpaces).toEqual([]);
    expect(store.getState().preferences.mutedChannels).toEqual([]);
  });

  it("does not store a mute past the cap or with an empty id", () => {
    const { store } = setup();
    for (let index = 0; index < MAX_MUTED_SPACES; index += 1) store.getState().setSpaceMuted(`space-${index}`, true);
    store.getState().setSpaceMuted("one-too-many", true);
    expect(store.getState().preferences.mutedSpaces).toHaveLength(MAX_MUTED_SPACES);
    expect(isSpaceMuted(store.getState().preferences, "one-too-many")).toBe(false);
    store.getState().setSpaceMuted("", true);
    expect(store.getState().preferences.mutedSpaces).toHaveLength(MAX_MUTED_SPACES);
    for (let index = 0; index < MAX_MUTED_CHANNELS + 5; index += 1) {
      store.getState().setChannelMuted(SPACE, `channel-${index}`, true);
    }
    expect(store.getState().preferences.mutedChannels).toHaveLength(MAX_MUTED_CHANNELS);
  });

  it("keeps the preferences in memory and says so when a write fails", () => {
    const { store, memory } = setup();
    memory.failWrites(true);
    store.getState().update({ sounds: false });
    expect(store.getState().preferences.sounds).toBe(false);
    expect(store.getState().saveFailed).toBe(true);
    memory.failWrites(false);
    store.getState().update({ sounds: true });
    expect(store.getState().saveFailed).toBe(false);
  });

  it("works without storage, and never calls that a failed save", () => {
    const store = createNotificationPreferencesStore(() => null);
    store.getState().update({ desktop: false });
    store.getState().setSpaceMuted(SPACE, true);
    expect(store.getState().preferences.desktop).toBe(false);
    expect(isSpaceMuted(store.getState().preferences, SPACE)).toBe(true);
    expect(store.getState().saveFailed).toBe(false);
  });
});

describe("mutes at the cap and mutes left over", () => {
  const id = (index: number): string => index.toString(16).padStart(64, "0");

  it("counts a refused mute at the cap instead of doing nothing silently", () => {
    const { store } = setup();
    for (let index = 0; index < MAX_MUTED_SPACES; index += 1) store.getState().setSpaceMuted(id(index), true);
    expect(store.getState().preferences.mutedSpaces).toHaveLength(MAX_MUTED_SPACES);
    expect(store.getState().muteRefusals).toBe(0);
    store.getState().setSpaceMuted(id(MAX_MUTED_SPACES), true);
    expect(store.getState().preferences.mutedSpaces).toHaveLength(MAX_MUTED_SPACES);
    expect(store.getState().muteRefusals).toBe(1);
    // Unmuting at the cap is never refused, and frees a place.
    store.getState().setSpaceMuted(id(0), false);
    store.getState().setSpaceMuted(id(MAX_MUTED_SPACES), true);
    expect(store.getState().muteRefusals).toBe(1);
    expect(isSpaceMuted(store.getState().preferences, id(MAX_MUTED_SPACES))).toBe(true);
  });

  it("counts a refused channel mute at the cap", () => {
    const { store } = setup();
    for (let index = 0; index < MAX_MUTED_CHANNELS; index += 1) {
      store.getState().setChannelMuted(id(1), id(index), true);
    }
    store.getState().setChannelMuted(id(1), id(MAX_MUTED_CHANNELS), true);
    expect(store.getState().muteRefusals).toBe(1);
    expect(store.getState().preferences.mutedChannels).toHaveLength(MAX_MUTED_CHANNELS);
  });

  it("drops the mutes of Spaces and groups that left the directory, and only those", () => {
    const { store, memory } = setup();
    const gone = id(1);
    const kept = id(2);
    const goneChannel = id(3);
    const state = store.getState();
    state.setSpaceMuted(gone, true, Date.now() + 60_000);
    state.setSpaceMuted(kept, true);
    state.setChannelMuted(gone, goneChannel, true, Date.now() + 60_000);
    state.setChannelMuted(kept, goneChannel, true);
    state.setChatMutedUntil(`group:${gone}`, Date.now() + 60_000);
    state.setChatMutedUntil(`dm:${gone}`, Date.now() + 60_000);

    store.getState().pruneMissing(new Set([kept]));

    const after = store.getState().preferences;
    expect(after.mutedSpaces).toEqual([kept]);
    expect(after.mutedChannels).toEqual([channelMuteKey(kept, goneChannel)]);
    // A direct chat is not in the Space directory: its timed mute stays.
    expect(Object.keys(after.mutedUntil)).toEqual([`chat:dm:${gone}`]);
    expect(saved(memory)).toMatchObject({ mutedSpaces: [kept] });

    const before = store.getState().preferences;
    store.getState().pruneMissing(new Set([kept]));
    expect(store.getState().preferences).toBe(before);
  });

  it("frees a full list by pruning, so a new mute sticks", () => {
    const { store } = setup();
    for (let index = 0; index < MAX_MUTED_SPACES; index += 1) store.getState().setSpaceMuted(id(index), true);
    store.getState().pruneMissing(new Set([id(0)]));
    store.getState().setSpaceMuted(id(1000), true);
    expect(store.getState().muteRefusals).toBe(0);
    expect(isSpaceMuted(store.getState().preferences, id(1000))).toBe(true);
  });
});
