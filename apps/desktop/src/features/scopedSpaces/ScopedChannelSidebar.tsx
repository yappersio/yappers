import { FolderPlus, Hash, LayoutGrid, Lock, Megaphone, Plus, RotateCcw, Settings } from "lucide-react";
import { Reorder, useDragControls } from "motion/react";
import { memo, useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { NavLink, useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useDecor } from "../../shared/theme/decorSlots";
import { useAppearance } from "../../shared/theme/useAppearance";
import {
  GameIconWithFallback,
  useGameIconStatus,
} from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubContextMenuLayer, type ContextMenuPosition } from "../../shared/ui/primitive/HubMenu";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";

import {
  handleChannelMoveKeyDown,
  isTouchContextMenu,
  startRowDrag,
  useScopedChannelMoves,
  type RowHold,
  type ScopedChannelMoves,
} from "./ScopedChannelMoveControls";
import { SKELETON_DELAY_MS, useDelayed } from "./ScopedChannelView";
import { ScopedUnreadCount } from "./ScopedUnreadCount";
import { ScopedVoiceChannelItem } from "./ScopedVoiceChannelItem";
import { channelRowSign } from "./channelGlyphModel";
import { isChannelListEmptySpace, scopedChannelMenuEntries } from "./scopedChannelMenu";
import { scopedChannelDragOrder } from "./scopedChannelOrder";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import {
  groupScopedChannels,
  scopedGroupUnreadCount,
  scopedListPhase,
  type ScopedChannelGroup,
} from "./scopedSpaceViewModel";
import { useScopedChannelManagement } from "./useScopedChannelManagement";
import { useScopedSidebarVoice } from "./useScopedSidebarVoice";
import { openWorkspaceLabel, openWorkspaceSource } from "../workspaces/openWorkspaceSource";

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
  /** Device keys that share their screen in each voice channel (T13), by channel id. */
  live: Readonly<Record<string, ReadonlySet<string>>>;
  /** Watches `participant`'s stream in `channelId`, joining first; `openStage` shows the stage. */
  onWatch(channelId: string, participant: ScopedVoiceParticipant, openStage: () => void): void;
}

const NOBODY: readonly ScopedVoiceParticipant[] = [];
const NOBODY_SPEAKING: ReadonlySet<string> = new Set();
const NOBODY_LIVE: ReadonlySet<string> = new Set();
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

/**
 * What the list offers an account that manages channels (test round 1, T29b
 * and T29c): a channel's settings, a new channel (in a category, or in none)
 * and a new category. `null` for an account that holds no `manage_channels`,
 * which then sees the list as anyone reads it: no drag, no menus, no "+".
 */
export interface ScopedChannelListActions {
  openSettings(channelId: string): void;
  /** Opens Create channel, with `categoryId` chosen when given. */
  createChannel(categoryId: string | null): void;
  createCategory(): void;
}

export interface ScopedChannelSidebarProps {
  accountId: string;
  spaceId: string;
  entry: ScopedQueryEntry | null;
  activeChannelId: string | null;
  /** The channel whose settings panel is open, if any. */
  channelSettingsChannelId: string | null;
  /** What the reader can do from the list; `null` while the reader may not manage channels. */
  actions: ScopedChannelListActions | null;
  /** Opens a voice channel's stage (its route, D9). */
  onOpenStage(channelId: string): void;
}

/**
 * What a channel row asks of the list when the reader manages channels: its
 * settings, its Edit form and its deletion, whose forms and confirmation the
 * list owns once (`useScopedChannelManagement`).
 */
interface RowManage {
  openSettings(channelId: string): void;
  edit(channel: ScopedChannelSummary): void;
  remove(channel: ScopedChannelSummary): void;
}

