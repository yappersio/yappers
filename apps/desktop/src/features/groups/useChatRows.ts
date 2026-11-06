import { useMemo } from "react";
import type { ContactSnapshot } from "../../bridge/backend";
import { useDmSummaries } from "../messages/useDmSummaries";
import { shortId } from "../../shared/format/shortId";
import { useGroups, type GroupData } from "./groupData";
import type { ChatRow } from "./chatModel";
export function useChatRows(accountId: string, contacts: readonly ContactSnapshot[]): readonly ChatRow[] {
  const { summaries } = useDmSummaries(accountId, contacts, true);
  const data = useGroups(accountId);
  return useMemo(() => [
    ...contacts.filter(c=>c.state==="accepted").map<ChatRow>(c=>({ key:`dm:${c.accountId}`, name:c.profile?.displayName ?? shortId(c.accountId),
      preview:summaries[c.accountId]?.preview ?? null, updatedAt:summaries[c.accountId]?.updatedAt ?? null, unread:summaries[c.accountId]?.unread ?? null, partial:summaries[c.accountId]?.unreadPartial ?? true })),
    ...groupChatRows(data),
  ],[contacts,summaries,data]);
}
/** The groups as chat rows: the newest readable message as the preview. */
export function groupChatRows(data: Pick<GroupData, "groups" | "previews">): ChatRow[] {
  return data.groups.map<ChatRow>(g=> { const message = data.previews[g.groupId]; return { key:`group:${g.groupId}`,name:g.name, preview:message?.content.kind==="available" ? message.content.text : null,
    updatedAt:g.lastActivityMs,unread:g.unreadCount,partial:g.unreadPartial }; });
}
