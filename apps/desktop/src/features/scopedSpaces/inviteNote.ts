// The line beside Invite on the Friends tab (test round 1, wave 3, T41; T69), pure: the hint, the
// count of friends picked, and after Invite what it did -- the summary of a run that ended, and who
// was left out because they joined or stopped being a friend since they were picked.

import type { MessageCatalog } from "../../i18n/types";

import { summarizeInvites, type InviteFlowState } from "./inviteFlow";

/** The line beside Invite: the hint, the count, a run's summary or a warning. */
export interface PickerNote {
  tone: "neutral" | "positive" | "warning";
  text: string;
  /** The line is the outcome of Invite, which the reader can clear. */
  dismissible: boolean;
}

export function pickerNote(
  state: Pick<InviteFlowState, "chosen" | "rows" | "skipped" | "finished">,
  words: MessageCatalog["inviteFlow"],
  /** A successful run is a toast on the phone (m43); only what needs attention stays inline. */
  successAsToast = false,
): PickerNote {
  const summary =
    state.finished && state.rows.length > 0 ? summarizeInvites(state.rows, state.skipped) : null;
  const leftOut =
    state.skipped.length > 0
      ? words.picker.leftOut(state.skipped.map(({ person, reason }) => ({ name: person.name, reason })))
      : null;
  if (successAsToast && summary !== null && summary.failed === 0 && leftOut === null) {
    return { tone: "neutral", text: words.picker.hint, dismissible: false };
  }
  if (summary !== null || leftOut !== null) {
    const text = [summary === null ? null : words.summary(summary), leftOut]
      .filter((part): part is string => part !== null)
      .join(" ");
    return {
      tone: leftOut !== null || (summary !== null && summary.failed > 0) ? "warning" : "positive",
      text,
      dismissible: true,
    };
  }
  if (state.chosen.length > 0) {
    return { tone: "neutral", text: words.picker.pickedCount(state.chosen.length), dismissible: false };
  }
  return { tone: "neutral", text: words.picker.hint, dismissible: false };
}
