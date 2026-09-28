// Home's unread Spaces (owner 2026-09-29): the Spaces with unread messages, for the bottom of
// "Needs attention". Pure: computed from the Space list and the channel lists already cached
// (the switcher's idle prefetch caches every member Space's list, and a message's
// `spaceChannel` invalidation refetches it), so no Space is fetched for Home alone.
//
// What the data cannot say yet: the Space list carries no newest-activity time and no mention
// count, per Space or per channel. Until it does, the most unread come first (then by name),
// and mentions cannot be put first.

import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
  ScopedSpaceAvatarSummary,
  ScopedSpaceSummary,
} from "../../bridge/scopedSpacesBridge";
import { groupScopedChannels, SCOPED_CHANNEL_UNREAD_COUNT_CAP } from "../scopedSpaces/scopedSpaceViewModel";

export interface UnreadChannel {
  channelId: string;
  name: string;
  unread: number;
}

export interface UnreadSpace {
  spaceId: string;
  name: string;
  avatar: ScopedSpaceAvatarSummary | null;
  /** Unread messages over the Space's text channels. */
  total: number;
  /** Whether a channel's count reached the backend's counting cap, so `total` is a floor. */
  saturated: boolean;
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
): UnreadSpace[] {
  const rows: UnreadSpace[] = [];
  for (const space of spaces) {
    if (!space.isMember || space.archived) continue;
    const list = lists.get(space.spaceId);
    if (list === undefined) continue;
    const channels = groupScopedChannels(list.channels, list.categories)
      .flatMap((group) => group.channels)
      .filter((channel) => channel.channelType === "text" && channel.unreadCount > 0)
      .map((channel) => ({ channelId: channel.channelId, name: channel.name, unread: channel.unreadCount }));
    if (channels.length === 0) continue;
    rows.push({
      spaceId: space.spaceId,
      name: space.name,
      avatar: space.avatar,
      total: channels.reduce((sum, channel) => sum + channel.unread, 0),
      saturated: channels.some((channel) => channel.unread >= SCOPED_CHANNEL_UNREAD_COUNT_CAP),
      channels,
    });
  }
  return rows.sort((left, right) => right.total - left.total || compareNames(left.name, right.name));
}
