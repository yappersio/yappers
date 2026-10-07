import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import {
  channelIsSilent,
  decideChannelMessage,
  decideDirectMessage,
  decideFriend,
  decideVoice,
  shownNotice,
  type Attention,
} from "./notificationDecision";
import { ALICE, GENERAL, OTHER_SPACE, RANDOM, SPACE, VOICE } from "./notificationFixtures";
import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  channelMuteKey,
  type NotificationPreferences,
} from "./notificationPreferences";

const channel = { spaceId: SPACE, channelId: GENERAL };

function preferences(overrides: Partial<NotificationPreferences> = {}): NotificationPreferences {
  return { ...DEFAULT_NOTIFICATION_PREFERENCES, ...overrides };
}

function attention(overrides: Partial<Attention> = {}): Attention {
  return { windowFocused: true, open: null, locked: false, ...overrides };
}

const openChannel: Attention["open"] = { kind: "channel", spaceId: SPACE, channelId: GENERAL };
const openDirect: Attention["open"] = { kind: "direct", peerAccountId: ALICE };

describe("a message in a Space channel", () => {
  it("notifies a focused window that has another channel open", () => {
    const other = { kind: "channel", spaceId: SPACE, channelId: RANDOM } as const;
    expect(decideChannelMessage(preferences(), attention({ open: other }), channel, false)).toEqual({
      toast: true,
      sound: "message",
    });
  });

  it("notifies a focused window that shows no conversation", () => {
    expect(decideChannelMessage(preferences(), attention(), channel, false)).toEqual({
      toast: true,
      sound: "message",
    });
  });

  it("notifies a focused window that has a channel of another Space with the same id open", () => {
    const other = { kind: "channel", spaceId: OTHER_SPACE, channelId: GENERAL } as const;
    expect(decideChannelMessage(preferences(), attention({ open: other }), channel, false)).not.toBeNull();
  });

  it("notifies a Space at Only mentions of mentions alone, and one at Nothing of none", () => {
    expect(decideChannelMessage(preferences(), attention(), channel, false, "mentions")).toBeNull();
    expect(decideChannelMessage(preferences(), attention(), channel, true, "mentions")).toEqual({
      toast: true,
      sound: "mention",
    });
    expect(decideChannelMessage(preferences(), attention(), channel, true, "nothing")).toBeNull();
  });

  it("says nothing while the channel is open in a focused window: the reader sees it arrive", () => {
    expect(decideChannelMessage(preferences(), attention({ open: openChannel }), channel, false)).toBeNull();
  });

  it("notifies an unfocused window even when the channel is open", () => {
    expect(
      decideChannelMessage(preferences(), attention({ windowFocused: false, open: openChannel }), channel, false),
    ).toEqual({ toast: true, sound: "message" });
  });

  it("notifies an unfocused window that shows a direct conversation or nothing", () => {
    for (const open of [null, openDirect]) {
      expect(
        decideChannelMessage(preferences(), attention({ windowFocused: false, open }), channel, false),
      ).not.toBeNull();
    }
  });

  it("gives a mention its own sound, under the same rule", () => {
    expect(decideChannelMessage(preferences(), attention(), channel, true)).toEqual({
      toast: true,
      sound: "mention",
    });
    expect(
      decideChannelMessage(preferences(), attention({ windowFocused: false, open: openChannel }), channel, true),
    ).toEqual({ toast: true, sound: "mention" });
    expect(decideChannelMessage(preferences(), attention({ open: openChannel }), channel, true)).toBeNull();
  });

  it("is silenced by Do Not Disturb, mention or not", () => {
    const dnd = preferences({ doNotDisturb: true });
    expect(decideChannelMessage(dnd, attention({ windowFocused: false }), channel, false)).toBeNull();
    expect(decideChannelMessage(dnd, attention({ windowFocused: false }), channel, true)).toBeNull();
  });

  it("is silenced by a muted Space, mention or not", () => {
    const muted = preferences({ mutedSpaces: [SPACE] });
    expect(decideChannelMessage(muted, attention({ windowFocused: false }), channel, false)).toBeNull();
    expect(decideChannelMessage(muted, attention({ windowFocused: false }), channel, true)).toBeNull();
    expect(
      decideChannelMessage(muted, attention({ windowFocused: false }), { spaceId: OTHER_SPACE, channelId: GENERAL }, false),
    ).not.toBeNull();
  });

  it("is silenced by a muted channel only in that channel", () => {
    const muted = preferences({ mutedChannels: [channelMuteKey(SPACE, GENERAL)] });
    expect(decideChannelMessage(muted, attention({ windowFocused: false }), channel, true)).toBeNull();
    expect(
      decideChannelMessage(muted, attention({ windowFocused: false }), { spaceId: SPACE, channelId: RANDOM }, false),
    ).not.toBeNull();
    expect(
      decideChannelMessage(muted, attention({ windowFocused: false }), { spaceId: OTHER_SPACE, channelId: GENERAL }, false),
    ).not.toBeNull();
  });

  it("keeps the sound when desktop notifications are off, and the toast when sounds are", () => {
    expect(decideChannelMessage(preferences({ desktop: false }), attention(), channel, false)).toEqual({
      toast: false,
      sound: "message",
    });
    expect(decideChannelMessage(preferences({ sounds: false }), attention(), channel, false)).toEqual({
      toast: true,
      sound: null,
    });
    expect(decideChannelMessage(preferences({ volume: 0 }), attention(), channel, false)).toEqual({
      toast: true,
      sound: null,
    });
  });

  it("does nothing when desktop notifications and sounds are both off", () => {
    expect(decideChannelMessage(preferences({ desktop: false, sounds: false }), attention(), channel, true)).toBeNull();
    expect(decideChannelMessage(preferences({ desktop: false, volume: 0 }), attention(), channel, false)).toBeNull();
  });
});

