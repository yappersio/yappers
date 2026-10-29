import { commandErrorCode } from "../../bridge/commandErrors";
/** Pure evidence selection, consent payload and local comparison. */
export const REASONS = [1, 2, 3, 4, 5, 6, 7] as const;
export interface Evidence {
  channelId: string;
  messageId: string;
  authorId: string;
  createdAtMs: number;
  text: string;
}
export interface ReportTarget {
  kind: "message" | "person" | "space";
  name: string;
  spaceId: string | null;
  spaceName: string;
  accountId: string | null;
  channelId: string | null;
  messageId: string | null;
  /** Only messages already readable on this device, in conversation order. */
  evidence: Evidence[];
}
export interface ReportDraft {
  nonce: string;
  createdAtMs: number;
  target: ReportTarget;
  reason: number;
  note: string;
  include: boolean;
  block: boolean;
}
export function pendingReportSteps(
  draft: ReportDraft,
  progress: { saved: boolean; blocked: boolean },
): ("save" | "block")[] {
  const steps: ("save" | "block")[] = [];
  if (draft.target.spaceId && !progress.saved) steps.push("save");
  if (draft.block && draft.target.accountId && !progress.blocked) steps.push("block");
  return steps;
}
export function validNote(note: string): boolean {
  return (
    !/[\uD800-\uDFFF]/u.test(note) &&
    [...note].length <= 500 &&
    new TextEncoder().encode(note).length <= 2000
  );
}
export function selectEvidence(
  messages: readonly Evidence[],
  channelId: string,
  messageId: string,
): Evidence[] {
  const conversation = messages.filter((message) => message.channelId === channelId);
  const index = conversation.findIndex((message) => message.messageId === messageId);
  if (index < 0) return [];
  return conversation.slice(Math.max(0, index - 5), index + 1).map((message) => ({
    ...message,
    text: [...message.text].slice(0, 4000).join(""),
  }));
}
export function canSubmit(draft: ReportDraft): boolean {
  return REASONS.includes(draft.reason as 1)
    && validNote(draft.note) && draft.target.spaceId !== null;
}

export type ReportState = "open" | "dismissed" | "resolved" | "delivered";
export const REPORT_PAGE_SIZE = 50;
export const REPORT_MAX_PAGES = Math.ceil(4096 / REPORT_PAGE_SIZE);
export function reportErrorMessage(error: unknown, text: { spaceFull: string; error: string }) {
  return commandErrorCode(error) === "scoped_space_full" ? text.spaceFull : text.error;
}

export type QueuedReportRefresh = Readonly<{ refresh: boolean; more: boolean }>;
export const NO_REPORT_REFRESH: QueuedReportRefresh = { refresh: false, more: false };
export function queuedReportRefresh(pending: QueuedReportRefresh, cursor: string | null) {
  return { refresh: pending.refresh || cursor === null, more: pending.more || cursor !== null };
}
export function nextReportRefresh(pending: QueuedReportRefresh, next: string | null) {
  // Refresh dirty loaded pages before using their new cursor for Load more.
  if (pending.refresh) return [null, { refresh: false, more: pending.more }] as const;
  return [pending.more ? next ?? false : false, NO_REPORT_REFRESH] as const;
}