/**
 * The Space's channel list in the nav column (design-system 10.2):
 * categories as disclosures (uncategorised first, open by default, the
 * reader's choice kept for the session), text channels as navigation rows
 * (the channel's own icon, else hash, lock or megaphone, the name, the unread
 * circle capped at "100+", `aria-current` on the open one, `data-private` and
 * `data-read-only`), voice channels as P5's rows with their participants. A
 * folded category shows the unread messages it hides in a circle of its own
 * (test round 1, T40).
 *
 * An account that holds `manage_channels` (test round 1, T29b and T29c: the
 * owner, every Admin, and any role that grants it) reorders a row by dragging
 * the row itself -- nothing appears on hover, focus or selection (owner
 * decisions 2026-09-28); on a touch screen a long press starts the drag, and
 * lifting a finger that did not drag opens the menu -- with
 * Alt+ArrowUp/ArrowDown and the row's context menu as the same moves'
 * accessible path (`ScopedChannelMoveControls.tsx`); a failed move is a toast
 * and the row's position is unchanged. That menu also edits the channel and
 * deletes it (`useScopedChannelManagement`). Each category header carries a
 * "+" that creates a channel in it, and a right click on the list's empty
 * space creates a channel or a category.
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
  entry,
  activeChannelId,
  channelSettingsChannelId,
  actions,
  onOpenStage,
}: ScopedChannelSidebarProps) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const manageText = messages.spaceManage;
  const Decor = useDecor("ChannelListDecor");
  const [, setVersion] = useState(0);
  const data = entry?.kind === "channels" ? entry : null;
  const channels = useMemo(() => data?.channels ?? [], [data]);
  const categories = useMemo(() => data?.categories ?? [], [data]);
  const phase = scopedListPhase(entry, channels.length);
  const groups = useMemo(() => groupScopedChannels(channels, categories), [categories, channels]);
  const voice = useScopedSidebarVoice(accountId, spaceId, channels);
  const skeletons = useDelayed(phase === "loading", SKELETON_DELAY_MS);
  const management = useScopedChannelManagement({
    accountId,
    spaceId,
    channels,
    channelsSettled: phase === "ready" || phase === "empty",
    activeChannelId,
  });
  const manage = useMemo<RowManage | null>(
    () =>
      actions === null
        ? null
        : { openSettings: actions.openSettings, edit: management.edit, remove: management.remove },
    [actions, management.edit, management.remove],
  );

  // A right click on the list's empty space (not on a row) creates a channel or a category.
  const [listMenu, setListMenu] = useState<ContextMenuPosition | null>(null);
  const listEntries = useMemo<HubMenuEntry[]>(
    () =>
      actions === null
        ? []
        : [
            {
              id: "create-channel",
              label: text.createChannel,
              icon: <Plus aria-hidden="true" />,
              onSelect: () => actions.createChannel(null),
            },
            {
              id: "create-category",
              label: text.createCategory,
              icon: <FolderPlus aria-hidden="true" />,
              onSelect: actions.createCategory,
            },
          ],
    [actions, text.createCategory, text.createChannel],
  );
  // The permission taken while the menu is open closes it.
  useEffect(() => {
    if (actions === null) setListMenu(null);
  }, [actions]);

  return (
    <div
      data-scope="channel-list"
      data-part="root"
      data-phase={phase}
      onContextMenu={(event: MouseEvent<HTMLDivElement>) => {
        if (actions === null) return;
        const target = event.target instanceof Element ? event.target : null;
        if (!isChannelListEmptySpace(target, event.currentTarget)) return;
        event.preventDefault();
        setListMenu({ x: event.clientX, y: event.clientY });
      }} className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-root"
    >
      <div data-scope="channel-list" data-part="decor" aria-hidden="true" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-decor">
        <Decor accent={SPACE_ACCENT} />
      </div>

      {phase === "loading" && skeletons && (
        <HubSkeletonGroup label={text.sidebarLoading}>
          <span data-scope="channel-list" data-part="skeleton" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-skeleton">
            {Array.from({ length: SKELETON_ROWS }, (_, index) => (
              <span key={index} data-scope="channel-list" data-part="skeleton-row" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-skeleton-row">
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

      {/* No channels: the stage beside it shows the designed empty state and its Create button
          (ScopedSpacesEmpty), so the list says it once, quietly, instead of a second copy of the
          same art, sentence and button (THEME2). */}
      {phase === "empty" && (
        <p data-scope="channel-list" data-part="empty" data-type="caption" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-empty">
          {text.noChannelsTitle}
        </p>
      )}

      {phase === "ready" &&
        groups.map((group, index) => {
          const key = categoryKey(spaceId, group.category);
          const open = !closedCategories.has(key);
          const name = group.category?.name ?? text.uncategorisedChannels;
          const hiddenUnread = open ? 0 : scopedGroupUnreadCount(group.channels, activeChannelId);
          return (
            <section
              key={key}
              data-scope="channel-list"
              data-part="category"
              data-uncategorised={group.category === null ? "" : undefined} className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-category"
            >
              <HubDisclosure
                open={open}
                onOpenChange={(next) => {
                  setCategoryClosed(key, !next);
                  setVersion((value) => value + 1);
                }}
                trigger={
                  <span data-scope="channel-list" data-part="category-label" data-type="section-label" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-category-label">
                    <span data-scope="channel-list" data-part="category-name" data-user-text="" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-category-name">
                      {name}
                    </span>
                    {hiddenUnread > 0 && (
                      <span data-scope="channel-list" data-part="category-unread" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-category-unread">
                        <ScopedUnreadCount count={hiddenUnread} describe={manageText.unreadInCategory} />
                      </span>
                    )}
                  </span>
                }
              >
                <ChannelCategoryRows
                  accountId={accountId}
                  spaceId={spaceId}
                  manage={manage}
                  group={group}
                  categories={categories}
                  groups={groups}
                  activeChannelId={activeChannelId}
                  channelSettingsChannelId={channelSettingsChannelId}
                  onOpenStage={onOpenStage}
                  voice={voice}
                />
              </HubDisclosure>
              {actions !== null && (
                <span data-scope="channel-list" data-part="category-tool" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-category-tool">
                  <HubIconButton
                    label={manageText.createChannelIn(name)}
                    size="xs"
                    icon={<Plus aria-hidden="true" />}
                    onClick={() => actions.createChannel(group.category?.categoryId ?? null)}
                  />
                </span>
              )}
            </section>
          );
        })}

      {listMenu !== null && listEntries.length > 0 && (
        <HubContextMenuLayer
          label={manageText.channelListActions}
          items={listEntries}
          position={listMenu}
          onClose={() => setListMenu(null)}
        />
      )}
      {management.dialog}
    </div>
  );
}

