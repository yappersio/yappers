import { invoke } from "@tauri-apps/api/core";

import type { ConversationPageResponse } from "./backend";
import { BridgeValidationError } from "./commandErrors";
import { parseConversationPage } from "./conversationDto";
import { array, assertNonEmptyString, assertScopedId, exactKeys, record } from "./scopedValidation";

/**
 * One DM list row (`get_dm_summary_pages`): the peer's newest page cut to its newest DM and its
 * unread incoming ones, or the code its read failed with.
 */
export type DmSummaryPage =
  | { peerAccountId: string; page: ConversationPageResponse; errorCode: null }
  | { peerAccountId: string; page: null; errorCode: string };

/** The rows of `peerAccountIds` in one call. */
export function getDmSummaryPages(peerAccountIds: readonly string[]): Promise<DmSummaryPage[]> {
  return invoke<unknown>("get_dm_summary_pages", { peerAccountIds: [...peerAccountIds] })
    .then(parseDmSummaryPages);
}

export function parseDmSummaryPages(value: unknown): DmSummaryPage[] {
  return array(value, "DM summary pages").map((value) => {
    const row = record(value, "DM summary page");
    exactKeys(row, ["peerAccountId", "page", "errorCode"], "DM summary page");
    assertScopedId(row.peerAccountId, "DM summary peer");
    if (row.page === null) {
      assertNonEmptyString(row.errorCode, "DM summary error");
      return { peerAccountId: row.peerAccountId, page: null, errorCode: row.errorCode };
    }
    if (row.errorCode !== null) throw new BridgeValidationError("DM summary page with an error");
    return { peerAccountId: row.peerAccountId, page: parseConversationPage(row.page), errorCode: null };
  });
}
