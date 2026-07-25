import type { CommandProvider } from "../types";
import { boundedStable } from "./shared";

export const peopleProvider: CommandProvider = {
  id: "people",
  maxResults: 12,
  collect(context, copy) {
    if (context.mode !== "ready") return [];
    return boundedStable(
      context.contacts
        .filter((contact) => contact.state === "accepted")
        .map((contact) => ({
          id: `person:${contact.accountId}`,
          group: "people",
          title: contact.profile?.displayName || contact.accountId.slice(0, 12),
          subtitle: copy.personSubtitle,
          keywords: [contact.accountId],
          icon: "people",
          intent: {
            kind: "open-person",
            accountId: contact.accountId,
          },
          sourceRevision: context.sourceRevision,
          safeRecentDestination: true,
        })),
      12,
    );
  },
};
