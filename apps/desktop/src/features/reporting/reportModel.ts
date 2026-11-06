/** Pure evidence selection, consent payload and local comparison. */
import { commandErrorCode } from "../../bridge/commandErrors";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { mayReadReports } from "./reportPermissions";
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
  // A received message is not held to the send cap; the report body is.
  return conversation.slice(Math.max(0, index - 5), index + 1).map((message) => ({
    ...message,
    text: [...message.text].slice(0, 4000).join(""),
  }));
}
export function canSubmit(draft: ReportDraft): boolean {
  return REASONS.includes(draft.reason as 1)
    && validNote(draft.note) && draft.target.spaceId !== null;
}

/** The members who will read a report: every moderator but `excluded`. */
export function reportModerators(
  members: readonly ScopedSpaceMember[],
  roles: readonly ScopedRoleSummary[],
  excluded: readonly (string | null)[],
): ScopedSpaceMember[] {
  const granting = new Set(roles.filter((r) => mayReadReports(r.permissions)).map((r) => r.roleId));
  return members.filter((m) => !excluded.includes(m.accountId)
    && (m.isOwner || m.isAdmin || m.roleIds.some((id) => granting.has(id))));
}
/** "A, B and 3 others": every name up to three, else two and a count. */
export function shortNameList(names: readonly string[], others: (count: number) => string,
  locale: string): string {
  const shown = names.length > 3 ? [...names.slice(0, 2), others(names.length - 2)] : names;
  return new Intl.ListFormat(locale, { style: "long", type: "conjunction" }).format(shown);
}
export const REPORT_STATES = ["open", "dismissed", "resolved", "delivered"] as const;
export type ReportState = (typeof REPORT_STATES)[number];
export const REPORT_PAGE_SIZE = 50;
export const REPORT_MAX_PAGES = Math.ceil(4096 / REPORT_PAGE_SIZE);
export function reportErrorMessage(
  error: unknown,
  text: { spaceFull: string; paced: string; staff: string; error: string },
) {
  const code = commandErrorCode(error);
  return code === "scoped_space_full" ? text.spaceFull
    : code === "scoped_send_paced" ? text.paced
    : code === "scoped_report_target_staff" ? text.staff
    : text.error;
}

/** One row per report: a later page's copy is newer, so it replaces and moves the earlier one. */
export function latestReports<T extends { reportId: string }>(rows: readonly T[]): T[] {
  const latest = new Map<string, T>();
  for (const row of rows) {
    latest.delete(row.reportId);
    latest.set(row.reportId, row);
  }
  return [...latest.values()];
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
