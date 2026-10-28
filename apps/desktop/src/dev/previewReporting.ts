import { canonicalStore } from "../state/canonical/canonicalStore";
import { privateReports } from "../bridge/reportingBridge";
import { scopedMessageReport, reportStore } from "../features/reporting/reportStore";
import { fetchScopedSpaceMembers } from "../features/scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { reportQueueStore } from "../features/reporting/reportQueueStore";
import { previewIds } from "../../e2e/preview/index.mjs";
/** Seeds real report components through the preview backend, without replacing UI markup. */
export async function seedReportingPreview(view: "sheet" | "queue") {
  const deadline = performance.now() + 15000;
  let account = "";
  while (!account) {
    const state = canonicalStore.getState().loadState;
    if (state.kind === "ready" && state.snapshot.account.state === "ready")
      account = state.snapshot.account.accountId;
    else {
      if (performance.now() > deadline) throw new Error("Reporting preview account missing");
      await new Promise((r) => setTimeout(r, 50));
    }
  }
  const space = previewIds.space("tokyo");
  if (view === "queue") {
    reportQueueStore.getState().open(account, space);
    return;
  }
  await fetchScopedSpaceMembers(scopedSpaceQueryStore, space);
  const page = await privateReports(account, space);
  const row = page.rows[0];
  const target = scopedMessageReport(
    space,
    row.channelId!,
    row.messageId!,
    row.targetAccount!,
    "Unknown person",
  );
  reportStore.getState().open(
    {
      ...target,
      evidence: row.evidence.map(({ check: _, ...e }) => e),
    },
    account,
  );
}
