import { ChevronDown, ChevronUp, Folder } from "lucide-react";
import { useState } from "react";

import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubMenu, type HubMenuItem } from "../../shared/ui/primitive/HubMenu";

import { moveScopedChannelAction } from "./scopedCategoryActions";
import {
  scopedChannelMoveDownNeighbors,
  scopedChannelMoveToCategoryNeighbors,
  scopedChannelMoveUpNeighbors,
  type ScopedChannelMoveNeighbors,
} from "./scopedChannelOrder";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import type { ScopedChannelGroup } from "./scopedSpaceViewModel";

/**
 * Owner-only reorder controls for one channel row (ADR 0055 plan slice
 * S7b2c, brief item 5): move up/down within its current category bucket,
 * or move to a different category (including back to uncategorised).
 * Keyboard-accessible buttons and a `HubMenu`, no drag and drop, matching
 * the brief's own "keyboard-accessible 'move up/down' and 'move to
 * category' actions are enough".
 */
export function ScopedChannelMoveControls({
  spaceId,
  channel,
  categories,
  groups,
}: {
  spaceId: string;
  channel: ScopedChannelSummary;
  categories: readonly ScopedCategorySummary[];
  groups: readonly ScopedChannelGroup[];
}) {
  const { messages } = useI18n();
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);

  function bucketOrder(categoryId: string | null): string[] {
    const group = groups.find((candidate) => (candidate.category?.categoryId ?? null) === categoryId);
    return group?.channels.map((entry) => entry.channelId) ?? [];
  }

  const ownBucketOrder = bucketOrder(channel.categoryId);
  const upNeighbors = scopedChannelMoveUpNeighbors(ownBucketOrder, channel.channelId);
  const downNeighbors = scopedChannelMoveDownNeighbors(ownBucketOrder, channel.channelId);

  async function runMove(categoryId: string | null, neighbors: ScopedChannelMoveNeighbors) {
    setBusy(true);
    setErrorCode(null);
    const result = await moveScopedChannelAction(
      scopedSpaceQueryStore,
      spaceId,
      channel.channelId,
      categoryId,
      neighbors,
    );
    setBusy(false);
    if (!result.ok) setErrorCode(result.errorCode);
  }

  function handleMoveUp() {
    if (upNeighbors !== null) void runMove(channel.categoryId, upNeighbors);
  }

  function handleMoveDown() {
    if (downNeighbors !== null) void runMove(channel.categoryId, downNeighbors);
  }

  const moveToItems: HubMenuItem[] = [];
  if (channel.categoryId !== null) {
    moveToItems.push({
      id: "uncategorised",
      label: messages.scopedSpaces.uncategorisedChannels,
      onSelect: () =>
        runMove(null, scopedChannelMoveToCategoryNeighbors(bucketOrder(null), channel.channelId)),
    });
  }
  for (const category of categories) {
    if (category.categoryId === channel.categoryId) continue;
    moveToItems.push({
      id: category.categoryId,
      label: category.name,
      onSelect: () =>
        runMove(
          category.categoryId,
          scopedChannelMoveToCategoryNeighbors(bucketOrder(category.categoryId), channel.channelId),
        ),
    });
  }

  return (
    <div className="scoped-channel-move-controls">
      <HubIconButton
        label={messages.scopedSpaces.moveChannelUp}
        size="compact"
        disabled={busy || upNeighbors === null}
        onClick={handleMoveUp}
      >
        <ChevronUp aria-hidden="true" size={13} />
      </HubIconButton>
      <HubIconButton
        label={messages.scopedSpaces.moveChannelDown}
        size="compact"
        disabled={busy || downNeighbors === null}
        onClick={handleMoveDown}
      >
        <ChevronDown aria-hidden="true" size={13} />
      </HubIconButton>
      {moveToItems.length > 0 && (
        <HubMenu
          label={messages.scopedSpaces.moveChannelToCategory}
          items={moveToItems}
          trigger={{ kind: "icon", icon: <Folder aria-hidden="true" size={13} />, size: "compact" }}
        />
      )}
      {errorCode !== null && (
        <span className="scoped-channel-move-error" role="alert">
          {messages.scopedSpaces.errorMessage(errorCode)}
        </span>
      )}
    </div>
  );
}
