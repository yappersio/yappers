import type { CommandProvider } from "../types";
import { stableById } from "./shared";

export const messagesProvider: CommandProvider = {
  id: "messages",
  collect(context, copy) {
    return stableById(
      context.contacts
        .filter((contact) => contact.state === "accepted")
        .map((contact) => ({
          id: `message:${contact.accountId}`,
          group: "messages",
          title: contact.profile?.displayName || contact.accountId.slice(0, 12),
          subtitle: copy.conversationSubtitle,
          keywords: [contact.accountId],
          icon: "message",
          intent: {
            kind: "open-message",
            accountId: contact.accountId,
          },
          sourceRevision: context.sourceRevision,
          safeRecentDestination: true,
        })),
    );
  },
};
