// Keeps the unread count on the app's icon current (plan slice T5): recounts (`unreadBadge.ts`)
// whenever a Space list or a channel list, a direct conversation or a mute changes, and hands the
// count to the badge, which writes only what changed. A window shown again from the tray has it
// written anew. Stopping clears the icon.

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { dmSummaryStore } from "../../features/messages/useDmSummaries";
import { unreadDmSummaries } from "../../features/messages/dmSummaryModel";
import { chatLockStore } from "../../features/chatLock/chatLockStore";
import { unreadBadgeCount } from "./unreadBadge";
import type { Watcher, WatcherContext } from "./watcherContext";

export function createBadgeWatcher(context: WatcherContext): Watcher {
  const { deps } = context;

  function count(): number {
    const entries = deps.queryStore.getState().entries;
    const list = entries[SCOPED_SPACE_LIST_KEY];
    const channelLists = new Map<string, readonly ScopedChannelSummary[]>();
    for (const entry of Object.values(entries)) {
      if (entry.kind === "channels") channelLists.set(entry.spaceId, entry.channels);
    }
    const summaries = dmSummaryStore.getState();
    const locked = Object.values(summaries.entries).filter((entry) => entry.locked);
    const lock = chatLockStore.getState();
    return unreadBadgeCount({
      spaces: list?.kind === "spaceList" ? list.spaces : [],
      channelLists,
      directUnread: summaries.accountId === context.accountId ? unreadDmSummaries(summaries.entries) : 0,
      lockedUnread: locked.reduce((total, entry) => total + entry.unread, 0),
      lockedHidden: lock.status !== null && lock.status.entryUnread === null && lock.status.locked.length > 0,
      preferences: context.preferences(),
    });
  }

  return {
    start() {
      const update = () => {
        const value = count();
        deps.badge.update(value);
        deps.unread?.(value);
      };
      update();
      const stops = [
        deps.queryStore.subscribe(update),
        dmSummaryStore.subscribe(update),
        deps.preferences.subscribe(update),
        deps.environment.onWindowShown(() => deps.badge.refresh()),
      ];
      return () => {
        for (const stop of stops) stop();
        deps.badge.clear();
      };
    },
  };
}
