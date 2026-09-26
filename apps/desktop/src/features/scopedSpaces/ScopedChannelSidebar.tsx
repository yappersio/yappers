import { Hash, Lock, Megaphone, Plus, RotateCcw, Settings } from "lucide-react";
import { memo, useMemo, useState, type KeyboardEvent, type MouseEvent } from "react";
import { NavLink } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { userTextLang } from "../../shared/theme/userTextLang";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubContextMenuLayer, type ContextMenuPosition } from "../../shared/ui/primitive/HubMenu";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

import { ScopedChannelMoveControls, useScopedChannelMoves } from "./ScopedChannelMoveControls";
import { SKELETON_DELAY_MS, useDelayed } from "./ScopedChannelView";
import { ScopedErrorCode } from "./ScopedSpacesEmpty";
import { ScopedVoiceChannelItem } from "./ScopedVoiceChannelItem";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import {
  groupScopedChannels,
  scopedListPhase,
  scopedUnreadDisplay,
  type ScopedChannelGroup,
} from "./scopedSpaceViewModel";
import { useScopedSidebarVoice } from "./useScopedSidebarVoice";

/** What the channel list shows of Space voice (plan slice V9), gathered by `useScopedSidebarVoice`. */
export interface ScopedSidebarVoice {
  /** Each voice channel's participants by channel id; a channel not yet fetched has none. */
  participants: Readonly<Record<string, readonly ScopedVoiceParticipant[]>>;
  /** The voice channel of this Space this device is in, if any. */
  connectedChannelId: string | null;
  joiningChannelId: string | null;
  busy: boolean;
  /** Device keys speaking in `connectedChannelId`. */
  speaking: ReadonlySet<string>;
  participantName(participant: ScopedVoiceParticipant): string;
  onJoin(channelId: string): void;
}

const NOBODY: readonly ScopedVoiceParticipant[] = [];
const NOBODY_SPEAKING: ReadonlySet<string> = new Set();
const SKELETON_ROWS = 7;

/** Which categories the reader closed, per Space and category, for this session (design-system 10.2; bounded). */
const CLOSED_CATEGORIES = 256;
const closedCategories = new Set<string>();

function setCategoryClosed(key: string, closed: boolean): void {
  closedCategories.delete(key);
  if (!closed) return;
  closedCategories.add(key);
  if (closedCategories.size <= CLOSED_CATEGORIES) return;
  const oldest = closedCategories.values().next().value;
  if (oldest !== undefined) closedCategories.delete(oldest);
}

function categoryKey(spaceId: string, category: ScopedCategorySummary | null): string {
  return `${spaceId}:${category?.categoryId ?? "uncategorised"}`;
}

/** The Space's line colour: the pack's layout sets `--space-accent` for the Space on screen. */
const SPACE_ACCENT = "var(--space-accent, var(--hub-accent))";

export interface ScopedChannelSidebarProps {
  accountId: string;
  spaceId: string;
  isOwner: boolean;
  entry: ScopedQueryEntry | null;
  activeChannelId: string | null;
  /** The channel whose settings panel is open, if any. */
  channelSettingsChannelId: string | null;
  /** Opens a channel's settings by id; null while the reader may not manage channels. */
  onOpenChannelSettings: ((channelId: string) => void) | null;
  /** Opens a voice channel's stage (its route, D9). */
  onOpenStage(channelId: string): void;
  /** Opens the create-channel dialog (an empty list offers it to those who may create one). */
  onCreateChannel: (() => void) | null;
  /** For the voice participants' names. */
  contacts: readonly ContactSnapshot[];
}

/**
 * The Space's channel list in the nav column (design-system 10.2):
 * categories as disclosures (uncategorised first, open by default, the
 * reader's choice kept for the session), text channels as navigation rows
 * (hash, lock or megaphone, the name, the unread badge capped at "100+",
 * `aria-current` on the open one, `data-private` and `data-read-only`),
 * voice channels as P5's rows with their participants. The owner's moves
 * sit in each row's hover toolbar and context menu, never as inline buttons
 * that change a row's height; a failed move is a toast.
 *
 * The list owns the voice subscription (who speaks, up to ten times a
 * second): only the voice rows follow it, the memoised text rows and
 * everything outside the list do not.
 *
 * The experience's `ChannelListDecor` (Night's transit line, Relay's
 * numbered sections) sits behind the rows and never changes their geometry;
 * it and the skins read the Space's line colour from `--space-accent`, which
 * the experience's layout sets.
 */
