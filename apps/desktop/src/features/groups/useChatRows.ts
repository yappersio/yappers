import { useMemo } from "react";
import { useStore } from "zustand";
import type { ContactSnapshot } from "../../bridge/backend";
import { useDmSummaries } from "../messages/useDmSummaries";
import { useI18n } from "../../i18n/I18nProvider";
import { friendName } from "../people/personName";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { useGroups } from "./groupData";
import { loadedGroupMembers, memberNamesLabel } from "./groupMembers";
import { useGroupsCopy } from "./groupsCopy";
import type { ChatRow } from "./chatModel";

/**
 * Every chat of the one Chats list: accepted friends and groups. A group without a name of its own
 * goes by its members' names (#114), from the members this device already holds; a display name
 * only, nothing is written.
 */
export function useChatRows(accountId: string, contacts: readonly ContactSnapshot[]): readonly ChatRow[] {
  const { summaries } = useDmSummaries(accountId, contacts, true);
  const data = useGroups(accountId);
  const { messages } = useI18n();
  const copy = useGroupsCopy();
  const friends = useMemo(() => new Map(contacts.filter(c => c.state === "accepted").map(c => [c.accountId, friendName(c, messages)])),
    [contacts, messages]);
  const unnamed = useMemo(() => data.groups.filter(g => g.name.trim() === "").map(g => g.groupId), [data.groups]);
  // One string per held state, so the list re-renders only when one of these names changes.
  const fallback = useStore(scopedSpaceQueryStore, state => JSON.stringify(unnamed.map(id =>
    memberNamesLabel(loadedGroupMembers(state, accountId, id), m => friends.get(m.accountId) ?? m.displayName))));
  return useMemo(() => {
    const names = new Map(unnamed.map((id, index) => [id, (JSON.parse(fallback) as (string | null)[])[index] ?? copy.untitled]));
    return [
      ...contacts.filter(c => c.state === "accepted").map<ChatRow>(c => ({ key: `dm:${c.accountId}`, name: friends.get(c.accountId)!,
        preview: summaries[c.accountId]?.preview ?? null, updatedAt: summaries[c.accountId]?.updatedAt ?? null,
        unread: summaries[c.accountId]?.unread ?? null, partial: summaries[c.accountId]?.unreadPartial ?? true })),
      ...data.groups.map<ChatRow>(g => { const message = data.previews[g.groupId]; return { key: `group:${g.groupId}`,
        name: names.get(g.groupId) ?? g.name, preview: message?.content.kind === "available" ? message.content.text : null,
        updatedAt: g.lastActivityMs, unread: g.unreadCount, partial: g.unreadPartial }; }),
    ];
  }, [contacts, friends, summaries, data, unnamed, fallback, copy.untitled]);
}
