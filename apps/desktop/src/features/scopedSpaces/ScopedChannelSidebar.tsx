import { Blocks, FolderPlus, Hash, LayoutGrid, Lock, Megaphone, MessagesSquare, Plus, RotateCcw, Settings } from "lucide-react";
import {
  createContext,
  Fragment,
  memo,
  useContext,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type AnchorHTMLAttributes,
  type ComponentProps,
  type DragEvent,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import { NavLink, useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useDecor } from "../../shared/theme/decorSlots";
import { getThemePack } from "../../shared/theme/packRegistry";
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
  type ScopedChannelMoves,
} from "./ScopedChannelMoveControls";
import { SKELETON_DELAY_MS, useDelayed } from "./ScopedChannelView";
import { ScopedUnreadCount } from "./ScopedUnreadCount";
import { SidebarThreadRows } from "./threads/ScopedSidebarThreads";
import { ScopedVoiceChannelItem } from "./ScopedVoiceChannelItem";
import { channelRowSign } from "./channelGlyphModel";
import {
  isChannelListEmptySpace,
  scopedCategoryMenuEntries,
  scopedChannelMenuEntries,
} from "./scopedChannelMenu";
import { scopedChannelMaySyncToCategory } from "./scopedChannelPermissionsModel";
import { fetchScopedChannelPermissions } from "./scopedChannelPermissionsQuery";
import type { ScopedChannelDropTarget } from "./scopedChannelOrder";
import { createRowLongPress, swallowNextClick } from "./scopedRowLongPress";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedChannelPermissionsKey } from "./scopedSpaceQueryRuntime";
import {
  scopedSpaceQueryStore,
  useScopedSpaceQuery,
  type ScopedQueryEntry,
} from "./scopedSpaceQueryStore";
import {
  groupScopedChannels,
  scopedGroupUnreadCount,
  scopedListPhase,
  type ScopedChannelGroup,
} from "./scopedSpaceViewModel";
import {
  useScopedCategoryManagement,
  type ScopedCategoryManagement,
} from "./useScopedCategoryManagement";
import { useScopedChannelManagement } from "./useScopedChannelManagement";
import { useScopedChannelPermissionChanges } from "./useScopedSyncChannelPermissions";
import { useScopedSidebarVoice } from "./useScopedSidebarVoice";
import { openWorkspaceLabel, openWorkspaceSource } from "../workspaces/openWorkspaceSource";
import { channelMuteEntries } from "../../app/notifications/muteMenu";
import { useNotificationPreferences } from "../../app/notifications/notificationPreferences";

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

/**
 * Where the list is a window's own room tree (a Space window on the Canvas), a text row picks
 * its room there instead of opening the Space's channel route; without a provider rows navigate.
 */
export const ScopedChannelSelectContext = createContext<((channel: ScopedChannelSummary) => void) | null>(null);

/** A text row's link where the row picks a room (`ScopedChannelSelectContext`): its own `aria-current`. */
function SelectLink({ to, state: _state, children, ...rest }: ComponentProps<typeof NavLink>) {
  return <a href={typeof to === "string" ? to : undefined} {...(rest as AnchorHTMLAttributes<HTMLAnchorElement>)}>{children as ReactNode}</a>;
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
  /** The reader also holds `manage_roles`: a category's Permissions and a channel's Sync with category. */
  canManageRoles: boolean;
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
  canManageRoles: boolean;
  openSettings(channelId: string): void;
  edit(channel: ScopedChannelSummary): void;
  remove(channel: ScopedChannelSummary): void;
}

/** The list's drag of one row, which the row starts from its own press. */
interface ListDrag {
  press(
    event: PointerEvent<HTMLElement>,
    channel: ScopedChannelSummary,
    moves: ScopedChannelMoves,
  ): void;
}

/** The row being dragged and where it would land: a category, and its drop line's top in it. */
interface DragView {
  channelId: string;
  target: { categoryId: string | null; lineTop: number | null } | null;
}

/** Whether dropping `channel` on `target` would leave it where it is. */
function staysPut(
  target: ScopedChannelDropTarget | null,
  channel: ScopedChannelSummary,
  moves: ScopedChannelMoves,
): boolean {
  return (
    target === null ||
    (target.categoryId === channel.categoryId && target.index === moves.ownIndex)
  );
}

