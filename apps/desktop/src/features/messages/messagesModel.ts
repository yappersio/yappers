import type {
  ContactSnapshot,
  ConversationMessageSnapshot,
} from "../../bridge/backend";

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

export function mergeNewestFirstMessages(
  current: readonly ConversationMessageSnapshot[],
  incoming: readonly ConversationMessageSnapshot[],
  placement: "replace" | "newer" | "older",
): ConversationMessageSnapshot[] {
  const source =
    placement === "replace"
      ? incoming
      : placement === "newer"
        ? [...incoming, ...current]
        : [...current, ...incoming];
  const deliveryIds = new Set<string>();
  const archiveSequences = new Set<string>();
  return source.filter((message) => {
    if (
      deliveryIds.has(message.deliveryId) ||
      archiveSequences.has(message.archiveSeq)
    ) {
      return false;
    }
    deliveryIds.add(message.deliveryId);
    archiveSequences.add(message.archiveSeq);
    return true;
  });
}

export function chronologicalMessages(
  newestFirst: readonly ConversationMessageSnapshot[],
): ConversationMessageSnapshot[] {
  return [...newestFirst].reverse();
}

export function compareDecimalStrings(left: string, right: string): number {
  if (left.length !== right.length) {
    return left.length < right.length ? -1 : 1;
  }
  return left === right ? 0 : left < right ? -1 : 1;
}

export function highestIncomingArchiveSequence(
  messages: readonly ConversationMessageSnapshot[],
): string | null {
  let highest: string | null = null;
  for (const message of messages) {
    if (
      message.direction === "incoming" &&
      (highest === null ||
        compareDecimalStrings(message.archiveSeq, highest) > 0)
    ) {
      highest = message.archiveSeq;
    }
  }
  return highest;
}
