import { ChevronDown, ChevronUp, FolderInput } from "lucide-react";
import { useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import type { HubMenuEntry, HubMenuItem } from "../../shared/ui/primitive/menuModel";

import { moveScopedChannelAction } from "./scopedCategoryActions";
import {
  scopedChannelDropTarget,
  scopedChannelMoveDownNeighbors,
  scopedChannelMoveNeighbors,
  scopedChannelMoveToCategoryNeighbors,
  scopedChannelMoveUpNeighbors,
  type ScopedChannelDropTarget,
  type ScopedChannelDropZone,
  type ScopedChannelMoveNeighbors,
} from "./scopedChannelOrder";
import { createRowLongPress, swallowNextClick } from "./scopedRowLongPress";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { useScopedMoveSyncQuestion } from "./useScopedMoveSyncQuestion";
import type { ScopedChannelGroup } from "./scopedSpaceViewModel";

export interface ScopedChannelMoves {
  busy: boolean;
  /** This channel's index in its own category's current, authoritative order (not the drag preview). */
  ownIndex: number;
  moveUp(): Promise<void>;
  moveDown(): Promise<void>;
  /**
   * Places the channel at `targetIndex` of `categoryId`'s current order, its
   * own or another (a drag-and-drop drop); the index counts that category's
   * other channels and is clamped to its end.
   */
  moveTo(categoryId: string | null, targetIndex: number): Promise<void>;
  /** "Move to category" targets: the other categories, and Channels when categorised. */
  targets: readonly HubMenuItem[];
  /** Every move as menu entries, for the row's context menu. */
  menuEntries: readonly HubMenuEntry[];
}

/**
 * A manager's moves for one channel row (design-system 10.2): up and down
 * within its category and to another category, computed from the list's
 * current order (`scopedChannelOrder.ts`). A failed move is a toast; the
 * row itself changes only when the refetched list arrives, and then the
 * moved row's link takes focus and the move is announced.
 */
export function useScopedChannelMoves(
  spaceId: string,
  channel: ScopedChannelSummary,
  categories: readonly ScopedCategorySummary[],
  groups: readonly ScopedChannelGroup[],
): ScopedChannelMoves {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const askSync = useScopedMoveSyncQuestion(spaceId);
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);

  return useMemo(() => {
    const bucketOrder = (categoryId: string | null): string[] =>
      groups
        .find((group) => (group.category?.categoryId ?? null) === categoryId)
        ?.channels.map((entry) => entry.channelId) ?? [];
    const own = bucketOrder(channel.categoryId);
    const ownIndex = own.indexOf(channel.channelId);
    const up = scopedChannelMoveUpNeighbors(own, channel.channelId);
    const down = scopedChannelMoveDownNeighbors(own, channel.channelId);

    async function run(categoryId: string | null, neighbors: ScopedChannelMoveNeighbors | null) {
      if (neighbors === null || inFlight.current) return;
      inFlight.current = true;
      setBusy(true);
      const result = await moveScopedChannelAction(
        scopedSpaceQueryStore,
        spaceId,
        channel.channelId,
        categoryId,
        neighbors,
      );
      inFlight.current = false;
      setBusy(false);
      if (result.ok) {
        // A move changes no permissions: a manager is asked whether the channel follows its new category.
        void askSync(channel, channel.categoryId, {
          categoryId,
          name: categories.find((category) => category.categoryId === categoryId)?.name ?? null,
        });
      }
      if (!result.ok) {
        toast.show({
          tone: "danger",
          title: text.moveFailed(channel.name),
          description: text.errorMessage(result.errorCode),
          dedupeKey: `scoped-move:${channel.channelId}`,
        });
        return;
      }
      announceMessage(text.channelMoved(channel.name));
      // The refetched list has committed: focus follows the row to its new place.
      window.requestAnimationFrame(() => focusChannelRow(spaceId, channel.channelId));
    }

    const targets: HubMenuItem[] = [];
    if (channel.categoryId !== null) {
      targets.push({
        id: "uncategorised",
        label: text.uncategorisedChannels,
        disabled: busy,
        onSelect: () => run(null, scopedChannelMoveToCategoryNeighbors(bucketOrder(null), channel.channelId)),
      });
    }
    for (const category of categories) {
      if (category.categoryId === channel.categoryId) continue;
      targets.push({
        id: category.categoryId,
        label: category.name,
        disabled: busy,
        onSelect: () =>
          run(
            category.categoryId,
            scopedChannelMoveToCategoryNeighbors(bucketOrder(category.categoryId), channel.channelId),
          ),
      });
    }

    const menuEntries: HubMenuEntry[] = [
      {
        id: "move-up",
        label: text.moveChannelUp,
        icon: <ChevronUp aria-hidden="true" />,
        disabled: busy || up === null,
        onSelect: () => run(channel.categoryId, up),
      },
      {
        id: "move-down",
        label: text.moveChannelDown,
        icon: <ChevronDown aria-hidden="true" />,
        disabled: busy || down === null,
        onSelect: () => run(channel.categoryId, down),
      },
    ];
    if (targets.length > 0) {
      menuEntries.push({
        kind: "submenu",
        id: "move-to",
        label: text.moveChannelToCategory,
        icon: <FolderInput aria-hidden="true" />,
        disabled: busy,
        items: targets,
      });
    }

    return {
      busy,
      ownIndex,
      moveUp: () => run(channel.categoryId, up),
      moveDown: () => run(channel.categoryId, down),
      moveTo: (categoryId: string | null, targetIndex: number) =>
        run(
          categoryId,
          scopedChannelMoveNeighbors(bucketOrder(categoryId), channel.channelId, targetIndex),
        ),
      targets,
      menuEntries,
    };
  }, [askSync, busy, categories, channel, groups, spaceId, text]);
}

