// After a channel moves into another category (0.0.1 test #39): a move never changes who may do
// what, so a reader who manages roles is asked whether the channel should now follow its new
// category's settings or keep its permissions. Nothing is ever synced or detached unasked, and
// nothing is asked when the answer would change nothing: no category to follow (the uncategorised
// bucket), or the channel follows that category already.

import { useCallback } from "react";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import { fetchScopedChannelPermissions } from "./scopedChannelPermissionsQuery";
import { syncScopedChannelPermissionsAction } from "./scopedChannelPermissionsActions";
import { scopedChannelAsksSyncAfterMove } from "./scopedChannelPermissionsModel";
import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelPermissionsKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Returns the question: `(channel, fromCategoryId, to)` asks about a channel that has just moved. */
export function useScopedMoveSyncQuestion(
  spaceId: string,
): (
  channel: Pick<ScopedChannelSummary, "channelId" | "name">,
  fromCategoryId: string | null,
  to: { categoryId: string | null; name: string | null },
) => Promise<void> {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  return useCallback(
    async (channel, fromCategoryId, to) => {
      if (to.categoryId === null || to.name === null || to.categoryId === fromCategoryId) return;
      const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
      const space = list?.kind === "spaceList" ? (list.spaces.find((item) => item.spaceId === spaceId) ?? null) : null;
      if (!scopedSpaceCapabilities(space).manageRoles) return;
      await fetchScopedChannelPermissions(scopedSpaceQueryStore, spaceId, channel.channelId);
      const entry = scopedSpaceQueryStore.getState().entries[scopedChannelPermissionsKey(spaceId, channel.channelId)];
      const permissions = entry?.kind === "channelPermissions" ? entry.permissions : null;
      if (!scopedChannelAsksSyncAfterMove(true, fromCategoryId, to.categoryId, permissions?.source?.categoryId ?? null)) {
        return;
      }
      const categoryName = to.name;
      void confirm({
        title: text.moveSyncTitle(categoryName),
        description: text.moveSyncDetail,
        confirmLabel: text.syncWithCategory,
        cancelLabel: text.moveKeepPermissions,
        action: async () => {
          const result = await syncScopedChannelPermissionsAction(scopedSpaceQueryStore, spaceId, channel.channelId);
          if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
          toast.show({ tone: "positive", title: text.syncedWithCategoryToast });
          return { ok: true };
        },
      });
    },
    [confirm, spaceId, text],
  );
}
