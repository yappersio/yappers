import { anatomyProps } from "../../shared/ui/anatomy";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileSpacesDashboard.css";
import { useMobileCopy } from "../../mobile/mobileCopy";
import { ChevronRight, Link2, Plus, RotateCcw, Volume2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type MouseEvent, type ReactNode } from "react";
import { Link } from "react-router";
import { useStore } from "zustand";

import { buildSpaceChannelRoute, buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { NavSlot, StageHeaderSlot } from "../../app/shell/RegionSlots";
import { useSwitcherItems } from "../../app/shell/SwitcherHost";
import { switcherSpaceOrder } from "../../app/shell/switcherModel";
import {
  openSyncingSpaceStatus,
  SyncingSpaceActions,
  useSyncingSpaceActions,
} from "../../app/shell/SyncingSpaceDialog";
import { syncingSpaceName } from "../../app/shell/syncingSpaceModel";
import { usePortalPrepare } from "../../app/shell/usePortalPrepare";
import { useSpaceTravel } from "../../app/shell/spaceTravel";
import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedDashboardChannel, ScopedDashboardParticipant } from "../../bridge/scopedSpacesDashboardBridge";
import type { ScopedSyncingSpace } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubContextMenu, HubMenu } from "../../shared/ui/primitive/HubMenu";
import { SpaceContextMenu } from "./spaceContextMenu";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { useSpaceArt } from "../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { catalogImage, type CatalogImageId } from "../../shared/ui/art/catalogModel";
import { useCatalogBackground } from "../../shared/ui/art/useCatalogBackground";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

import { ScopedSpaceAvatar } from "./ScopedSpaceAvatar";
import { SpaceMirrorBadge } from "./SpaceMirrorBadge";
import { useMirrorSpaces } from "./mirrorSpacesStore";
import { ScopedDashboardChannelLink, ScopedDashboardCounts, ScopedSpacesDashboardNav,
  type ScopedDashboardVoiceActions, VoicePeopleCount } from "./ScopedSpacesDashboardNav";
import { filterScopedDashboardSpaces, recentScopedDashboardChannels, sortScopedDashboardSpaces,
  type ScopedDashboardSort, type ScopedDashboardSpace } from "./scopedSpacesDashboardModel";
import { scopedAuthor, scopedMemberNames } from "./scopedTimelineAdapter";
import { joinScopedVoiceChannel } from "./scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "./scopedVoiceStore";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { ScopedPendingJoinsList } from "./ScopedPendingJoinsList";
import { MobileSpacesHeader, SPACE_SORTS } from "./MobileSpacesHeader";

const SHOWN_RECENT_CHANNELS = 3;
const SHOWN_VOICE_CHANNELS = 1;
const SHOWN_PARTICIPANTS = 4;

export interface ScopedSpacesDashboardProps {
  accountId: string;
  spaces: readonly ScopedDashboardSpace[];
  contacts: readonly ContactSnapshot[];
  localName: string | null;
  loading: boolean;
  errorCode: string | null;
  /** Live Spaces past the account directory bound that the list cannot show. */
  directoryOverflow?: number;
  onRetry(): void;
  onCreate(): void;
  onJoin(): void;
  initialSort?: ScopedDashboardSort;
}

/** Open a joined room only while the requesting dashboard, account and target are still current. */
export async function joinScopedDashboardVoice(accountId: string, spaceId: string, channelId: string,
  isCurrent: () => boolean, onJoined: () => void): Promise<void> {
  const before = scopedVoiceStore.getState();
  if (!isCurrent() || before.accountId !== accountId) return;
  const connected = before.voice?.channel?.spaceId === spaceId && before.voice.channel.channelId === channelId;
  if (before.pending !== null && !connected) return;
  await joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId);
  const after = scopedVoiceStore.getState();
  if (!isCurrent() || after.accountId !== accountId || after.voice?.channel?.spaceId !== spaceId ||
    after.voice.channel.channelId !== channelId) return;
  onJoined();
}

