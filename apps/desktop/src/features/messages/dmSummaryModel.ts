import type { ConversationPageResponse } from "../../bridge/backend";
import { compareDecimalStrings } from "./messagesModel";

export interface DmSummary {
  peerAccountId: string;
  preview: string | null;
  updatedAt: number | null;
  unread: number;
  unreadPartial: boolean;
  hasHistory: boolean;
  status: "idle" | "loading" | "ready" | "error";
  errorCode: string | null;
  revision: number;
}
/** Compact list metadata for every accepted peer; detailed message pages live elsewhere. */
export function acceptDmSummary(
  entries: Readonly<Record<string, DmSummary>>, peerAccountId: string, page: ConversationPageResponse,
): Readonly<Record<string, DmSummary>> {
  const held = entries[peerAccountId];
  if (held && (held.revision > page.revision || (held.revision === page.revision && held.status === "ready"))) return entries;
  return { ...entries, [peerAccountId]: dmSummaryOf(peerAccountId, page) };
}

/** Only the newest authenticated page is summarized. A partial page never claims a total. */
export function dmSummaryOf(peerAccountId: string, page: ConversationPageResponse): DmSummary {
  const newest = page.messages[0];
  const unread = page.messages.filter(message => message.direction === "incoming" &&
    (page.readThroughSeq === null || compareDecimalStrings(message.archiveSeq, page.readThroughSeq) > 0) &&
    (page.readThroughCreatedAtMs == null || message.createdAtMs > page.readThroughCreatedAtMs)).length;
  return { peerAccountId, preview: newest ? (newest.text.trim() || newest.attachments.map(file => file.fileName).join(", ")) : null,
    updatedAt: newest?.createdAtMs ?? null, unread, unreadPartial: page.nextBeforeSeq !== null,
    hasHistory: newest !== undefined, status: "ready", errorCode: null, revision: page.revision };
}