/**
 * One category's rows, drag-and-drop reordering owned here (design-system
 * 10.2, owner decision 2026-09-28): the account that manages channels sees
 * `Reorder.Group` around plain rows, its `values` a *display* order this
 * component alone holds while a drag is live, seeded from and normally
 * equal to the category's real, authoritative order (`group.channels`).
 * Dragging one row updates only that local order (Motion's own live FLIP:
 * the other rows animate to make room, respecting reduced motion through
 * the app-wide `MotionConfig` every row's `layout` prop already answers
 * to); nothing is written until the drag ends, and then only if the row's
 * final index actually differs from where it started
 * (`ScopedChannelMoves.moveToIndex`, `TextRow`/`VoiceRow`'s own
 * `onDragEnd`). The display order is dropped back to `null` (reverting to
 * the real order) once that settles, whether it succeeded or not -- a
 * failed move's row has nothing to revert visually, since the real order
 * never changed. A reader who may not manage channels gets the original
 * static list: no drag machinery, no behaviour change.
 */
function ChannelCategoryRows({
  accountId,
  spaceId,
  manage,
  group,
  categories,
  groups,
  activeChannelId,
  channelSettingsChannelId,
  onOpenStage,
  voice,
}: {
  accountId: string;
  spaceId: string;
  manage: RowManage | null;
  group: ScopedChannelGroup;
  categories: readonly ScopedCategorySummary[];
  groups: readonly ScopedChannelGroup[];
  activeChannelId: string | null;
  channelSettingsChannelId: string | null;
  onOpenStage(channelId: string): void;
  voice: ScopedSidebarVoice;
}) {
  const realOrder = useMemo(() => group.channels.map((channel) => channel.channelId), [group.channels]);
  const [dragOrder, setDragOrder] = useState<string[] | null>(null);
  const displayOrder = useMemo(() => scopedChannelDragOrder(realOrder, dragOrder), [realOrder, dragOrder]);
  const byId = useMemo(
    () => new Map(group.channels.map((channel) => [channel.channelId, channel])),
    [group.channels],
  );
  // Stable, so the memoised rows keep bailing out while the voice rows' speaking state moves.
  const settleDrag = useCallback(() => setDragOrder(null), []);

  const rows = displayOrder.map((channelId, visualIndex) => {
    const channel = byId.get(channelId);
    if (channel === undefined) return null;
    return channel.channelType === "voice" ? (
      <VoiceRow
        key={channelId}
        accountId={accountId}
        spaceId={spaceId}
        channel={channel}
        active={activeChannelId === channelId}
        manage={manage}
        categories={categories}
        groups={groups}
        voice={voice}
        onOpenStage={onOpenStage}
        visualIndex={visualIndex}
        onDragSettled={settleDrag}
      />
    ) : (
      <TextRow
        key={channelId}
        accountId={accountId}
        spaceId={spaceId}
        channel={channel}
        active={activeChannelId === channelId}
        manage={manage}
        categories={categories}
        groups={groups}
        settingsOpen={channelSettingsChannelId === channelId}
        visualIndex={visualIndex}
        onDragSettled={settleDrag}
      />
    );
  });

  return manage !== null ? (
    <Reorder.Group
      as="ul"
      axis="y"
      data-scope="channel-list"
      data-part="rows"
      values={displayOrder}
      onReorder={setDragOrder} className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-rows"
    >
      {rows}
    </Reorder.Group>
  ) : (
    <ul data-scope="channel-list" data-part="rows" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-rows">
      {rows}
    </ul>
  );
}

