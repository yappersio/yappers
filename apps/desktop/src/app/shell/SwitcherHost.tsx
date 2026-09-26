// The switcher's host (design-system 9.5, owner decision D12): builds the
// items from the Dock document, the Space list and what the stores know,
// and hands the active skin (`SpaceSwitcher` slot) everything it renders --
// items, roving focus and per-item bindings -- so skins only draw. It owns
// what the items do: Spaces travel with their portal (prepared on intent),
// people open their conversation with the peer portal and stay drag sources
// into Canvases, devices open the device inspector, groups open their
// popover, and `create` and `join` go to the Spaces route with an intent.
// Its context menu (and Shift+F10) pins, moves, groups and leaves, through
// the Dock document's existing actions and the moderation confirmation; a
// pointer drag reorders docked items with a preview in the drag layer. The
// items a skin cannot fit are listed by the "More" item's menu.

import { ArrowDown, ArrowUp, FolderInput, FolderMinus, FolderPlus, LogOut, Pin, PinOff } from "lucide-react";
import { useCallback, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent, type PointerEvent } from "react";
import { useLocation, useNavigate } from "react-router";
import { useStore } from "zustand";

import type { ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { createDockFolderAndMove } from "../../features/dock/dockCommitWorkflow";
import { leaveScopedSpaceAction } from "../../features/scopedSpaces/scopedModerationActions";
import { fetchScopedSpaceList } from "../../features/scopedSpaces/scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQueries } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { useScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { useDecor } from "../../shared/theme/decorSlots";
import { spaceCodes } from "../../shared/ui/art/spaceCode";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { getLayerRoots } from "../../shared/ui/overlay/useLayerRoot";
import { HubContextMenuLayer, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { promoteForGesture } from "../../shared/ui/motion/promote";
import { spaceArtStore } from "../../state/appearance/spaceArtStore";
import { nextDockFolderId } from "../../state/layout/dockMutations";
import { uiLayoutStore, useUiLayoutStore, type UiLayoutCommitResult } from "../../state/layout/uiLayoutStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { buildProductRoute, productLocationState, productRoutePaths } from "../router/routeDescriptors";
import { spaceIntentLocationState } from "./spaceIntents";
import { placeOfSpace, spaceIdOfPath, usePeerTravel, useSpaceTravel } from "./spaceTravel";
import { SwitcherFolderPopover } from "./SwitcherFolderPopover";
import { buildSwitcherItems, isEntityItem, type SpaceFacts, type SwitcherEntityItem, type SwitcherGroupItem, type SwitcherItem } from "./switcherModel";
import type { SwitcherItemBindings, SwitcherMoreBindings, SwitcherProps, SwitcherStatus } from "./useSwitcherItem";
import { useSwitcherKeyboard } from "./useSwitcherKeyboard";
import { usePrepareSpace } from "./usePortalPrepare";

/** A pointer that moves this far from its press starts a reorder drag (px). */
const DRAG_THRESHOLD_PX = 6;

export interface SwitcherData {
  items: SwitcherItem[];
  status: SwitcherStatus;
}

/** The switcher's items for the signed-in account (the shell's shortcuts walk the same list). */
export function useSwitcherItems({
  accountId,
  contacts,
  devices,
  spaces,
  listStatus,
}: {
  accountId: string;
  contacts: readonly ContactSnapshot[];
  devices: readonly DeviceSnapshot[];
  spaces: readonly ScopedSpaceSummary[];
  listStatus: SwitcherStatus;
}): SwitcherData {
  const dock = useUiLayoutStore((state) => state.document?.dock ?? null);
  const art = useStore(spaceArtStore, (state) => state.entries);
  const voiceSpaceId = useScopedVoiceStore((state) => state.voice?.channel?.spaceId ?? null);
  const keys = useMemo(() => spaces.map((space) => scopedChannelsKey(space.spaceId)), [spaces]);
  const entries = useScopedSpaceQueries(accountId, keys);
  return useMemo(() => {
    const facts = new Map<string, SpaceFacts>();
    spaces.forEach((space, index) => {
      const entry = entries[index];
      facts.set(space.spaceId, {
        channels: entry?.kind === "channels" && entry.status !== "loading" ? entry.channels : null,
        refreshing: entry?.status === "refreshing",
      });
    });
    const codes = spaceCodes(spaces.map((space) => ({ id: space.spaceId, name: space.name })));
    const items = buildSwitcherItems({
      dock,
      spaces,
      contacts,
      devices,
      facts,
      voiceSpaceId,
      // `art` is read so a new device-local place choice rebuilds the items.
      places: (spaceId) => art[spaceId] ?? placeOfSpace(spaceId),
      codes,
    });
    return { items, status: listStatus };
  }, [art, contacts, devices, dock, entries, listStatus, spaces, voiceSpaceId]);
}

function itemName(item: SwitcherItem, thisDevice: string): string {
  switch (item.kind) {
    case "space":
      return item.name;
    case "person":
      return item.name ?? shortId(item.accountId);
    case "device":
      return item.isLocal ? thisDevice : shortId(item.deviceId);
    case "group":
      return item.label;
    case "create":
    case "join":
      return "";
  }
}

interface MenuSession {
  item: SwitcherItem;
  position: { x: number; y: number };
  anchor: HTMLElement | null;
}

interface MoreSession {
  anchor: HTMLElement;
  keyboard: boolean;
}

const NO_HIDDEN: ReadonlySet<number> = new Set();

function sameSet(a: ReadonlySet<number>, b: readonly number[]): boolean {
  return a.size === b.length && b.every((index) => a.has(index));
}

interface DragState {
  item: SwitcherEntityItem;
  pointerId: number;
  x: number;
  y: number;
  preview: HTMLElement | null;
  release: (() => void) | null;
}

export function SwitcherHost({ accountId, data }: { accountId: string; data: SwitcherData }) {
  const { messages, locale } = useI18n();
  const text = messages.shell.switcher;
  const Switcher = useDecor("SpaceSwitcher");
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const travel = useSpaceTravel();
  const peerTravel = usePeerTravel();
  const prepareSpace = usePrepareSpace();
  const confirm = useConfirm();
  const openModal = useUtilityStore((state) => state.openModal);
  const openInspector = useUtilityStore((state) => state.openInspector);
  const folders = useUiLayoutStore((state) => state.document?.dock.folders ?? null);
  const [menu, setMenu] = useState<MenuSession | null>(null);
  const [more, setMore] = useState<MoreSession | null>(null);
  const [hidden, setHidden] = useState<ReadonlySet<number>>(NO_HIDDEN);
  const [group, setGroup] = useState<{ item: SwitcherGroupItem; anchor: HTMLElement } | null>(null);
  const drag = useRef<DragState | null>(null);
  const suppressClick = useRef(false);

  const { items, status } = data;
  const currentSpaceId = spaceIdOfPath(pathname);
  const currentId = currentSpaceId === null ? null : `space:${currentSpaceId}`;
  const names = useMemo(
    () => items.map((item) => itemName(item, messages.shell.identity.thisDevice)),
    [items, messages.shell.identity.thisDevice],
  );
  const currentIndex = items.findIndex((item) => item.id === currentId);
  const keyboard = useSwitcherKeyboard(names, Math.max(currentIndex, 0), locale, hidden);
  const onOverflow = useCallback((next: readonly number[]) => {
    setHidden((current) => (sameSet(current, next) ? current : next.length === 0 ? NO_HIDDEN : new Set(next)));
  }, []);

  const commit = useCallback(
    async (action: Promise<UiLayoutCommitResult>) => {
      const result = await action;
      if (result.status === "failed") toast.show({ tone: "warning", title: text.layoutFailed, dedupeKey: "shell:switcher-layout" });
    },
    [text.layoutFailed],
  );

  const activate = useCallback(
    (item: SwitcherItem, origin: DOMRect | undefined, viaKeyboard: boolean, element: HTMLElement | null) => {
      switch (item.kind) {
        case "space":
          travel({ spaceId: item.spaceId, origin, keyboard: viaKeyboard });
          return;
        case "person":
          peerTravel({ peerAccountId: item.accountId, origin, keyboard: viaKeyboard });
          return;
        case "device":
          void navigate(buildProductRoute({ kind: "devices" }), { state: productLocationState(accountId) });
          void openInspector({
            kind: "device-detail",
            target: { deviceId: item.deviceId, deviceGeneration: item.deviceGeneration },
            origin: "command-shortcut",
          });
          return;
        case "group":
          if (element !== null) setGroup((open) => (open?.item.id === item.id ? null : { item, anchor: element }));
          return;
        case "create":
        case "join":
          void navigate(productRoutePaths.spaces, { state: spaceIntentLocationState(accountId, item.kind) });
          return;
      }
    },
    [accountId, navigate, openInspector, peerTravel, travel],
  );

  function menuEntries(item: SwitcherItem): HubMenuEntry[] {
    if (item.kind === "group") {
      return [
        {
          id: "rename",
          label: text.renameGroup,
          onSelect: () =>
            void openModal({
              kind: "dock-folder-rename",
              target: { accountId, folderId: item.folderId },
              origin: "dock-folder-actions-trigger",
            }),
        },
      ];
    }
    if (!isEntityItem(item)) return [];
    const store = uiLayoutStore.getState();
    const entries: HubMenuEntry[] = [
      item.pinned
        ? { id: "unpin", label: text.unpin, icon: <PinOff size={14} aria-hidden="true" />, onSelect: () => commit(store.unpin(item.ref)) }
        : { id: "pin", label: text.pin, icon: <Pin size={14} aria-hidden="true" />, onSelect: () => commit(store.pin(item.ref)) },
    ];
    if (item.docked) {
      entries.push(
        { id: "earlier", label: text.moveEarlier, icon: <ArrowUp size={14} aria-hidden="true" />, onSelect: () => commit(store.move(item.ref, "up")) },
        { id: "later", label: text.moveLater, icon: <ArrowDown size={14} aria-hidden="true" />, onSelect: () => commit(store.move(item.ref, "down")) },
      );
    }
    if (item.folderId === null) {
      entries.push({
        kind: "submenu",
        id: "group",
        label: text.moveToGroup,
        icon: <FolderInput size={14} aria-hidden="true" />,
        items: [
          ...Object.entries(folders ?? {}).map(
            ([folderId, folder]): HubMenuEntry => ({
              id: `group:${folderId}`,
              label: folder.label,
              onSelect: () => commit(store.moveToFolder(item.ref, folderId)),
            }),
          ),
          {
            id: "new-group",
            label: text.newGroup,
            icon: <FolderPlus size={14} aria-hidden="true" />,
            onSelect: async () => {
              const document = uiLayoutStore.getState().document;
              if (document === null) return;
              const folderId = nextDockFolderId(document);
              await commit(
                createDockFolderAndMove(
                  () => uiLayoutStore.getState().createFolder(folderId, messages.dock.newGroup),
                  () => uiLayoutStore.getState().moveToFolder(item.ref, folderId),
                ),
              );
            },
          },
        ],
      });
    } else {
      entries.push({
        id: "ungroup",
        label: text.removeFromGroup,
        icon: <FolderMinus size={14} aria-hidden="true" />,
        onSelect: () => commit(store.removeFromFolder(item.ref)),
      });
    }
    if (item.kind === "space" && !item.owner) {
      entries.push(
        { kind: "separator", id: "separator" },
        {
          id: "leave",
          label: text.leaveSpace,
          tone: "danger",
          icon: <LogOut size={14} aria-hidden="true" />,
          onSelect: () => {
            void confirm({
              title: messages.scopedSpaces.leaveSpaceTitle,
              description: messages.scopedSpaces.leaveSpaceDetail,
              confirmLabel: messages.scopedSpaces.leaveSpace,
              tone: "danger",
              target: {
                key: item.id,
                isCurrent: () => {
                  const entry = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
                  return entry?.kind === "spaceList" && entry.spaces.some((space) => space.spaceId === item.spaceId);
                },
              },
              action: async () => {
                const result = await leaveScopedSpaceAction(scopedSpaceQueryStore, item.spaceId);
                return result.ok ? { ok: true } : { ok: false, message: text.leaveFailed(result.errorCode) };
              },
            });
          },
        },
      );
    }
    return entries;
  }

  // -- reorder by pointer drag ------------------------------------------------

  function endDrag(commitDrop: { x: number; y: number } | null) {
    const state = drag.current;
    drag.current = null;
    if (state === null) return;
    state.release?.();
    state.preview?.remove();
    if (state.preview === null || commitDrop === null) return;
    suppressClick.current = true;
    const target = document
      .elementsFromPoint(commitDrop.x, commitDrop.y)
      .map((element) => element.closest<HTMLElement>("[data-switcher-item]"))
      .find((element): element is HTMLElement => element !== null);
    const targetItem = items.find((candidate) => candidate.id === target?.dataset.switcherItem);
    if (targetItem === undefined || targetItem.id === state.item.id) return;
    if (!isEntityItem(targetItem) || !targetItem.docked) return;
    void commit(uiLayoutStore.getState().reorder(state.item.ref, targetItem.ref));
  }

  function startPreview(state: DragState, element: HTMLElement) {
    const layer = getLayerRoots()?.drag;
    if (layer === undefined) return;
    const preview = document.createElement("div");
    preview.dataset.scope = "switcher";
    preview.dataset.part = "drag-preview";
    preview.textContent = itemName(state.item, messages.shell.identity.thisDevice);
    layer.append(preview);
    state.preview = preview;
    state.release = promoteForGesture(preview);
    element.setPointerCapture(state.pointerId);
  }

  /** An item's accessible name, with the facts a tile shows (unread, voice, refreshing, owner). */
  function labelOf(index: number): string {
    const item = items[index];
    const name = names[index];
    const facts: string[] = [];
    if (item.kind === "space") {
      if (item.unread !== null && item.unread > 0) facts.push(text.unread(item.unread));
      if (item.voiceLive === true) facts.push(text.voiceLive);
      if (item.refreshing) facts.push(text.refreshing);
      if (item.owner) facts.push(text.owner);
    }
    return item.kind === "space"
      ? text.spaceItem(name, facts)
      : item.kind === "person"
        ? text.personItem(name)
        : item.kind === "device"
          ? text.deviceItem(name, messages.dock.deviceState(item.status))
          : item.kind === "group"
            ? text.groupItem(name, item.children.length)
            : item.kind === "create"
              ? text.create
              : text.join;
  }

  const moreIndex = items.length;
  const moreProps = (): SwitcherMoreBindings => {
    const open = (element: HTMLElement, viaKeyboard: boolean) =>
      setMore((session) => (session === null ? { anchor: element, keyboard: viaKeyboard } : null));
    return {
      ref: (element) => keyboard.register(moreIndex, element),
      tabIndex: hidden.size > 0 && keyboard.focusIndex === moreIndex ? 0 : -1,
      "aria-label": text.more(hidden.size),
      "aria-haspopup": "menu",
      "aria-expanded": more !== null,
      "data-switcher-more": "",
      onClick(event: MouseEvent<HTMLElement>) {
        open(event.currentTarget, event.detail === 0);
      },
      onKeyDown(event: KeyboardEvent<HTMLElement>) {
        const action = keyboard.keyDown(moreIndex, event);
        if (action === "activate" || action === "menu") open(event.currentTarget, true);
      },
      onFocus: () => keyboard.focused(moreIndex),
    };
  };

  const moreEntries = (session: MoreSession): HubMenuEntry[] =>
    [...hidden]
      .sort((a, b) => a - b)
      .filter((index) => items[index] !== undefined)
      .map((index): HubMenuEntry => ({
        id: items[index].id,
        label: labelOf(index),
        onSelect: () => activate(items[index], session.anchor.getBoundingClientRect(), session.keyboard, session.anchor),
      }));

  const itemProps = (index: number): SwitcherItemBindings => {
    const item = items[index];
    const label = labelOf(index);
    const openMenu = (at: { x: number; y: number } | HTMLElement) => {
      if (menuEntries(item).length === 0) return;
      setMenu(
        at instanceof HTMLElement
          ? { item, anchor: at, position: { x: at.getBoundingClientRect().left, y: at.getBoundingClientRect().bottom } }
          : { item, anchor: null, position: at },
      );
    };
    return {
      ref: (element) => keyboard.register(index, element),
      tabIndex: index === keyboard.focusIndex ? 0 : -1,
      "aria-label": label,
      "aria-current": item.id === currentId ? "page" : undefined,
      "aria-haspopup": item.kind === "group" ? "dialog" : undefined,
      "aria-expanded": item.kind === "group" ? group?.item.id === item.id : undefined,
      "data-switcher-item": item.id,
      "data-kind": item.kind,
      "data-current": item.id === currentId ? "" : undefined,
      "data-focus-target": item.kind === "group" ? `dock-folder:${item.folderId}` : undefined,
      onClick(event: MouseEvent<HTMLElement>) {
        if (suppressClick.current) {
          suppressClick.current = false;
          return;
        }
        activate(item, event.currentTarget.getBoundingClientRect(), event.detail === 0, event.currentTarget);
      },
      onKeyDown(event: KeyboardEvent<HTMLElement>) {
        const action = keyboard.keyDown(index, event);
        if (action === "activate") activate(item, event.currentTarget.getBoundingClientRect(), true, event.currentTarget);
        else if (action === "menu") openMenu(event.currentTarget);
      },
      onFocus: () => keyboard.focused(index),
      onContextMenu(event: MouseEvent<HTMLElement>) {
        event.preventDefault();
        openMenu({ x: event.clientX, y: event.clientY });
      },
      onPointerEnter: () => undefined,
      onPointerLeave: () => undefined,
      onPointerDown(event: PointerEvent<HTMLElement>) {
        // People keep their own gesture (a drag into a Canvas); groups open on click.
        if (event.button !== 0 || (item.kind !== "space" && item.kind !== "device") || !item.docked) return;
        drag.current = { item, pointerId: event.pointerId, x: event.clientX, y: event.clientY, preview: null, release: null };
      },
      onPointerMove(event: PointerEvent<HTMLElement>) {
        const state = drag.current;
        if (state === null || state.pointerId !== event.pointerId) return;
        if (state.preview === null) {
          if (Math.hypot(event.clientX - state.x, event.clientY - state.y) < DRAG_THRESHOLD_PX) return;
          startPreview(state, event.currentTarget);
        }
        state.preview?.style.setProperty("transform", `translate(${event.clientX}px, ${event.clientY}px)`);
      },
      onPointerUp(event: PointerEvent<HTMLElement>) {
        if (drag.current?.pointerId !== event.pointerId) return;
        endDrag({ x: event.clientX, y: event.clientY });
      },
      onPointerCancel: () => endDrag(null),
      onLostPointerCapture: () => {
        if (drag.current?.preview !== null) endDrag(null);
      },
    };
  };

  const props: SwitcherProps = {
    items,
    currentId,
    orientation: "horizontal",
    label: messages.shell.regions.switcher,
    status,
    onRetry: () => void fetchScopedSpaceList(scopedSpaceQueryStore),
    onActivate: (item, origin, viaKeyboard) => activate(item, origin, viaKeyboard, null),
    onPrepare: (item) => {
      if (item.kind === "space") prepareSpace(item.spaceId);
    },
    onContextMenu: (item, at) => {
      if (menuEntries(item).length === 0) return;
      setMenu(
        at instanceof HTMLElement
          ? { item, anchor: at, position: { x: at.getBoundingClientRect().left, y: at.getBoundingClientRect().bottom } }
          : { item, anchor: null, position: at },
      );
    },
    itemProps,
    hidden,
    onOverflow,
    moreProps,
    accountId,
  };

  return (
    <nav data-scope="switcher" data-part="root" data-region="switcher" aria-label={messages.shell.regions.switcher}>
      <Switcher {...props} />
      {menu !== null && (
        <HubContextMenuLayer
          label={text.itemMenu(itemName(menu.item, messages.shell.identity.thisDevice))}
          items={menuEntries(menu.item)}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
      {more !== null && (
        <HubContextMenuLayer
          label={text.more(hidden.size)}
          items={moreEntries(more)}
          position={{ x: more.anchor.getBoundingClientRect().left, y: more.anchor.getBoundingClientRect().bottom }}
          anchor={more.keyboard ? more.anchor : null}
          focusFallback={() => more.anchor}
          onClose={() => setMore(null)}
        />
      )}
      {group !== null && (
        <SwitcherFolderPopover
          group={group.item}
          anchor={group.anchor}
          onActivate={(child, origin, viaKeyboard) => {
            setGroup(null);
            activate(child, origin, viaKeyboard, null);
          }}
          onRename={() => {
            const folderId = group.item.folderId;
            setGroup(null);
            void openModal({
              kind: "dock-folder-rename",
              target: { accountId, folderId },
              origin: "dock-folder-actions-trigger",
            });
          }}
          onClose={() => setGroup(null)}
        />
      )}
    </nav>
  );
}
