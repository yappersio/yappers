import { CircleHelp, RefreshCw } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";

import type { ScopedChannelSyncInfo } from "./ScopedChannelPermissionsSection";

/**
 * Where a channel in a category stands against the category's permission rules (0.0.1 test #39):
 * "Synced with <category>" while it follows them, "Own permissions" while it keeps rules of its
 * own, with a (?) saying what that means and, once it has its own, Sync with category as the
 * way back. The state text is left, the control right.
 */
export function ScopedChannelSyncRow({ sync }: { sync: ScopedChannelSyncInfo }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  return (
    <div data-scope="space-channel-permissions" data-part="sync" data-synced={sync.synced ? "" : undefined}
      className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-sync"
    >
      <span data-scope="space-channel-permissions" data-part="sync-state" data-type="row-title" data-user-text=""
        className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-sync-state"
      >
        {sync.synced ? text.permissionsSyncedWith(sync.categoryName) : text.permissionsOwn}
      </span>
      <HubIconButton
        size="xs"
        label={sync.synced ? text.permissionsSyncedTip : text.permissionsOwnTip}
        icon={<CircleHelp aria-hidden="true" />}
      />
      {!sync.synced && (
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<RefreshCw aria-hidden="true" size={14} />}
          onClick={sync.onSync}
        >
          {text.syncWithCategory}
        </HubButton>
      )}
    </div>
  );
}