interface RowBase {
  accountId: string;
  spaceId: string;
  channel: ScopedChannelSummary;
  active: boolean;
  /** What the row asks of the list; `null` while the reader may not manage channels. */
  manage: RowManage | null;
  categories: readonly ScopedCategorySummary[];
  groups: readonly ScopedChannelGroup[];
  /** This row's index in the list as currently displayed (the live drag preview while dragging). */
  visualIndex: number;
  /** Clears the list's local drag-preview order once this row's move has settled, win or lose. */
  onDragSettled(): void;
}

type MenuState = { position: ContextMenuPosition; anchor: HTMLElement | null } | null;

/**
 * The row's actions menu for an account that manages channels
 * (`scopedChannelMenuEntries`), else none. Text and voice rows share it, so
 * their menus agree.
 */
function useRowMenuEntries(
  manage: RowManage | null,
  channel: ScopedChannelSummary,
  moves: ScopedChannelMoves,
  accountId: string,
  spaceId: string,
): HubMenuEntry[] {
  const { locale, messages } = useI18n();
  const navigate = useNavigate();
  const text = messages.scopedSpaces;
  const copy = messages.spaceManage;
  return useMemo(
    () => {
      const management = manage === null ? [] : scopedChannelMenuEntries({
            labels: { edit: copy.editChannel, settings: text.channelSettings, remove: copy.deleteChannel },
            edit: () => manage.edit(channel),
            openSettings: () => manage.openSettings(channel.channelId),
            remove: () => manage.remove(channel),
            moves: moves.menuEntries,
          });
      if (isMobileRuntime()) return management;
      const workspace: HubMenuEntry = { id: "open-workspace", label: openWorkspaceLabel(locale), icon: <LayoutGrid size={16} aria-hidden="true" />,
        onSelect: () => { openWorkspaceSource({ accountId, source: { kind: channel.channelType === "voice" ? "voice" : "channel", spaceId, channelId: channel.channelId }, title: channel.name, locale, navigate }); } };
      return [workspace, ...(management.length ? [{ kind: "separator" as const, id: "workspace-management-separator" }, ...management] : [])];
    },
    [accountId, channel, copy, locale, manage, moves.menuEntries, navigate, spaceId, text],
  );
}

/**
 * A text channel's row, memoised: its props are the list's stable data and
 * callbacks, so the voice rows' speaking updates never re-render it.
 */
