// The two ways a channel's permissions change against its category (0.0.1 test #39), each asked
// first because it changes what members may do: "Sync with category" (the channel follows the live
// category it sits in) and "Keep as own" (what applies now becomes the channel's own). One owner of
// both questions for the channel's menu and settings, so both say and do the same.

import { useCallback, useMemo } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import {
  keepOwnScopedChannelPermissionsAction,
  syncScopedChannelPermissionsAction,
} from "./scopedChannelPermissionsActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export interface ScopedChannelPermissionChanges {
  /** Asks, then makes the channel follow `categoryName`, the category it sits in. */
  sync(channelId: string, channelName: string, categoryName: string): void;
  /** Asks, then makes what applies to the channel its own rules. */
  keepOwn(channelId: string, channelName: string): void;
}

export function useScopedChannelPermissionChanges(spaceId: string): ScopedChannelPermissionChanges {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  const sync = useCallback(
    (channelId: string, channelName: string, categoryName: string) => {
      void confirm({
        title: text.syncWithCategoryTitle(channelName, categoryName),
        description: text.syncWithCategoryDetail,
        confirmLabel: text.syncWithCategoryConfirm,
        action: async () => {
          const result = await syncScopedChannelPermissionsAction(scopedSpaceQueryStore, spaceId, channelId);
          if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
          toast.show({ tone: "positive", title: text.syncedWithCategoryToast });
          return { ok: true };
        },
      });
    },
    [confirm, spaceId, text],
  );
  const keepOwn = useCallback(
    (channelId: string, channelName: string) => {
      void confirm({
        title: text.keepOwnTitle(channelName),
        description: text.keepOwnDetail,
        confirmLabel: text.keepOwn,
        action: async () => {
          const result = await keepOwnScopedChannelPermissionsAction(scopedSpaceQueryStore, spaceId, channelId);
          if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
          toast.show({ tone: "positive", title: text.keptOwnToast });
          return { ok: true };
        },
      });
    },
    [confirm, spaceId, text],
  );
  return useMemo(() => ({ sync, keepOwn }), [keepOwn, sync]);
}