/** The category section `categoryId` names in `list` (the uncategorised one for `null`). */
function categorySection(list: HTMLElement, categoryId: string | null): HTMLElement | null {
  const sections = list.querySelectorAll<HTMLElement>(
    '[data-scope="channel-list"][data-part="category"]',
  );
  return (
    Array.from(sections).find((section) => (section.dataset.categoryId ?? null) === categoryId) ??
    null
  );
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
 * owner, every Admin, and any role that grants it) moves a row by dragging
 * the row itself, within its category or into another (0.0.1 test #25) --
 * nothing appears on hover, focus or selection (owner decisions 2026-09-28);
 * while it drags, the target category lights up and a line marks where the
 * row lands; on a touch screen a long press starts the drag, and lifting a
 * finger that did not drag opens the menu -- with Alt+ArrowUp/ArrowDown and
 * the row's context menu as the same moves' accessible path
 * (`ScopedChannelMoveControls.tsx`); a failed move is a toast and the row's
 * position is unchanged. That menu also edits the channel and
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
// A panel change in SpaceScene leaves the channel list alone. Voice, thread and
// permission subscriptions still update independently of these stable props.
export const ScopedChannelSidebar = memo(function ScopedChannelSidebar({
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
  // An empty category is drawn for a reader who manages channels (#38), who creates and drops
  // channels there; nobody else sees one.
  const groups = useMemo(
    () => groupScopedChannels(channels, categories, actions !== null),
    [actions, categories, channels],
  );
  const voice = useScopedSidebarVoice(accountId, spaceId, channels);
  const skeletons = useDelayed(phase === "loading", SKELETON_DELAY_MS);
  const management = useScopedChannelManagement({
    accountId,
    spaceId,
    channels,
    channelsSettled: phase === "ready" || phase === "empty",
    activeChannelId,
  });
  const categoryManagement = useScopedCategoryManagement({ accountId, spaceId, categories });
  const manage = useMemo<RowManage | null>(
    () =>
      actions === null
        ? null
        : {
            canManageRoles: actions.canManageRoles,
            openSettings: actions.openSettings,
            edit: management.edit,
            remove: management.remove,
          },
    [actions, management.edit, management.remove],
  );

  const rootRef = useRef<HTMLDivElement>(null);
  const dragStop = useRef<(() => void) | null>(null);
  const [drag, setDrag] = useState<DragView | null>(null);
  useEffect(() => () => { dragStop.current?.(); dragStop.current = null; }, []);
  const listDrag = useMemo<ListDrag | null>(
    () =>
      manage === null
        ? null
        : {
            press(event, channel, moves) {
              const list = rootRef.current;
              if (list === null) return;
              dragStop.current?.();
              dragStop.current = startRowDrag(event, list, channel.channelId, {
                started: () => setDrag({ channelId: channel.channelId, target: null }),
                over: (target) => {
                  let next: DragView["target"] = null;
                  const section = target === null ? null : categorySection(list, target.categoryId);
                  if (target !== null && section !== null && !staysPut(target, channel, moves)) {
                    const top = section.getBoundingClientRect().top;
                    next = {
                      categoryId: target.categoryId,
                      lineTop: target.lineY === null ? null : Math.round(target.lineY - top),
                    };
                  }
                  setDrag((current) =>
                    current === null ||
                    (current.target?.categoryId === next?.categoryId &&
                      current.target?.lineTop === next?.lineTop)
                      ? current
                      : { ...current, target: next },
                  );
                },
                dropped: (target) => {
                  if (target === null || staysPut(target, channel, moves)) return;
                  void moves.moveTo(target.categoryId, target.index);
                },
                ended: () => setDrag(null),
              });
            },
          },
    [manage],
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
      ref={rootRef}
      data-scope="channel-list"
      data-part="root"
      data-phase={phase}
      data-dragging={drag !== null ? "" : undefined}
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
      {phase === "empty" && groups.length === 0 && (
        <p data-scope="channel-list" data-part="empty" data-type="caption" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-empty">
          {text.noChannelsTitle}
        </p>
      )}

      {(phase === "ready" || (phase === "empty" && groups.length > 0)) &&
        groups.map((group) => (
          <CategorySection
            key={categoryKey(spaceId, group.category)}
            accountId={accountId}
            spaceId={spaceId}
            group={group}
            groups={groups}
            categories={categories}
            actions={actions}
            categoryManagement={categoryManagement}
            manage={manage}
            drag={listDrag}
            dragView={drag}
            activeChannelId={activeChannelId}
            channelSettingsChannelId={channelSettingsChannelId}
            onOpenStage={onOpenStage}
            voice={voice}
            onToggled={() => setVersion((value) => value + 1)}
          />
        ))}

      {listMenu !== null && listEntries.length > 0 && (
        <HubContextMenuLayer
          label={manageText.channelListActions}
          items={listEntries}
          position={listMenu}
          onClose={() => setListMenu(null)}
        />
      )}
      {management.dialog}
      {categoryManagement.dialog}
    </div>
  );
});

/**
 * One category of the list: its header (a disclosure, the "+" that creates a channel in it) and its
 * rows. For a reader who manages channels the header has a menu (0.0.1 test #38): a right click, the
 * context-menu key, or a long press on a touch screen opens Rename, Create channel here, Collapse
 * or Expand, Permissions and Delete. The uncategorised group has no header menu.
 */
function CategorySection({
  accountId,
  spaceId,
  group,
  groups,
  categories,
  actions,
  categoryManagement,
  manage,
  drag,
  dragView,
  activeChannelId,
  channelSettingsChannelId,
  onOpenStage,
  voice,
  onToggled,
}: {
  accountId: string;
  spaceId: string;
  group: ScopedChannelGroup;
  groups: readonly ScopedChannelGroup[];
  categories: readonly ScopedCategorySummary[];
  actions: ScopedChannelListActions | null;
  categoryManagement: ScopedCategoryManagement;
  manage: RowManage | null;
  drag: ListDrag | null;
  dragView: DragView | null;
  activeChannelId: string | null;
  channelSettingsChannelId: string | null;
  onOpenStage(channelId: string): void;
  voice: ScopedSidebarVoice;
  onToggled(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const manageText = messages.spaceManage;
  const key = categoryKey(spaceId, group.category);
  const open = !closedCategories.has(key);
  const category = group.category;
  const name = category?.name ?? text.uncategorisedChannels;
  const hiddenUnread = open ? 0 : scopedGroupUnreadCount(group.channels, activeChannelId);
  const dropTarget = dragView?.target ?? null;
  const dropHere = dropTarget !== null && dropTarget.categoryId === (category?.categoryId ?? null);
  const setOpen = useCallback(
    (next: boolean) => {
      setCategoryClosed(key, !next);
      onToggled();
    },
    [key, onToggled],
  );

  const [menu, setMenu] = useState<MenuState>(null);
  const entries = useMemo<HubMenuEntry[]>(
    () =>
      actions === null || category === null
        ? []
        : scopedCategoryMenuEntries({
            labels: {
              rename: manageText.renameCategory,
              createHere: manageText.createChannelHere,
              collapse: manageText.collapseCategory,
              expand: manageText.expandCategory,
              permissions: manageText.categoryPermissions,
              remove: manageText.deleteCategory,
            },
            open,
            canManageRoles: actions.canManageRoles,
            rename: () => categoryManagement.rename(category),
            createHere: () => actions.createChannel(category.categoryId),
            toggle: () => setOpen(!open),
            openPermissions: () => categoryManagement.permissions(category),
            remove: () => categoryManagement.remove(category),
          }),
    [actions, category, categoryManagement, manageText, open, setOpen],
  );
  // The permission taken while the menu is open closes it.
  useEffect(() => {
    if (entries.length === 0) setMenu(null);
  }, [entries.length]);

  // Whether an event came from this category's own header (its toggle or its "+"), not a row.
  const inHeader = (target: EventTarget | null, section: HTMLElement): boolean =>
    target instanceof Element &&
    target.closest(
      '[data-scope="disclosure"][data-part="trigger"], [data-scope="channel-list"][data-part="category-tool"]',
    ) !== null &&
    target.closest('[data-scope="channel-list"][data-part="category"]') === section;

  // A long press on a touch screen opens the same menu as a right click.
  const press = useRef<ReturnType<typeof createRowLongPress> | null>(null);
  const pressPoint = useRef({ x: 0, y: 0 });
  useEffect(() => () => press.current?.end(), []);
  const onPointerDown = (event: PointerEvent<HTMLElement>) => {
    if (entries.length === 0 || event.pointerType !== "touch") return;
    if (!inHeader(event.target, event.currentTarget)) return;
    pressPoint.current = { x: event.clientX, y: event.clientY };
    press.current?.end();
    press.current = createRowLongPress(() => {
      swallowNextClick(window);
      navigator.vibrate?.(12);
      setMenu({ position: pressPoint.current, anchor: null });
    });
    press.current.down(pressPoint.current);
  };
  const onPointerMove = (event: PointerEvent<HTMLElement>) =>
    press.current?.move({ x: event.clientX, y: event.clientY });
  const onPointerEnd = () => press.current?.end();

  return (
    <section
      data-scope="channel-list"
      data-part="category"
      data-category-id={category?.categoryId}
      data-uncategorised={category === null ? "" : undefined}
      data-drop-target={dropHere ? "" : undefined}
      onContextMenu={(event: MouseEvent<HTMLElement>) => {
        if (entries.length === 0 || !inHeader(event.target, event.currentTarget)) return;
        event.preventDefault();
        setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
      }}
      onKeyDown={(event: KeyboardEvent<HTMLElement>) => {
        if (entries.length === 0 || !inHeader(event.target, event.currentTarget)) return;
        if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
        event.preventDefault();
        const anchor = event.target as HTMLElement;
        const rect = anchor.getBoundingClientRect();
        setMenu({ position: { x: rect.left, y: rect.bottom }, anchor });
      }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerEnd}
      onPointerCancel={onPointerEnd}
      className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-category"
    >
      <HubDisclosure
        open={open}
        onOpenChange={setOpen}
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
          drag={drag}
          draggingId={dragView?.channelId ?? null}
          group={group}
          categories={categories}
          groups={groups}
          activeChannelId={activeChannelId}
          channelSettingsChannelId={channelSettingsChannelId}
          onOpenStage={onOpenStage}
          voice={voice}
        />
      </HubDisclosure>
      {dropHere && dropTarget.lineTop !== null && (
        <span
          data-scope="channel-list"
          data-part="drop-line"
          aria-hidden="true"
          style={{ insetBlockStart: dropTarget.lineTop }}
          className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-drop-line"
        />
      )}
      {actions !== null && (
        <span data-scope="channel-list" data-part="category-tool" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-category-tool">
          <HubIconButton
            label={manageText.createChannelIn(name)}
            size="xs"
            icon={<Plus aria-hidden="true" />}
            onClick={() => actions.createChannel(category?.categoryId ?? null)}
          />
        </span>
      )}
      {menu !== null && entries.length > 0 && category !== null && (
        <HubContextMenuLayer
          label={manageText.categoryActions(category.name)}
          items={entries}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
    </section>
  );
}

/** One category's rows; a drag is the list's (`ListDrag`), which every row starts from its press. */
function ChannelCategoryRows({
  accountId,
  spaceId,
  manage,
  drag,
  draggingId,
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
  drag: ListDrag | null;
  draggingId: string | null;
  group: ScopedChannelGroup;
  categories: readonly ScopedCategorySummary[];
  groups: readonly ScopedChannelGroup[];
  activeChannelId: string | null;
  channelSettingsChannelId: string | null;
  onOpenStage(channelId: string): void;
  voice: ScopedSidebarVoice;
}) {
  return (
    <ul data-scope="channel-list" data-part="rows" className="hub-has-scope hub-scope-channel-list hub-has-part hub-part-rows">
      {group.channels.map((channel) =>
        channel.channelType === "voice" ? (
          <VoiceRow
            key={channel.channelId}
            accountId={accountId}
            spaceId={spaceId}
            channel={channel}
            active={activeChannelId === channel.channelId}
            manage={manage}
            drag={drag}
            dragging={draggingId === channel.channelId}
            categories={categories}
            groups={groups}
            voice={voice}
            onOpenStage={onOpenStage}
          />
        ) : (
          <Fragment key={channel.channelId}>
          <TextRow
            accountId={accountId}
            spaceId={spaceId}
            channel={channel}
            active={activeChannelId === channel.channelId}
            manage={manage}
            drag={drag}
            dragging={draggingId === channel.channelId}
            categories={categories}
            groups={groups}
            settingsOpen={channelSettingsChannelId === channel.channelId}
          />
          <SidebarThreadRows channelId={channel.channelId} />
          </Fragment>
        ),
      )}
    </ul>
  );
}

/** Keeps the browser's own drag of a row's link (or its text) from taking over the row's drag. */
function preventNativeDrag(event: DragEvent<HTMLElement>): void {
  event.preventDefault();
}

interface RowBase {
  accountId: string;
  spaceId: string;
  channel: ScopedChannelSummary;
  active: boolean;
  /** What the row asks of the list; `null` while the reader may not manage channels. */
  manage: RowManage | null;
  /** The list's drag; `null` while the reader may not manage channels. */
  drag: ListDrag | null;
  /** Whether this row is the one being dragged. */
  dragging: boolean;
  categories: readonly ScopedCategorySummary[];
  groups: readonly ScopedChannelGroup[];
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
  categories: readonly ScopedCategorySummary[],
  moves: ScopedChannelMoves,
  accountId: string,
  spaceId: string,
): { entries: HubMenuEntry[]; prepare(): void } {
  const { locale, messages } = useI18n();
  const navigate = useNavigate();
  const text = messages.scopedSpaces;
  const copy = messages.spaceManage;
  const preferences = useNotificationPreferences((state) => state.preferences);
  // "Sync with category" (#39) is offered for a channel in a category that keeps rules of its own,
  // to a reader who manages roles; whether it does is read when the menu is asked for.
  const categoryName =
    categories.find((category) => category.categoryId === channel.categoryId)?.name ?? null;
  const wantsSync = manage?.canManageRoles === true && categoryName !== null;
  const permissionsEntry = useScopedSpaceQuery(
    accountId,
    scopedChannelPermissionsKey(spaceId, channel.channelId),
  );
  const own = scopedChannelMaySyncToCategory(
    permissionsEntry?.kind === "channelPermissions" ? permissionsEntry.permissions : null,
  );
  const { sync: askSync } = useScopedChannelPermissionChanges(spaceId);
  const prepare = useCallback(() => {
    if (wantsSync) void fetchScopedChannelPermissions(scopedSpaceQueryStore, spaceId, channel.channelId);
  }, [channel.channelId, spaceId, wantsSync]);
  const entries = useMemo(
    () => {
      // A text channel can be muted for a while; the entry follows the mute through `preferences`.
      const mute = channel.channelType === "voice" ? [] : channelMuteEntries(spaceId, channel.channelId, {
        ...messages.notifications.mute,
        mute: messages.notifications.mute.muteChannel,
        unmute: messages.notifications.mute.unmuteChannel,
      }, preferences);
      const management = manage === null ? [] : scopedChannelMenuEntries({
            labels: { edit: copy.editChannel, settings: text.channelSettings, remove: copy.deleteChannel },
            edit: () => manage.edit(channel),
            openSettings: () => manage.openSettings(channel.channelId),
            remove: () => manage.remove(channel),
            sync:
              wantsSync && own && categoryName !== null
                ? {
                    label: text.syncWithCategory,
                    run: () => askSync(channel.channelId, channel.name, categoryName),
                  }
                : null,
            moves: moves.menuEntries,
          });
      const rows = mute.length ? [{ kind: "separator" as const, id: "mute-separator" }, ...mute] : [];
      if (isMobileRuntime()) return [...mute, ...(mute.length && management.length ? [{ kind: "separator" as const, id: "mute-management-separator" }] : []), ...management];
      const workspace: HubMenuEntry = { id: "open-workspace", label: openWorkspaceLabel(locale), icon: <LayoutGrid size={16} aria-hidden="true" />,
        onSelect: () => { openWorkspaceSource({ accountId, source: { kind: channel.channelType === "voice" ? "voice" : "channel", spaceId, channelId: channel.channelId }, title: channel.name, locale, navigate }); } };
      return [workspace, ...rows, ...(management.length ? [{ kind: "separator" as const, id: "workspace-management-separator" }, ...management] : [])];
    },
    [accountId, askSync, categoryName, channel, copy, locale, manage, messages.notifications.mute, moves.menuEntries, navigate, own, preferences, spaceId, text, wantsSync],
  );
  return { entries, prepare };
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
  drag,
  dragging,
  categories,
  groups,
  settingsOpen,
}: RowBase & {
  accountId: string;
  settingsOpen: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const { effective } = useAppearance();
  const moves = useScopedChannelMoves(spaceId, channel, categories, groups);
  const [menu, setMenu] = useState<MenuState>(null);
  const readOnly = channel.mode === "read_only";
  // A channel the owner gave an icon shows it where the "#" is (test round 1, T19), unless the
  // library does not have it, when the row is drawn as any other. Horizon keeps the "#" on a
  // private channel and puts its lock at the row's end; so does a row with an icon of its own.
  const custom = useGameIconStatus(channel.icon) !== "unknown";
  const { glyph, trailingLock } = channelRowSign(
    { isPrivate: channel.isPrivate, readOnly, app: channel.channelType === "app" },
    { ownIcon: custom, lockAtEnd: getThemePack(effective.experience).lockAtEnd === true },
  );
  const TypeIcon = useDecor("ChannelTypeIcon");
  const select = useContext(ScopedChannelSelectContext);
  // A row that picks its room marks the room shown, not the route (a NavLink would follow the route).
  const RowLink = select === null ? NavLink : SelectLink;
  const Icon = glyph === "app" ? Blocks : glyph === "lock" ? Lock : glyph === "megaphone" ? Megaphone : channel.channelType === "forum" ? MessagesSquare : Hash;
  // The open channel is being read: its count is not shown, and the view marks it read.
  const unread = !active && channel.unreadCount > 0;
  const { entries, prepare } = useRowMenuEntries(manage, channel, categories, moves, accountId, spaceId);
  // The permission taken while the menu is open closes it.
  useEffect(() => {
    if (entries.length === 0) setMenu(null);
  }, [entries.length]);

  const content = (
    <>
      <RowLink
        to={buildSpaceChannelRoute(spaceId, channel.channelId)}
        state={productLocationState(accountId)}
        aria-current={active ? "page" : undefined}
        aria-haspopup={entries.length > 0 ? "menu" : undefined}
        data-scope="channel-row"
        data-part="link"
        onClick={select === null ? undefined : (event: MouseEvent<HTMLAnchorElement>) => {
          event.preventDefault();
          select(channel);
        }}
        onContextMenu={(event: MouseEvent<HTMLAnchorElement>) => {
          if (entries.length === 0) return;
          event.preventDefault();
          // A long press on a touch screen drags the row, or opens this menu once the finger
          // lifts (`startRowDrag`); the browser's own long-press menu event comes too early.
          if (isTouchContextMenu(event)) return;
          prepare();
          setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
        }}
        onKeyDown={(event: KeyboardEvent<HTMLAnchorElement>) => {
          if (entries.length === 0) return;
          if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
          event.preventDefault();
          prepare();
          const rect = event.currentTarget.getBoundingClientRect();
          setMenu({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
        }} className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-link"
      >
        <span data-scope="channel-row" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-channel-row hub-has-part hub-part-icon">
          <GameIconWithFallback id={channel.icon} size={16} fallback={
            <TypeIcon kind={glyph === "app" ? "app" : glyph === "lock" ? "private" : readOnly ? "announcement" : "text"}>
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
      </RowLink>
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

  return drag !== null ? (
    <li
      onPointerDown={(event) => drag.press(event, channel, moves)}
      onDragStart={preventNativeDrag}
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
    </li>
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
  drag,
  dragging,
  categories,
  groups,
  voice,
  onOpenStage,
}: RowBase & {
  voice: ScopedSidebarVoice;
  onOpenStage(channelId: string): void;
}) {
  const moves = useScopedChannelMoves(spaceId, channel, categories, groups);
  const connected = voice.connectedChannelId === channel.channelId;
  const { entries, prepare } = useRowMenuEntries(manage, channel, categories, moves, accountId, spaceId);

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

  return drag !== null ? (
    <li
      onPointerDown={(event) => drag.press(event, channel, moves)}
      onDragStart={preventNativeDrag}
      onKeyDown={(event) => handleChannelMoveKeyDown(event, moves)}
      onContextMenuCapture={prepare}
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
    </li>
  ) : (
    <li
      onContextMenuCapture={prepare}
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
