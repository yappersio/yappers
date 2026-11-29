import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { parseNoticeTarget, encodeNoticeTarget } from "./noticeTarget";
import { DEFAULT_NOTIFICATION_PREFERENCES, type NotificationPreferences } from "./notificationPreferences";
import {
  coalesceReminderEvents,
  parseRemindersDue,
  reminderNotices,
  STALE_EVENT_MS,
  type FiredReminder,
  type ReminderFacts,
  type RemindersDueEvent,
} from "./yappReminders";

const PEER = "a".repeat(64);
const SPACE = "b".repeat(64);
const CHANNEL = "c".repeat(64);
const I1 = "1".repeat(32);
const I2 = "2".repeat(32);
const NOW = 1_800_000_000_000;

function fired(instance: string, target: FiredReminder["target"], app = "Events"): FiredReminder {
  return { instance, id: "r", app, title: "Board games", body: "Sat 17:00 · Moda", target };
}

const dm: FiredReminder["target"] = { kind: "direct", peerAccountId: PEER, message: "d".repeat(32) };
const channel: FiredReminder["target"] = { kind: "channel", spaceId: SPACE, channelId: CHANNEL, message: "e".repeat(64) };

function facts(overrides: Partial<ReminderFacts> = {}, preferences: Partial<NotificationPreferences> = {}): ReminderFacts {
  return {
    preferences: { ...DEFAULT_NOTIFICATION_PREFERENCES, ...preferences },
    mutedChats: [],
    now: NOW,
    copy: enCatalog.webxdc,
    appLocked: false,
    chatLocked: () => false,
    entryHidden: false,
    chatName: (target) => (target.kind === "direct" ? "Kenji" : "Tokyo › #general"),
    lockCopy: { lockedTitle: "Yappers", lockedBody: "You have new activity.", noticeOne: "New message" },
    ...overrides,
  };
}

const event = (fire: FiredReminder[], missed: RemindersDueEvent["missed"] = null): RemindersDueEvent => ({
  takenAtMs: NOW,
  fire,
  missed,
  keys: [[I1, "r"]],
});

