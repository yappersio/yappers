import { useMemo } from "react";
import type { ContactSnapshot } from "../../bridge/backend";
import { useDmSummaries } from "../messages/useDmSummaries";
import { useI18n } from "../../i18n/I18nProvider";
import { friendName } from "../people/personName";
import { withoutPreviewSecrets } from "../messageBody/previewText";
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
  const previewLabels = messages.notifications.toast;
  return useMemo(() => [
    ...contacts.filter(c => c.state === "accepted").map<ChatRow>(c => {
      const summary = summaries[c.accountId];
      return { key: `dm:${c.accountId}`, name: friendName(c, messages),
        preview: summary?.preview == null ? null : withoutPreviewSecrets(summary.preview, previewLabels, true),
        updatedAt: summary?.updatedAt ?? null,
        unread: summary?.unread ?? null, partial: summary?.unreadPartial ?? true, locked: summary?.locked === true };
    }),
    ...data.groups.map<ChatRow>(g => { const message = data.previews[g.groupId]; return { key: `group:${g.groupId}`,
      name: label(g), preview: message?.content.kind === "available" && message.content.text !== null
        ? withoutPreviewSecrets(message.content.text, previewLabels, false) : null,
      updatedAt: g.lastActivityMs, unread: g.unreadCount, partial: g.unreadPartial, locked: g.locked }; }),
  ], [contacts, messages, summaries, data, label, previewLabels]);
}
