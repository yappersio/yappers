// Home's unread Spaces: confirmed mentions first, then latest activity. The cached channel lists,
// which each channel's own events keep current, supply the unread channels and counts; a dashboard
// snapshot supplies the mentions and latest activity, and its channels stand in for a list that
// has not loaded yet. Without a snapshot those facts are unknown.

import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
  ScopedSpaceAvatarSummary,
  ScopedSpaceSummary,
} from "../../bridge/scopedSpacesBridge";
import type { ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { groupScopedChannels, SCOPED_CHANNEL_UNREAD_COUNT_CAP } from "../scopedSpaces/scopedSpaceViewModel";

export interface UnreadChannel {
  channelId: string;
  name: string;
  unread: number;
  /** The snapshot's mentions still standing in this channel; 0 without a snapshot. */
  mentions: number;
}

export interface UnreadSpace {
  spaceId: string;
  name: string;
  avatar: ScopedSpaceAvatarSummary | null;
  /** Unread messages over the Space's text channels. */
  total: number;
  /** Whether a channel's count reached the backend's counting cap, so `total` is a floor. */
  saturated: boolean;
  /** Unread mentions the snapshot saw on channels still unread now; null without a snapshot. */
  mentionCount: number | null;
  /** Whether more mentions may exist than `mentionCount` (newer messages, or a capped count). */
  mentionsPartial: boolean | null;
  lastActivityMs: number | null;
  /** The text channels with unread messages, in the order the Space's channel list shows them. */
  channels: UnreadChannel[];
}

export interface CachedChannelList {
  channels: readonly ScopedChannelSummary[];
  categories: readonly ScopedCategorySummary[];
}

export function deriveUnreadSpaces(
  spaces: readonly ScopedSpaceSummary[],
  lists: ReadonlyMap<string, CachedChannelList>,
  compareNames: (left: string, right: string) => number,
  dashboards: readonly ScopedSpaceDashboard[] = [],
): UnreadSpace[] {
  const rows: UnreadSpace[] = [];
  const facts = new Map(dashboards.map((dashboard) => [dashboard.spaceId, dashboard]));
  for (const space of spaces) {
    if (!space.isMember || space.archived) continue;
    const list = lists.get(space.spaceId);
    const dashboard = facts.get(space.spaceId);
    if (list === undefined && dashboard === undefined) continue;
    const orderedChannels = list === undefined ? dashboard?.channels ?? [] :
      groupScopedChannels(list.channels, list.categories).flatMap((group) => group.channels);
    const channels = orderedChannels
      .filter((channel) => (channel.channelType === "text" || channel.channelType === "forum") && channel.unreadCount > 0)
      .map((channel) => ({
        channelId: channel.channelId, name: channel.name, unread: channel.unreadCount, mentions: 0,
      }));
    if (channels.length === 0) continue;
    const mentions = dashboard === undefined ? null : currentMentions(dashboard, channels);
    rows.push({
      spaceId: space.spaceId,
      name: space.name,
      avatar: space.avatar,
      total: channels.reduce((sum, channel) => sum + channel.unread, 0),
      saturated: channels.some((channel) => channel.unread >= SCOPED_CHANNEL_UNREAD_COUNT_CAP),
      mentionCount: mentions?.count ?? null,
      mentionsPartial: mentions?.partial ?? null,
      lastActivityMs: dashboard?.lastActivityMs ?? null,
      channels,
    });
  }
  return rows.sort((left, right) => {
    const mentions = Number((right.mentionCount ?? 0) > 0) -
      Number((left.mentionCount ?? 0) > 0);
    if (mentions !== 0) return mentions;
    if (left.lastActivityMs !== right.lastActivityMs) {
      if (left.lastActivityMs === null) return 1;
      if (right.lastActivityMs === null) return -1;
      return right.lastActivityMs - left.lastActivityMs;
    }
    return compareNames(left.name, right.name) ||
      (left.spaceId < right.spaceId ? -1 : left.spaceId > right.spaceId ? 1 : 0);
  });
}

/**
 * The snapshot's mentions on the channels unread now, noted on each channel too: a channel read
 * since counts none, one with fewer unread messages at most that many, and one with newer messages
 * than the snapshot saw (or missing from it) may hold mentions it never counted, so the count is a
 * floor then.
 */
function currentMentions(
  dashboard: ScopedSpaceDashboard,
  channels: UnreadChannel[],
): { count: number; partial: boolean } {
  const snapshot = new Map(dashboard.channels.map((channel) => [channel.channelId, channel]));
  let count = 0;
  let partial = false;
  for (const channel of channels) {
    const facts = snapshot.get(channel.channelId);
    if (facts === undefined) {
      partial = true;
      continue;
    }
    channel.mentions = Math.min(facts.mentionCount, channel.unread);
    count += channel.mentions;
    partial ||= facts.mentionsPartial || channel.unread > facts.unreadCount;
  }
  return { count, partial };
}
