import type { DragControls } from "motion/react";
import { ChevronDown, ChevronUp, FolderInput } from "lucide-react";
import { useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import type { HubMenuEntry, HubMenuItem } from "../../shared/ui/primitive/menuModel";

import { moveScopedChannelAction } from "./scopedCategoryActions";
import {
  scopedChannelMoveDownNeighbors,
  scopedChannelMoveNeighbors,
  scopedChannelMoveToCategoryNeighbors,
  scopedChannelMoveUpNeighbors,
  type ScopedChannelMoveNeighbors,
} from "./scopedChannelOrder";
import { createRowLongPress, swallowNextClick } from "./scopedRowLongPress";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import type { ScopedChannelGroup } from "./scopedSpaceViewModel";

export interface ScopedChannelMoves {
  busy: boolean;
  /** This channel's index in its own category's current, authoritative order (not the drag preview). */
  ownIndex: number;
  moveUp(): Promise<void>;
  moveDown(): Promise<void>;
  /** Places the channel at `targetIndex` of its own category's current order (a drag-and-drop drop). */
  moveToIndex(targetIndex: number): Promise<void>;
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
      moveToIndex: (targetIndex: number) =>
        run(channel.categoryId, scopedChannelMoveNeighbors(own, channel.channelId, targetIndex)),
      targets,
      menuEntries,
    };
  }, [busy, categories, channel, groups, spaceId, text]);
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

/** What a row tells a held touch when it lets go. */
export interface RowHold {
  /** Whether Motion started dragging the row since the press began. */
  dragged(): boolean;
}

/**
 * Starts a channel row's drag from the row itself (owner decisions,
 * 2026-09-28): nothing on the row shows a move control, on hover, focus or
 * selection. Only the primary button starts it, and Motion's pan threshold
 * keeps a click a click: the link still opens the channel and the voice row
 * still joins. The row's own tools (the settings gear) never start a drag.
 * A screen-reader or keyboard-only reader reorders with
 * `handleChannelMoveKeyDown` or the row's context menu instead.
 *
 * On a touch screen a finger that goes down on a row would be scrolling the
 * list, so the drag waits for a long press (`scopedRowLongPress.ts`): a finger
 * that rests on the row starts it, and one that lets go without dragging opens
 * the row's menu instead, as a long press does elsewhere on a touch screen.
 */
export function startRowDrag(
  event: PointerEvent<HTMLElement>,
  controls: DragControls,
  hold: RowHold,
): void {
  if (event.button !== 0) return;
  if (event.target instanceof Element && event.target.closest('[data-part="tool"]') !== null) return;
  if (event.pointerType === "touch") {
    holdToDrag(event.currentTarget, event.nativeEvent, controls, hold);
    return;
  }
  controls.start(event);
}

/** Whether the browser raised this context menu event for a touch, where a long press stands for the row's drag. */
export function isTouchContextMenu(event: { nativeEvent: Event }): boolean {
  const native: Event & { pointerType?: string } = event.nativeEvent;
  return native.pointerType === "touch";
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

/** Waits for the long press of `down`'s finger, starts the drag then, and follows the finger until it lets go. */
function holdToDrag(
  row: HTMLElement,
  down: globalThis.PointerEvent,
  controls: DragControls,
  hold: RowHold,
): void {
  const pointerId = down.pointerId;
  const press = createRowLongPress(() => {
    stopWaiting();
    // From now on the finger drags instead of scrolling the list.
    window.addEventListener("touchmove", keepStill, { passive: false });
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);
    navigator.vibrate?.(12);
    controls.start(down);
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
    if (!hold.dragged()) openRowMenu(row, { x: event.clientX, y: event.clientY });
  }

  press.down({ x: down.clientX, y: down.clientY });
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onEnd);
  window.addEventListener("pointercancel", onEnd);
}

/** Focuses a channel row's link (a voice row's first control) in the Space's list, wherever it now sits. */
function focusChannelRow(spaceId: string, channelId: string): void {
  const row = document.querySelector<HTMLElement>(
    `[data-scope="channel-row"][data-space-id="${CSS.escape(spaceId)}"][data-channel-id="${CSS.escape(channelId)}"]`,
  );
  row?.querySelector<HTMLElement>('[data-part="link"], a[href], button')?.focus();
}

