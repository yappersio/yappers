import { ChatList } from "../groups/ChatList";
import "../../mobile/MobileMessages.css";

import { NavSlot } from "../../app/shell/RegionSlots";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";

export type MessagesNavActive =
  | { type: "classic"; peerAccountId: string | null }
  | { type: "group"; groupId: string | null };

/**
 * The Messages drawer (design-system 9.6, 10.9): the one Chats list -- friends and groups together,
 * one search (test 0.0.1 #73, #114) -- whichever conversation is open. A normal click on a friend
 * opens the inbox through the peer portal; an explicit context action opens a Workspace view.
 */
export function MessagesNav({
  accountId,
  contacts,
  active,
}: {
  accountId: string;
  contacts: readonly ContactSnapshot[];
  active: MessagesNavActive;
}) {
  const { messages } = useI18n();
  const key = active.type === "classic"
    ? (active.peerAccountId === null ? null : `dm:${active.peerAccountId}` as const)
    : (active.groupId === null ? null : `group:${active.groupId}` as const);
  return (
    <NavSlot label={messages.messages.navLabel}>
      <ChatList accountId={accountId} contacts={contacts} active={key} />
    </NavSlot>
  );
}
