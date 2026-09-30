// Voice in the palette (design-system 7.9): "Join Lounge" for the voice
// channels of cached channel lists, and, while this device is in a voice
// channel, "Leave voice" and "Mute" or "Unmute". Voice actions are never
// recents.

import { userTextLang } from "../../../shared/theme/userTextLang";
import type { CommandProvider, CommandResult } from "../types";
import { stableById } from "./shared";

export const voiceProvider: CommandProvider = {
  id: "actions",
  collect(context, copy) {
    const session: CommandResult[] =
      context.voice === null
        ? []
        : [
            {
              id: "voice:leave",
              group: "actions",
              title: copy.voice.leave,
              subtitle: copy.voice.sessionSubtitle,
              keywords: copy.voice.keywords,
              icon: "voice-leave",
              intent: { kind: "leave-voice" },
              sourceRevision: context.sourceRevision,
              safeRecentDestination: false,
            },
            {
              id: "voice:mute",
              group: "actions",
              title: context.voice.muted ? copy.voice.unmute : copy.voice.mute,
              subtitle: copy.voice.sessionSubtitle,
              keywords: copy.voice.keywords,
              icon: "mute",
              intent: { kind: "toggle-mute" },
              sourceRevision: context.sourceRevision,
              safeRecentDestination: false,
            },
          ];
    const current = context.voice;
    const joins = context.channels.flatMap((list) =>
      list.channels
        .filter(
          (channel) =>
            channel.channelType === "voice" &&
            !(current?.spaceId === list.spaceId && current.channelId === channel.channelId),
        )
        .map(
          (channel): CommandResult => ({
            id: `voice:join:${list.spaceId}:${channel.channelId}`,
            group: "actions",
            title: copy.voice.join(channel.name),
            titleLang: userTextLang(channel.name),
            subtitle: copy.voice.joinSubtitle(list.spaceName),
            keywords: [channel.name, list.spaceName, ...copy.voice.keywords],
            icon: "voice",
            gameIcon: channel.icon,
            intent: { kind: "join-voice", spaceId: list.spaceId, channelId: channel.channelId },
            sourceRevision: context.sourceRevision,
            safeRecentDestination: false,
          }),
        ),
    );
    return [...session, ...stableById(joins)];
  },
};