/** The overview fills the existing stage and nav slots, leaving the voice footer mounted. */
export function ScopedSpacesDashboard({ accountId, spaces, contacts, localName, loading, errorCode,
  directoryOverflow = 0, onRetry, onCreate, onJoin, initialSort = "activity" }: ScopedSpacesDashboardProps) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const mobile = isMobileRuntime();
  const mobileCopy = useMobileCopy();
  const [sort, setSort] = useState<ScopedDashboardSort>(initialSort);
  // The phone's Spaces tab searches its cards from the shared tab bar.
  const [query, setQuery] = useState("");
  const eligible = useMemo(() => spaces.filter((space) => space.isMember && !space.archived), [spaces]);
  const switcher = useSwitcherItems({ accountId, spaces: eligible, listStatus: "ready" });
  const mirror = useMirrorSpaces();
  const dockOrder = useMemo(() => switcherSpaceOrder(switcher.items).map((space) => space.spaceId), [switcher.items]);
  const ordered = useMemo(() => sortScopedDashboardSpaces(eligible, sort, dockOrder, localeTag),
    [dockOrder, eligible, localeTag, sort]);
  const shown = useMemo(() => filterScopedDashboardSpaces(ordered, query, localeTag), [ordered, query, localeTag]);
  // 0.0.1 test #75: the Spaces still being fetched follow, by their backup's name.
  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const standIn = messages.shell.switcher.syncingSpace;
  const syncing = useMemo(() => {
    const all = listEntry?.kind === "spaceList" ? listEntry.syncing : [];
    const needle = query.trim().toLocaleLowerCase(localeTag);
    return needle === "" ? all
      : all.filter((entry) => syncingSpaceName(entry, standIn).toLocaleLowerCase(localeTag).includes(needle));
  }, [listEntry, localeTag, query, standIn]);
  const travel = useSpaceTravel();
  const connected = useScopedVoiceStore((state) => state.accountId === accountId ? state.voice?.channel ?? null : null);
  const pending = useScopedVoiceStore((state) => state.accountId === accountId ? state.pending : null);
  const joiningChannelId = useScopedVoiceStore((state) =>
    state.accountId === accountId ? state.joiningChannelId : null);
  const voiceError = useScopedVoiceStore((state) => state.accountId === accountId ? state.errorCode : null);
  const active = useRef(false);
  const revision = useRef(0);
  const latest = useRef({ accountId, spaces: eligible });
  latest.current = { accountId, spaces: eligible };
  useEffect(() => {
    active.current = true; ++revision.current;
    return () => { active.current = false; ++revision.current; };
  }, [accountId]);

  const voice: ScopedDashboardVoiceActions = {
    connected, joiningChannelId, busy: pending !== null,
    onJoin: (spaceId, channelId, event) => {
      const generation = revision.current;
      const origin = event.currentTarget.getBoundingClientRect();
      const keyboard = event.detail === 0;
      const isCurrent = () => active.current && revision.current === generation &&
        latest.current.accountId === accountId &&
        latest.current.spaces.some((space) => space.spaceId === spaceId &&
          space.channels?.some((channel) => channel.channelId === channelId && channel.channelType === "voice"));
      void joinScopedDashboardVoice(accountId, spaceId, channelId, isCurrent,
        () => travel({ spaceId, channelId, origin, keyboard }));
    },
  };
  const sortLabels = { activity: text.dashboardSortActivity, name: text.dashboardSortName,
    unread: text.dashboardSortUnread, dock: text.dashboardSortDock };
  const sortControl = <HubSelect label={text.dashboardSort} labelVisibility="hidden" value={sort} onValueChange={(value) => {
    if (SPACE_SORTS.includes(value as ScopedDashboardSort)) setSort(value as ScopedDashboardSort);
  }} options={SPACE_SORTS.map((value) => ({ value, label: sortLabels[value] }))}
    placeholder={text.dashboardSortActivity} size={mobile ? "md" : "sm"} />;

  return <>
    <NavSlot label={text.railTitle}>
      <ScopedSpacesDashboardNav accountId={accountId} spaces={eligible} voice={voice} loading={loading} />
    </NavSlot>
    {!mobile && <StageHeaderSlot>
      <div data-scope="spaces-dashboard" data-part="header" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-header">
        <h1 data-type="page-title" data-route-focus-fallback="" tabIndex={-1}>{text.dashboardTitle}</h1>
        {/* Create and Join are compact actions beside the sort, never cards of their own (#22).
            The select's value says what it sorts by: its name stays for assistive technology. */}
        <div data-scope="spaces-dashboard" data-part="actions" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-actions">
          <HubButton type="button" variant="secondary" size="sm" icon={<Plus />} onClick={onCreate}>
            {text.createSpace}
          </HubButton>
          <HubButton type="button" variant="secondary" size="sm" icon={<Link2 />} onClick={onJoin}>
            {text.joinWithLinkTitle}
          </HubButton>
          {sortControl}
        </div>
      </div>
    </StageHeaderSlot>}
    <section data-scope="spaces-dashboard" data-part="root" aria-label={text.dashboardTitle}
      aria-busy={loading || undefined} className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-root">
      {mobile && <MobileSpacesHeader query={query} onQueryChange={setQuery} sort={sort} onSortChange={setSort}
        onCreate={onCreate} onJoin={onJoin} />}
      <ScopedPendingJoinsList />
      <div data-scope="spaces-dashboard" data-part="feedback" role={errorCode !== null ? "alert" : undefined} className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-feedback">
        {directoryOverflow > 0 && <HubCallout tone="warning" title={text.directoryOverflowTitle}>
          {text.directoryOverflow(directoryOverflow)}
        </HubCallout>}
        {errorCode !== null ? <HubCallout tone="warning" title={text.dashboardRefreshFailed}
          actions={<HubButton type="button" variant="link" size="sm" icon={<RotateCcw />} onClick={onRetry}>
            {text.retry}
          </HubButton>}>
          {text.errorMessage(errorCode)}
        </HubCallout> : loading ? <HubLoading size="inline" label={text.dashboardLoading} /> : null}
      </div>
      <ul data-scope="spaces-dashboard" data-part="grid" aria-label={text.railTitle} className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-grid">
        {shown.length === 0 && query.trim() !== "" && <li data-scope="spaces-dashboard" data-part="no-match" data-type="caption"
          className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-no-match">{mobileCopy.noMatchingSpaces}</li>}
        {shown.map((space) => mobile ? <MobileSpaceRow key={space.spaceId} accountId={accountId} space={space}
          mirrored={mirror.spaces.has(space.spaceId)} /> :
          <DashboardSpaceCard key={space.spaceId} accountId={accountId} space={space}
            mirrored={mirror.spaces.has(space.spaceId)}
            contacts={contacts} localName={localName} voice={voice} loading={loading} />)}
        {syncing.map((entry) => mobile
          ? <MobileSyncingSpaceRow key={entry.spaceId} accountId={accountId} entry={entry} />
          : <DashboardSyncingCard key={entry.spaceId} accountId={accountId} entry={entry} />)}
      </ul>
      <div data-scope="spaces-dashboard" data-part="voice-feedback" role="status" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-voice-feedback">
        {voiceError !== null && <span data-type="caption">{text.errorMessage(voiceError)}</span>}
      </div>
    </section>
  </>;
}

