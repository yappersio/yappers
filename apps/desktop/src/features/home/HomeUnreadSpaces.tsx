import { useDecor } from "../../shared/theme/decorSlots";
import { anatomyProps } from "../../shared/ui/anatomy";
import type { MouseEvent, ReactNode } from "react";
import { Link } from "react-router";

import {
  buildSpaceChannelRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { placeOfSpace, useSpaceTravel } from "../../app/shell/spaceTravel";
import { usePortalPrepare } from "../../app/shell/usePortalPrepare";
import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { ScopedSpaceAvatar } from "../scopedSpaces/ScopedSpaceAvatar";
import { scopedUnreadDisplay } from "../scopedSpaces/scopedSpaceViewModel";
import { HomeSpaceThumb } from "./HomeNav";
import type { UnreadSpace } from "./unreadSpaces";

/** At most this many Spaces; "See all" opens the Spaces screen for the rest. */
const MAX_UNREAD_SPACES = 5;
/** Channels named on a row before "+N". */
const NAMED_CHANNELS = 2;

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
  const Mark = useDecor("SpaceMark");
  const { localeTag, messages } = useI18n();
  const text = messages.home;
  const spaceTravel = useSpaceTravel();
  const prepare = usePortalPrepare(row.spaceId);
  const first = row.channels[0];
  const named = row.channels.slice(0, NAMED_CHANNELS);
  const others = row.channels.length - named.length;
  const total = `${new Intl.NumberFormat(localeTag).format(row.total)}${row.saturated ? "+" : ""}`;
  // Only a confirmed mention shows: a count that may be incomplete (a busy channel past the
  // counting cap) adds "+" to one, and alone it would read as a mention that never happened.
  const mentions = row.mentionCount === null || row.mentionCount === 0 ? null :
    `${new Intl.NumberFormat(localeTag).format(row.mentionCount)}${row.mentionsPartial ? "+" : ""}`;
  const mentionLabel = mentions === null ? null : text.unreadMentionsLabel(mentions) +
    (row.mentionsPartial ? `. ${text.unreadMentionsPartial}` : "");
  const accessibleLabel = text.unreadSpaceLabel(row.name, total, first.name) +
    (mentionLabel === null ? "" : `. ${mentionLabel}`);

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
          <Mark spaceId={row.spaceId}>{row.avatar !== null ? (
            <ScopedSpaceAvatar spaceId={row.spaceId} name={row.name} avatar={row.avatar} size="compact" />
          ) : (
            <HomeSpaceThumb place={placeOfSpace(row.spaceId)} size={32} />
          )}</Mark>
        </span>
        <span data-scope="home-unread" data-part="copy" aria-hidden="true" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-copy">
          <span data-scope="home-unread" data-part="name" data-user-text="" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-name">
            {row.name}
          </span>
          <span data-scope="home-unread" data-part="channels" data-type="caption" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-channels">
            {named.map((channel) => (
              <span key={channel.channelId} data-scope="home-unread" data-part="channel" className="hub-has-scope hub-scope-home-unread hub-has-part hub-part-channel">
                <span data-user-text="">#{channel.name}</span>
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
          {mentions !== null && mentionLabel !== null && (
            <HubTooltip label={mentionLabel} kind="label">
              <span>
                <HubBadge kind="count" tone="danger" size="sm" value={`@${mentions}`} />
              </span>
            </HubTooltip>
          )}
          <HubBadge kind="count" tone="accent" size="sm" value={total} />
        </span>
      </Link>
    </li>
  );
}
