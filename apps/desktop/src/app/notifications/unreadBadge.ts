// The unread count on the taskbar or dock icon (plan slice T5). Pure: the same numbers the
// switcher and the Messages entry already show, added up. Unread messages in the text channels of
// every Space the account is a member of (from the channel lists this session has cached, the
// switcher's idle prefetch having fetched them), without those of a muted Space or channel, plus
// the unread incoming direct messages of the conversations this session has loaded. Do Not Disturb
// leaves it alone: it silences what interrupts, not what counts. The count never claims more than
// the app knows, so a Space whose list is not cached adds nothing yet.

import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { spaceUnread } from "../shell/switcherModel";
import {
  isChannelMuted,
  isSpaceMuted,
  type NotificationPreferences,
} from "./notificationPreferences";

export interface UnreadBadgeInput {
  spaces: readonly ScopedSpaceSummary[];
  /** The channel lists this session has cached, by Space id. */
  channelLists: ReadonlyMap<string, readonly ScopedChannelSummary[]>;
  /** Unread incoming direct messages (`unreadDirectMessages`). */
  directUnread: number;
  /** #173: unread in locked chats whose entry is visible; counted on the Locked toggle. */
  lockedUnread?: number;
  /** #173: the Locked chats entry is hidden, so locked chats count in no badge. */
  lockedHidden?: boolean;
  preferences: NotificationPreferences;
}

export function unreadBadgeCount(input: UnreadBadgeInput): number {
  const { preferences } = input;
  let total = Math.max(0, Math.floor(input.directUnread));
  for (const space of input.spaces) {
    if (!space.isMember || space.archived || isSpaceMuted(preferences, space.spaceId)) continue;
    const channels = input.channelLists.get(space.spaceId);
    if (channels === undefined) continue;
    const audible = channels.filter(
      (channel) => !isChannelMuted(preferences, space.spaceId, channel.channelId),
    );
    total += spaceUnread(audible) ?? 0;
  }
  // #173: with the Locked chats entry hidden, a locked chat's unread is counted nowhere.
  if (input.lockedHidden === true) total = Math.max(0, total - (input.lockedUnread ?? 0));
  return total;
}
