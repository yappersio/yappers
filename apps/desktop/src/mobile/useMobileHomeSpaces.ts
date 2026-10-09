import { useMemo } from "react";
import { useUnreadSpaces } from "../features/home/useUnreadSpaces";

/** Desktop Home's unread feed, with the Spaces that hold confirmed mentions listed apart. */
export function useMobileHomeSpaces(accountId: string) {
  const { rows, loading, failed } = useUnreadSpaces(accountId);
  const mentions = useMemo(() => rows.flatMap(row => {
    const channel = row.channels.find(candidate => candidate.mentions > 0);
    return channel && row.mentionCount !== null && row.mentionCount > 0 ? [{ spaceId: row.spaceId, name: row.name, channelId: channel.channelId, count: row.mentionCount, partial: row.mentionsPartial === true }] : [];
  }), [rows]);
  return { rows, mentions, failed, loading };
}
