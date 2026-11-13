import { anatomyProps } from "../../shared/ui/anatomy";
import { Hash, Lock, UsersRound, Volume2 } from "lucide-react";
import type { MouseEvent, ReactNode } from "react";
import { Link } from "react-router";

import { buildSpaceChannelRoute, buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { usePortalPrepare } from "../../app/shell/usePortalPrepare";
import { useSpaceTravel } from "../../app/shell/spaceTravel";
import type { ScopedDashboardChannel } from "../../bridge/scopedSpacesDashboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubListRow } from "../../shared/ui/primitive/HubListRow";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

import { ScopedSpaceAvatar } from "./ScopedSpaceAvatar";
import { SpaceMirrorBadge } from "./SpaceMirrorBadge";
import { useMirrorSpaces } from "./mirrorSpacesStore";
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
  const mirror = useMirrorSpaces();
  const pending = spaces.some((space) => space.channels === null);
  const unknown = loading ? text.dashboardLoading : text.dashboardUnknown;

  return <div data-scope="spaces-dashboard-nav" data-part="root" className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-root">
    <section aria-labelledby="dashboard-nav-spaces-title">
      <h2 id="dashboard-nav-spaces-title" data-type="section-label">{text.dashboardNavSpaces}</h2>
      <ul data-scope="spaces-dashboard-nav" data-part="spaces" aria-label={text.dashboardNavSpaces} className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-spaces">
        {ordered.map((space) => <DashboardSpaceNavRow key={space.spaceId} accountId={accountId} space={space}
          mirrored={mirror.spaces.has(space.spaceId)} />)}
      </ul>
    </section>
    <section aria-labelledby="dashboard-nav-unread-title">
      <h2 id="dashboard-nav-unread-title" data-type="section-label">{text.dashboardUnreadTitle}</h2>
      {rows.unread.length === 0 ? <p data-type="caption">
        {pending ? unknown : text.dashboardNoUnread}
      </p> :
        <ul data-scope="spaces-dashboard-nav" data-part="channels" aria-label={text.dashboardUnreadTitle} className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-channels">
          {rows.unread.map(({ space, channel }) => <li key={`${space.spaceId}:${channel.channelId}`}>
            <ScopedDashboardChannelLink accountId={accountId} spaceId={space.spaceId}
              spaceName={space.name} channel={channel}>
              <span data-scope="spaces-dashboard-nav" data-part="channel-name" data-type="nav-item" data-user-text="" className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-channel-name">
                {channel.name}
              </span>
              <span data-scope="spaces-dashboard-nav" data-part="space-name" data-type="caption"
                data-user-text="" className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-space-name">{space.name}</span>
              <ScopedDashboardCounts unread={channel.unreadCount} mentions={channel.mentionCount}
                partial={channel.mentionsPartial} />
            </ScopedDashboardChannelLink>
          </li>)}
        </ul>}
    </section>
    <section aria-labelledby="dashboard-nav-voice-title">
      <h2 id="dashboard-nav-voice-title" data-type="section-label">{text.dashboardVoiceTitle}</h2>
      {rows.voice.length === 0 ? <p data-type="caption">{pending ? unknown : text.dashboardNoVoice}</p> :
        <ul data-scope="spaces-dashboard-nav" data-part="voice" aria-label={text.dashboardVoiceTitle} className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-voice">
          {rows.voice.map(({ space, channel }) => {
            const connected = voice.connected?.spaceId === space.spaceId &&
              voice.connected.channelId === channel.channelId;
            const joining = voice.busy && voice.joiningChannelId === channel.channelId;
            const blocked = voice.busy && !connected;
            // A drawer row like the others: icon, the room over its Space, the people at the end.
            return <li key={`${space.spaceId}:${channel.channelId}`}>
              {/* Blocked joins stay focusable (aria-disabled), as the shared buttons do. */}
              <button type="button" aria-disabled={blocked || undefined} aria-busy={joining || undefined}
                data-scope="spaces-dashboard-nav" data-part="voice-row" data-connected={connected ? "" : undefined}
                aria-describedby={`dashboard-nav-room-${space.spaceId}-${channel.channelId}-people`} aria-label={connected ?
                  messages.voice.connectedChannel(channel.name) :
                  messages.voice.joinChannel(text.dashboardChannelInSpace(channel.name, space.name))}
                onClick={(event) => { if (!blocked) voice.onJoin(space.spaceId, channel.channelId, event); }}
                className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-voice-row">
                <span data-scope="spaces-dashboard" data-part="channel-icon" aria-hidden="true" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-channel-icon">
                  {joining ? <HubSpinner size={16} /> : <Volume2 />}
                </span>
                <span data-scope="spaces-dashboard-nav" data-part="channel-name" data-type="nav-item" data-user-text="" className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-channel-name">
                  {channel.name}
                </span>
                <span data-scope="spaces-dashboard-nav" data-part="space-name" data-type="caption" data-user-text="" className="hub-has-scope hub-scope-spaces-dashboard-nav hub-has-part hub-part-space-name">
                  {space.name}
                </span>
                <VoicePeopleCount id={`dashboard-nav-room-${space.spaceId}-${channel.channelId}-people`}
                  count={channel.participants.length} />
              </button>
            </li>;
          })}
        </ul>}
    </section>
  </div>;
}

