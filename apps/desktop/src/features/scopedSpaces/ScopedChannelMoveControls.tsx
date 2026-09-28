import { ChevronDown, ChevronUp, FolderInput, GripVertical } from "lucide-react";
import { useMemo, useRef, useState, type KeyboardEvent, type PointerEventHandler } from "react";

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
 * The owner's moves for one channel row (design-system 10.2): up and down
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

/**
 * The pointer-only affordance that starts a channel row's drag (owner
 * decision, 2026-09-28): shown on the row's hover/focus, never the row
 * itself, so the row's own link keeps its ordinary click and nothing sits
 * over the channel name at rest. Decorative only (`aria-hidden`, no tab
 * stop): a screen-reader or keyboard-only reader reorders with
 * `handleChannelMoveKeyDown` or the row's context menu instead, both of
 * which this handle takes no part in.
 */
export function ChannelDragHandle({ onPointerDown }: { onPointerDown: PointerEventHandler<HTMLSpanElement> }) {
  return (
    <span
      aria-hidden="true"
      tabIndex={-1}
      data-scope="channel-row"
      data-part="drag-handle"
      onPointerDown={onPointerDown}
    >
      <GripVertical aria-hidden="true" size={14} />
    </span>
  );
}

/** Focuses a channel row's link (a voice row's first control) in the Space's list, wherever it now sits. */
function focusChannelRow(spaceId: string, channelId: string): void {
  const row = document.querySelector<HTMLElement>(
    `[data-scope="channel-row"][data-space-id="${CSS.escape(spaceId)}"][data-channel-id="${CSS.escape(channelId)}"]`,
  );
  row?.querySelector<HTMLElement>('[data-part="link"], a[href], button')?.focus();
}

