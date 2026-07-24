import type { ContactSnapshot } from "../../bridge/backend";

export type ConversationEligibility =
  | { kind: "selection"; accepted: ContactSnapshot[] }
  | { kind: "eligible"; contact: ContactSnapshot }
  | { kind: "ineligible"; reason: "missing" | "relationship" };

export function conversationEligibility(
  contacts: readonly ContactSnapshot[],
  peerAccountId: string | undefined,
): ConversationEligibility {
  const accepted = contacts.filter((contact) => contact.state === "accepted");
  if (peerAccountId === undefined) {
    return { kind: "selection", accepted };
  }
  const contact = contacts.find(
    (candidate) => candidate.accountId === peerAccountId,
  );
  if (contact === undefined) {
    return { kind: "ineligible", reason: "missing" };
  }
  if (contact.state !== "accepted") {
    return { kind: "ineligible", reason: "relationship" };
  }
  return { kind: "eligible", contact };
}