describe("channelIsSilent", () => {
  it("is true when nothing can come of the channel's news", () => {
    expect(channelIsSilent(preferences(), channel)).toBe(false);
    expect(channelIsSilent(preferences({ doNotDisturb: true }), channel)).toBe(true);
    expect(channelIsSilent(preferences({ mutedSpaces: [SPACE] }), channel)).toBe(true);
    expect(channelIsSilent(preferences({ mutedChannels: [channelMuteKey(SPACE, GENERAL)] }), channel)).toBe(true);
    expect(channelIsSilent(preferences({ desktop: false, sounds: false }), channel)).toBe(true);
    expect(channelIsSilent(preferences({ desktop: false }), channel)).toBe(false);
    expect(channelIsSilent(preferences({ sounds: false }), channel)).toBe(false);
  });
});

describe("a direct message", () => {
  it("follows the same rule: news unless that conversation is open in a focused window", () => {
    expect(decideDirectMessage(preferences(), attention(), ALICE)).toEqual({ toast: true, sound: "direct" });
    expect(decideDirectMessage(preferences(), attention({ open: openChannel }), ALICE)).not.toBeNull();
    expect(
      decideDirectMessage(preferences(), attention({ open: { kind: "direct", peerAccountId: "someone-else" } }), ALICE),
    ).not.toBeNull();
    expect(decideDirectMessage(preferences(), attention({ open: openDirect }), ALICE)).toBeNull();
    expect(
      decideDirectMessage(preferences(), attention({ windowFocused: false, open: openDirect }), ALICE),
    ).toEqual({ toast: true, sound: "direct" });
  });

  it("is silenced by Do Not Disturb; no mute applies to a friend", () => {
    expect(decideDirectMessage(preferences({ doNotDisturb: true }), attention(), ALICE)).toBeNull();
    expect(
      decideDirectMessage(preferences({ mutedSpaces: [SPACE], mutedChannels: [`${SPACE}/${GENERAL}`] }), attention(), ALICE),
    ).not.toBeNull();
  });

  it("honours the desktop and sound switches", () => {
    expect(decideDirectMessage(preferences({ desktop: false }), attention(), ALICE)).toEqual({
      toast: false,
      sound: "direct",
    });
    expect(decideDirectMessage(preferences({ sounds: false }), attention(), ALICE)).toEqual({
      toast: true,
      sound: null,
    });
    expect(decideDirectMessage(preferences({ desktop: false, sounds: false }), attention(), ALICE)).toBeNull();
  });
});