describe("Yapp reminders on screen", () => {
  it("titles each reminder with a fixed host label and the chat, the Yapp's words in the body", () => {
    const shown = reminderNotices(event([fired(I1, dm), fired(I2, channel, "Poll")]), facts());
    expect(shown.map((notice) => notice.title)).toEqual(["Yapp · Events · Kenji", "Yapp · Poll · Tokyo › #general"]);
    expect(shown[0]!.body).toBe("Board games — Sat 17:00 · Moda");
    expect(shown[0]!.target).toEqual({ kind: "direct", peerAccountId: PEER, yapp: I1 });
    expect(shown[1]!.target).toEqual({ kind: "channel", spaceId: SPACE, channelId: CHANNEL, yapp: I2 });
    expect(parseNoticeTarget(encodeNoticeTarget(shown[1]!.target!))).toEqual(shown[1]!.target);
  });

  it("respects notifications off, Do Not Disturb and every mute", () => {
    const both = event([fired(I1, dm), fired(I2, channel)]);
    expect(reminderNotices(both, facts({}, { desktop: false }))).toEqual([]);
    expect(reminderNotices(both, facts({}, { doNotDisturb: true }))).toEqual([]);
    expect(reminderNotices(both, facts({ mutedChats: [`dm:${PEER}`] })).map((notice) => notice.target)).toEqual([
      { kind: "channel", spaceId: SPACE, channelId: CHANNEL, yapp: I2 },
    ]);
    expect(reminderNotices(both, facts({}, { mutedSpaces: [SPACE] }))).toHaveLength(1);
    expect(reminderNotices(both, facts({}, { mutedChannels: [`${SPACE}/${CHANNEL}`] }))).toHaveLength(1);
    expect(reminderNotices(both, facts({ mutedChats: [`group:${SPACE}`] }))).toHaveLength(1);
  });

  it("shows none of the Yapp's own words, title or body, when message content is hidden", () => {
    const [notice] = reminderNotices(event([fired(I1, dm)]), facts({}, { showContent: false }));
    expect(notice!.title).toBe("Yapp · Events · Kenji");
    expect(notice!.body).toBe("Reminder");
    expect(`${notice!.title} ${notice!.body}`).not.toContain("Board games");
  });

  it("goes through the app lock and the chat lock as every notice does", () => {
    const locked = reminderNotices(event([fired(I1, dm)]), facts({ appLocked: true }));
    expect(locked).toEqual([{ title: "Yappers", body: "You have new activity." }]);
    const chatLocked = reminderNotices(event([fired(I1, dm), fired(I2, channel)]), facts({ chatLocked: (key) => key === `dm:${PEER}` }));
    expect(chatLocked[0]).toEqual({ title: "Yappers", body: "New message", target: { kind: "direct", peerAccountId: PEER, yapp: I1 }, locked: true });
    expect(chatLocked[1]!.title).toBe("Yapp · Events · Tokyo › #general");
    const hidden = reminderNotices(event([fired(I1, dm)]), facts({ chatLocked: () => true, entryHidden: true }));
    expect(hidden[0]!.target).toBeUndefined();
  });

  it("folds late reminders into one summary, never a burst, naming no Yapp of a locked chat", () => {
    const one = { count: 40, groups: [{ instance: I1, app: "Events", target: dm, count: 40 }] };
    const shown = reminderNotices(event([], one), facts());
    expect(shown).toHaveLength(1);
    expect(shown[0]!.title).toBe("Missed Yapp reminders");
    expect(shown[0]!.body).toBe("Events (40)");
    expect(shown[0]!.target).toEqual({ kind: "direct", peerAccountId: PEER, yapp: I1 });
    const late = reminderNotices(event([fired(I1, dm), fired(I2, channel, "Poll")]), facts({ now: NOW + STALE_EVENT_MS + 1 }));
    expect(late).toHaveLength(1);
    expect(late[0]!.body).toBe("Events, Poll (2)");
    expect(late[0]!.target).toBeUndefined();
    // A muted chat's missed reminders are not told; a locked chat's are counted without names.
    expect(reminderNotices(event([], one), facts({ mutedChats: [`dm:${PEER}`] }))).toEqual([]);
    const two = {
      count: 3,
      groups: [
        { instance: I1, app: "Events", target: dm, count: 2 },
        { instance: I2, app: "Secret plans", target: channel, count: 1 },
      ],
    };
    const lockedChat = reminderNotices(event([], two), facts({ chatLocked: (key) => key === `group:${SPACE}` }));
    expect(lockedChat[0]!.body).toBe("3");
    expect(lockedChat[0]!.body).not.toContain("Secret plans");
    expect(reminderNotices(event([], two), facts({ appLocked: true }))).toEqual([{ title: "Yappers", body: "You have new activity." }]);
  });

  it("reads only what the host sends and drops anything malformed", () => {
    expect(parseRemindersDue(null)).toBeNull();
    expect(parseRemindersDue({ takenAtMs: "x", fire: [] })).toBeNull();
    const parsed = parseRemindersDue({
      takenAtMs: NOW,
      fire: [
        { instance: I1, id: "r", app: "Events", title: "t", body: "", target: { kind: "direct", peerAccountId: PEER, message: "m" } },
        { instance: "../x", app: "Events", title: "t", body: "", target: { kind: "direct", peerAccountId: PEER, message: "m" } },
        { instance: I2, app: "Events", title: "t", body: "", target: { kind: "person", accountId: PEER } },
      ],
      missed: { count: 2, groups: [{ instance: I1, app: "Events", target: dm, count: 2 }, { instance: "x", app: 4 }] },
      keys: [[I1, "r"], ["../x", "r"], [I2]],
    });
    expect(parsed?.fire.map((reminder) => reminder.instance)).toEqual([I1]);
    expect(parsed?.missed).toEqual({ count: 2, groups: [{ instance: I1, app: "Events", target: dm, count: 2 }] });
    expect(parsed?.keys).toEqual([[I1, "r"]]);
  });

  it("shows a resume's queued events as one, and never a reminder twice", () => {
    const missedOne = { count: 2, groups: [{ instance: I1, app: "Events", target: dm, count: 2 }] };
    const merged = coalesceReminderEvents([
      { takenAtMs: NOW, fire: [], missed: missedOne, keys: [[I1, "a"], [I1, "b"]] },
      { takenAtMs: NOW + 30_000, fire: [fired(I2, channel)], missed: { count: 1, groups: [{ instance: I1, app: "Events", target: dm, count: 1 }] }, keys: [[I2, "r"], [I1, "c"]] },
    ], new Set());
    expect(merged.missed).toEqual({ count: 3, groups: [{ instance: I1, app: "Events", target: dm, count: 3 }] });
    expect(merged.keys).toHaveLength(4);
    expect(merged.takenAtMs).toBe(NOW);
    const shown = reminderNotices(merged, facts());
    expect(shown.filter((notice) => notice.title === "Missed Yapp reminders")).toHaveLength(1);
    // Offered again after a lost acknowledgement: not shown again, still acknowledged.
    const again = coalesceReminderEvents([
      { takenAtMs: NOW, fire: [fired(I2, channel)], missed: missedOne, keys: [[I2, "r"], [I1, "a"], [I1, "b"]] },
    ], new Set([`${I2}\u0000r`, `${I1}\u0000a`, `${I1}\u0000b`]));
    expect(again.fire).toEqual([]);
    expect(again.missed).toBeNull();
    expect(again.keys).toHaveLength(3);
  });

  it("acknowledges every event it handled, shown or silenced", async () => {
    vi.useFakeTimers();
    const listeners: Array<(message: { payload: unknown }) => void> = [];
    vi.doMock("@tauri-apps/api/event", () => ({ listen: async (_name: string, handler: (message: { payload: unknown }) => void) => {
      listeners.push(handler);
      return () => undefined;
    } }));
    vi.resetModules();
    const fresh = await import("./yappReminders");
    const acknowledged: unknown[] = [];
    const shown: unknown[] = [];
    fresh.startYappReminders("acct", (notice) => shown.push(notice), () => {
      const { mutedChats: _muted, ...rest } = facts({}, { desktop: false });
      return rest;
    }, async (keys) => {
      acknowledged.push(keys);
    });
    await vi.advanceTimersByTimeAsync(0);
    listeners[0]!({ payload: { takenAtMs: NOW, fire: [fired(I1, dm)], missed: null, keys: [[I1, "r"]] } });
    await vi.advanceTimersByTimeAsync(fresh.COALESCE_MS);
    expect(shown).toEqual([]);
    expect(acknowledged).toEqual([[[I1, "r"]]]);
    vi.doUnmock("@tauri-apps/api/event");
    vi.useRealTimers();
  });
});
