import { afterEach, describe, expect, it, vi } from "vitest";

import { OTHER_SPACE, SPACE, memoryStorage } from "./notificationFixtures";
import {
  channelMuteUntilKey,
  chatMuteKey,
  listMuteActive,
  muteEndsAt,
  muteRemainingMs,
  nextMuteEnd,
  parseMutedUntil,
  remainingParts,
  spaceMuteKey,
  sweepEnded,
  timedMuteActive,
} from "./muteUntil";
import {
  activeMutedChannels,
  activeMutedSpaces,
  activeTimedChatMutes,
  channelMuteKey,
  createNotificationPreferencesStore,
  isChannelMuted,
  isChatMutedTimed,
  isSpaceMuted,
  parseNotificationPreferences,
} from "./notificationPreferences";

const MINUTE = 60_000;

afterEach(() => {
  vi.useRealTimers();
});

describe("timed mute arithmetic", () => {
  it("ends 15 minutes to 24 hours after the start, or never for 'until turned back on'", () => {
    expect(muteEndsAt("15m", 1_000)).toBe(1_000 + 15 * MINUTE);
    expect(muteEndsAt("1h", 0)).toBe(60 * MINUTE);
    expect(muteEndsAt("8h", 0)).toBe(8 * 60 * MINUTE);
    expect(muteEndsAt("24h", 0)).toBe(24 * 60 * MINUTE);
    expect(muteEndsAt("forever", 5)).toBeNull();
  });

  it("is active only before its end", () => {
    const until = { a: 100 };
    expect(timedMuteActive(until, "a", 99)).toBe(true);
    expect(timedMuteActive(until, "a", 100)).toBe(false);
    expect(timedMuteActive(until, "b", 0)).toBe(false);
    expect(muteRemainingMs(until, "a", 40)).toBe(60);
    expect(muteRemainingMs(until, "a", 100)).toBeNull();
  });

  it("holds a list mute without an end until it is turned off, and one with an end until then", () => {
    expect(listMuteActive(["x"], {}, "x", "u:x", 10)).toBe(true);
    expect(listMuteActive([], {}, "x", "u:x", 10)).toBe(false);
    expect(listMuteActive(["x"], { "u:x": 20 }, "x", "u:x", 10)).toBe(true);
    expect(listMuteActive(["x"], { "u:x": 20 }, "x", "u:x", 20)).toBe(false);
  });

  it("rounds the remaining time up to minutes, then hours", () => {
    expect(remainingParts(1)).toEqual({ unit: "minutes", amount: 1 });
    expect(remainingParts(41 * MINUTE + 1)).toEqual({ unit: "minutes", amount: 42 });
    expect(remainingParts(59 * MINUTE)).toEqual({ unit: "minutes", amount: 59 });
    expect(remainingParts(60 * MINUTE)).toEqual({ unit: "hours", amount: 1 });
    expect(remainingParts(7 * 60 * MINUTE + 1)).toEqual({ unit: "hours", amount: 8 });
  });

  it("finds the earliest end and sweeps the ended ones", () => {
    expect(nextMuteEnd({})).toBeNull();
    expect(nextMuteEnd({ a: 30, b: 10, c: 20 })).toBe(10);
    const none = { a: 30 };
    expect(sweepEnded(none, 10).until).toBe(none);
    const swept = sweepEnded({ a: 30, b: 10, c: 20 }, 20);
    expect(swept.until).toEqual({ a: 30 });
    expect([...swept.ended].sort()).toEqual(["b", "c"]);
  });

  it("parses only a record of positive whole instants", () => {
    expect(parseMutedUntil({ a: 5 })).toEqual({ a: 5 });
    expect(parseMutedUntil([])).toBeNull();
    expect(parseMutedUntil({ a: "5" })).toBeNull();
    expect(parseMutedUntil({ a: 0 })).toBeNull();
    expect(parseMutedUntil({ a: 1.5 })).toBeNull();
    expect(parseMutedUntil({ "": 5 })).toBeNull();
  });
});

describe("timed mutes in the preferences", () => {
  it("honours a timed Space, channel and chat mute until it ends, then drops them by itself", () => {
    vi.useFakeTimers();
    vi.setSystemTime(1_000_000);
    const memory = memoryStorage();
    const store = createNotificationPreferencesStore(() => memory.storage);
    const state = () => store.getState();
    state().setSpaceMuted(SPACE, true, Date.now() + 15 * MINUTE);
    state().setChannelMuted(SPACE, "c1", true, Date.now() + 60 * MINUTE);
    state().setChatMutedUntil("dm:peer", Date.now() + 15 * MINUTE);
    state().setSpaceMuted(OTHER_SPACE, true);

    let prefs = state().preferences;
    expect(isSpaceMuted(prefs, SPACE)).toBe(true);
    expect(isChannelMuted(prefs, SPACE, "c1")).toBe(true);
    expect(isChatMutedTimed(prefs, "dm:peer")).toBe(true);
    expect(activeMutedSpaces(prefs, Date.now())).toEqual([SPACE, OTHER_SPACE]);
    expect(activeTimedChatMutes(prefs, Date.now())).toEqual(["dm:peer"]);
    expect(parseNotificationPreferences(JSON.parse(memory.storage.getItem("hub.notifications.v1")!))).not.toBeNull();

    vi.advanceTimersByTime(15 * MINUTE);
    prefs = state().preferences;
    expect(isSpaceMuted(prefs, SPACE)).toBe(false);
    expect(prefs.mutedSpaces).toEqual([OTHER_SPACE]);
    expect(isChatMutedTimed(prefs, "dm:peer")).toBe(false);
    expect(isChannelMuted(prefs, SPACE, "c1")).toBe(true);
    expect(isSpaceMuted(prefs, OTHER_SPACE)).toBe(true);

    vi.advanceTimersByTime(45 * MINUTE);
    prefs = state().preferences;
    expect(prefs.mutedChannels).toEqual([]);
    expect(prefs.mutedUntil).toEqual({});
  });

  it("does not hold a mute past its end even before the sweep runs, and unmuting clears the end", () => {
    const memory = memoryStorage();
    const store = createNotificationPreferencesStore(() => memory.storage);
    store.getState().setSpaceMuted(SPACE, true, 5_000);
    const prefs = store.getState().preferences;
    expect(isSpaceMuted(prefs, SPACE, 4_999)).toBe(true);
    expect(isSpaceMuted(prefs, SPACE, 5_000)).toBe(false);
    expect(activeMutedSpaces(prefs, 5_000)).toEqual([]);
    expect(activeMutedChannels(prefs, 5_000)).toEqual([]);
    store.getState().setSpaceMuted(SPACE, false);
    expect(store.getState().preferences.mutedUntil).toEqual({});
    store.getState().setSpaceMuted(SPACE, true, 9_000);
    store.getState().setSpaceMuted(SPACE, true);
    expect(store.getState().preferences.mutedUntil).toEqual({});
    expect(store.getState().preferences.mutedSpaces).toEqual([SPACE]);
  });

  it("names its keys apart so a Space, a channel and a chat never share an end", () => {
    expect(new Set([spaceMuteKey("x"), channelMuteUntilKey(channelMuteKey("x", "y")), chatMuteKey("dm:x")]).size).toBe(3);
  });
});