function DashboardSpaceNavRow({ accountId, space, mirrored }: {
  accountId: string; space: ScopedDashboardSpace; mirrored: boolean;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const travel = useSpaceTravel();
  const prepare = usePortalPrepare(space.spaceId);
  const online = space.onlineCount === null ? text.dashboardOnlineUnknown :
    text.dashboardOnline(new Intl.NumberFormat(localeTag).format(space.onlineCount));
  return <li>
    <Link to={buildSpaceRoute(space.spaceId)} state={productLocationState(accountId)} {...anatomyProps("a", {
...(prepare),
"data-scope": "spaces-dashboard-nav",
"data-part": "space-link",
"onClick": (event) => {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
        event.preventDefault(); travel({ spaceId: space.spaceId,
          origin: event.currentTarget.getBoundingClientRect(), keyboard: event.detail === 0 });
      }
})}>
      <HubListRow icon={<ScopedSpaceAvatar spaceId={space.spaceId} name={space.name}
        avatar={space.avatar} size="compact" />}
        label={<span data-user-text="">{space.name}</span>}
        meta={<><span>{online}</span><SpaceMirrorBadge mirrored={mirrored} /></>}
        end={<ScopedDashboardCounts unread={space.unreadCount} mentions={space.mentionCount}
          partial={space.mentionsPartial} />} />
    </Link>
  </li>;
}

/**
 * How many people are in a voice room: a person icon and the number, at a row's end (test 0.0.1
 * #21); the words ("5 people") are for assistive technology, which `id` lets a row's button cite.
 */
export function VoicePeopleCount({ id, count }: { id: string; count: number }) {
  const { localeTag, messages } = useI18n();
  const formatted = new Intl.NumberFormat(localeTag).format(count);
  return <span id={id} data-scope="spaces-dashboard" data-part="people-count" data-type="meta"
    className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-people-count">
    <UsersRound aria-hidden="true" size={14} />
    <span aria-hidden="true" data-numeric="">{formatted}</span>
    <HubVisuallyHidden>{messages.scopedSpaces.dashboardVoicePeople(count, formatted)}</HubVisuallyHidden>
  </span>;
}

/**
 * Counts share the badge primitive; their text remains available to assistive technology. Only a
 * confirmed mention shows: an incomplete count (a busy channel past the counting cap) adds "+" to
 * one, and alone it would read as a mention that never happened.
 */
export function ScopedDashboardCounts({ unread, mentions, partial = false }: {
  unread: number | null; mentions: number | null; partial?: boolean | null;
}) {
  const { localeTag, messages } = useI18n();
  const format = new Intl.NumberFormat(localeTag);
  return <span data-scope="spaces-dashboard" data-part="badges" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-badges">
    {unread !== null && unread > 0 && <><HubBadge kind="count" tone="accent" size="sm"
      value={scopedUnreadDisplay(unread, localeTag)} />
      <HubVisuallyHidden>{messages.scopedSpaces.unreadCount(scopedUnreadDisplay(unread, localeTag))}
      </HubVisuallyHidden></>}
    {mentions !== null && mentions > 0 && <><HubBadge kind="attention" tone="warning" size="sm"
      value={`@${format.format(mentions)}${partial ? "+" : ""}`} />
      <HubVisuallyHidden>{partial ?
        messages.scopedSpaces.dashboardMentionsAtLeast(mentions,format.format(mentions)) :
        messages.scopedSpaces.dashboardMentions(mentions,format.format(mentions))}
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
      messages.scopedSpaces.dashboardMentionsAtLeast(channel.mentionCount,numbers.format(channel.mentionCount)) :
      messages.scopedSpaces.dashboardMentions(channel.mentionCount,numbers.format(channel.mentionCount))) : null,
    channel.mentionCount > 0 && channel.mentionsPartial ? messages.scopedSpaces.dashboardMentionsPartial : null]
    .filter(Boolean).join(", ");
  return <Link to={buildSpaceChannelRoute(spaceId, channel.channelId)} state={productLocationState(accountId)}
    {...anatomyProps("a", {
...(prepare),
"aria-label": label,
"data-scope": "spaces-dashboard",
"data-part": "channel-link",
"onClick": (event) => {
      if (event.button !== 0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
      event.preventDefault(); travel({ spaceId, channelId: channel.channelId,
        origin: event.currentTarget.getBoundingClientRect(), keyboard: event.detail === 0 });
    }
})}>
    <span data-scope="spaces-dashboard" data-part="channel-icon" aria-hidden="true" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-channel-icon">
      <GameIconWithFallback id={channel.icon} fallback={<Hash />} />
    </span>
    {children}
    {channel.isPrivate && <Lock aria-hidden="true" data-scope="spaces-dashboard" data-part="private" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-private" />}
  </Link>;
}
