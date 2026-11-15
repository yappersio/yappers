import type { ConversationPageResponse } from "../../bridge/backend";
import { compareDecimalStrings } from "./messagesModel";

export interface DmSummary {
  peerAccountId: string;
  /** #173: the chat is locked and the Locked view is closed. */
  locked: boolean;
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
  const locked = page.locked === true;
  if (held && held.locked === locked && (held.revision > page.revision || (held.revision === page.revision && held.status === "ready"))) return entries;
  return { ...entries, [peerAccountId]: dmSummaryOf(peerAccountId, page) };
}

export const DM_PREVIEW_CHARACTERS = 320;
function compactPreview(text: string): string {
  const chars = Array.from(text);
  return chars.length <= DM_PREVIEW_CHARACTERS ? text : chars.slice(0, DM_PREVIEW_CHARACTERS - 1).join("") + "\u2026";
}

/** Only the newest authenticated page is summarized. A partial page never claims a total. */
export function dmSummaryOf(peerAccountId: string, page: ConversationPageResponse): DmSummary {
  const newest = page.messages[0];
  const unread = page.messages.filter(message => message.direction === "incoming" &&
    (page.readThroughSeq === null || compareDecimalStrings(message.archiveSeq, page.readThroughSeq) > 0) &&
    (page.readThroughCreatedAtMs == null || message.createdAtMs > page.readThroughCreatedAtMs)).length;
  return { peerAccountId, locked: page.locked === true,
    preview: newest ? compactPreview(newest.text.trim() || newest.attachments.map(file => file.fileName).join(", ")) : null,
    updatedAt: newest?.createdAtMs ?? null, unread, unreadPartial: page.nextBeforeSeq !== null,
    hasHistory: newest !== undefined, status: "ready", errorCode: null, revision: page.revision };
}

/** Badges use compact summaries, never the size or position of a loaded timeline window. */
export function unreadDmSummaries(entries: Readonly<Record<string, DmSummary>>): number {
  return Object.values(entries).reduce((total, summary) => total + summary.unread, 0);
}
