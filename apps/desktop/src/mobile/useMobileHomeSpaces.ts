import { useEffect, useMemo } from "react";
import { useI18n } from "../i18n/I18nProvider";
import { SCOPED_SPACE_LIST_KEY, SCOPED_SPACES_DASHBOARD_KEY, scopedChannelsKey } from "../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQueries, useScopedSpaceQuery } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { leaseScopedSpacesDashboard } from "../features/scopedSpaces/scopedSpacesDashboardQuery";
import { deriveUnreadSpaces, type CachedChannelList } from "../features/home/unreadSpaces";
import type { ScopedSpaceSummary } from "../bridge/scopedSpacesBridge";
const EMPTY: readonly ScopedSpaceSummary[] = [];

/** Reuses the account cache warmed by the switcher; Home never invents a zero for unread queries. */
export function useMobileHomeSpaces(accountId: string) {
  const { localeTag } = useI18n();
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const allSpaces = list?.kind === "spaceList" ? list.spaces : EMPTY;
  const spaces = useMemo(() => allSpaces.filter(space => space.isMember && !space.archived), [allSpaces]);
  useEffect(() => leaseScopedSpacesDashboard(scopedSpaceQueryStore), [accountId]);
  const keys = useMemo(() => spaces.map(space => scopedChannelsKey(space.spaceId)), [spaces]);
  const entries = useScopedSpaceQueries(accountId, keys);
  const dashboard = useScopedSpaceQuery(accountId, SCOPED_SPACES_DASHBOARD_KEY);
  const rows = useMemo(() => {
    const lists = new Map<string, CachedChannelList>();
    spaces.forEach((space, index) => {
      const entry = entries[index];
      if (entry?.kind === "channels") lists.set(space.spaceId, { channels: entry.channels, categories: entry.categories });
    });
    return deriveUnreadSpaces(spaces, lists, new Intl.Collator(localeTag, { sensitivity: "base" }).compare);
  }, [spaces, entries, localeTag]);
  const mentions = dashboard?.kind === "spacesDashboard" ? dashboard.spaces.flatMap(row => {
    const space = spaces.find(candidate => candidate.spaceId === row.spaceId && candidate.isMember && !candidate.archived);
    const channel = row.channels.find(candidate => candidate.channelType === "text" && candidate.mentionCount > 0);
    return space && channel && row.mentionCount > 0 ? [{ spaceId: row.spaceId, name: space.name, channelId: channel.channelId, count: row.mentionCount, partial: row.mentionsPartial }] : [];
  }) : [];
  return { rows, mentions,
    failed: list?.status === "error" || entries.some(entry => entry?.status === "error") || dashboard?.status === "error",
    loading: list === null || list.status === "loading" || entries.some(entry => entry === null || entry.status === "loading") };
}
