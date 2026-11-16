// #182: the requester dialog's pure step model and the range wording. The dialog has no
// "declined" step on purpose: a friend's decline is local to their devices, so the requester
// reads "Waiting for {name}" until the ask expires, exactly like no answer.

import type {
  DmHistoryShareIncoming,
  DmHistoryShareOutgoing,
} from "../../../bridge/dmHistoryShareBridge";

export const HISTORY_SHARE_RANGES = [7, 30, 90, 0] as const;
export type HistoryShareRange = (typeof HISTORY_SHARE_RANGES)[number];

export type HistoryShareDialogStep =
  | "choose"
  | "waiting"
  | "getting"
  | "done"
  | "ended"
  | "noAnswer";

/** The step a stored outgoing row reads as now; no row is the range chooser. */
export function dialogStep(
  outgoing: DmHistoryShareOutgoing | null,
  nowMs: number,
): HistoryShareDialogStep {
  if (outgoing === null) return "choose";
  switch (outgoing.state) {
    case "asked":
      return nowMs >= outgoing.expiresAtMs ? "noAnswer" : "waiting";
    case "getting":
      return "getting";
    case "done":
      return "done";
    case "ended":
      return "ended";
    case "expired":
      return "noAnswer";
  }
}

/** Whether a dialog stays open by itself: the steps that still wait on the friend or the pull. */
export function stepIsRunning(step: HistoryShareDialogStep): boolean {
  return step === "waiting" || step === "getting";
}

export interface HistoryShareRangeCopy {
  range7: string;
  range30: string;
  range90: string;
  rangeAll: string;
  rangeDays(days: number): string;
}

/** The label the UI gives a `days` value; the prompt shows whatever number arrived. */
export function rangeText(copy: HistoryShareRangeCopy, days: number): string {
  switch (days) {
    case 7:
      return copy.range7;
    case 30:
      return copy.range30;
    case 90:
      return copy.range90;
    case 0:
      return copy.rangeAll;
    default:
      return copy.rangeDays(days);
  }
}

/** The friend's own progress line: the estimate may be unknown (`0` on the wire). */
export function progressText(imported: number, estimate: number | null): {
  done: number;
  total: number | null;
} {
  return { done: imported, total: estimate !== null && estimate > 0 ? estimate : null };
}

/** A friend request waits while `pending` and its seven days have not run out. */
export function incomingIsLive(incoming: DmHistoryShareIncoming, nowMs: number): boolean {
  return incoming.state === "pending" && nowMs < incoming.expiresAtMs;
}

/** The card's words for a friend's row: pending asks, sending reports, sent finishes. */
export type HistoryApprovalState = "pending" | "sending" | "sent" | "stopped";

export function approvalState(incoming: DmHistoryShareIncoming): HistoryApprovalState {
  switch (incoming.state) {
    case "pending":
    case "approved":
      return "pending";
    case "sending":
      return "sending";
    case "sent":
      return "sent";
    case "stopped":
      return "stopped";
  }
}
