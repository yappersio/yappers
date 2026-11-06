import { useDockActions } from "./useDockActions";
// The switcher's host (design-system 9.5, owner decision D12 as amended:
// Spaces only): builds the items from the Dock document, the Space list and
// what the stores know, and hands the active skin (`SpaceSwitcher` slot)
// everything it renders -- items, roving focus and per-item bindings -- so
// skins only draw. It owns what the items do: Spaces travel with their
// portal (prepared on intent), groups expand in place, and `create` and
// `join` go to the Spaces route with an intent.
// Its context menu (and Shift+F10) pins, moves, groups, mutes and leaves,
// through the Dock document's existing actions, the device's notification
// preferences and the moderation confirmation; a Space still syncing opens its
// status, and its menu tries it again or leaves it (SyncingSpaceDialog.tsx); a pointer drag moves docked
// Spaces and folders (switcherDrag.ts: beside an item, into a folder, onto a
// Space to make a folder, or to the end), marking the drop target as it goes. A skin with more Spaces
// than it can show scrolls them, with `create` and `join` pinned after the
// scroll (useSwitcherScroller; owner 2026-09-29).

import { ArrowDown, ArrowUp, Building2, ChevronDown, FolderInput, FolderMinus, FolderPlus, LogOut, Pin, PinOff } from "lucide-react";
import {
  lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState,
  type DragEvent, type KeyboardEvent, type MouseEvent, type PointerEvent,
  type ReactNode,
} from "react";
import { useLocation, useNavigate } from "react-router";
import { useStore } from "zustand";

