// "Sync with category" (0.0.1 test #39): asks first, because the channel's own permission rules
// are replaced by its category's, then clears them. One owner of the question for the channel's
// menu and its settings, so both say and do the same.

import { useCallback } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import { syncScopedChannelPermissionsAction } from "./scopedChannelPermissionsActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Returns the question: `(channelId, channelName, categoryName)` asks, and syncs once confirmed. */
export function useScopedSyncChannelPermissions(
  spaceId: string,
): (channelId: string, channelName: string, categoryName: string) => void {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  return useCallback(
    (channelId, channelName, categoryName) => {
      void confirm({
        title: text.syncWithCategoryTitle(channelName, categoryName),
        description: text.syncWithCategoryDetail,
        confirmLabel: text.syncWithCategoryConfirm,
        action: async () => {
          const result = await syncScopedChannelPermissionsAction(
            scopedSpaceQueryStore,
            spaceId,
            channelId,
          );
          if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
          toast.show({ tone: "positive", title: text.syncedWithCategoryToast });
          return { ok: true };
        },
      });
    },
    [confirm, spaceId, text],
  );
}
