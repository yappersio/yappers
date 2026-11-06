import { useMemo } from "react";
import type { ContactSnapshot } from "../../bridge/backend";
import { useDmSummaries } from "../messages/useDmSummaries";
import { useI18n } from "../../i18n/I18nProvider";
import { friendName } from "../people/personName";
import { useGroups } from "./groupData";
import { useGroupLabel } from "./groupMembers";
import type { ChatRow } from "./chatModel";

/**
 * Every chat of the one Chats list: accepted friends and groups. A group without a name of its own
 * goes by its members' names (#114), from the members its group info previews, so the list names
 * it on first load; a display name only, nothing is written.
 */
export function useChatRows(accountId: string, contacts: readonly ContactSnapshot[]): readonly ChatRow[] {
  const { summaries } = useDmSummaries(accountId, contacts, true);
  const data = useGroups(accountId);
  const { messages } = useI18n();
  const label = useGroupLabel();
  return useMemo(() => [
    ...contacts.filter(c => c.state === "accepted").map<ChatRow>(c => ({ key: `dm:${c.accountId}`, name: friendName(c, messages),
      preview: summaries[c.accountId]?.preview ?? null, updatedAt: summaries[c.accountId]?.updatedAt ?? null,
      unread: summaries[c.accountId]?.unread ?? null, partial: summaries[c.accountId]?.unreadPartial ?? true })),
    ...data.groups.map<ChatRow>(g => { const message = data.previews[g.groupId]; return { key: `group:${g.groupId}`,
      name: label(g), preview: message?.content.kind === "available" ? message.content.text : null,
      updatedAt: g.lastActivityMs, unread: g.unreadCount, partial: g.unreadPartial }; }),
  ], [contacts, messages, summaries, data, label]);
}