export function ScopedChannelSidebar({
  accountId,
  spaceId,
  isOwner,
  entry,
  activeChannelId,
  channelSettingsChannelId,
  onOpenChannelSettings,
  onOpenStage,
  onCreateChannel,
  contacts,
}: ScopedChannelSidebarProps) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const Decor = useDecor("ChannelListDecor");
  const [, setVersion] = useState(0);
  const data = entry?.kind === "channels" ? entry : null;
  const channels = useMemo(() => data?.channels ?? [], [data]);
  const categories = useMemo(() => data?.categories ?? [], [data]);
  const phase = scopedListPhase(entry, channels.length);
  const groups = useMemo(() => groupScopedChannels(channels, categories), [categories, channels]);
  const voice = useScopedSidebarVoice(accountId, spaceId, channels, contacts);
  const skeletons = useDelayed(phase === "loading", SKELETON_DELAY_MS);

  return (
    <div data-scope="channel-list" data-part="root" data-phase={phase}>
      <div data-scope="channel-list" data-part="decor" aria-hidden="true">
        <Decor accent={SPACE_ACCENT} />
      </div>

      {phase === "loading" && skeletons && (
        <HubSkeletonGroup label={text.sidebarLoading}>
          <span data-scope="channel-list" data-part="skeleton">
            {Array.from({ length: SKELETON_ROWS }, (_, index) => (
              <span key={index} data-scope="channel-list" data-part="skeleton-row">
                <HubSkeleton width={index % 3 === 0 ? "short" : index % 3 === 1 ? "medium" : "long"} />
              </span>
            ))}
          </span>
        </HubSkeletonGroup>
      )}

      {phase === "error" && (
        <HubEmptyState
          kind="error"
          size="panel"
          title={text.sidebarErrorTitle}
          description={text.errorMessage(entry?.errorCode ?? null)}
          actions={
            <>
              <ScopedErrorCode code={entry?.errorCode ?? null} />
              <HubButton
                variant="secondary"
                size="sm"
                icon={<RotateCcw aria-hidden="true" size={16} />}
                onClick={() => void fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId)}
              >
                {text.retry}
              </HubButton>
            </>
          }
        />
      )}

      {phase === "empty" && (
        <HubEmptyState
          kind="no-channels"
          size="panel"
          description={text.sidebarEmpty}
          actions={
            onCreateChannel === null ? undefined : (
              <HubButton
                variant="secondary"
                size="sm"
                icon={<Plus aria-hidden="true" size={16} />}
                onClick={onCreateChannel}
              >
                {text.createChannel}
              </HubButton>
            )
          }
        />
      )}

      {phase === "ready" &&
        groups.map((group, index) => {
          const key = categoryKey(spaceId, group.category);
          const open = !closedCategories.has(key);
          const name = group.category?.name ?? text.uncategorisedChannels;
          return (
            <section
              key={key}
              data-scope="channel-list"
              data-part="category"
              data-uncategorised={group.category === null ? "" : undefined}
            >
              <HubDisclosure
                open={open}
                onOpenChange={(next) => {
                  setCategoryClosed(key, !next);
                  setVersion((value) => value + 1);
                }}
                trigger={
                  <span data-scope="channel-list" data-part="category-label" data-type="section-label">
                    <span data-scope="channel-list" data-part="category-number" data-numeric="" aria-hidden="true">
                      {String(index + 1).padStart(2, "0")}
                      <span data-scope="channel-list" data-part="category-rule">{" // "}</span>
                    </span>
                    <span data-scope="channel-list" data-part="category-name" lang={userTextLang(name)}>
                      {name}
                    </span>
                  </span>
                }
              >
                <ul data-scope="channel-list" data-part="rows">
                  {group.channels.map((channel) =>
                    channel.channelType === "voice" ? (
                      <VoiceRow
                        key={channel.channelId}
                        spaceId={spaceId}
                        channel={channel}
                        active={activeChannelId === channel.channelId}
                        isOwner={isOwner}
                        categories={categories}
                        groups={groups}
                        voice={voice}
                        onOpenSettings={onOpenChannelSettings}
                        onOpenStage={onOpenStage}
                      />
                    ) : (
                      <TextRow
                        key={channel.channelId}
                        accountId={accountId}
                        spaceId={spaceId}
                        channel={channel}
                        active={activeChannelId === channel.channelId}
                        isOwner={isOwner}
                        categories={categories}
                        groups={groups}
                        settingsOpen={channelSettingsChannelId === channel.channelId}
                        onOpenSettings={onOpenChannelSettings}
                      />
                    ),
                  )}
                </ul>
              </HubDisclosure>
            </section>
          );
        })}
    </div>
  );
}

interface RowBase {
  spaceId: string;
  channel: ScopedChannelSummary;
  active: boolean;
  isOwner: boolean;
  categories: readonly ScopedCategorySummary[];
  groups: readonly ScopedChannelGroup[];
}

type MenuState = { position: ContextMenuPosition; anchor: HTMLElement | null } | null;

/**
 * A text channel's row, memoised: its props are the list's stable data and
 * callbacks, so the voice rows' speaking updates never re-render it.
 */
