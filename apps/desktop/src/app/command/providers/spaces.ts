// Spaces and channels in the palette (design-system 7.9): every Space the
// account is a member of (a highlighted row prepares its portal), and the
// channels of the Spaces whose channel lists are already cached -- the
// palette never fetches to search.

import { userTextLang } from "../../../shared/theme/userTextLang";
import type { CommandProvider } from "../types";
import { stableById } from "./shared";

export const spacesProvider: CommandProvider = {
  id: "spaces",
  collect(context, copy) {
    return stableById(
      context.spaces.map((space) => ({
        id: `space:${space.spaceId}`,
        group: "spaces" as const,
        title: space.name,
        titleLang: userTextLang(space.name),
        subtitle: copy.spaceSubtitle,
        keywords: [space.spaceId],
        icon: "space" as const,
        intent: { kind: "open-space" as const, spaceId: space.spaceId },
        sourceRevision: context.sourceRevision,
        safeRecentDestination: true,
      })),
    );
  },
};

export const channelsProvider: CommandProvider = {
  id: "channels",
  collect(context, copy) {
    return stableById(
      context.channels.flatMap((list) =>
        list.channels
          .filter((channel) => channel.channelType === "text")
          .map((channel) => ({
            id: `channel:${list.spaceId}:${channel.channelId}`,
            group: "channels" as const,
            title: channel.name,
            titleLang: userTextLang(channel.name),
            subtitle: copy.channelSubtitle(list.spaceName),
            keywords: [list.spaceName],
            icon: "channel" as const,
            gameIcon: channel.icon,
            intent: { kind: "open-channel" as const, spaceId: list.spaceId, channelId: channel.channelId },
            sourceRevision: context.sourceRevision,
            safeRecentDestination: true,
          })),
      ),
    );
  },
};
