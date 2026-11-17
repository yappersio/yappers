import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary } from "../../../bridge/scopedSpacesBridge";
import type { CommandCopy, CommandProviderContext } from "../types";
import { voiceProvider } from "./voice";

function channel(channelId: string, name: string, channelType: "text" | "voice"): ScopedChannelSummary {
  return {
    channelId,
    name,
    mode: "read_write",
    channelType,
    isPrivate: false,
    unreadCount: 0,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
  };
}

const base: CommandProviderContext = {
  sourceRevision: 1,
  accountId: "account-a",
  contacts: [],
  devices: [],
  deviceName: () => "",
  recentActivity: [],
  providerActivity: [],
  spaces: [{ spaceId: "tokyo", name: "Tokyo Crew" }],
  channels: [
    {
      spaceId: "tokyo",
      spaceName: "Tokyo Crew",
      channels: [channel("general", "general", "text"), channel("lounge", "Lounge", "voice"), channel("late", "Late Night", "voice")],
    },
  ],
  voice: null,
  appearance: {
    current: "sky",
    names: { sky: "Open Sky", night: "Night Transit", lens: "Aperture", horizon: "Horizon", pixel: "Pixel City", relay: "Relay", terminal: "Threshold" },
  },
};

const copy = {
  voice: {
    join: (name: string) => `Join ${name}`,
    joinSubtitle: (space: string) => space,
    leave: "Leave voice",
    mute: "Mute",
    unmute: "Unmute",
    sessionSubtitle: "Voice",
    keywords: ["voice"],
  },
} as unknown as CommandCopy;

describe("voice in the palette", () => {
  it("offers to join the voice channels of cached lists, never text channels", () => {
    const results = voiceProvider.collect(base, copy);
    expect(results.map((result) => result.title)).toEqual(["Join Late Night", "Join Lounge"]);
    expect(results.every((result) => !result.safeRecentDestination)).toBe(true);
    expect(results[1].intent).toEqual({ kind: "join-voice", spaceId: "tokyo", channelId: "lounge" });
  });

  it("offers leave and the mute toggle while connected, and not the channel it is in", () => {
    const results = voiceProvider.collect({ ...base, voice: { spaceId: "tokyo", channelId: "lounge", muted: true } }, copy);
    expect(results.map((result) => result.id)).toEqual(["voice:leave", "voice:mute", "voice:join:tokyo:late"]);
    expect(results[1]).toMatchObject({ title: "Unmute", intent: { kind: "toggle-mute" } });
  });

  it("carries a voice channel's own icon, and none for a channel without one", () => {
    const iconic = { ...channel("lounge", "Lounge", "voice"), icon: "headphones" };
    const results = voiceProvider.collect(
      {
        ...base,
        channels: [
          { spaceId: "tokyo", spaceName: "Tokyo Crew", channels: [iconic, channel("late", "Late Night", "voice")] },
        ],
      },
      copy,
    );
    expect(results.map((result) => [result.title, result.gameIcon])).toEqual([
      ["Join Late Night", null],
      ["Join Lounge", "headphones"],
    ]);
  });

  it("offers every cached voice channel, so the query decides what is found", () => {
    const many = Array.from({ length: 30 }, (_, index) => channel(`v${index}`, `Room ${index}`, "voice"));
    const results = voiceProvider.collect({ ...base, channels: [{ spaceId: "tokyo", spaceName: "Tokyo Crew", channels: many }] }, copy);
    expect(results).toHaveLength(30);
  });
});
