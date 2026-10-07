import { anatomyProps } from "../../shared/ui/anatomy";
import { useEffect, useMemo, type MouseEvent, type ReactNode } from "react";
import { Link } from "react-router";

import {
  buildSpaceChannelRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { placeOfSpace, useSpaceTravel } from "../../app/shell/spaceTravel";
import { usePortalPrepare } from "../../app/shell/usePortalPrepare";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { ScopedSpaceAvatar } from "../scopedSpaces/ScopedSpaceAvatar";
import {
  SCOPED_SPACE_LIST_KEY,
  SCOPED_SPACES_DASHBOARD_KEY,
  scopedChannelsKey,
} from "../scopedSpaces/scopedSpaceQueryRuntime";
import {
  scopedSpaceQueryStore,
  useScopedSpaceQueries,
  useScopedSpaceQuery,
} from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedUnreadDisplay } from "../scopedSpaces/scopedSpaceViewModel";
import { leaseScopedSpacesDashboard } from "../scopedSpaces/scopedSpacesDashboardQuery";
import { HomeSpaceThumb } from "./HomeNav";
import { deriveUnreadSpaces, type CachedChannelList, type UnreadSpace } from "./unreadSpaces";

/** At most this many Spaces; "See all" opens the Spaces screen for the rest. */
const MAX_UNREAD_SPACES = 5;
/** Channels named on a row before "+N". */
const NAMED_CHANNELS = 2;

const NO_SPACES: readonly ScopedSpaceSummary[] = [];
const NO_DASHBOARDS: readonly ScopedSpaceDashboard[] = [];