/** Alt+ArrowUp/ArrowDown on a focused channel row moves it, the accessible
 * equivalent of dragging it (owner decision, 2026-09-28): no visible button,
 * same moves, same toast on failure and live-region announcement on success
 * (`useScopedChannelMoves`'s own `run`). */
export function handleChannelMoveKeyDown(event: KeyboardEvent<HTMLElement>, moves: ScopedChannelMoves): void {
  if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
  event.preventDefault();
  void (event.key === "ArrowUp" ? moves.moveUp() : moves.moveDown());
}

/** How far a press travels, in pixels, before it drags the row instead of clicking it. */
const DRAG_START_PX = 4;

/** How near the scrolling list's top or bottom edge, in pixels, a drag scrolls it. */
const DRAG_EDGE_PX = 32;

/** How far the list scrolls per frame while a drag rests at its edge. */
const DRAG_EDGE_STEP_PX = 8;

/** What a row's drag reports to the list that draws it. */
export interface RowDragEvents {
  /** The press travelled far enough to drag the row. */
  started(): void;
  /** Where the row would land now. */
  over(target: ScopedChannelDropTarget | null): void;
  /** The row was let go over `target`. */
  dropped(target: ScopedChannelDropTarget | null): void;
  /** The press is over, dragged or not. */
  ended(): void;
}

/**
 * Starts a channel row's drag from the row itself (owner decisions,
 * 2026-09-28): nothing on the row shows a move control, on hover, focus or
 * selection. Only the primary button starts it, and a press that travels
 * less than `DRAG_START_PX` stays a click: the link still opens the channel
 * and the voice row still joins. The row's own tools (the settings gear)
 * never start a drag. A screen-reader or keyboard-only reader reorders with
 * `handleChannelMoveKeyDown` or the row's context menu instead.
 *
 * The row drags across the whole list (0.0.1 test #25): into another
 * category, open or folded, and to any place in it (`followRowDrag`).
 *
 * On a touch screen a finger that goes down on a row would be scrolling the
 * list, so the drag waits for a long press (`scopedRowLongPress.ts`): a finger
 * that rests on the row starts it, and one that lets go without dragging opens
 * the row's menu instead, as a long press does elsewhere on a touch screen.
 */
