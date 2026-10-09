// The unread Spaces both Homes show (desktop "Needs attention", mobile Home). The cached channel
// lists, which each channel's own events keep current, carry the unread counts; the mentions and
// latest activity come from a Spaces dashboard snapshot. The dashboard walks every Space's members,
// so Home never leases it: it takes a snapshot when it shows and then at most once per
// FACTS_REFRESH_MS while the unread counts change, never once per event burst.

import { useEffect, useMemo, useRef } from "react";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import {
  SCOPED_SPACE_LIST_KEY,
  SCOPED_SPACES_DASHBOARD_KEY,
  scopedChannelsKey,
} from "../scopedSpaces/scopedSpaceQueryRuntime";
import { fetchScopedSpaceChannels } from "../scopedSpaces/scopedSpaceQueries";
import {
  scopedSpaceQueryStore,
  useScopedSpaceQueries,
  useScopedSpaceQuery,
} from "../scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedSpacesDashboard } from "../scopedSpaces/scopedSpacesDashboardQuery";
import { deriveUnreadSpaces, type CachedChannelList, type UnreadSpace } from "./unreadSpaces";

/** How often at most Home asks again for the mentions and latest activity it shows. */
const FACTS_REFRESH_MS = 30_000;

const NO_SPACES: readonly ScopedSpaceSummary[] = [];
const NO_DASHBOARDS: readonly ScopedSpaceDashboard[] = [];

export interface UnreadSpaceFeed {
  rows: UnreadSpace[];
  /** The Space list or a member Space's channel list has not loaded yet. */
  loading: boolean;
  /** The Space list, a channel list or the snapshot failed to load. */
  failed: boolean;
}

/** Live unread Spaces: current cached channel lists, with mentions and activity from a snapshot. */
export function useUnreadSpaces(accountId: string): UnreadSpaceFeed {
  const { localeTag } = useI18n();
  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const dashboardEntry = useScopedSpaceQuery(accountId, SCOPED_SPACES_DASHBOARD_KEY);
  const live = accountId !== "" && listEntry?.kind === "spaceList";
  const allSpaces = listEntry?.kind === "spaceList" ? listEntry.spaces : NO_SPACES;
  const spaces = useMemo(
    () => allSpaces.filter((space) => space.isMember && !space.archived),
    [allSpaces],
  );
  const dashboards = dashboardEntry?.kind === "spacesDashboard" &&
    (dashboardEntry.status === "ready" || dashboardEntry.status === "refreshing")
    ? dashboardEntry.spaces : NO_DASHBOARDS;
  const keys = useMemo(() => spaces.map((space) => scopedChannelsKey(space.spaceId)), [spaces]);
  const entries = useScopedSpaceQueries(accountId, keys);
  const rows = useMemo(() => {
    const lists = new Map<string, CachedChannelList>();
    spaces.forEach((space, index) => {
      const entry = entries[index];
      if (entry?.kind === "channels") {
        lists.set(space.spaceId, { channels: entry.channels, categories: entry.categories });
      }
    });
    const collator = new Intl.Collator(localeTag, { sensitivity: "base" });
    return deriveUnreadSpaces(spaces, lists, collator.compare, dashboards);
  }, [dashboards, entries, localeTag, spaces]);
  /** What the rows show unread; the snapshot is retaken only when this changes. */
  const unread = useMemo(() => rows.map((row) => `${row.spaceId}:${
    row.channels.map((channel) => `${channel.channelId}=${channel.unread}`).join(",")}`).join(";"), [rows]);
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const unreadRef = useRef(unread);
  unreadRef.current = unread;
  const owns = () => live && scopedSpaceQueryStore.getState().accountId === accountId;

  // A Space whose channels nothing fetched yet is fetched once; then its channels' own events keep
  // its list current.
  useEffect(() => {
    if (!owns()) return;
    spaces.forEach((space, index) => {
      if (entries[index] === null) void fetchScopedSpaceChannels(scopedSpaceQueryStore, space.spaceId);
    });
  }, [accountId, live, spaces, entries]);
  // A read, on any device, refreshes only the Space list: the Spaces still shown as unread ask
  // again for their channels.
  useEffect(() => {
    if (!owns()) return;
    for (const row of rowsRef.current) {
      void fetchScopedSpaceChannels(scopedSpaceQueryStore, row.spaceId);
    }
  }, [accountId, live, spaces]);

  // The facts snapshot: taken when Home shows, then at most once per FACTS_REFRESH_MS while
  // unread counts change.
  const facts = useRef<{ at: number; unread: string; timer: number | null }>({
    at: 0, unread: "", timer: null,
  });
  useEffect(() => {
    if (!owns()) return;
    const state = facts.current;
    state.at = performance.now();
    state.unread = unread;
    void fetchScopedSpacesDashboard(scopedSpaceQueryStore);
    return () => {
      if (state.timer !== null) window.clearTimeout(state.timer);
      state.timer = null;
    };
  }, [accountId, live]);
  useEffect(() => {
    const state = facts.current;
    if (!owns() || state.timer !== null || state.unread === unread) return;
    state.timer = window.setTimeout(() => {
      state.timer = null;
      state.at = performance.now();
      state.unread = unreadRef.current;
      void fetchScopedSpacesDashboard(scopedSpaceQueryStore);
    }, Math.max(0, state.at + FACTS_REFRESH_MS - performance.now()));
  }, [accountId, live, unread]);

  return {
    rows,
    loading: listEntry === null || listEntry.status === "loading" ||
      entries.some((entry) => entry === null || entry.status === "loading"),
    failed: listEntry?.status === "error" || entries.some((entry) => entry?.status === "error") ||
      dashboardEntry?.status === "error",
  };
}