describe("a friend request and its acceptance", () => {
  it("are always news, in a focused window too", () => {
    expect(decideFriend(preferences())).toEqual({ toast: true, sound: "friendRequest" });
  });

  it("are silenced by Do Not Disturb", () => {
    expect(decideFriend(preferences({ doNotDisturb: true }))).toBeNull();
  });

  it("honour the desktop and sound switches", () => {
    expect(decideFriend(preferences({ desktop: false }))).toEqual({ toast: false, sound: "friendRequest" });
    expect(decideFriend(preferences({ sounds: false }))).toEqual({ toast: true, sound: null });
    expect(decideFriend(preferences({ desktop: false, sounds: false }))).toBeNull();
  });
});

describe("a voice cue", () => {
  const room = { spaceId: SPACE, channelId: VOICE };

  it("is a sound only, focused window or not", () => {
    expect(decideVoice(preferences(), room, "voiceJoin")).toEqual({ toast: false, sound: "voiceJoin" });
    expect(decideVoice(preferences(), room, "voiceLeave")).toEqual({ toast: false, sound: "voiceLeave" });
  });

  it("is silenced by Do Not Disturb and by a muted Space or channel", () => {
    expect(decideVoice(preferences({ doNotDisturb: true }), room, "voiceJoin")).toBeNull();
    expect(decideVoice(preferences({ mutedSpaces: [SPACE] }), room, "voiceJoin")).toBeNull();
    expect(decideVoice(preferences({ mutedChannels: [channelMuteKey(SPACE, VOICE)] }), room, "voiceLeave")).toBeNull();
    expect(decideVoice(preferences({ mutedSpaces: [OTHER_SPACE] }), room, "voiceJoin")).not.toBeNull();
  });

  it("needs the sounds on: desktop notifications never carry a cue", () => {
    expect(decideVoice(preferences({ sounds: false }), room, "voiceJoin")).toBeNull();
    expect(decideVoice(preferences({ volume: 0 }), room, "voiceJoin")).toBeNull();
    expect(decideVoice(preferences({ desktop: false }), room, "voiceJoin")).toEqual({
      toast: false,
      sound: "voiceJoin",
    });
  });
});

describe("a locked app (test round 1, T30)", () => {
  const locked = attention({ locked: true });
  const lockedOnChannel = attention({ locked: true, open: openChannel });
  const lockedOnDirect = attention({ locked: true, open: openDirect });

  it("notifies of news in the conversation the window showed: the reader sees the lock screen", () => {
    expect(decideChannelMessage(preferences(), lockedOnChannel, channel, false)).toEqual({
      toast: true,
      sound: "message",
    });
    expect(decideDirectMessage(preferences(), lockedOnDirect, ALICE)).toEqual({
      toast: true,
      sound: "direct",
    });
  });

  it("keeps Do Not Disturb and the mutes", () => {
    expect(decideChannelMessage(preferences({ doNotDisturb: true }), locked, channel, true)).toBeNull();
    expect(decideChannelMessage(preferences({ mutedSpaces: [SPACE] }), locked, channel, false)).toBeNull();
    expect(decideDirectMessage(preferences({ doNotDisturb: true }), locked, ALICE)).toBeNull();
  });

  it("shows the locked notice in place of any notice's words, and the words when unlocked", () => {
    const copy = enCatalog.notifications.toast;
    const notice = { title: "Atlas #general", body: "Alice: the launch code is 4471" };
    expect(shownNotice(locked, notice, copy)).toEqual({
      title: copy.lockedTitle,
      body: copy.lockedBody,
    });
    expect(shownNotice(attention(), notice, copy)).toBe(notice);
  });
});
