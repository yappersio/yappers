import { REPORT_PAGE_SIZE } from "../features/reporting/reportModel";
import { invoke } from "@tauri-apps/api/core";
import { BridgeValidationError } from "./commandErrors";
import { assertScopedId, assertSafeCount, array, record, exactKeys } from "./scopedValidation";
import type { Evidence, ReportDraft, ReportState } from "../features/reporting/reportModel";
export interface ReportRow {
  reporter: string;
  canOpenMessage: boolean;
  reportId: string;
  createdAtMs: number;
  targetAccount: string | null;
  channelId: string | null;
  messageId: string | null;
  reason: number;
  note: string;
  evidence: (Evidence & { check: "matches" | "differs" | "notCheckable" })[];
  state: ReportState;
}
export interface ReportsPage {
  accountId: string;
  spaceId: string;
  rows: ReportRow[];
  nextCursor: string | null;
}
export type ReportFact = Pick<ReportRow, "reportId" | "createdAtMs" | "state">;
export interface ReportFactsPage {
  accountId: string;
  spaceId: string;
  rows: ReportFact[];
  nextCursor: string | null;
}
const fail = () => {
  throw new BridgeValidationError("Invalid private report");
};
export function parseReports(value: unknown, account: string, space: string): ReportsPage {
  const page = record(value, "Reports");
  exactKeys(page, ["accountId", "spaceId", "rows", "nextCursor"], "Reports");
  if (page.accountId !== account || page.spaceId !== space) fail();
  const rows = array(page.rows, "Reports");
  if (rows.length > REPORT_PAGE_SIZE) fail();
  for (const value of rows) {
    const row = record(value, "Report");
    assertScopedId(row.reporter, "Reporter");
    if (typeof row.canOpenMessage !== "boolean") fail();
    assertScopedId(row.reportId, "Report ID");
    assertSafeCount(row.createdAtMs, "Report time");
    exactKeys(
      row,
      [
        "reporter",
        "canOpenMessage",
        "reportId",
        "createdAtMs",
        "targetAccount",
        "channelId",
        "messageId",
        "reason",
        "note",
        "evidence",
        "state",
      ],
      "Report",
    );
    if (
      typeof row.reason !== "number" ||
      typeof row.state !== "string" ||
      ![1, 2, 3, 4, 5, 6, 7].includes(row.reason) ||
      !["open", "dismissed", "resolved", "delivered"].includes(String(row.state)) ||
      typeof row.note !== "string" ||
      [...row.note].length > 500
    )
      fail();
    for (const key of ["targetAccount", "channelId", "messageId"])
      if (row[key] !== null) assertScopedId(row[key], key);
    const evidence = array(row.evidence, "Evidence");
    if (evidence.length > 6) fail();
    for (const value of evidence) {
      const e = record(value, "Evidence");
      exactKeys(e, ["channelId", "messageId", "authorId", "createdAtMs", "text", "check"], "Evidence");
      for (const key of ["channelId", "messageId", "authorId"]) assertScopedId(e[key], key);
      assertSafeCount(e.createdAtMs, "Evidence time");
      if (
        typeof e.text !== "string" ||
        [...e.text].length > 4000 ||
        !["matches", "differs", "notCheckable"].includes(String(e.check))
      )
        fail();
    }
  }
  if (page.nextCursor !== null) assertScopedId(page.nextCursor, "Report cursor");
  if (new Set(rows.map((row) => (row as ReportRow).reportId)).size !== rows.length) fail();
  return page as unknown as ReportsPage;
}
export async function privateReports(
  accountId: string,
  spaceId: string,
  cursor: string | null = null,
) {
  assertScopedId(accountId, "Account");
  assertScopedId(spaceId, "Space");
  return parseReports(await invoke("private_reports", { spaceId, cursor }), accountId, spaceId);
}
export function parseReportFacts(value: unknown, account: string, space: string): ReportFactsPage {
  const page = record(value, "Report facts");
  exactKeys(page, ["accountId", "spaceId", "rows", "nextCursor"], "Report facts");
  if (page.accountId !== account || page.spaceId !== space) fail();
  const rows = array(page.rows, "Report facts");
  if (rows.length > REPORT_PAGE_SIZE) fail();
  for (const value of rows) {
    const row = record(value, "Report fact");
    exactKeys(row, ["reportId", "createdAtMs", "state"], "Report fact");
    assertScopedId(row.reportId, "Report");
    assertSafeCount(row.createdAtMs, "Report time");
    if (typeof row.state !== "string" || !["open", "dismissed", "resolved", "delivered"].includes(String(row.state))) fail();
  }
  if (page.nextCursor !== null) assertScopedId(page.nextCursor, "Report cursor");
  if (new Set(rows.map((row) => (row as ReportFact).reportId)).size !== rows.length) fail();
  return page as unknown as ReportFactsPage;
}
export async function privateReportFacts(
  accountId: string,
  spaceId: string,
  cursor: string | null = null,
) {
  assertScopedId(accountId, "Account");
  assertScopedId(spaceId, "Space");
  return parseReportFacts(
    await invoke("private_report_facts", { spaceId, cursor }),
    accountId,
    spaceId,
  );
}
export async function submitReport(draft: ReportDraft) {
  const t = draft.target;
  const response = record(
    await invoke("submit_private_report", {
      input: {
        spaceId: t.spaceId,
        nonce: draft.nonce,
        createdAtMs: draft.createdAtMs,
        targetKind: t.kind === "message" ? 1 : t.kind === "person" ? 2 : 3,
        targetAccount: t.accountId,
        channelId: t.channelId,
        messageId: t.messageId,
        reason: draft.reason,
        note: draft.note,
        evidence: draft.include ? t.evidence : [],
      },
    }),
    "Report receipt",
  );
  assertScopedId(response.reportId, "Report ID");
  if (typeof response.received !== "boolean") fail();
  return {
    reportId: response.reportId as string,
    received: response.received as boolean,
    hasRecipients: response.hasRecipients as boolean,
  };
}
export async function resolveReport(spaceId: string, reportId: string, terminal: "dismissed" | "resolved") {
  assertScopedId(spaceId, "Space");
  assertScopedId(reportId, "Report");
  await invoke("resolve_private_report", { spaceId, reportId, terminal });
}
export async function reportDelivery(spaceId: string, reportId: string) {
  const result = record(
    await invoke("report_delivery_status", { spaceId, reportId }),
    "Report delivery",
  );
  if (typeof result.received !== "boolean" || typeof result.hasRecipients !== "boolean") fail();
  return { received: result.received as boolean, hasRecipients: result.hasRecipients as boolean };
}