const TextRow = memo(function TextRow({
  accountId,
  spaceId,
  channel,
  active,
  isOwner,
  categories,
  groups,
  settingsOpen,
  onOpenSettings,
}: RowBase & {
  accountId: string;
  settingsOpen: boolean;
  onOpenSettings: ((channelId: string) => void) | null;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const { effective } = useAppearance();
  const moves = useScopedChannelMoves(spaceId, channel, categories, groups);
  const [menu, setMenu] = useState<MenuState>(null);
  const readOnly = channel.mode === "read_only";
  // Horizon keeps the "#" on a private channel and puts its lock at the row's end.
  const trailingLock = channel.isPrivate && effective.experience === "horizon";
  const Icon = channel.isPrivate && !trailingLock ? Lock : readOnly ? Megaphone : Hash;
  const unread = !active && channel.unreadCount > 0 ? scopedUnreadDisplay(channel.unreadCount, localeTag) : null;
  const entries = [
    ...(onOpenSettings === null
      ? []
      : [{ id: "settings", label: text.channelSettings, onSelect: () => onOpenSettings(channel.channelId) }]),
    ...(isOwner ? moves.menuEntries : []),
  ];

  return (
    <li
      data-scope="channel-row"
      data-part="root"
      data-kind="text"
      data-space-id={spaceId}
      data-channel-id={channel.channelId}
      data-active={active ? "" : undefined}
      data-unread={unread !== null ? "" : undefined}
      data-private={channel.isPrivate ? "" : undefined}
      data-read-only={readOnly ? "" : undefined}
    >
      <NavLink
        to={buildSpaceChannelRoute(spaceId, channel.channelId)}
        state={productLocationState(accountId)}
        aria-current={active ? "page" : undefined}
        aria-haspopup={entries.length > 0 ? "menu" : undefined}
        data-scope="channel-row"
        data-part="link"
        onContextMenu={(event: MouseEvent<HTMLAnchorElement>) => {
          if (entries.length === 0) return;
          event.preventDefault();
          setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
        }}
        onKeyDown={(event: KeyboardEvent<HTMLAnchorElement>) => {
          if (entries.length === 0) return;
          if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
          event.preventDefault();
          const rect = event.currentTarget.getBoundingClientRect();
          setMenu({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
        }}
      >
        <span data-scope="channel-row" data-part="icon" aria-hidden="true">
          <Icon size={16} />
        </span>
        <span
          data-scope="channel-row"
          data-part="name"
          data-type="nav-item"
          data-truncate=""
          lang={userTextLang(channel.name)}
        >
          {channel.name}
        </span>
        {channel.isPrivate && <HubVisuallyHidden>{text.privateChannel}</HubVisuallyHidden>}
        {readOnly && <HubVisuallyHidden>{text.readOnlyLabel}</HubVisuallyHidden>}
        <span data-scope="channel-row" data-part="end">
          {trailingLock && (
            <span data-scope="channel-row" data-part="lock" aria-hidden="true">
              <Lock size={14} />
            </span>
          )}
          {unread !== null && (
            <>
              <HubBadge kind="count" tone="accent" emphasis="soft" value={unread} />
              <HubVisuallyHidden>{text.unreadCount(unread)}</HubVisuallyHidden>
            </>
          )}
        </span>
      </NavLink>
      {/* Pixel's concept puts the channel's gear on the open row; the other skins leave it out. */}
      {active && onOpenSettings !== null && (
        <span data-scope="channel-row" data-part="tool">
          <HubIconButton
            label={text.channelSettings}
            size="xs"
            pressed={settingsOpen}
            icon={<Settings aria-hidden="true" />}
            onClick={() => onOpenSettings(channel.channelId)}
          />
        </span>
      )}
      {isOwner && <ScopedChannelMoveControls channelName={channel.name} moves={moves} />}
      {menu !== null && (
        <HubContextMenuLayer
          label={text.channelActions(channel.name)}
          items={entries}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
    </li>
  );
});

function VoiceRow({
  spaceId,
  channel,
  active,
  isOwner,
  categories,
  groups,
  voice,
  onOpenSettings,
  onOpenStage,
}: RowBase & {
  voice: ScopedSidebarVoice;
  onOpenSettings: ((channelId: string) => void) | null;
  onOpenStage(channelId: string): void;
}) {
  const moves = useScopedChannelMoves(spaceId, channel, categories, groups);
  const connected = voice.connectedChannelId === channel.channelId;
  return (
    <li
      data-scope="channel-row"
      data-part="root"
      data-kind="voice"
      data-space-id={spaceId}
      data-channel-id={channel.channelId}
      data-active={active ? "" : undefined}
      data-connected={connected ? "" : undefined}
    >
      <ScopedVoiceChannelItem
        channel={channel}
        participants={voice.participants[channel.channelId] ?? NOBODY}
        connected={connected}
        joining={voice.joiningChannelId === channel.channelId}
        busy={voice.busy}
        speaking={connected ? voice.speaking : NOBODY_SPEAKING}
        participantName={voice.participantName}
        onJoin={() => voice.onJoin(channel.channelId)}
        onOpenStage={() => onOpenStage(channel.channelId)}
        active={active}
        onOpenSettings={onOpenSettings === null ? null : () => onOpenSettings(channel.channelId)}
        menuEntries={isOwner ? moves.menuEntries : undefined}
      />
      {isOwner && <ScopedChannelMoveControls channelName={channel.name} moves={moves} />}
    </li>
  );
}
