import { openPersonProfile } from "../features/profile/PersonProfileModal";
import { canonicalStore } from "../state/canonical/canonicalStore";
import { privateReports } from "../bridge/reportingBridge";
import { scopedMessageReport, reportStore } from "../features/reporting/reportStore";
import { fetchScopedSpaceMembers } from "../features/scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { reportQueueStore } from "../features/reporting/reportQueueStore";
import { previewIds } from "../../e2e/preview/index.mjs";
/** Seeds real report components through the preview backend, without replacing UI markup. */
export async function seedReportingPreview(
  view: "sheet" | "queue" | "review" | "submitted" | "profile",
) {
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
  if (view === "profile") {
    openPersonProfile(row.targetAccount!);
    return;
  }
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
  if (view === "sheet") return;
  const wait = async (selector: string): Promise<HTMLElement> => {
    for (let n = 0; n < 600; n++) {
      const node = document.querySelector<HTMLElement>(selector);
      if (node) return node;
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    throw new Error(`Reporting preview missing ${selector}`);
  };
  (await wait('[data-report-sheet] [data-scope="select"][data-part="trigger"]')).click();
  const option = await wait(
    '[role="option"][data-value="2"], [role="option"][data-selection-index="1"]',
  );
  option.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0 }));
  option.click();
  await new Promise((resolve) => setTimeout(resolve, 50));
  const checks = document.querySelectorAll<HTMLInputElement>(
    '[data-report-sheet] input[type="checkbox"]',
  );
  checks[0].click();
  await new Promise((resolve) => setTimeout(resolve, 50));
  (await wait('.report-sheet [data-part="footer"] button')).click();
  await wait(".report-review");
  if (view === "review") return;
  (
    await wait('[data-scope="dialog"][data-part="footer"] button:not([data-least-destructive])')
  ).click();
  await wait('[data-scope="toast"][data-part="root"][data-tone="positive"]');
}
