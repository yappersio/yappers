import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { parseNoticeTarget, encodeNoticeTarget } from "./noticeTarget";
import { DEFAULT_NOTIFICATION_PREFERENCES, type NotificationPreferences } from "./notificationPreferences";
import {
  parseRemindersDue,
  reminderNotices,
  STALE_EVENT_MS,
  type FiredReminder,
  type RemindersDueEvent,
} from "./yappReminders";

const PEER = "a".repeat(64);
const SPACE = "b".repeat(64);
const CHANNEL = "c".repeat(64);
const I1 = "1".repeat(32);
const I2 = "2".repeat(32);
const NOW = 1_800_000_000_000;

function fired(instance: string, target: FiredReminder["target"], app = "Events"): FiredReminder {
  return { instance, app, title: "Board games", body: "Sat 17:00 · Moda", target };
}

const dm: FiredReminder["target"] = { kind: "direct", peerAccountId: PEER, message: "d".repeat(32) };
const channel: FiredReminder["target"] = { kind: "channel", spaceId: SPACE, channelId: CHANNEL, message: "e".repeat(64) };

function notices(
  event: RemindersDueEvent,
  preferences: Partial<NotificationPreferences> = {},
  mutedChats: string[] = [],
  now = NOW,
) {
  return reminderNotices(event, {
    preferences: { ...DEFAULT_NOTIFICATION_PREFERENCES, ...preferences },
    mutedChats,
    now,
    copy: enCatalog.webxdc,
  });
}

const event = (fire: FiredReminder[], missed: RemindersDueEvent["missed"] = null): RemindersDueEvent => ({
  takenAtMs: NOW,
  fire,
  missed,
});

describe("Yapp reminders on screen", () => {
  it("shows each reminder under the Yapp's name, and its tap opens the chat and the Yapp", () => {
    const shown = notices(event([fired(I1, dm), fired(I2, channel, "Poll")]));
    expect(shown.map((notice) => notice.title)).toEqual(["Events: Board games", "Poll: Board games"]);
    expect(shown[0]!.body).toBe("Sat 17:00 · Moda");
    expect(shown[0]!.target).toEqual({ kind: "direct", peerAccountId: PEER, yapp: I1 });
    expect(shown[1]!.target).toEqual({ kind: "channel", spaceId: SPACE, channelId: CHANNEL, yapp: I2 });
    // The target survives the trip through the desktop and back.
    expect(parseNoticeTarget(encodeNoticeTarget(shown[1]!.target!))).toEqual(shown[1]!.target);
  });

  it("respects notifications off, Do Not Disturb and every mute", () => {
    const both = event([fired(I1, dm), fired(I2, channel)]);
    expect(notices(both, { desktop: false })).toEqual([]);
    expect(notices(both, { doNotDisturb: true })).toEqual([]);
    expect(notices(both, {}, [`dm:${PEER}`]).map((notice) => notice.target)).toEqual([
      { kind: "channel", spaceId: SPACE, channelId: CHANNEL, yapp: I2 },
    ]);
    expect(notices(both, { mutedSpaces: [SPACE] })).toHaveLength(1);
    expect(notices(both, { mutedChannels: [`${SPACE}/${CHANNEL}`] })).toHaveLength(1);
    expect(notices(both, {}, [`group:${SPACE}`])).toHaveLength(1);
  });

  it("keeps the reminder's words off the screen when message content is hidden", () => {
    const [notice] = notices(event([fired(I1, dm)]), { showContent: false });
    expect(notice!.title).toBe("Events: Board games");
    expect(notice!.body).toBe("Reminder");
  });

  it("folds late reminders into one summary, never a burst", () => {
    const shown = notices(event([], { count: 40, apps: ["Events"], instance: I1, target: dm }));
    expect(shown).toHaveLength(1);
    expect(shown[0]!.title).toBe("Missed Yapp reminders");
    expect(shown[0]!.body).toBe("Events (40)");
    expect(shown[0]!.target).toEqual({ kind: "direct", peerAccountId: PEER, yapp: I1 });
    // An event heard long after the host took it (a paused webview) is missed too.
    const late = notices(event([fired(I1, dm), fired(I2, channel, "Poll")]), {}, [], NOW + STALE_EVENT_MS + 1);
    expect(late).toHaveLength(1);
    expect(late[0]!.body).toBe("Events, Poll (2)");
    expect(late[0]!.target).toBeUndefined();
    // A muted chat's missed reminders are not told either.
    expect(notices(event([], { count: 3, apps: ["Events"], instance: I1, target: dm }), {}, [`dm:${PEER}`])).toEqual([]);
  });

  it("reads only what the host sends and drops anything malformed", () => {
    expect(parseRemindersDue(null)).toBeNull();
    expect(parseRemindersDue({ takenAtMs: "x", fire: [] })).toBeNull();
    const parsed = parseRemindersDue({
      takenAtMs: NOW,
      fire: [
        { instance: I1, app: "Events", title: "t", body: "", target: { kind: "direct", peerAccountId: PEER, message: "m" } },
        { instance: "../x", app: "Events", title: "t", body: "", target: { kind: "direct", peerAccountId: PEER, message: "m" } },
        { instance: I2, app: "Events", title: "t", body: "", target: { kind: "person", accountId: PEER } },
      ],
      missed: { count: 2, apps: ["Events", 4], instance: null, target: null },
    });
    expect(parsed?.fire.map((reminder) => reminder.instance)).toEqual([I1]);
    expect(parsed?.missed).toEqual({ count: 2, apps: ["Events"], instance: null, target: null });
  });
});
