import type { CommandProvider } from "../types";
import { stableById } from "./shared";

export const peopleProvider: CommandProvider = {
  id: "people",
  collect(context, copy) {
    return stableById(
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
    );
  },
};