/** A phone overview is a directory; channel detail belongs inside the Space. */
function MobileSpaceRow({ accountId, space, mirrored }: {
  accountId: string; space: ScopedDashboardSpace; mirrored: boolean;
}) {
  const { messages, localeTag } = useI18n();
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const travel = useSpaceTravel();
  const prepare = usePortalPrepare(space.spaceId);
  const people = space.channels?.filter(channel => channel.channelType === "voice")
    .reduce((total, channel) => total + channel.participants.length, 0) ?? 0;
  return <li className="mobile-space-row" data-space-id={space.spaceId}>
    <SpaceContextMenu accountId={accountId} spaceId={space.spaceId} name={space.name}
      renderTarget={(targetProps) => (
        <Link {...targetProps} to={buildSpaceRoute(space.spaceId)} state={productLocationState(accountId)} {...prepare} className="mobile-list-row"
          onClick={event => {
            if (event.button !== 0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
            event.preventDefault();
            travel({ spaceId: space.spaceId, origin: event.currentTarget.getBoundingClientRect(), keyboard: event.detail === 0 });
          }}>
          <ScopedSpaceAvatar spaceId={space.spaceId} name={space.name} avatar={space.avatar} size="2xl" />
          <span className="mobile-space-row-copy mobile-list-copy">
            <strong className="mobile-list-name" data-user-text="">{space.name}</strong>
            <SpaceMirrorBadge mirrored={mirrored} />
            {people > 0 && <small className="mobile-list-secondary"><Volume2 size={14} aria-hidden="true" />{messages.scopedSpaces.dashboardVoicePeople(people, numbers.format(people))}</small>}
          </span>
          <span className="mobile-list-tail"><ScopedDashboardCounts unread={space.unreadCount} mentions={space.mentionCount} partial={space.mentionsPartial} />
          <ChevronRight size={18} aria-hidden="true" /></span>
        </Link>
      )} />
  </li>;
}

/**
 * A card's banner: the full catalog image drawn at the banner's device size around its focal point,
 * shared through the header-image cache, never a stretched thumbnail (#42).
 */
function DashboardBanner({ id }: { id: CatalogImageId }) {
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const picture = useRef<HTMLImageElement>(null);
  useCatalogBackground(picture, id, dpr);
  return (
    <span data-scope="spaces-dashboard" data-part="banner" aria-hidden="true" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-banner">
      <img ref={picture} alt="" draggable={false} decoding="async" onLoad={event => { event.currentTarget.dataset.artReady = ""; }}
        onError={event => { delete event.currentTarget.dataset.artReady; }} />
    </span>
  );
}

function DashboardSpaceCard({ accountId, space, mirrored, contacts, localName, voice, loading }: {
  accountId: string; space: ScopedDashboardSpace; mirrored: boolean; contacts: readonly ContactSnapshot[];
  localName: string | null; voice: ScopedDashboardVoiceActions; loading: boolean;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const activityFormat = useMemo(() => new Intl.DateTimeFormat(localeTag, {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
  }), [localeTag]);
  const travel = useSpaceTravel();
  const prepare = usePortalPrepare(space.spaceId);
  const recent = recentScopedDashboardChannels(space.channels).slice(0, SHOWN_RECENT_CHANNELS);
  const remainingText = (space.channels?.filter(channel => channel.channelType === "text").length ?? 0) - recent.length;
  const place=useSpaceArt(space.spaceId);
  // A plain black backdrop (Threshold's own) is no art: the tile keeps a slim header (test 0.0.1 #55).
  const plain = catalogImage(place.id).name === "black";
  const channels = space.channels?.filter((channel) => channel.channelType === "voice") ?? [];
  const at = space.lastActivityMs === null ? null : new Date(space.lastActivityMs);
  const validActivity = at !== null && Number.isFinite(at.getTime());
  const when = validActivity ? activityFormat.format(at) : null;

  return <li data-scope="spaces-dashboard" data-part="card" data-space-id={space.spaceId} className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-card">
    <article aria-labelledby={`dashboard-space-${space.spaceId}`}>
      <SpaceContextMenu accountId={accountId} spaceId={space.spaceId} name={space.name}
        renderTarget={(targetProps) => (
          <Link {...targetProps} to={buildSpaceRoute(space.spaceId)} state={productLocationState(accountId)} {...anatomyProps("a", {
...(prepare),
"data-scope": "spaces-dashboard",
"data-part": "space-link",
"data-art": plain ? "none" : undefined,
"onClick": (event) => {
          if (event.button !== 0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
          event.preventDefault(); travel({ spaceId: space.spaceId,
            origin: event.currentTarget.getBoundingClientRect(), keyboard: event.detail === 0 });
        }
})}>
        {!plain && <DashboardBanner id={place.id} />}
        <span data-scope="spaces-dashboard" data-part="identity" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-identity">
        <ScopedSpaceAvatar spaceId={space.spaceId} name={space.name} avatar={space.avatar} size="2xl" />
        <HubTooltip kind="truncation" label={space.name}><h2 id={`dashboard-space-${space.spaceId}`} data-type="panel-title" data-user-text="">
          {space.name}
        </h2></HubTooltip>
        <SpaceMirrorBadge mirrored={mirrored} />
        <ScopedDashboardCounts unread={space.unreadCount} mentions={space.mentionCount}
          partial={space.mentionsPartial} />
        </span>
          </Link>
        )} />
      <div data-scope="spaces-dashboard" data-part="body" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-body">
      <p data-scope="spaces-dashboard" data-part="activity" data-type="caption" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-activity">
        {space.channels === null ? text.dashboardUnknown : when === null ? text.dashboardNoActivity :
          <time dateTime={at!.toISOString()}>{text.dashboardActivity(when)}</time>}
      </p>
      {space.mentionsPartial && <p data-scope="spaces-dashboard" data-part="mentions-note" data-type="caption" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-mentions-note">
        {text.dashboardMentionsPartial}
      </p>}
      <section data-scope="spaces-dashboard" data-part="recent" aria-label={text.dashboardRecentTitle} className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-recent">
        <h3 data-type="section-label">{text.dashboardRecentTitle}</h3>
        {space.channels === null ? (loading ? <HubSkeleton shape="line" width="long" /> :
          <p data-type="caption">{text.dashboardUnknown}</p>) : recent.length === 0 ?
          <p data-type="caption">{text.dashboardChannelsEmpty}</p> :
          <ul aria-label={text.dashboardRecentTitle}>{recent.map((channel) => <li key={channel.channelId}>
            <ScopedDashboardChannelLink accountId={accountId} spaceId={space.spaceId}
              spaceName={space.name} channel={channel}>
              <span data-scope="spaces-dashboard" data-part="channel-name" data-type="nav-item" data-user-text="" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-channel-name">
                {channel.name}
              </span>
              <ScopedDashboardCounts unread={channel.unreadCount} mentions={channel.mentionCount}
                partial={channel.mentionsPartial} />
            </ScopedDashboardChannelLink>
          </li>)}</ul>}
        {remainingText > 0 && <DashboardMoreLink accountId={accountId} to={buildSpaceRoute(space.spaceId)}
          label={text.dashboardChannelInSpace(text.dashboardChannelsMore(numbers.format(remainingText)), space.name)}>
          {text.dashboardChannelsMore(numbers.format(remainingText))}
        </DashboardMoreLink>}
      </section>
      {channels.length > 0 && <section data-scope="spaces-dashboard" data-part="voice-channels"
        aria-label={messages.voice.kickerVoice} className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-voice-channels">
        <h3 data-type="section-label">{messages.voice.kickerVoice}</h3>
        <ul aria-label={messages.voice.kickerVoice}>{channels.slice(0, SHOWN_VOICE_CHANNELS).map((channel) => <DashboardVoiceChannel key={channel.channelId} accountId={accountId}
          spaceId={space.spaceId} channel={channel} contacts={contacts} localName={localName} voice={voice} />)}</ul>
        {channels.length > SHOWN_VOICE_CHANNELS && <DashboardMoreLink accountId={accountId} to={buildSpaceRoute(space.spaceId)}
          label={text.dashboardChannelInSpace(text.dashboardVoiceMore(numbers.format(channels.length - SHOWN_VOICE_CHANNELS)), space.name)}>
          {text.dashboardVoiceMore(numbers.format(channels.length - SHOWN_VOICE_CHANNELS))}
        </DashboardMoreLink>}
      </section>}
      </div>
      {/* The facts stay on the tile's bottom edge: a short tile's free space grows above them (#55). */}
      <footer data-scope="spaces-dashboard" data-part="facts" data-type="caption" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-facts">
        <span>{space.memberCount === null ? text.dashboardUnknown :
          text.dashboardMembers(space.memberCount,numbers.format(space.memberCount))}</span>
        <span>{space.onlineCount === null ? text.dashboardOnlineUnknown :
          text.dashboardOnline(numbers.format(space.onlineCount))}</span>
      </footer>
    </article>
  </li>;
}

/** A Space still being fetched (0.0.1 test #75): its state and actions, never a dead card. */
function DashboardSyncingCard({ accountId, entry }: { accountId: string; entry: ScopedSyncingSpace }) {
  const { messages } = useI18n();
  const actions = useSyncingSpaceActions();
  const place = useSpaceArt(entry.spaceId);
  const name = syncingSpaceName(entry, messages.shell.switcher.syncingSpace);
  const label = messages.shell.switcher.spaceItem(name, [messages.shell.syncingSpace.state[entry.state]]);
  return <li data-scope="spaces-dashboard" data-part="card" data-state="syncing" data-space-id={entry.spaceId}
    className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-card">
    <HubContextMenu label={label} items={actions.menuEntries(accountId, entry.spaceId, name)}
      renderTarget={(targetProps) => <article {...targetProps}>
        <button type="button" data-scope="spaces-dashboard" data-part="space-link" aria-label={label}
          onClick={(event) => openSyncingSpaceStatus(accountId, entry.spaceId, event.currentTarget)}
          className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-space-link">
          <DashboardBanner id={place.id} />
          <span data-scope="spaces-dashboard" data-part="identity" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-identity">
            <ScopedSpaceAvatar spaceId={entry.spaceId} name={name} avatar={null} size="2xl" />
            <HubTooltip kind="truncation" label={name}><h2 data-type="panel-title"
              data-user-text={entry.name === null ? undefined : ""}>{name}</h2></HubTooltip>
          </span>
        </button>
        <div data-scope="spaces-dashboard" data-part="body" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-body">
          <p data-type="body">{messages.shell.syncingSpace.step[entry.state]}</p>
          <div data-scope="spaces-dashboard" data-part="syncing-actions"
            className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-syncing-actions">
            <SyncingSpaceActions entry={entry} name={name} />
          </div>
        </div>
      </article>} />
  </li>;
}

/** The phone's row of a Space still being fetched: its name and state; it opens its status. */
function MobileSyncingSpaceRow({ accountId, entry }: { accountId: string; entry: ScopedSyncingSpace }) {
  const { messages } = useI18n();
  const actions = useSyncingSpaceActions();
  const name = syncingSpaceName(entry, messages.shell.switcher.syncingSpace);
  const state = messages.shell.syncingSpace.state[entry.state];
  return <li className="mobile-space-row" data-space-id={entry.spaceId} data-state="syncing">
    <HubContextMenu label={messages.shell.switcher.spaceItem(name, [state])}
      items={actions.menuEntries(accountId, entry.spaceId, name)} renderTarget={(targetProps) => (
        <button type="button" {...targetProps} className="mobile-list-row"
          onClick={(event) => openSyncingSpaceStatus(accountId, entry.spaceId, event.currentTarget)}>
          <ScopedSpaceAvatar spaceId={entry.spaceId} name={name} avatar={null} size="2xl" />
          <span className="mobile-space-row-copy mobile-list-copy">
            <strong className="mobile-list-name" data-user-text={entry.name === null ? undefined : ""}>{name}</strong>
            <small className="mobile-list-secondary">{state}</small>
          </span>
          <span className="mobile-list-tail"><ChevronRight size={18} aria-hidden="true" /></span>
        </button>
      )} />
  </li>;
}

function DashboardVoiceChannel({ accountId, spaceId, channel, contacts, localName, voice }: {
  accountId: string; spaceId: string; channel: ScopedDashboardChannel; contacts: readonly ContactSnapshot[];
  localName: string | null; voice: ScopedDashboardVoiceActions;
}) {
  const { messages, localeTag } = useI18n();
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const connected = voice.connected?.spaceId === spaceId && voice.connected.channelId === channel.channelId;
  const joining = voice.busy && voice.joiningChannelId === channel.channelId;
  const nameOf = (person: ScopedDashboardParticipant) => scopedAuthor(person.accountId, {
    localAccountId: accountId, localName, youLabel: messages.scopedSpaces.authorYou, contacts,
    memberNames: scopedMemberNames([person]),
  }).name;
  const people = (participants: readonly ScopedDashboardParticipant[]) => <ul
    data-scope="spaces-dashboard" data-part="participants" aria-label={messages.voice.participantsLabel(channel.name)} className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-participants">
    {participants.map((person) => {
      const name = nameOf(person);
      return <li key={person.accountId}>
        <HubAvatar seed={person.accountId} name={name} size="sm" standalone={false}
          flags={{ muted: person.muted, deafened: person.deafened }} />
        <span data-user-text="">{name}</span>
        {(person.muted || person.deafened) && <HubVisuallyHidden>
          {[person.muted ? messages.voice.muted : null, person.deafened ? messages.voice.deafened : null]
            .filter(Boolean).join(", ")}
        </HubVisuallyHidden>}
        {person.blocked && <span data-type="caption">{messages.voice.blocked}</span>}
      </li>;
    })}
  </ul>;
  const more = channel.participants.slice(SHOWN_PARTICIPANTS);

  return <li data-scope="spaces-dashboard" data-part="voice-channel" className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-voice-channel">
    <HubButton type="button" variant="ghost" size="sm" icon={<Volume2 />} state={Boolean(joining) ? "busy" : "idle"}
      disabled={voice.busy && !connected} aria-describedby={channel.participants.length>0?`dashboard-room-${spaceId}-${channel.channelId}-people`:undefined} aria-label={connected ? messages.voice.connectedChannel(channel.name) :
        messages.voice.joinChannel(channel.name)} onClick={(event) => voice.onJoin(spaceId, channel.channelId, event)}>
      <span data-user-text="">{channel.name}</span>
      {channel.participants.length>0&&<VoicePeopleCount id={`dashboard-room-${spaceId}-${channel.channelId}-people`}
        count={channel.participants.length} />}
    </HubButton>
    {channel.participants.length === 0 ? <p data-type="caption">{messages.scopedSpaces.dashboardVoiceEmpty}</p> :
      people(channel.participants.slice(0, SHOWN_PARTICIPANTS))}
    {more.length > 0 && <DashboardMoreLink accountId={accountId} to={buildSpaceChannelRoute(spaceId, channel.channelId)}
      label={`${messages.voice.participantsLabel(channel.name)}: ${messages.scopedSpaces.dashboardPeopleMore(numbers.format(more.length))}`}>
      {messages.scopedSpaces.dashboardPeopleMore(numbers.format(more.length))}
    </DashboardMoreLink>}
  </li>;
}

/** Continue in the Space/room instead of growing or scrolling a dashboard preview. */
function DashboardMoreLink({ accountId, to, label, children }: {
  accountId: string; to: string; label: string; children: ReactNode;
}) {
  return <Link to={to} state={productLocationState(accountId)} aria-label={label}
    data-scope="spaces-dashboard" data-part="more-link"
    className="hub-has-scope hub-scope-spaces-dashboard hub-has-part hub-part-more-link">
    {children}<ChevronRight size={14} aria-hidden="true" />
  </Link>;
}