export function startRowDrag(
  event: PointerEvent<HTMLElement>,
  list: HTMLElement,
  channelId: string,
  events: RowDragEvents,
): () => void {
  // Portal events follow React ancestry. Only a press in the row's DOM may lift it.
  if (event.button !== 0 || !(event.target instanceof Node) || !event.currentTarget.contains(event.target)) {
    return () => undefined;
  }
  if (event.target instanceof Element && event.target.closest('[data-part="tool"]') !== null) return () => undefined;
  const row = event.currentTarget;
  const down = event.nativeEvent;
  if (event.pointerType !== "touch") {
    return followRowDrag(list, row, channelId, down, events);
  }
  let dragged = false;
  return holdToDrag(
    row,
    down,
    () => dragged,
    () =>
      followRowDrag(list, row, channelId, down, {
        ...events,
        started() {
          dragged = true;
          events.started();
        },
      }),
  );
}

/** Whether the browser raised this context menu event for a touch, where a long press stands for the row's drag. */
export function isTouchContextMenu(event: { nativeEvent: Event }): boolean {
  const native: Event & { pointerType?: string } = event.nativeEvent;
  return native.pointerType === "touch";
}

/** The list's categories and their drawn rows, as a drag measures them. */
function dropZones(list: HTMLElement): ScopedChannelDropZone[] {
  const sections = list.querySelectorAll<HTMLElement>(
    '[data-scope="channel-list"][data-part="category"]',
  );
  return Array.from(sections, (section) => {
    const box = section.getBoundingClientRect();
    const rows = Array.from(
      section.querySelectorAll<HTMLElement>('[data-scope="channel-row"][data-part="root"]'),
    )
      // A folded category's rows are hidden and draw no box.
      .filter((row) => row.getClientRects().length > 0)
      .map((row) => {
        const rowBox = row.getBoundingClientRect();
        return { channelId: row.dataset.channelId ?? "", top: rowBox.top, bottom: rowBox.bottom };
      });
    const open = section.querySelector('[data-scope="disclosure"][data-state="open"]') !== null;
    return {
      categoryId: section.dataset.categoryId ?? null,
      top: box.top,
      bottom: box.bottom,
      open,
      rows,
    };
  });
}

/** The nearest ancestor of `element` that scrolls vertically, if any. */
function scrollingAncestor(element: HTMLElement): HTMLElement | null {
  for (let node = element.parentElement; node !== null; node = node.parentElement) {
    const overflow = getComputedStyle(node).overflowY;
    if ((overflow === "auto" || overflow === "scroll") && node.scrollHeight > node.clientHeight) {
      return node;
    }
  }
  return null;
}

/**
 * Follows the press `down` on `row` until it lets go: past `DRAG_START_PX`
 * the row lifts and follows the pointer, the list scrolls while the pointer
 * rests at its edge, and `events` hear where it would land. Escape puts the
 * row back without a move.
 */
function followRowDrag(
  list: HTMLElement,
  row: HTMLElement,
  channelId: string,
  down: globalThis.PointerEvent,
  events: RowDragEvents,
): () => void {
  const pointerId = down.pointerId;
  const origin = { x: down.clientX, y: down.clientY };
  const scroller = scrollingAncestor(list);
  const scrollStart = scroller?.scrollTop ?? 0;
  let pointerY = origin.y;
  let dragging = false;
  let finished = false;
  let target: ScopedChannelDropTarget | null = null;
  let frame = 0;

  function place() {
    const scrolled = (scroller?.scrollTop ?? 0) - scrollStart;
    row.style.transform = `translateY(${pointerY - origin.y + scrolled}px)`;
    target = scopedChannelDropTarget(dropZones(list), pointerY, channelId);
    events.over(target);
  }
  function scrollAtEdge() {
    if (scroller !== null) {
      const box = scroller.getBoundingClientRect();
      const step =
        pointerY < box.top + DRAG_EDGE_PX
          ? -DRAG_EDGE_STEP_PX
          : pointerY > box.bottom - DRAG_EDGE_PX
            ? DRAG_EDGE_STEP_PX
            : 0;
      const before = scroller.scrollTop;
      scroller.scrollTop += step;
      if (scroller.scrollTop !== before) place();
    }
    frame = window.requestAnimationFrame(scrollAtEdge);
  }
  function onMove(event: globalThis.PointerEvent) {
    if (event.pointerId !== pointerId) return;
    pointerY = event.clientY;
    if (!dragging) {
      if (Math.hypot(event.clientX - origin.x, event.clientY - origin.y) < DRAG_START_PX) return;
      dragging = true;
      events.started();
      frame = window.requestAnimationFrame(scrollAtEdge);
    }
    event.preventDefault();
    place();
  }
  function onEnd(event: globalThis.PointerEvent) {
    if (event.pointerId !== pointerId) return;
    finish(event.type === "pointerup");
  }
  function onKey(event: globalThis.KeyboardEvent) {
    if (!dragging || event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    finish(false);
  }
  function finish(drop: boolean) {
    if (finished) return;
    finished = true;
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onEnd);
    window.removeEventListener("pointercancel", onEnd);
    window.removeEventListener("keydown", onKey, true);
    window.cancelAnimationFrame(frame);
    row.style.transform = "";
    if (dragging) {
      // A mouse that dragged the row opens neither the channel nor the call when it lets go; a
      // held finger's click is `holdToDrag`'s to swallow.
      if (down.pointerType !== "touch") swallowNextClick(window);
      if (drop) events.dropped(target);
    }
    events.ended();
  }

  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onEnd);
  window.addEventListener("pointercancel", onEnd);
  window.addEventListener("keydown", onKey, true);
  return () => finish(false);
}

