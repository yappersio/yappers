import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary } from "../../../bridge/scopedSpacesBridge";
import type { CommandCopy, CommandProviderContext } from "../types";
import { channelsProvider, spacesProvider } from "./spaces";

function channel(channelId: string, name: string, channelType: "text" | "voice" = "text"): ScopedChannelSummary {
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

const context: CommandProviderContext = {
  sourceRevision: 3,
  accountId: "account-a",
  contacts: [],
  devices: [],
  deviceName: () => "",
  recentActivity: [],
  providerActivity: [],
  spaces: [
    { spaceId: "tokyo", name: "Tokyo Crew" },
    { spaceId: "istanbul", name: "\u015ei\u015fli" },
  ],
  channels: [{ spaceId: "tokyo", spaceName: "Tokyo Crew", channels: [channel("general", "general"), channel("lounge", "Lounge", "voice")] }],
  voice: null,
  appearance: {
    current: "sky",
    names: { sky: "Open Sky", night: "Night Transit", lens: "Aperture", horizon: "Horizon", pixel: "Pixel City", relay: "Relay", terminal: "Threshold" },
  },
};

const copy = {
  spaceSubtitle: "Space",
  channelSubtitle: (spaceName: string) => `in ${spaceName}`,
} as unknown as CommandCopy;

describe("Spaces and channels in the palette", () => {
  it("lists every member Space as a recent-safe travel target, in its own language", () => {
    const results = spacesProvider.collect(context, copy);
    expect(results.map((result) => result.intent)).toEqual([
      { kind: "open-space", spaceId: "istanbul" },
      { kind: "open-space", spaceId: "tokyo" },
    ]);
    expect(results.every((result) => result.group === "spaces" && result.safeRecentDestination)).toBe(true);
    expect(results.find((result) => result.id === "space:istanbul")?.userTitle).toBe(true);
  });

  it("searches only cached text channels", () => {
    const results = channelsProvider.collect(context, copy);
    expect(results.map((result) => result.id)).toEqual(["channel:tokyo:general"]);
    expect(results[0]).toMatchObject({
      subtitle: "in Tokyo Crew",
      intent: { kind: "open-channel", spaceId: "tokyo", channelId: "general" },
    });
  });

  it("carries a channel's own icon so the palette draws it, and none for a channel without one", () => {
    const iconic = { ...channel("news", "news"), icon: "bell" };
    const results = channelsProvider.collect(
      { ...context, channels: [{ spaceId: "tokyo", spaceName: "Tokyo Crew", channels: [iconic, channel("general", "general")] }] },
      copy,
    );
    expect(results.map((result) => [result.id, result.gameIcon])).toEqual([
      ["channel:tokyo:general", null],
      ["channel:tokyo:news", "bell"],
    ]);
  });

  it("returns every Space and cached channel, so the query decides what is found", () => {
    const spaces = Array.from({ length: 40 }, (_, index) => ({ spaceId: `s${index}`, name: `Space ${index}` }));
    const channels = Array.from({ length: 60 }, (_, index) => channel(`c${index}`, `room-${index}`));
    const many = { ...context, spaces, channels: [{ spaceId: "s0", spaceName: "Space 0", channels }] };
    expect(spacesProvider.collect(many, copy)).toHaveLength(40);
    expect(channelsProvider.collect(many, copy)).toHaveLength(60);
  });
});
