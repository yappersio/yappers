import { REPORT_PAGE_SIZE, REPORT_STATES } from "../features/reporting/reportModel";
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
/** The page fields both report reads share; `row` checks one row, `cursor` the next page. */
function parsePage<T extends { reportId: string }>(
  value: unknown,
  account: string,
  space: string,
  name: string,
  cursor: RegExp,
  row: (value: Record<string, unknown>) => void,
): { accountId: string; spaceId: string; rows: T[]; nextCursor: string | null } {
  const page = record(value, name);
  exactKeys(page, ["accountId", "spaceId", "rows", "nextCursor"], name);
  if (page.accountId !== account || page.spaceId !== space) fail();
  const rows = array(page.rows, name);
  if (rows.length > REPORT_PAGE_SIZE) fail();
  for (const value of rows) {
    const r = record(value, name);
    assertScopedId(r.reportId, "Report ID");
    assertSafeCount(r.createdAtMs, "Report time");
    if (!REPORT_STATES.includes(r.state as ReportState)) fail();
    row(r);
  }
  const next = page.nextCursor;
  if (next !== null && (typeof next !== "string" || !cursor.test(next))) fail();
  if (new Set(rows.map((r) => (r as T).reportId)).size !== rows.length) fail();
  return page as unknown as ReturnType<typeof parsePage<T>>;
}
const REPORT_KEYS = [
  "reporter", "canOpenMessage", "reportId", "createdAtMs", "targetAccount", "channelId",
  "messageId", "reason", "note", "evidence", "state",
];
const EVIDENCE_KEYS = ["channelId", "messageId", "authorId", "createdAtMs", "text", "check"];
export function parseReports(value: unknown, account: string, space: string): ReportsPage {
  // The queue cursor is its sort key: closed flag, time and report id.
  return parsePage<ReportRow>(value, account, space, "Reports", /^[0-9a-f]{82}$/, (row) => {
    exactKeys(row, REPORT_KEYS, "Report");
    assertScopedId(row.reporter, "Reporter");
    if (
      typeof row.canOpenMessage !== "boolean" ||
      typeof row.reason !== "number" ||
      ![1, 2, 3, 4, 5, 6, 7].includes(row.reason) ||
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
      exactKeys(e, EVIDENCE_KEYS, "Evidence");
      for (const key of ["channelId", "messageId", "authorId"]) assertScopedId(e[key], key);
      assertSafeCount(e.createdAtMs, "Evidence time");
      if (
        typeof e.text !== "string" ||
        [...e.text].length > 4000 ||
        !["matches", "differs", "notCheckable"].includes(String(e.check))
      )
        fail();
    }
  });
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
  return parsePage<ReportFact>(value, account, space, "Report facts", /^[0-9a-f]{64}$/, (row) =>
    exactKeys(row, ["reportId", "createdAtMs", "state"], "Report fact"));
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
  return parseReceipt(response, null);
}
/** A submit or delivery answer about one report. */
function parseReceipt(value: Record<string, unknown>, reportId: string | null) {
  exactKeys(value, ["reportId", "received", "hasRecipients"], "Report receipt");
  assertScopedId(value.reportId, "Report ID");
  if (
    (reportId !== null && value.reportId !== reportId) ||
    typeof value.received !== "boolean" ||
    typeof value.hasRecipients !== "boolean"
  )
    fail();
  return value as { reportId: string; received: boolean; hasRecipients: boolean };
}
export async function resolveReport(
  spaceId: string,
  reportId: string,
  terminal: "dismissed" | "resolved",
) {
  assertScopedId(spaceId, "Space");
  assertScopedId(reportId, "Report");
  await invoke("resolve_private_report", { spaceId, reportId, terminal });
}
export async function reportDelivery(spaceId: string, reportId: string) {
  const answer = await invoke("report_delivery_status", { spaceId, reportId });
  const { received, hasRecipients } = parseReceipt(record(answer, "Report delivery"), reportId);
  return { received, hasRecipients };
}