import type { ScopedSpaceSummary, ScopedSyncingSpace } from "../../bridge/scopedSpacesBridge";
import {
  CALL_NOT_ENDED,
  heldSpaceCall,
  spaceCallLine,
  withCallLines,
} from "../../features/calls/callImpact";
import { createDockFolderAndMove } from "../../features/dock/dockCommitWorkflow";
import { folderArtStore } from "../../features/dock/folderArtStore";
import { createFolderArtLayoutSync } from "../../features/dock/folderArtLifecycle";
import { FolderArtDialog } from "../../features/dock/FolderArtDialog";
import { leaveScopedSpaceAction } from "../../features/scopedSpaces/scopedModerationActions";
import { fetchScopedSpaceList } from "../../features/scopedSpaces/scopedSpaceQueries";
import { scopedRefreshVisible } from "../../features/scopedSpaces/scopedRefreshPolicy";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import {
  scopedSpaceQueryStore,
  useScopedSpaceQueries,
  useScopedSpaceQuery,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { useScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../../i18n/I18nProvider";
import { loadPixelBuildingPicker } from "../../shared/experiences/pixel/decor/loadBuildingPicker";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { useDecor } from "../../shared/theme/decorSlots";
import { spaceCodes } from "../../shared/ui/art/spaceCode";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { getLayerRoots } from "../../shared/ui/overlay/useLayerRoot";
import { HubContextMenuLayer, HubMenu, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { promoteForGesture } from "../../shared/ui/motion/promote";
import { spaceArtStore,placeForLook } from "../../state/appearance/spaceArtStore";
import { nextDockFolderId } from "../../state/layout/dockMutations";
import { uiLayoutStore, useUiLayoutStore, type UiLayoutCommitResult } from "../../state/layout/uiLayoutStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { spaceNotificationsMenuEntry } from "../notifications/spaceNotificationsMenu";
import { mirrorMenuEntry, useMirrorControls } from "../../features/scopedSpaces/ScopedMirrorControl";
import { productRoutePaths } from "../router/routeDescriptors";
import { spaceIntentLocationState } from "./spaceIntents";
import { spaceIdOfPath, useSpaceTravel } from "./spaceTravel";
import { folderControlId, SwitcherFolderFrames } from "./SwitcherFolderFrames";
import { expandSwitcherFolders, visibleFolderOf } from "./switcherFolderView";
import { dragSourceOf, dropZoneAt, switcherDrop } from "./switcherDrag";
import { dropMarkerBox, gapDropAt, type GapCandidate } from "./switcherGap";
import { buildSwitcherItems, type SpaceFacts, type SwitcherItem } from "./switcherModel";
import type { SwitcherItemBindings, SwitcherProps, SwitcherStatus } from "./useSwitcherItem";
import { useSwitcherKeyboard, type SwitcherOrientation } from "./useSwitcherKeyboard";
import { useSwitcherFit } from "./useSwitcherFit";
import { openSyncingSpaceStatus, SyncingSpaceDialog, useSyncingSpaceActions } from "./SyncingSpaceDialog";
import { usePrepareSpace } from "./usePortalPrepare";
import { useShellMetrics } from "./RegionSlots";
import { syncAnatomy, anatomyProps } from "../../shared/ui/anatomy";
import { useScopedJoins } from "../../features/scopedSpaces/scopedJoins";
import { shareStructure } from "../../state/structuralShare";

/** A pointer that moves this far from its press starts a reorder drag (px). */
const DRAG_THRESHOLD_PX = 6;

export interface SwitcherData {
  items: SwitcherItem[];
  status: SwitcherStatus;
  errorCode?: string | null;
}

/** The switcher's items for the signed-in account (the shell's shortcuts walk the same list). */
export function useSwitcherItems({
  accountId,
  spaces,
  listStatus,
}: {
  accountId: string;
  spaces: readonly ScopedSpaceSummary[];
  listStatus: SwitcherStatus;
}): SwitcherData {
  const { messages } = useI18n();
  const syncingName = messages.shell.switcher.syncingSpace;
  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const syncing = listEntry?.kind === "spaceList" ? listEntry.syncing : NO_SYNCING;
  const errorCode = listEntry?.kind === "spaceList" ? listEntry.errorCode : null;
  const dock = useUiLayoutStore((state) => state.document?.dock ?? null);
  const art = useStore(spaceArtStore, (state) => state.entries);
  const look=useStore(appliedAppearanceStore,(state)=>state.effective.look);
  const voiceSpaceId = useScopedVoiceStore((state) => state.voice?.channel?.spaceId ?? null);
  const keys = useMemo(() => spaces.map((space) => scopedChannelsKey(space.spaceId)), [spaces]);
  const entries = useScopedSpaceQueries(accountId, keys);
  // A rebuild that changes no item keeps the previous items, so the switcher and its readers
  // (the shell's shortcuts, the dashboard) do not re-render.
  const previous = useRef<SwitcherData | null>(null);
  return useMemo(() => {
    const facts = new Map<string, SpaceFacts>();
    spaces.forEach((space, index) => {
      const entry = entries[index];
      facts.set(space.spaceId, {
        channels: entry?.kind === "channels" && entry.status !== "loading" ? entry.channels : null,
        refreshing: scopedRefreshVisible(entry),
      });
    });
    const codes = spaceCodes(spaces.map((space) => ({ id: space.spaceId, name: space.name })));
    const items = buildSwitcherItems({
      dock,
      spaces,
      syncing,
      syncingName,
      facts,
      voiceSpaceId,
      // `art` is read so a new device-local place choice rebuilds the items.
      places: (spaceId) => placeForLook(art[spaceId]??null,spaceId,look),
      codes,
    });
    previous.current = shareStructure(previous.current, { items, status: listStatus, errorCode });
    return previous.current;
  }, [art, look,dock, entries, listStatus, errorCode, spaces, syncing, syncingName, voiceSpaceId]);
}

const NO_SYNCING: readonly ScopedSyncingSpace[] = [];
const NO_OPEN_FOLDERS: ReadonlySet<string> = new Set();

const LazyBuildingPicker = lazy(() => loadPixelBuildingPicker().then((module) => ({
  default: module.BuildingPicker,
})));

function itemName(item: SwitcherItem): string {
  switch (item.kind) {
    case "space":
      return item.name;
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

interface DragState {
  item: SwitcherItem;
  pointerId: number;
  x: number;
  y: number;
  preview: HTMLElement | null;
  release: (() => void) | null;
  /** The element marked as the drop target, with `data-drop`. */
  marked: HTMLElement | null;
  indicator: HTMLElement | null;
}

/** Preserve ordinary box hits; only a missing hit tries a visible adjacent insertion gap. */
function itemDropAt(root: HTMLElement, x: number, y: number, vertical: boolean) {
  type ItemBox = { element: HTMLElement; rect: DOMRect; borderRadius: string };
  let best: ItemBox | null = null;
  let bestArea = Infinity;
  const candidates: GapCandidate<ItemBox>[] = [];
  const clips = new Map<Element, DOMRect>();
  for (const element of root.querySelectorAll<HTMLElement>("[data-switcher-item]")) {
    const rect = element.getBoundingClientRect();
    if (rect.width === 0) continue;
    const style = getComputedStyle(element);
    const excluded = element.closest("[data-far]") !== null || style.visibility === "hidden";
    const scroller = element.closest("[data-scroller]");
    let clip: DOMRect | undefined;
    if (scroller !== null) { clip = clips.get(scroller); if (clip === undefined) { clip = scroller.getBoundingClientRect(); clips.set(scroller, clip); } }
    const value = { element, rect, borderRadius: style.borderRadius };
    candidates.push({ value, rect, clip, excluded: excluded || element.closest("[inert]") !== null });
    if (excluded || x < rect.left || x > rect.right || y < rect.top || y > rect.bottom ||
      (clip !== undefined && (x < clip.left || x > clip.right || y < clip.top || y > clip.bottom))) continue;
    const area = rect.width * rect.height;
    if (area < bestArea) { best = value; bestArea = area; }
  }
  return best !== null ? { kind: "item" as const, value: best } : gapDropAt(candidates, { x, y }, vertical);
}

/** Room at a scroller's edge where a drag scrolls it (px). */
const DRAG_EDGE_PX = 20;

/** Where an item's menu opens: below it on a row, beside it on a column. */
function menuPoint(anchor: HTMLElement, orientation: SwitcherOrientation): { x: number; y: number } {
  const rect = anchor.getBoundingClientRect();
  return orientation === "vertical" ? { x: rect.right, y: rect.top } : { x: rect.left, y: rect.bottom };
}

export function SwitcherHost({ accountId, data, render }: { accountId: string; data: SwitcherData; render?(props: SwitcherProps): ReactNode }) {
  const { switcherOrientation: orientation, width } = useShellMetrics();
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  const hasSpaces = data.items.some(item => item.kind === "space" || item.kind === "group");
  const horizontalMenu = experience !== "horizon" && orientation === "horizontal";
  const compactSwitcher = horizontalMenu && width === "compact" && hasSpaces;
  const { messages, locale } = useI18n();
  const text = messages.shell.switcher;
  const Switcher = useDecor("SpaceSwitcher");
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const travel = useSpaceTravel();
  const prepareSpace = usePrepareSpace();
  const confirm = useConfirm();
  const syncingActions = useSyncingSpaceActions();
  const mirrors = useMirrorControls(accountId);
  const openModal = useUtilityStore((state) => state.openModal);
  const folders = useUiLayoutStore((state) => state.document?.dock.folders ?? null);
  const [menu, setMenu] = useState<MenuSession | null>(null);
  const [expanded, setExpanded] = useState({ accountId, ids: new Set<string>() });
  const openFolders = expanded.accountId === accountId ? expanded.ids : NO_OPEN_FOLDERS;
  const [artTarget, setArtTarget] = useState<{ accountId: string; folderId: string } | null>(null);
  // Pixel City draws each Space as a building, which a person can choose (owner 2026-10-03).
  const pixel = useStore(appliedAppearanceStore, (state) => state.effective.experience === "pixel");
  const [buildingTarget, setBuildingTarget] = useState<{ accountId: string; spaceId: string; name: string } | null>(null);
  const buildingRequest = useRef(0);
  const buildingMounted = useRef(false);
  const buildingLive = useRef({ accountId, pixel, items: data.items,
    failed: messages.experiencePixel.building.loadFailed });
  buildingLive.current = { accountId, pixel, items: data.items,
    failed: messages.experiencePixel.building.loadFailed };
  const root = useRef<HTMLElement>(null);
  const fitContent = [locale, experience, data.status,
    data.items.map(item => `${item.id}:${itemName(item)}`).join("|"), [...openFolders].join("|"),
  ].join(":");
  const emptyDock = !hasSpaces && data.status === "ready";
  // Horizon's arc places its own beacons and actions; only a row of places measures its fit.
  const density = useSwitcherFit(root, horizontalMenu && !compactSwitcher, fitContent);
  const drag = useRef<DragState | null>(null);
  const suppressClick = useRef(false);

  const { status } = data;
  const items = useMemo(() => expandSwitcherFolders(data.items, openFolders), [data.items, openFolders]);
  const currentSpaceId = spaceIdOfPath(pathname);
  const spaceCurrentId = currentSpaceId === null ? null : `space:${currentSpaceId}`;
  const containingFolder = data.items.find((item) => item.kind === "group" && !openFolders.has(item.folderId) &&
    item.children.some((child) => child.id === spaceCurrentId));
  const currentId = containingFolder?.id ?? spaceCurrentId;
  const names = useMemo(() => items.map((item) => itemName(item)), [items]);
  const joinCounts = useScopedJoins((state) => state.read?.counts);
  const joinRequestCounts = useMemo(() => new Map((joinCounts ?? []).map((entry) => [entry.spaceId, entry.count])), [joinCounts]);
  const dockActions = useDockActions(root, hasSpaces, `${fitContent}:${currentId}`);
  const currentIndex = items.findIndex((item) => item.id === currentId);
  const keyboard = useSwitcherKeyboard(names, Math.max(currentIndex, 0), locale);

  useEffect(() => {
    buildingMounted.current = true;
    return () => {
      buildingMounted.current = false;
      buildingRequest.current += 1;
    };
  }, []);
  useEffect(() => {
    buildingRequest.current += 1;
    setBuildingTarget(null);
  }, [accountId, pixel]);

  function preloadBuildingPicker(item: SwitcherItem) {
    if (pixel && item.kind === "space" && item.syncing === null) {
      void loadPixelBuildingPicker().catch(() => {});
    }
  }

  function currentBuildingSpace(request: number, spaceId: string) {
    const live = buildingLive.current;
    if (!buildingMounted.current || request !== buildingRequest.current ||
      live.accountId !== accountId || !live.pixel) return null;
    const space = live.items.flatMap((item) => item.kind === "group" ? item.children : [item])
      .find((item) => item.kind === "space" && item.spaceId === spaceId && item.syncing === null);
    return space?.kind === "space" ? space : null;
  }

  async function openBuildingPicker(spaceId: string) {
    const request = ++buildingRequest.current;
    try {
      await loadPixelBuildingPicker();
      const space = currentBuildingSpace(request, spaceId);
      if (space === null) return;
      setBuildingTarget({ accountId, spaceId, name: space.name });
    } catch {
      if (currentBuildingSpace(request, spaceId) !== null) {
        toast.show({ tone: "warning", title: buildingLive.current.failed,
          dedupeKey: "pixel:building-picker-load" });
      }
    }
  }

  useEffect(() => {
    const lifecycle = createFolderArtLayoutSync(accountId, folderArtStore);
    lifecycle.sync(uiLayoutStore.getState());
    const unsubscribe = uiLayoutStore.subscribe((state) => lifecycle.sync(state));
    return () => { unsubscribe(); lifecycle.release(); };
  }, [accountId]);

  const commit = useCallback(
    async (action: Promise<UiLayoutCommitResult>) => {
      const result = await action;
      if (result.status === "failed") toast.show({ tone: "warning", title: text.layoutFailed, dedupeKey: "shell:switcher-layout" });
    },
    [text.layoutFailed],
  );

  const activate = useCallback(
    (item: SwitcherItem, origin: DOMRect | undefined, viaKeyboard: boolean, element: HTMLElement | null) => {
      if ((item.kind === "create" || item.kind === "join") && !viaKeyboard
        && dockActions.touchMenu.current && element) {
        dockActions.touchMenu.current = false;
        setMenu({ item, anchor: element, position: menuPoint(element, orientation) });
        return;
      }
      switch (item.kind) {
        case "space":
          // A syncing Space has nothing to show until it arrives: it says how it is getting on.
          if (item.syncing === null) travel({ spaceId: item.spaceId, origin, keyboard: viaKeyboard });
          else openSyncingSpaceStatus(accountId, item.spaceId, element ?? origin ?? null);
          return;
        case "group":
          setExpanded((previous) => {
            const ids = new Set(previous.accountId === accountId ? previous.ids : []);
            if (ids.has(item.folderId)) ids.delete(item.folderId);
            else ids.add(item.folderId);
            return { accountId, ids };
          });
          return;
        case "create":
        case "join":
          void navigate(productRoutePaths.spaces, { state: spaceIntentLocationState(accountId, item.kind) });
          return;
      }
    },
    [accountId, navigate, travel, orientation, dockActions.touchMenu],
  );

  function menuEntries(item: SwitcherItem): HubMenuEntry[] {
    if (item.kind === "create" || item.kind === "join") return ["create", "join"].map(kind => ({
      id: kind, label: kind === "create" ? text.create : text.join,
      onSelect: () => void navigate(productRoutePaths.spaces, {
        state: spaceIntentLocationState(accountId, kind as "create" | "join"),
      }),
    }));
    if (item.kind === "group") {
      return [
        { id: "art", label: messages.dock.folderArt,
          onSelect: () => setArtTarget({ accountId, folderId: item.folderId }) },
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
    if (item.kind !== "space") return [];
    if (item.syncing !== null) return syncingActions.menuEntries(accountId, item.spaceId, item.name);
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
    if (pixel) {
      entries.push({ id: "building", label: messages.experiencePixel.building.choose, icon: <Building2 size={14} aria-hidden="true" />,
        onSelect: () => openBuildingPicker(item.spaceId) });
    }
    entries.push(spaceNotificationsMenuEntry(item.spaceId, messages.notifications));
    if (item.canMirror) entries.push(mirrorMenuEntry(mirrors(item.spaceId), messages.scopedSpaces.mirrorOnDevice));
    if (!item.owner) {
      entries.push(
        { kind: "separator", id: "separator" },
        {
          id: "leave",
          label: text.leaveSpace,
          tone: "danger",
          icon: <LogOut size={14} aria-hidden="true" />,
          onSelect: () => {
            const call = heldSpaceCall(item.spaceId);
            void confirm({
              title: messages.scopedSpaces.leaveSpaceTitle,
              // A leave ends the call the reader is in there, and says so.
              description: withCallLines(
                messages.scopedSpaces.leaveSpaceDetail,
                call === null ? [] : [spaceCallLine(messages.calls, call)],
              ),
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
                if (result.ok) return { ok: true };
                // A call that would not end is said in words, not as a code.
                return {
                  ok: false,
                  message:
                    result.errorCode === CALL_NOT_ENDED
                      ? messages.calls.endFailed
                      : text.leaveFailed(result.errorCode),
                };
              },
            });
          },
        },
      );
    }
    return entries;
  }

  // -- move by pointer drag ---------------------------------------------------

  /** Where a release at `point` would drop the dragged item; `null` outside the switcher. */
  function dropAt(state: DragState, point: { x: number; y: number }) {
    const element = root.current;
    const layout = uiLayoutStore.getState().document;
    if (element === null || layout === null) return null;
    const band = element.getBoundingClientRect();
    if (point.x < band.left || point.x > band.right || point.y < band.top || point.y > band.bottom) return null;
    const hit = itemDropAt(element, point.x, point.y, orientation === "vertical");
    if (hit.kind === "occupied") return null;
    const target = hit.kind === "empty" ? null : hit.value.element;
    const targetItem = target === null ? null : (items.find((candidate) => candidate.id === target.dataset.switcherItem) ?? null);
    const zone = hit.kind === "gap" ? hit.side : hit.kind === "empty" ? "after" : dropZoneAt(hit.value.rect, point, orientation === "vertical");
    if (hit.kind === "gap") {
      if (targetItem === null) return null;
      const sourcePinned = state.item.kind === "space" && state.item.pinned;
      const targetPinned = targetItem.kind === "space" && targetItem.pinned;
      if (sourcePinned !== targetPinned) return null;
    }
    const drop = switcherDrop(state.item, targetItem, zone, { folderId: nextDockFolderId(layout), label: messages.dock.newGroup });
    if (drop === null) return null;
    return { drop, target, rect: hit.kind === "empty" ? null : hit.value.rect, borderRadius: hit.kind === "empty" ? "0" : hit.value.borderRadius, zone: drop.kind === "group" || drop.kind === "into" ? "onto" : zone };
  }

  /** Marks the item the drag would drop on (`data-drop`: before, onto or after). */
  function markDrop(state: DragState, point: { x: number; y: number }) {
    const next = dropAt(state, point);
    const element = next?.target ?? null;
    if (state.marked !== element) state.marked?.removeAttribute("data-drop");
    state.marked = element;
    if (element !== null && next !== null) element.setAttribute("data-drop", next.zone);
    const indicator = state.indicator;
    if (indicator !== null) {
      indicator.hidden = next === null || next.rect === null;
      if (next !== null && next.rect !== null) {
        const box = dropMarkerBox(next.rect, next.zone, orientation === "vertical");
        indicator.dataset.drop = next.zone;
        indicator.style.transform = `translate(${box.x}px, ${box.y}px)`;
        indicator.style.width = `${box.width}px`; indicator.style.height = `${box.height}px`;
        indicator.style.borderRadius = next.zone === "onto" ? next.borderRadius : "0";
      }
    }
  }

  /** Near a scroller's edge a drag scrolls it, so a far Space can be reached. */
  function scrollNearEdge(point: { x: number; y: number }) {
    const scroller = root.current?.querySelector<HTMLElement>("[data-scroller]");
    if (scroller == null) return;
    const box = scroller.getBoundingClientRect();
    if (orientation === "vertical") {
      if (point.y < box.top + DRAG_EDGE_PX) scroller.scrollTop -= 8;
      else if (point.y > box.bottom - DRAG_EDGE_PX) scroller.scrollTop += 8;
    } else if (point.x < box.left + DRAG_EDGE_PX) scroller.scrollLeft -= 8;
    else if (point.x > box.right - DRAG_EDGE_PX) scroller.scrollLeft += 8;
  }

  function endDrag(commitDrop: { x: number; y: number } | null) {
    const state = drag.current;
    drag.current = null;
    if (state === null) return;
    state.release?.();
    state.preview?.remove();
    state.indicator?.remove();
    state.marked?.removeAttribute("data-drop");
    root.current?.removeAttribute("data-dragging");
    if (state.preview === null || commitDrop === null) return;
    // The click that ends a drag is swallowed; when the release lands elsewhere no click comes,
    // so the next real click must not be.
    suppressClick.current = true;
    window.setTimeout(() => {
      suppressClick.current = false;
    }, 0);
    const source = dragSourceOf(state.item);
    const next = dropAt(state, commitDrop);
    if (source === null || next === null) return;
    void commit(uiLayoutStore.getState().drop(source, next.drop));
  }

  // The window losing focus mid-press (Alt+Tab) ends the gesture: its release never comes here (#20).
  const endDragRef = useRef(endDrag);
  endDragRef.current = endDrag;
  useEffect(() => {
    const end = () => endDragRef.current(null);
    const hidden = () => { if (document.visibilityState === "hidden") end(); };
    window.addEventListener("blur", end);
    document.addEventListener("visibilitychange", hidden);
    return () => {
      window.removeEventListener("blur", end);
      document.removeEventListener("visibilitychange", hidden);
      end();
    };
  }, []);

  function startPreview(state: DragState, element: HTMLElement) {
    const layer = getLayerRoots()?.drag;
    if (layer === undefined) return;
    const preview = document.createElement("div");
    preview.dataset.scope = "switcher";
    preview.dataset.part = "drag-preview";
    syncAnatomy(preview);
    preview.textContent = itemName(state.item);
    layer.append(preview);
    state.preview = preview;
    const indicator = document.createElement("div");
    indicator.dataset.scope = "switcher"; indicator.dataset.part = "drop-marker";
    syncAnatomy(indicator); indicator.setAttribute("aria-hidden", "true"); indicator.hidden = true;
    layer.append(indicator); state.indicator = indicator;
    state.release = promoteForGesture(preview);
    root.current?.setAttribute("data-dragging", "");
    element.setPointerCapture(state.pointerId);
  }

  /** An item's accessible name, with the facts a tile shows (unread, voice, refreshing, owner). */
  function labelFor(item: SwitcherItem): string {
    const name = itemName(item);
    const facts: string[] = [];
    if (item.kind === "space") {
      if (item.syncing !== null) facts.push(text.syncing[item.syncing]);
      if (item.unread !== null && item.unread > 0) facts.push(text.unread(item.unread));
      if (item.voiceLive === true) facts.push(text.voiceLive);
      if (item.refreshing) facts.push(text.refreshing);
      if (item.owner) facts.push(text.owner);
      const requests = joinRequestCounts.get(item.spaceId) ?? 0;
      if (requests > 0) facts.push(messages.scopedSpaces.joinRequestsCount(requests));
    }
    switch (item.kind) {
      case "space":
        return text.spaceItem(name, facts);
      case "group":
        return text.groupItem(name, item.children.length);
      case "create":
        return text.create;
      case "join":
        return text.join;
    }
  }

  const labelOf = (index: number) => labelFor(items[index]);
  const switcherMenuEntry = (item: SwitcherItem): HubMenuEntry => item.kind === "group" ? {
    kind: "submenu", id: item.id, label: itemName(item), items: item.children.map(switcherMenuEntry),
  } : item.kind === "space" ? {
    kind: "radio-group", id: item.id, label: messages.shell.regions.switcher, labelHidden: true,
    value: currentId ?? "", items: [{ value: item.id, label: itemName(item) }],
    onValueChange: () => activate(item, root.current?.getBoundingClientRect(), true, root.current),
  } : {
    id: item.id, label: labelFor(item),
    onSelect: () => activate(item, root.current?.getBoundingClientRect(), true, root.current),
  };

  const itemProps = (index: number): SwitcherItemBindings => {
    const item = items[index];
    const label = labelOf(index);
    const openMenu = (at: { x: number; y: number } | HTMLElement) => {
      if (menuEntries(item).length === 0) return;
      preloadBuildingPicker(item);
      setMenu(
        at instanceof HTMLElement
          ? { item, anchor: at, position: menuPoint(at, orientation) }
          : { item, anchor: null, position: at },
      );
    };
    return {
      ref: (element) => keyboard.register(index, element),
      tabIndex: item.kind === "create" || item.kind === "join" ? 0
        : index === (items[keyboard.focusIndex]?.kind === "create" || items[keyboard.focusIndex]?.kind === "join"
          ? Math.max(currentIndex, 0) : keyboard.focusIndex) ? 0 : -1,
      "aria-label": label,
      "aria-current": item.id === currentId ? "page" : undefined,
      "aria-expanded": item.kind === "group" ? openFolders.has(item.folderId) : undefined,
      id: item.kind === "group" ? folderControlId(accountId, item.folderId) : undefined,
      "aria-describedby": item.kind === "space" && visibleFolderOf(item, openFolders) !== null
        ? folderControlId(accountId, item.folderId!) : undefined,
      "data-folder-frame": visibleFolderOf(item, openFolders) ?? undefined,
      "data-switcher-item": item.id,
      // #36: join requests wait here for the reader; a dot on the Space in every look.
      "data-join-requests": item.kind === "space" && (joinRequestCounts.get(item.spaceId) ?? 0) > 0 ? "" : undefined,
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
        const folderId = visibleFolderOf(item, openFolders);
        if (event.key === "Escape" && folderId !== null) {
          event.preventDefault();
          setExpanded((previous) => ({ accountId, ids: new Set([...previous.ids].filter((id) => id !== folderId)) }));
          requestAnimationFrame(() => document.getElementById(folderControlId(accountId, folderId))?.focus({ preventScroll: true }));
          return;
        }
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
        // Docked Spaces and folders move; a click still opens a folder or travels.
        if (event.button !== 0 || dragSourceOf(item) === null) return;
        drag.current = { item, pointerId: event.pointerId, x: event.clientX, y: event.clientY,
          preview: null, release: null, marked: null, indicator: null };
      },
      onPointerMove(event: PointerEvent<HTMLElement>) {
        const state = drag.current;
        if (state === null || state.pointerId !== event.pointerId) return;
        // No button held: the release went elsewhere (Alt+Tab, another window). A drag started now
        // would capture the pointer and swallow every sidebar click after it (#20).
        if (event.buttons === 0) { endDrag(null); return; }
        if (state.preview === null) {
          if (Math.hypot(event.clientX - state.x, event.clientY - state.y) < DRAG_THRESHOLD_PX) return;
          startPreview(state, event.currentTarget);
        }
        const point = { x: event.clientX, y: event.clientY };
        state.preview?.style.setProperty("transform", `translate(${point.x + 12}px, ${point.y + 12}px)`);
        scrollNearEdge(point);
        markDrop(state, point);
      },
      // A native drag (an image, a selection) would cancel the pointer drag.
      onDragStart: (event: DragEvent<HTMLElement>) => event.preventDefault(),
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
    orientation,
    label: messages.shell.regions.switcher,
    status,
    errorCode: data.errorCode,
    onRetry: () => void fetchScopedSpaceList(scopedSpaceQueryStore),
    onActivate: (item, origin, viaKeyboard) => activate(item, origin, viaKeyboard, null),
    onPrepare: (item, origin) => {
      if (item.kind === "space" && item.syncing === null) prepareSpace(item.spaceId, origin);
    },
    onContextMenu: (item, at) => {
      if (menuEntries(item).length === 0) return;
      preloadBuildingPicker(item);
      setMenu(
        at instanceof HTMLElement
          ? { item, anchor: at, position: menuPoint(at, orientation) }
          : { item, anchor: null, position: at },
      );
    },
    itemProps,
    accountId,
  };

  return (
    <nav ref={root} {...anatomyProps("nav", {
        "data-scope": "switcher",
        "data-part": "root",
        "data-region": "switcher",
        "data-presentation": compactSwitcher ? "menu" : emptyDock ? "empty" : "dock",
        "data-density": density,
        "data-has-spaces": hasSpaces ? "" : undefined,
        "data-actions-open": dockActions.expanded ? "" : undefined,
        "data-actions-ready": dockActions.pointerReady ? "" : undefined,
        ...dockActions.handlers,
        "aria-label": messages.shell.regions.switcher,
      })} >
      {compactSwitcher ? <HubMenu label={messages.shell.regions.switcher}
        trigger={{ kind: "custom", render: (bindings) => <button {...bindings} className="shell-spaces-menu">
          <Building2 size={18} /><span>{messages.shell.routes.spaces}</span><ChevronDown size={14} />
        </button> }}
        items={data.items.map(switcherMenuEntry)} /> : render ? render(props) : <Switcher {...props} />}
      {!compactSwitcher && <SwitcherFolderFrames root={root} items={items} open={openFolders} currentId={currentId} />}
      {menu !== null && (
        <HubContextMenuLayer
          label={menu.item.kind === "create" || menu.item.kind === "join" ? messages.shell.regions.switcher : text.itemMenu(itemName(menu.item))}
          items={menuEntries(menu.item)}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
      <SyncingSpaceDialog accountId={accountId} />
      {artTarget !== null && artTarget.accountId === accountId && (
        <FolderArtDialog key={`${accountId}:${artTarget.folderId}`} accountId={accountId} folderId={artTarget.folderId}
          onClose={() => setArtTarget(null)} />
      )}
      {pixel && buildingTarget !== null && buildingTarget.accountId === accountId && (
        <Suspense fallback={null}>
          <LazyBuildingPicker key={`${accountId}:${buildingTarget.spaceId}`} accountId={accountId}
            spaceId={buildingTarget.spaceId} spaceName={buildingTarget.name}
            onClose={() => setBuildingTarget(null)} />
        </Suspense>
      )}
    </nav>
  );
}
