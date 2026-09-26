import { ChevronDown, ChevronUp, FolderInput } from "lucide-react";
import { useMemo, useRef, useState } from "react";

import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubContextMenuLayer } from "../../shared/ui/primitive/HubMenu";
import { HubToolbar, type HubToolbarItem } from "../../shared/ui/primitive/HubToolbar";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import type { HubMenuEntry, HubMenuItem } from "../../shared/ui/primitive/menuModel";

import { moveScopedChannelAction } from "./scopedCategoryActions";
import {
  scopedChannelMoveDownNeighbors,
  scopedChannelMoveToCategoryNeighbors,
  scopedChannelMoveUpNeighbors,
  type ScopedChannelMoveNeighbors,
} from "./scopedChannelOrder";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import type { ScopedChannelGroup } from "./scopedSpaceViewModel";

export interface ScopedChannelMoves {
  busy: boolean;
  canMoveUp: boolean;
  canMoveDown: boolean;
  moveUp(): Promise<void>;
  moveDown(): Promise<void>;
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
      canMoveUp: up !== null,
      canMoveDown: down !== null,
      moveUp: () => run(channel.categoryId, up),
      moveDown: () => run(channel.categoryId, down),
      targets,
      menuEntries,
    };
  }, [busy, categories, channel, groups, spaceId, text]);
}

/** Focuses a channel row's link (a voice row's first control) in the Space's list, wherever it now sits. */
function focusChannelRow(spaceId: string, channelId: string): void {
  const row = document.querySelector<HTMLElement>(
    `[data-scope="channel-row"][data-space-id="${CSS.escape(spaceId)}"][data-channel-id="${CSS.escape(channelId)}"]`,
  );
  row?.querySelector<HTMLElement>('[data-part="link"], a[href], button')?.focus();
}

/**
 * The row's hover and focus toolbar of moves (design-system 10.2): an
 * overlay at the row's end that takes no space, so showing it never changes
 * the row's height. One tab stop; arrow keys move inside it.
 */
export function ScopedChannelMoveControls({ channelName, moves }: { channelName: string; moves: ScopedChannelMoves }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [menu, setMenu] = useState<{ x: number; y: number; anchor: HTMLElement } | null>(null);
  const items: HubToolbarItem[] = [
    {
      id: "up",
      disabled: moves.busy || !moves.canMoveUp,
      content: (
        <HubIconButton
          label={text.moveChannelUp}
          size="xs"
          disabled={moves.busy || !moves.canMoveUp}
          icon={<ChevronUp aria-hidden="true" />}
          onClick={() => void moves.moveUp()}
        />
      ),
    },
    {
      id: "down",
      disabled: moves.busy || !moves.canMoveDown,
      content: (
        <HubIconButton
          label={text.moveChannelDown}
          size="xs"
          disabled={moves.busy || !moves.canMoveDown}
          icon={<ChevronDown aria-hidden="true" />}
          onClick={() => void moves.moveDown()}
        />
      ),
    },
  ];
  if (moves.targets.length > 0) {
    items.push({
      id: "to",
      disabled: moves.busy,
      content: (
        <HubIconButton
          label={text.moveChannelToCategory}
          size="xs"
          disabled={moves.busy}
          aria-haspopup="menu"
          aria-expanded={menu !== null}
          icon={<FolderInput aria-hidden="true" />}
          onClick={(event) => {
            const anchor = event.currentTarget;
            const rect = anchor.getBoundingClientRect();
            setMenu({ x: rect.left, y: rect.bottom, anchor });
          }}
        />
      ),
    });
  }
  return (
    <div data-scope="channel-row" data-part="moves">
      <HubToolbar items={items} label={text.moveChannelToolbar(channelName)} />
      {menu !== null && (
        <HubContextMenuLayer
          label={text.moveChannelToCategory}
          items={moves.targets}
          position={{ x: menu.x, y: menu.y }}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
    </div>
  );
}