const TextRow = memo(function TextRow({
  accountId,
  spaceId,
  channel,
  active,
  manage,
  categories,
  groups,
  visualIndex,
  onDragSettled,
  settingsOpen,
}: RowBase & {
  accountId: string;
  settingsOpen: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const { effective } = useAppearance();
  const moves = useScopedChannelMoves(spaceId, channel, categories, groups);
  const dragControls = useDragControls();
  const dragged = useRef(false);
  const hold = useMemo<RowHold>(() => ({ dragged: () => dragged.current }), []);
  const [dragging, setDragging] = useState(false);
  const [menu, setMenu] = useState<MenuState>(null);
  const readOnly = channel.mode === "read_only";
  // A channel the owner gave an icon shows it where the "#" is (test round 1, T19), unless the
  // library does not have it, when the row is drawn as any other. Horizon keeps the "#" on a
  // private channel and puts its lock at the row's end; so does a row with an icon of its own.
  const custom = useGameIconStatus(channel.icon) !== "unknown";
  const { glyph, trailingLock } = channelRowSign(
    { isPrivate: channel.isPrivate, readOnly },
    { ownIcon: custom, lockAtEnd: effective.experience === "horizon" },
  );
  const TypeIcon = useDecor("ChannelTypeIcon");
  const Icon = glyph === "lock" ? Lock : glyph === "megaphone" ? Megaphone : Hash;
  // The open channel is being read: its count is not shown, and the view marks it read.
  const unread = !active && channel.unreadCount > 0;
  const entries = useRowMenuEntries(manage, channel, moves, accountId, spaceId);
  // The permission taken while the menu is open closes it.
  useEffect(() => {
    if (entries.length === 0) setMenu(null);
  }, [entries.length]);

  function endDrag() {
    setDragging(false);
    if (visualIndex === moves.ownIndex) {
      onDragSettled();
      return;
    }
    void moves.moveToIndex(visualIndex).finally(onDragSettled);
  }

  const content = (
    <>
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
          // A long press on a touch screen drags the row, or opens this menu once the finger
          // lifts (`startRowDrag`); the browser's own long-press menu event comes too early.
          if (isTouchContextMenu(event)) return;
          setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
        }}
        onKeyDown={(event: KeyboardEvent<HTMLAnchorElement>) => {
          if (entries.length === 0) return;
          if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
          event.preventDefault();
          const rect = event.currentTarget.getBoundingClientRect();
          setMenu({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
        }} className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-link"
      >
        <span data-scope="channel-row" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-icon">
          <GameIconWithFallback id={channel.icon} size={16} fallback={
            <TypeIcon kind={glyph === "lock" ? "private" : readOnly ? "announcement" : "text"}>
              <Icon size={16} />
            </TypeIcon>
          } />
        </span>
        <span
          data-scope="channel-row"
          data-part="name"
          data-type="nav-item"
          data-truncate=""
          data-user-text="" className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-name"
        >
          {channel.name}
        </span>
        {channel.isPrivate && <HubVisuallyHidden>{text.privateChannel}</HubVisuallyHidden>}
        {readOnly && <HubVisuallyHidden>{text.readOnlyLabel}</HubVisuallyHidden>}
        <span data-scope="channel-row" data-part="end" className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-end">
          {trailingLock && (
            <span data-scope="channel-row" data-part="lock" aria-hidden="true" className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-lock">
              <Lock size={14} />
            </span>
          )}
          {unread && <ScopedUnreadCount count={channel.unreadCount} describe={text.unreadCount} />}
        </span>
      </NavLink>
      {/* Pixel's concept puts the channel's gear on the open row; the other skins leave it out. */}
      {!isMobileRuntime() && active && manage !== null && (
        <span data-scope="channel-row" data-part="tool" className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-tool">
          <HubIconButton
            label={text.channelSettings}
            size="xs"
            pressed={settingsOpen}
            icon={<Settings aria-hidden="true" />}
            onClick={() => manage.openSettings(channel.channelId)}
          />
        </span>
      )}
      {menu !== null && entries.length > 0 && (
        <HubContextMenuLayer
          label={text.channelActions(channel.name)}
          items={entries}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );

  return manage !== null ? (
    <Reorder.Item
      as="li"
      value={channel.channelId}
      layout="position"
      dragListener={false}
      dragControls={dragControls}
      onPointerDown={(event) => {
        dragged.current = false;
        startRowDrag(event, dragControls, hold);
      }}
      onDragStart={() => {
        dragged.current = true;
        setDragging(true);
      }}
      onDragEnd={endDrag}
      onKeyDown={(event) => handleChannelMoveKeyDown(event, moves)}
      data-scope="channel-row"
      data-part="root"
      data-kind="text"
      data-space-id={spaceId}
      data-channel-id={channel.channelId}
      data-active={active ? "" : undefined}
      data-unread={unread ? "" : undefined}
      data-private={channel.isPrivate ? "" : undefined}
      data-read-only={readOnly ? "" : undefined}
      data-custom-icon={custom ? "" : undefined}
      data-dragging={dragging ? "" : undefined} className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-root"
    >
      {content}
    </Reorder.Item>
  ) : (
    <li
      data-scope="channel-row"
      data-part="root"
      data-kind="text"
      data-space-id={spaceId}
      data-channel-id={channel.channelId}
      data-active={active ? "" : undefined}
      data-unread={unread ? "" : undefined}
      data-private={channel.isPrivate ? "" : undefined}
      data-read-only={readOnly ? "" : undefined}
      data-custom-icon={custom ? "" : undefined} className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-root"
    >
      {content}
    </li>
  );
});

function VoiceRow({
  accountId,
  spaceId,
  channel,
  active,
  manage,
  categories,
  groups,
  visualIndex,
  onDragSettled,
  voice,
  onOpenStage,
}: RowBase & {
  voice: ScopedSidebarVoice;
  onOpenStage(channelId: string): void;
}) {
  const moves = useScopedChannelMoves(spaceId, channel, categories, groups);
  const dragControls = useDragControls();
  const dragged = useRef(false);
  const hold = useMemo<RowHold>(() => ({ dragged: () => dragged.current }), []);
  const [dragging, setDragging] = useState(false);
  const connected = voice.connectedChannelId === channel.channelId;
  const entries = useRowMenuEntries(manage, channel, moves, accountId, spaceId);

  function endDrag() {
    setDragging(false);
    if (visualIndex === moves.ownIndex) {
      onDragSettled();
      return;
    }
    void moves.moveToIndex(visualIndex).finally(onDragSettled);
  }

  const content = (
    <>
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
        live={voice.live[channel.channelId] ?? NOBODY_LIVE}
        onWatch={(participant) =>
          voice.onWatch(channel.channelId, participant, () => onOpenStage(channel.channelId))
        }
        spaceId={spaceId}
        active={active}
        unreadCount={active ? 0 : channel.unreadCount}
        menuEntries={entries}
      />
    </>
  );

  return manage !== null ? (
    <Reorder.Item
      as="li"
      value={channel.channelId}
      layout="position"
      dragListener={false}
      dragControls={dragControls}
      onPointerDown={(event) => {
        dragged.current = false;
        startRowDrag(event, dragControls, hold);
      }}
      onDragStart={() => {
        dragged.current = true;
        setDragging(true);
      }}
      onDragEnd={endDrag}
      onKeyDown={(event) => handleChannelMoveKeyDown(event, moves)}
      data-scope="channel-row"
      data-part="root"
      data-kind="voice"
      data-space-id={spaceId}
      data-channel-id={channel.channelId}
      data-active={active ? "" : undefined}
      data-connected={connected ? "" : undefined}
      data-dragging={dragging ? "" : undefined} className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-root"
    >
      {content}
    </Reorder.Item>
  ) : (
    <li
      data-scope="channel-row"
      data-part="root"
      data-kind="voice"
      data-space-id={spaceId}
      data-channel-id={channel.channelId}
      data-active={active ? "" : undefined}
      data-connected={connected ? "" : undefined} className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-root"
    >
      {content}
    </li>
  );
}