/** Live unread Spaces, with dashboard facts and cached-channel fallback while facts load. */
export function useUnreadSpaces(accountId: string): UnreadSpace[] {
  const { localeTag } = useI18n();
  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const dashboardEntry = useScopedSpaceQuery(accountId, SCOPED_SPACES_DASHBOARD_KEY);
  const hasSpaceList = listEntry?.kind === "spaceList";
  const spaces = listEntry?.kind === "spaceList" ? listEntry.spaces : NO_SPACES;
  const dashboards = dashboardEntry?.kind === "spacesDashboard" &&
    (dashboardEntry.status === "ready" || dashboardEntry.status === "refreshing")
    ? dashboardEntry.spaces : NO_DASHBOARDS;
  useEffect(() => {
    if (!hasSpaceList || accountId === "" ||
      scopedSpaceQueryStore.getState().accountId !== accountId) return;
    return leaseScopedSpacesDashboard(scopedSpaceQueryStore);
  }, [accountId, hasSpaceList]);
  const keys = useMemo(() => spaces.map((space) => scopedChannelsKey(space.spaceId)), [spaces]);
  const entries = useScopedSpaceQueries(accountId, keys);
  return useMemo(() => {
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
}

/**
 * The unread Spaces at the bottom of "Needs attention" (owner 2026-09-29): each Space's icon or
 * its place, its name, its unread total and the channels with unread messages ("#genel · 5");
 * a row opens the first unread channel with the look's portal. Five at most, then "See all".
 */
export function HomeUnreadSpaces({ accountId, rows, headerMeta }: { accountId: string; rows: readonly UnreadSpace[]; headerMeta?: ReactNode }) {
  const { messages } = useI18n();
  const text = messages.home;
  const shown = rows.slice(0, MAX_UNREAD_SPACES);
  return (
    <section data-scope="home-unread" data-part="root" aria-labelledby="home-unread-title" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-root">
      <div data-scope="home-unread" data-part="header" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-header">
        <h3 id="home-unread-title" data-scope="home-unread" data-part="title" data-type="section-label" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-title">
          {text.unreadSpacesTitle}
        </h3>
        {(headerMeta !== undefined || rows.length > shown.length) && (
          <span data-scope="home-unread" data-part="meta" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-meta">
            {rows.length > shown.length && (
              <Link
                to={productRoutePaths.spaces}
                state={productLocationState(accountId)}
                data-scope="home-unread"
                data-part="all"
                data-type="caption" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-all"
              >
                {text.unreadSpacesAll}
              </Link>
            )}
            {headerMeta}
          </span>
        )}
      </div>
      <ul data-scope="home-unread" data-part="list" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-list">
        {shown.map((row) => (
          <UnreadSpaceRow key={row.spaceId} accountId={accountId} row={row} />
        ))}
      </ul>
    </section>
  );
}

function UnreadSpaceRow({ accountId, row }: { accountId: string; row: UnreadSpace }) {
  const { localeTag, messages } = useI18n();
  const text = messages.home;
  const spaceTravel = useSpaceTravel();
  const prepare = usePortalPrepare(row.spaceId);
  const first = row.channels[0];
  const named = row.channels.slice(0, NAMED_CHANNELS);
  const others = row.channels.length - named.length;
  const total = `${new Intl.NumberFormat(localeTag).format(row.total)}${row.saturated ? "+" : ""}`;
  const mentions = row.mentionCount === null ? null :
    `${new Intl.NumberFormat(localeTag).format(row.mentionCount)}${row.mentionsPartial ? "+" : ""}`;
  const mentionLabel = mentions !== null && row.mentionCount !== null && row.mentionCount > 0
    ? `${text.unreadMentionsLabel(mentions)}${row.mentionsPartial ? `. ${text.unreadMentionsPartial}` : ""}`
    : text.unreadMentionsPartial;
  const mentionBadge = row.mentionCount !== null &&
    (row.mentionCount > 0 || row.mentionsPartial)
    ? `@${row.mentionCount > 0 ? mentions : "?"}` : null;
  const accessibleLabel = text.unreadSpaceLabel(row.name, total, first.name) +
    (mentionBadge === null ? "" : `. ${mentionLabel}`);

  function onClick(event: MouseEvent<HTMLAnchorElement>) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    spaceTravel({
      spaceId: row.spaceId,
      channelId: first.channelId,
      origin: event.currentTarget.getBoundingClientRect(),
      keyboard: event.detail === 0,
    });
  }

  return (
    <li data-scope="home-unread" data-part="item" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-item">
      <Link
        to={buildSpaceChannelRoute(row.spaceId, first.channelId)}
        state={productLocationState(accountId)}
        {...anatomyProps("a", {
"data-scope": "home-unread",
"data-part": "row",
"aria-label": accessibleLabel,
"onClick": onClick,
...(prepare)
})}
      >
        <span data-scope="home-unread" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-icon">
          {row.avatar !== null ? (
            <ScopedSpaceAvatar spaceId={row.spaceId} name={row.name} avatar={row.avatar} size="compact" />
          ) : (
            <HomeSpaceThumb place={placeOfSpace(row.spaceId)} size={32} />
          )}
        </span>
        <span data-scope="home-unread" data-part="copy" aria-hidden="true" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-copy">
          <span data-scope="home-unread" data-part="name" lang={userTextLang(row.name)} className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-name">
            {row.name}
          </span>
          <span data-scope="home-unread" data-part="channels" data-type="caption" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-channels">
            {named.map((channel) => (
              <span key={channel.channelId} data-scope="home-unread" data-part="channel" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-channel">
                <span lang={userTextLang(channel.name)}>#{channel.name}</span>
                {" · "}
                <span data-numeric="">{scopedUnreadDisplay(channel.unread, localeTag)}</span>
              </span>
            ))}
            {others > 0 && (
              <span data-scope="home-unread" data-part="more" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-more">
                {text.unreadSpacesMoreChannels(others)}
              </span>
            )}
          </span>
        </span>
        <span data-scope="home-unread" data-part="count" aria-hidden="true" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-count">
          {mentionBadge !== null && (
            <HubTooltip label={mentionLabel} kind="label">
              <span>
                <HubBadge kind="count" tone="danger" size="sm" value={mentionBadge} />
              </span>
            </HubTooltip>
          )}
          <HubBadge kind="count" tone="accent" size="sm" value={total} />
        </span>
      </Link>
    </li>
  );
}
