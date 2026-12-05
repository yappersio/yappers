// The composer's look at the Space's word filter before a send (test round 1, T34b). The backend is
// the authority -- a send the filter blocks is refused with `scoped_word_filter_blocked` whichever
// command it comes through -- so this only names the words early: a blocked text stays in the
// composer with the matched words said, a text that would be held goes on with a note that it waits
// for review. A check that cannot be made (offline, not a member any more) never stops a send: it
// goes on, and the send's own answer says what is wrong.

import { useCallback, useRef } from "react";

import type { ScopedAutoModReason } from "../../bridge/scopedAutoModBridge";
import {
  scopedCheckOutgoingText,
  type ScopedOutgoingTextCheck,
} from "../../bridge/scopedWordFilterBridge";
import type { SpaceReference } from "../../state/sendIntents";

export type OutgoingVerdict =
  | { kind: "clear" }
  /** The text would be held for review: the entries and AutoMod reasons that hold it. */
  | { kind: "held"; entries: string[]; reasons: ScopedAutoModReason[] }
  /** The text would be refused: the entries and AutoMod reasons that refuse it. */
  | { kind: "blocked"; entries: string[]; reasons: ScopedAutoModReason[] }
  /** The check could not be made; the send goes on and the backend decides. */
  | { kind: "unchecked" };

type Check = (
  spaceId: string,
  text: string,
  references?: readonly SpaceReference[],
) => Promise<ScopedOutgoingTextCheck>;

/**
 * How long a send waits for the courtesy check: past it the check counts as not made, the send goes
 * on and the backend (the authority) decides, so a slow backend never holds the composer.
 */
export const SCREEN_BUDGET_MS = 400;

/** What the filter makes of `text`, carrying `references`, if it were sent to the Space now. */
export async function screenOutgoingText(
  spaceId: string,
  text: string,
  check: Check = scopedCheckOutgoingText,
  references: readonly SpaceReference[] = [],
  budgetMs: number = SCREEN_BUDGET_MS,
): Promise<OutgoingVerdict> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const result = await Promise.race([
      check(spaceId, text, references),
      new Promise<never>((_resolve, reject) => { timer = setTimeout(() => reject(new Error("screen_budget")), budgetMs); }),
    ]);
    if (result.blocked.length > 0 || result.blockedReasons.length > 0) {
      return {
        kind: "blocked",
        entries: result.blocked,
        reasons: result.blockedReasons,
      };
    }
    if (result.held.length > 0 || result.heldReasons.length > 0) {
      return {
        kind: "held",
        entries: result.held,
        reasons: result.heldReasons,
      };
    }
    return { kind: "clear" };
  } catch {
    return { kind: "unchecked" };
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

/**
 * The composer's screen for one Space: `screen(text)` answers the verdict, or `"busy"` while an
 * earlier check is still out, so a second Enter cannot send the same text twice.
 */
export function useOutgoingScreen(
  spaceId: string,
  check: Check = scopedCheckOutgoingText,
): (text: string, references?: readonly SpaceReference[]) => Promise<OutgoingVerdict | "busy"> {
  const running = useRef(false);
  return useCallback(
    async (text, references = []) => {
      if (running.current) return "busy";
      running.current = true;
      try {
        return await screenOutgoingText(spaceId, text, check, references);
      } finally {
        running.current = false;
      }
    },
    [check, spaceId],
  );
}
