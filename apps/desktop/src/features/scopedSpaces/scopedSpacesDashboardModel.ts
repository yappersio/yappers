import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type {
  ScopedDashboardChannel,
  ScopedDashboardParticipant,
  ScopedSpaceDashboard,
} from "../../bridge/scopedSpacesDashboardBridge";

export type ScopedDashboardSort = "activity" | "name" | "unread" | "dock";

/** Base Space identity with dashboard facts; absent facts stay unknown. */
export interface ScopedDashboardSpace extends ScopedSpaceSummary {
  memberCount: number | null;
  onlineCount: number | null;
  unreadCount: number | null;
  mentionCount: number | null;
  /** Whether the known mention count is incomplete; null before facts arrive. */
  mentionsPartial: boolean | null;
  lastActivityMs: number | null;
  channels: readonly ScopedDashboardChannel[] | null;
}

export interface ScopedDashboardChannelRow {
  space: ScopedDashboardSpace;
  channel: ScopedDashboardChannel;
}

export interface ScopedDashboardVoiceRow extends ScopedDashboardChannelRow {
  /** The complete account-level participant list returned by the bridge. */
  participants: readonly ScopedDashboardParticipant[];
}

export interface ScopedDashboardChannelRows {
  unread: ScopedDashboardChannelRow[];
  voice: ScopedDashboardVoiceRow[];
}

/** Join only Spaces the base list still holds; dashboard-only entries cannot resurrect one. */
export function joinScopedDashboardSpaces(
  spaces: readonly ScopedSpaceSummary[],
  dashboards: readonly ScopedSpaceDashboard[],
): ScopedDashboardSpace[] {
  const bySpace = new Map(dashboards.map((dashboard) => [dashboard.spaceId, dashboard]));
  return spaces.map((space) => {
    const dashboard = bySpace.get(space.spaceId);
    return {
      ...space,
      memberCount: dashboard?.memberCount ?? null,
      onlineCount: dashboard?.onlineCount ?? null,
      unreadCount: dashboard?.unreadCount ?? null,
      mentionCount: dashboard?.mentionCount ?? null,
      mentionsPartial: dashboard?.mentionsPartial ?? null,
      lastActivityMs: dashboard?.lastActivityMs ?? null,
      channels: dashboard?.channels ?? null,
    };
  });
}

function compareId(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}

/** A known zero sorts before unknown, just as a known activity time does. */
function descendingKnown(left: number | null, right: number | null): number {
  if (left === right) return 0;
  if (left === null) return 1;
  if (right === null) return -1;
  return right - left;
}

/** Sort a copy; tied primary facts follow Dock order, then locale-aware name and stable id. */
export function sortScopedDashboardSpaces(
  spaces: readonly ScopedDashboardSpace[],
  sort: ScopedDashboardSort,
  dockSpaceIds: readonly string[] = [],
  localeTag = "en-US",
): ScopedDashboardSpace[] {
  const dockRanks = new Map<string, number>();
  for (const [index, spaceId] of dockSpaceIds.entries()) {
    if (!dockRanks.has(spaceId)) dockRanks.set(spaceId, index);
  }
  const collator = new Intl.Collator(localeTag, { sensitivity: "base" });
  const dockRank = (space: ScopedDashboardSpace) => dockRanks.get(space.spaceId) ?? dockSpaceIds.length;
  const byDock = (left: ScopedDashboardSpace, right: ScopedDashboardSpace) =>
    dockRank(left) - dockRank(right);
  const byName = (left: ScopedDashboardSpace, right: ScopedDashboardSpace) =>
    collator.compare(left.name, right.name);

  return [...spaces].sort((left, right) => {
    let primary: number;
    switch (sort) {
      case "activity":
        primary = descendingKnown(left.lastActivityMs, right.lastActivityMs);
        break;
      case "name":
        primary = byName(left, right);
        break;
      case "unread":
        primary = descendingKnown(left.unreadCount, right.unreadCount);
        break;
      case "dock":
        primary = byDock(left, right);
        break;
    }
    return primary || byDock(left, right) || byName(left, right) || compareId(left.spaceId, right.spaceId);
  });
}

/** The Spaces whose name holds the query, in the caller's locale and order; a blank query keeps all. */
export function filterScopedDashboardSpaces(
  spaces: readonly ScopedDashboardSpace[],
  query: string,
  localeTag = "en-US",
): readonly ScopedDashboardSpace[] {
  const needle = query.trim().toLocaleLowerCase(localeTag);
  if (needle === "") return spaces;
  return spaces.filter((space) => space.name.toLocaleLowerCase(localeTag).includes(needle));
}

/** At most ten text links, newest first; channels without activity fill remaining places. */
export function recentScopedDashboardChannels(
  channels: readonly ScopedDashboardChannel[] | null,
): ScopedDashboardChannel[] {
  return (channels ?? [])
    .filter((channel) => channel.channelType === "text" || channel.channelType === "forum")
    .sort((left, right) =>
      descendingKnown(left.lastActivityMs, right.lastActivityMs) || compareId(left.channelId, right.channelId),
    )
    .slice(0, 10);
}

/** Cross-Space attention and live voice, independent of the main grid's chosen sort. */
export function deriveScopedDashboardChannelRows(
  spaces: readonly ScopedDashboardSpace[],
): ScopedDashboardChannelRows {
  const unread: ScopedDashboardChannelRow[] = [];
  const voice: ScopedDashboardVoiceRow[] = [];
  for (const space of spaces) {
    for (const channel of space.channels ?? []) {
      if (channel.channelType === "text" && (channel.unreadCount > 0 || channel.mentionCount > 0)) {
        unread.push({ space, channel });
      } else if (channel.channelType === "voice" && channel.participants.length > 0) {
        voice.push({ space, channel, participants: channel.participants });
      }
    }
  }
  const byIdentity = (left: ScopedDashboardChannelRow, right: ScopedDashboardChannelRow) =>
    compareId(left.space.spaceId, right.space.spaceId) || compareId(left.channel.channelId, right.channel.channelId);
  unread.sort((left, right) =>
    right.channel.mentionCount - left.channel.mentionCount ||
    right.channel.unreadCount - left.channel.unreadCount ||
    descendingKnown(left.channel.lastActivityMs, right.channel.lastActivityMs) ||
    byIdentity(left, right),
  );
  voice.sort((left, right) =>
    right.participants.length - left.participants.length ||
    descendingKnown(left.channel.lastActivityMs, right.channel.lastActivityMs) ||
    byIdentity(left, right),
  );
  return { unread, voice };
}
