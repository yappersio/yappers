import { CircleHelp, RefreshCw } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";

import type { ScopedChannelSyncInfo } from "./ScopedChannelPermissionsSection";

/**
 * What a channel's permissions follow (0.0.1 test #39): "Synced with <category>" while it follows
 * the category it sits in, "Own permissions" while it keeps rules of its own, "Follows <name>"
 * (with "(deleted)") while it follows another or a deleted category -- with a (?) saying a channel
 * follows a category only after "apply". Sync with category and Keep as own are the ways to change
 * that. The state text is left, the controls right.
 */
export function ScopedChannelSyncRow({ sync }: { sync: ScopedChannelSyncInfo }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const { standing } = sync;
  const label =
    standing.kind === "synced"
      ? text.permissionsSyncedWith(standing.name)
      : standing.kind === "follows"
        ? text.permissionsFollows(standing.name, standing.archived)
        : text.permissionsOwn;
  return (
    <div data-scope="space-channel-permissions" data-part="sync" data-standing={standing.kind}
      className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-sync"
    >
      <span data-scope="space-channel-permissions" data-part="sync-state" data-type="row-title" data-user-text=""
        className="hub-has-scope hub-scope-space-channel-permissions hub-has-part hub-part-sync-state"
      >
        {label}
      </span>
      <HubIconButton size="xs" label={text.permissionsFollowTip} icon={<CircleHelp aria-hidden="true" />} />
      {sync.syncWith !== null && (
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
      {standing.kind === "follows" && (
        <HubButton type="button" variant="secondary" size="sm" onClick={sync.onKeepOwn}>
          {text.keepOwn}
        </HubButton>
      )}
    </div>
  );
}
