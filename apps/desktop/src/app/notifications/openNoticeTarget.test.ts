import { describe, expect, it, vi } from "vitest";

import type { NoticeTarget } from "./noticeTarget";
import {
  openNoticeTarget,
  type NoticeTargetActions,
  type NoticeTargetFacts,
} from "./openNoticeTarget";
import {
  ALICE,
  BOB,
  GENERAL,
  OTHER_SPACE,
  RANDOM,
  SPACE,
  channelSummary,
  contact,
  spaceSummary,
} from "./notificationFixtures";

function facts(overrides: Partial<NoticeTargetFacts> = {}): NoticeTargetFacts {
  return {
    locked: false,
    contacts: [contact({ accountId: ALICE })],
    spaces: [spaceSummary()],
    channelsOf: () => [
      channelSummary({ channelId: GENERAL }),
      channelSummary({ channelId: RANDOM }),
    ],
    ...overrides,
  };
}

function actions() {
  return {
    openChannel: vi.fn(),
    openDirect: vi.fn(),
    openFriend: vi.fn(),
    openPeople: vi.fn(),
    unavailable: vi.fn(),
  } satisfies NoticeTargetActions;
}

const channel: NoticeTarget = { kind: "channel", spaceId: SPACE, channelId: GENERAL };
const direct: NoticeTarget = { kind: "direct", peerAccountId: ALICE };
const person: NoticeTarget = { kind: "person", accountId: ALICE };

function opensNothing(a: ReturnType<typeof actions>) {
  expect(a.openChannel).not.toHaveBeenCalled();
  expect(a.openDirect).not.toHaveBeenCalled();
  expect(a.openFriend).not.toHaveBeenCalled();
  expect(a.openPeople).not.toHaveBeenCalled();
}

describe("a click on a notification of a channel", () => {
  it("opens the channel", () => {
    const a = actions();
    expect(openNoticeTarget(channel, facts(), a)).toBe("opened");
    expect(a.openChannel).toHaveBeenCalledExactlyOnceWith(SPACE, GENERAL);
    expect(a.unavailable).not.toHaveBeenCalled();
  });

  it("opens it again for a second click: the travel sees to the rest", () => {
    const a = actions();
    openNoticeTarget(channel, facts(), a);
    openNoticeTarget(channel, facts(), a);
    expect(a.openChannel).toHaveBeenCalledTimes(2);
    expect(a.openChannel).toHaveBeenNthCalledWith(2, SPACE, GENERAL);
  });

  it("opens a channel of a Space that is not the first", () => {
    const a = actions();
    const second = spaceSummary({ spaceId: OTHER_SPACE, name: "Btlas" });
    const target = { kind: "channel", spaceId: OTHER_SPACE, channelId: RANDOM } as const;
    expect(openNoticeTarget(target, facts({ spaces: [spaceSummary(), second] }), a)).toBe("opened");
    expect(a.openChannel).toHaveBeenCalledExactlyOnceWith(OTHER_SPACE, RANDOM);
  });

  it("says the conversation is gone when the Space is not in the list", () => {
    const a = actions();
    expect(openNoticeTarget(channel, facts({ spaces: [] }), a)).toBe("gone");
    expect(a.unavailable).toHaveBeenCalledTimes(1);
    opensNothing(a);
  });

  it("says the conversation is gone when the Space is no longer the person's", () => {
    const left = actions();
    openNoticeTarget(channel, facts({ spaces: [spaceSummary({ isMember: false })] }), left);
    expect(left.unavailable).toHaveBeenCalledTimes(1);
    opensNothing(left);

    const archived = actions();
    openNoticeTarget(channel, facts({ spaces: [spaceSummary({ archived: true, updateRequired: false })] }), archived);
    expect(archived.unavailable).toHaveBeenCalledTimes(1);
    opensNothing(archived);
  });

  it("says the conversation is gone when the channel is not in the Space any more", () => {
    const a = actions();
    const only = [channelSummary({ channelId: RANDOM })];
    expect(openNoticeTarget(channel, facts({ channelsOf: () => only }), a)).toBe("gone");
    expect(a.unavailable).toHaveBeenCalledTimes(1);
    opensNothing(a);
  });

  it("asks for the channels of the Space the notification names", () => {
    const channelsOf = vi.fn((_spaceId: string) => null);
    openNoticeTarget(channel, facts({ channelsOf }), actions());
    expect(channelsOf).toHaveBeenCalledExactlyOnceWith(SPACE);
  });

  it("opens what the device has not listed yet: the scene loads its own data", () => {
    const noChannels = actions();
    expect(openNoticeTarget(channel, facts({ channelsOf: () => null }), noChannels)).toBe("opened");
    expect(noChannels.openChannel).toHaveBeenCalledExactlyOnceWith(SPACE, GENERAL);

    const noSpaces = actions();
    expect(openNoticeTarget(channel, facts({ spaces: null }), noSpaces)).toBe("opened");
    expect(noSpaces.openChannel).toHaveBeenCalledExactlyOnceWith(SPACE, GENERAL);
    expect(noSpaces.unavailable).not.toHaveBeenCalled();
  });
});

describe("a click on a notification of a direct message", () => {
  it("opens the conversation with the friend", () => {
    const a = actions();
    expect(openNoticeTarget(direct, facts(), a)).toBe("opened");
    expect(a.openDirect).toHaveBeenCalledExactlyOnceWith(ALICE);
  });

  it.each([
    ["not a contact", []],
    ["a request not accepted yet", [contact({ accountId: ALICE, state: "pending" })]],
    ["blocked", [contact({ accountId: ALICE, state: "blocked" })]],
    ["another person's contact only", [contact({ accountId: BOB })]],
  ])("says the conversation is gone when the friend is %s", (_name, contacts) => {
    const a = actions();
    expect(openNoticeTarget(direct, facts({ contacts }), a)).toBe("gone");
    expect(a.unavailable).toHaveBeenCalledTimes(1);
    opensNothing(a);
  });
});

describe("a click on a notification of a person", () => {
  it("opens the friend's profile on the People page", () => {
    const a = actions();
    expect(openNoticeTarget(person, facts(), a)).toBe("opened");
    expect(a.openFriend).toHaveBeenCalledExactlyOnceWith(ALICE);
    expect(a.openPeople).not.toHaveBeenCalled();
  });

  it.each(["pending", "blocked"] as const)(
    "opens the People page alone while the person is %s: there is no profile to show",
    (state) => {
      const a = actions();
      const contacts = [contact({ accountId: ALICE, state })];
      expect(openNoticeTarget(person, facts({ contacts }), a)).toBe("opened");
      expect(a.openPeople).toHaveBeenCalledTimes(1);
      expect(a.openFriend).not.toHaveBeenCalled();
    },
  );

  it("says the person is gone when the request was withdrawn", () => {
    const a = actions();
    expect(openNoticeTarget(person, facts({ contacts: [] }), a)).toBe("gone");
    expect(a.unavailable).toHaveBeenCalledTimes(1);
    opensNothing(a);
  });
});

describe("a click while the app is locked", () => {
  it.each([channel, direct, person])("opens nothing and says nothing: $kind", (target) => {
    const a = actions();
    expect(openNoticeTarget(target, facts({ locked: true }), a)).toBe("held");
    opensNothing(a);
    expect(a.unavailable).not.toHaveBeenCalled();
  });

  it("holds a conversation that is gone too: the lock screen shows no news", () => {
    const a = actions();
    expect(openNoticeTarget(direct, facts({ locked: true, contacts: [] }), a)).toBe("held");
    expect(a.unavailable).not.toHaveBeenCalled();
  });
});
