import { Hash, Lock, Volume2 } from "lucide-react";
import type { MouseEvent, ReactNode } from "react";
import { Link } from "react-router";

import { buildSpaceChannelRoute, buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { usePortalPrepare } from "../../app/shell/usePortalPrepare";
import { useSpaceTravel } from "../../app/shell/spaceTravel";
import type { ScopedDashboardChannel } from "../../bridge/scopedSpacesDashboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubListRow } from "../../shared/ui/primitive/HubListRow";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

import { ScopedSpaceAvatar } from "./ScopedSpaceAvatar";
import { scopedUnreadDisplay } from "./scopedSpaceViewModel";
import { deriveScopedDashboardChannelRows, sortScopedDashboardSpaces,
  type ScopedDashboardSpace } from "./scopedSpacesDashboardModel";

export interface ScopedDashboardVoiceActions {
  connected: { spaceId: string; channelId: string } | null;
  joiningChannelId: string | null;
  busy: boolean;
  onJoin(spaceId: string, channelId: string, event: MouseEvent<HTMLButtonElement>): void;
}

/** The dashboard's first column: Space navigation, unread text channels and live voice. */
export function ScopedSpacesDashboardNav({ accountId, spaces, voice, loading = true }: {
  accountId: string; spaces: readonly ScopedDashboardSpace[]; voice: ScopedDashboardVoiceActions;
  loading?: boolean;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const ordered = sortScopedDashboardSpaces(spaces, "activity", [], localeTag);
  const rows = deriveScopedDashboardChannelRows(ordered);
  const pending = spaces.some((space) => space.channels === null);
  const unknown = loading ? text.dashboardLoading : text.dashboardUnknown;
  const numbers = new Intl.NumberFormat(localeTag);

  return <div data-scope="spaces-dashboard-nav" data-part="root">
    <section aria-labelledby="dashboard-nav-spaces-title">
      <h2 id="dashboard-nav-spaces-title" data-type="section-label">{text.dashboardNavSpaces}</h2>
      <ul data-scope="spaces-dashboard-nav" data-part="spaces" aria-label={text.dashboardNavSpaces}>
        {ordered.map((space) => <DashboardSpaceNavRow key={space.spaceId} accountId={accountId} space={space} />)}
      </ul>
    </section>
    <section aria-labelledby="dashboard-nav-unread-title">
      <h2 id="dashboard-nav-unread-title" data-type="section-label">{text.dashboardUnreadTitle}</h2>
      {rows.unread.length === 0 ? <p data-type="caption">
        {pending ? unknown : text.dashboardNoUnread}
      </p> :
        <ul data-scope="spaces-dashboard-nav" data-part="channels" aria-label={text.dashboardUnreadTitle}>
          {rows.unread.map(({ space, channel }) => <li key={`${space.spaceId}:${channel.channelId}`}>
            <ScopedDashboardChannelLink accountId={accountId} spaceId={space.spaceId}
              spaceName={space.name} channel={channel}>
              <span data-scope="spaces-dashboard-nav" data-part="channel-name" lang={userTextLang(channel.name)}>
                {channel.name}
              </span>
              <span data-scope="spaces-dashboard-nav" data-part="space-name" data-type="caption"
                lang={userTextLang(space.name)}>{space.name}</span>
              <ScopedDashboardCounts unread={channel.unreadCount} mentions={channel.mentionCount}
                partial={channel.mentionsPartial} />
            </ScopedDashboardChannelLink>
          </li>)}
        </ul>}
    </section>
    <section aria-labelledby="dashboard-nav-voice-title">
      <h2 id="dashboard-nav-voice-title" data-type="section-label">{text.dashboardVoiceTitle}</h2>
      {rows.voice.length === 0 ? <p data-type="caption">{pending ? unknown : text.dashboardNoVoice}</p> :
        <ul data-scope="spaces-dashboard-nav" data-part="voice" aria-label={text.dashboardVoiceTitle}>
          {rows.voice.map(({ space, channel }) => {
            const connected = voice.connected?.spaceId === space.spaceId &&
              voice.connected.channelId === channel.channelId;
            const joining = voice.busy && voice.joiningChannelId === channel.channelId;
            return <li key={`${space.spaceId}:${channel.channelId}`}>
              <HubButton type="button" variant="quiet" size="sm" disabled={voice.busy && !connected}
                busy={joining} icon={<Volume2 />} aria-label={connected ?
                  messages.voice.connectedChannel(channel.name) :
                  messages.voice.joinChannel(text.dashboardChannelInSpace(channel.name, space.name))}
                onClick={(event) => voice.onJoin(space.spaceId, channel.channelId, event)}>
                <span data-scope="spaces-dashboard-nav" data-part="voice-copy">
                  <span lang={userTextLang(channel.name)}>{channel.name}</span>
                  <span data-type="caption" lang={userTextLang(space.name)}>{space.name}</span>
                </span>
                <span data-numeric="">{numbers.format(channel.participants.length)}</span>
              </HubButton>
            </li>;
          })}
        </ul>}
    </section>
  </div>;
}

function DashboardSpaceNavRow({ accountId, space }: { accountId: string; space: ScopedDashboardSpace }) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const travel = useSpaceTravel();
  const prepare = usePortalPrepare(space.spaceId);
  const online = space.onlineCount === null ? text.dashboardOnlineUnknown :
    text.dashboardOnline(new Intl.NumberFormat(localeTag).format(space.onlineCount));
  return <li>
    <Link to={buildSpaceRoute(space.spaceId)} state={productLocationState(accountId)} {...prepare}
      data-scope="spaces-dashboard-nav" data-part="space-link"
      onClick={(event) => {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
        event.preventDefault(); travel({ spaceId: space.spaceId,
          origin: event.currentTarget.getBoundingClientRect(), keyboard: event.detail === 0 });
      }}>
      <HubListRow icon={<ScopedSpaceAvatar spaceId={space.spaceId} name={space.name}
        avatar={space.avatar} size="compact" />}
        label={<span lang={userTextLang(space.name)}>{space.name}</span>} meta={online}
        end={<ScopedDashboardCounts unread={space.unreadCount} mentions={space.mentionCount}
          partial={space.mentionsPartial} />} />
    </Link>
  </li>;
}

/** Counts share the badge primitive; their text remains available to assistive technology. */
export function ScopedDashboardCounts({ unread, mentions, partial = false }: {
  unread: number | null; mentions: number | null; partial?: boolean | null;
}) {
  const { localeTag, messages } = useI18n();
  const format = new Intl.NumberFormat(localeTag);
  return <span data-scope="spaces-dashboard" data-part="badges">
    {unread !== null && unread > 0 && <><HubBadge kind="count" tone="accent" size="sm"
      value={scopedUnreadDisplay(unread, localeTag)} />
      <HubVisuallyHidden>{messages.scopedSpaces.unreadCount(scopedUnreadDisplay(unread, localeTag))}
      </HubVisuallyHidden></>}
    {mentions !== null && (mentions > 0 || partial) && <><HubBadge kind="attention" tone="warning" size="sm"
      value={mentions === 0 ? "@?" : `@${format.format(mentions)}${partial ? "+" : ""}`} />
      <HubVisuallyHidden>{mentions > 0 ? (partial ?
        messages.scopedSpaces.dashboardMentionsAtLeast(format.format(mentions)) :
        messages.scopedSpaces.dashboardMentions(format.format(mentions))) : ""}
        {partial && ` ${messages.scopedSpaces.dashboardMentionsPartial}`}</HubVisuallyHidden></>}
  </span>;
}

/** A real channel link keeps modified-click behavior and the account-aware portal path. */
export function ScopedDashboardChannelLink({ accountId, spaceId, spaceName, channel, children }: {
  accountId: string; spaceId: string; spaceName: string; channel: ScopedDashboardChannel; children: ReactNode;
}) {
  const { messages, localeTag } = useI18n();
  const travel = useSpaceTravel();
  const prepare = usePortalPrepare(spaceId);
  const numbers = new Intl.NumberFormat(localeTag);
  const label = [messages.scopedSpaces.dashboardChannelInSpace(channel.name, spaceName),
    channel.unreadCount > 0 ?
      messages.scopedSpaces.unreadCount(scopedUnreadDisplay(channel.unreadCount, localeTag)) : null,
    channel.mentionCount > 0 ? (channel.mentionsPartial ?
      messages.scopedSpaces.dashboardMentionsAtLeast(numbers.format(channel.mentionCount)) :
      messages.scopedSpaces.dashboardMentions(numbers.format(channel.mentionCount))) : null,
    channel.mentionsPartial ? messages.scopedSpaces.dashboardMentionsPartial : null]
    .filter(Boolean).join(", ");
  return <Link to={buildSpaceChannelRoute(spaceId, channel.channelId)} state={productLocationState(accountId)}
    {...prepare} aria-label={label} data-scope="spaces-dashboard" data-part="channel-link"
    onClick={(event) => {
      if (event.button !== 0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
      event.preventDefault(); travel({ spaceId, channelId: channel.channelId,
        origin: event.currentTarget.getBoundingClientRect(), keyboard: event.detail === 0 });
    }}>
    <span data-scope="spaces-dashboard" data-part="channel-icon" aria-hidden="true">
      <GameIconWithFallback id={channel.icon} fallback={<Hash />} />
    </span>
    {children}
    {channel.isPrivate && <Lock aria-hidden="true" data-scope="spaces-dashboard" data-part="private" />}
  </Link>;
}
