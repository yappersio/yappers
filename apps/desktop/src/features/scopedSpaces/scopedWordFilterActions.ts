// Mutations of the Space word filter and its review queue (test round 1, T34b), one bridge command
// each, as the other scoped actions are (`scopedSpaceActions.ts`): the result is a typed code and
// never a thrown error, and an approval refetches the channel's page so the message the store holds
// shows without its note -- the store's own generation guard is the only thing that writes a page.

import {
  scopedApproveMessage,
  scopedSetWordFilter,
  type ScopedWordFilterRule,
} from "../../bridge/scopedWordFilterBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import type { MessageCatalog } from "../../i18n/types";
import type { ToastOptions } from "../../shared/ui/overlay/toastQueue";

import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import type { ScopedActionResult } from "./scopedSpaceActions";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The code of an approval of a revision that waits no more (edited, deleted, approved or gone). */
export const HELD_GONE_CODE = "scoped_not_found";

export type SaveWordFilterResult =
  /** `changed`: something was written; false when the rule was already what the Space has. */
  | { ok: true; changed: boolean }
  | { ok: false; errorCode: string };

/** Makes `rule` the Space's word filter; the backend writes only the parts that change. */
export async function saveScopedWordFilterAction(
  spaceId: string,
  rule: ScopedWordFilterRule,
): Promise<SaveWordFilterResult> {
  try {
    const write = await scopedSetWordFilter(spaceId, rule);
    return { ok: true, changed: write.operationIds.length > 0 };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/**
 * Approves the held revision `revisionOperationId` of the message `createOperationId` in `channelId`,
 * then refetches the channel's page. A revision that waits no more ({@link HELD_GONE_CODE}) is
 * refetched too: the page then shows what became of the message.
 */
export async function approveHeldMessageAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  createOperationId: string,
  revisionOperationId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedApproveMessage(spaceId, channelId, createOperationId, revisionOperationId);
    await loadScopedChannelMessages(store, spaceId, channelId);
    return { ok: true };
  } catch (error) {
    const errorCode = commandErrorCode(error);
    if (errorCode === HELD_GONE_CODE) await loadScopedChannelMessages(store, spaceId, channelId);
    return { ok: false, errorCode };
  }
}

/**
 * The notice an approval leaves, the same in the review queue and on the timeline's note: approved,
 * "no longer waits" for a revision that is gone ({@link HELD_GONE_CODE}), or the refusal in words with
 * a retry. `key` is the message's create operation id, so a repeated failure replaces its notice.
 */
export function approvalNotice(
  result: ScopedActionResult,
  key: string,
  section: MessageCatalog["wordFilter"]["section"],
  errors: MessageCatalog["scopedSpaces"],
  retry: () => void,
): ToastOptions {
  if (result.ok) return { tone: "positive", title: section.approved };
  if (result.errorCode === HELD_GONE_CODE) return { tone: "info", title: section.approveGone };
  return {
    tone: "danger",
    title: section.approveFailed,
    description: errors.errorMessage(result.errorCode),
    dedupeKey: `held-approve:${key}`,
    action: { label: errors.retry, onAction: retry },
  };
}
