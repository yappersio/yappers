import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import {
  ALICE,
  GENERAL,
  OTHER_SPACE,
  RANDOM,
  SPACE,
  VOICE,
  channelSummary,
  spaceSummary,
} from "./notificationFixtures";
import { DEFAULT_NOTIFICATION_PREFERENCES, channelMuteKey, type NotificationPreferences } from "./notificationPreferences";
import { unreadBadgeCount, type UnreadBadgeInput } from "./unreadBadge";

const preferences = (overrides: Partial<NotificationPreferences> = {}) => ({
  ...DEFAULT_NOTIFICATION_PREFERENCES,
  ...overrides,
});

function badge(overrides: Partial<UnreadBadgeInput> = {}, lists: [string, ScopedChannelSummary[]][] = []) {
  return unreadBadgeCount({
    spaces: [spaceSummary({ spaceId: SPACE }), spaceSummary({ spaceId: OTHER_SPACE, name: "Beta" })],
    channelLists: new Map(lists),
    directUnread: 0,
    preferences: preferences(),
    ...overrides,
  });
}

describe("unreadBadgeCount", () => {
  it("is zero with nothing unread, or nothing known", () => {
    expect(badge()).toBe(0);
    expect(badge({}, [[SPACE, [channelSummary()]]])).toBe(0);
    expect(badge({ spaces: [] })).toBe(0);
  });

  it("adds the unread messages of the text channels of every member Space", () => {
    const count = badge({}, [
      [SPACE, [channelSummary({ unreadCount: 3 }), channelSummary({ channelId: RANDOM, unreadCount: 4 })]],
      [OTHER_SPACE, [channelSummary({ unreadCount: 2 })]],
    ]);
    expect(count).toBe(9);
  });

  it("leaves out voice channels", () => {
    const count = badge({}, [
      [SPACE, [channelSummary({ unreadCount: 3 }), channelSummary({ channelId: VOICE, channelType: "voice", unreadCount: 9 })]],
    ]);
    expect(count).toBe(3);
  });

  it("adds the unread direct messages", () => {
    expect(badge({ directUnread: 5 })).toBe(5);
    expect(badge({ directUnread: 2 }, [[SPACE, [channelSummary({ unreadCount: 3 })]]])).toBe(5);
  });

  it("counts locked chats while their entry is visible and not at all when it is hidden", () => {
    expect(badge({ directUnread: 5, lockedUnread: 4 })).toBe(5);
    expect(badge({ directUnread: 5, lockedUnread: 4, lockedHidden: true })).toBe(1);
    expect(badge({ directUnread: 3, lockedUnread: 9, lockedHidden: true })).toBe(0);
  });

  it("leaves out a muted Space", () => {
    const count = badge({ preferences: preferences({ mutedSpaces: [SPACE] }) }, [
      [SPACE, [channelSummary({ unreadCount: 3 })]],
      [OTHER_SPACE, [channelSummary({ unreadCount: 2 })]],
    ]);
    expect(count).toBe(2);
  });

  it("leaves out a muted channel, in its own Space only", () => {
    const muted = preferences({ mutedChannels: [channelMuteKey(SPACE, GENERAL)] });
    const count = badge({ preferences: muted }, [
      [SPACE, [channelSummary({ unreadCount: 3 }), channelSummary({ channelId: RANDOM, unreadCount: 4 })]],
      [OTHER_SPACE, [channelSummary({ unreadCount: 2 })]],
    ]);
    expect(count).toBe(6);
  });

  it("keeps counting under Do Not Disturb: it silences, it does not hide", () => {
    const count = badge({ preferences: preferences({ doNotDisturb: true }), directUnread: 1 }, [
      [SPACE, [channelSummary({ unreadCount: 3 })]],
    ]);
    expect(count).toBe(4);
  });

  it("does not count Spaces the account is not a member of, or that were deleted", () => {
    const count = badge(
      {
        spaces: [
          spaceSummary({ spaceId: SPACE, isMember: false }),
          spaceSummary({ spaceId: OTHER_SPACE, archived: true, updateRequired: false }),
        ],
      },
      [
        [SPACE, [channelSummary({ unreadCount: 3 })]],
        [OTHER_SPACE, [channelSummary({ unreadCount: 2 })]],
      ],
    );
    expect(count).toBe(0);
  });

  it("does not count a list of a Space it does not know", () => {
    expect(badge({}, [[ALICE, [channelSummary({ unreadCount: 7 })]]])).toBe(0);
  });

  it("keeps a whole number, never negative", () => {
    expect(badge({ directUnread: -3 })).toBe(0);
    expect(badge({ directUnread: 2.7 })).toBe(2);
  });
});