/** Opens `row`'s context menu at `point`, by the same event a right click raises, so the row's own handler answers. */
function openRowMenu(row: HTMLElement, point: { x: number; y: number }): void {
  const target = row.querySelector<HTMLElement>(
    '[data-scope="channel-row"][data-part="link"], [data-scope="voice-channel"][data-part="row"]',
  );
  target?.dispatchEvent(
    new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: point.x, clientY: point.y, button: 2 }),
  );
}

/**
 * Waits for the long press of `down`'s finger, then calls `follow` to drag the
 * row, and keeps the finger from scrolling the list until it lets go; a finger
 * that did not drag (`dragged`) opens the row's menu then.
 */
function holdToDrag(
  row: HTMLElement,
  down: globalThis.PointerEvent,
  dragged: () => boolean,
  follow: () => () => void,
): () => void {
  const pointerId = down.pointerId;
  let following: (() => void) | null = null;
  let disposed = false;
  const press = createRowLongPress(() => {
    stopWaiting();
    // From now on the finger drags instead of scrolling the list.
    window.addEventListener("touchmove", keepStill, { passive: false });
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);
    navigator.vibrate?.(12);
    following = follow();
  });

  function onMove(event: globalThis.PointerEvent) {
    if (event.pointerId === pointerId) press.move({ x: event.clientX, y: event.clientY });
  }
  function onEnd(event: globalThis.PointerEvent) {
    if (event.pointerId !== pointerId) return;
    press.end();
    stopWaiting();
  }
  function stopWaiting() {
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onEnd);
    window.removeEventListener("pointercancel", onEnd);
  }
  function keepStill(event: TouchEvent) {
    if (event.cancelable) event.preventDefault();
  }
  function release(event: globalThis.PointerEvent) {
    if (event.pointerId !== pointerId) return;
    window.removeEventListener("touchmove", keepStill);
    window.removeEventListener("pointerup", release);
    window.removeEventListener("pointercancel", release);
    if (event.type !== "pointerup") return;
    // A finger that held the row opens neither the channel nor the call when it lets go.
    swallowNextClick(window);
    if (!dragged()) openRowMenu(row, { x: event.clientX, y: event.clientY });
  }

  press.down({ x: down.clientX, y: down.clientY });
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onEnd);
  window.addEventListener("pointercancel", onEnd);
  return () => {
    if (disposed) return;
    disposed = true;
    press.end();
    stopWaiting();
    window.removeEventListener("touchmove", keepStill);
    window.removeEventListener("pointerup", release);
    window.removeEventListener("pointercancel", release);
    following?.();
    following = null;
  };
}

/** Focuses a channel row's link (a voice row's first control) in the Space's list, wherever it now sits. */
function focusChannelRow(spaceId: string, channelId: string): void {
  const row = document.querySelector<HTMLElement>(
    `[data-scope="channel-row"][data-space-id="${CSS.escape(spaceId)}"][data-channel-id="${CSS.escape(channelId)}"]`,
  );
  row?.querySelector<HTMLElement>('[data-part="link"], a[href], button')?.focus();
}

