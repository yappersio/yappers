// Where a Space opens (plan 7.9): the channel it showed last this session, else its first text
// channel. Shared by the Spaces route, its scenes and the phone's Space travel, which goes straight
// to that channel instead of passing through the Space's own route.

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { readLastTextChannel } from "./lastTextChannel";
import { groupScopedChannels } from "./scopedSpaceViewModel";

/** Spaces whose last channel this session remembers, oldest first (bounded). */
const REMEMBERED_SPACES = 64;
const lastChannelOfSpace = new Map<string, string>();

/** Remembers the channel a Space shows (bounded, oldest out). */
export function rememberChannel(spaceId: string, channelId: string): void {
  lastChannelOfSpace.delete(spaceId);
  lastChannelOfSpace.set(spaceId, channelId);
  if (lastChannelOfSpace.size <= REMEMBERED_SPACES) return;
  const oldest = lastChannelOfSpace.keys().next().value;
  if (oldest !== undefined) lastChannelOfSpace.delete(oldest);
}

/** The channel a Space last showed this session, if any (a pre-rendered scene opens there). */
export function rememberedChannel(spaceId: string): string | null {
  return lastChannelOfSpace.get(spaceId) ?? null;
}

/** The channel a Space opens without one in its route: the last one shown this session, else its first text or forum channel. */
export function landingChannel(spaceId: string, channels: readonly ScopedChannelSummary[]): string | null {
  const remembered = lastChannelOfSpace.get(spaceId);
  if (remembered !== undefined && channels.some((channel) => channel.channelId === remembered)) return remembered;
  const groups = groupScopedChannels(channels, []);
  const ordered = groups.flatMap((group) => group.channels);
  return (ordered.find((channel) => channel.channelType === "text" || channel.channelType === "forum") ?? null)?.channelId ?? null;
}

/**
 * A voice call's chat: the text channel the voice channel names as its own (#214), then the text
 * channel this device last showed in the Space, then the Space's first writable text channel,
 * else its first one.
 */
export function callChatChannel(
  spaceId: string,
  channels: readonly ScopedChannelSummary[],
  storage?: Pick<Storage, "getItem"> | null,
  voiceChannelId?: string,
): ScopedChannelSummary | null {
  const text = channels.filter((channel) => channel.channelType === "text");
  const own = channels.find((channel) => channel.channelId === voiceChannelId)?.chatChannelId;
  const paired = own === undefined ? undefined : text.find((channel) => channel.channelId === own);
  const remembered = readLastTextChannel(spaceId, storage);
  const lastText = remembered === null ? undefined : text.find((channel) => channel.channelId === remembered);
  return paired ?? lastText ?? text.find((channel) => channel.mode !== "read_only") ?? text[0] ?? null;
}
