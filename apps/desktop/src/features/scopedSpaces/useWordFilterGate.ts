// The composer's gate on the Space's word filter (test round 1, T34b), at the one seam every text send
// and edit passes: before the text goes anywhere, ask the filter what it makes of it. A text the filter
// blocks stays in the composer with the words named; a text it holds goes on, and the person is told
// it waits for review. The check is a courtesy (the backend refuses a blocked send whichever command
// it comes through), so it never stops a send it could not make.
//
// While a check is out a second Enter is ignored, and text typed meanwhile is not sent: the check was
// of what was submitted, so the person presses Enter again for the rest.

import { useCallback, useRef, type RefObject } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ComposerFeedback } from "../../shared/ui/composite/HubComposer";
import { toast } from "../../shared/ui/overlay/toast";

import type { SpaceReference } from "../../state/sendIntents";

import { useOutgoingScreen, type OutgoingVerdict } from "./scopedOutgoingCheck";
import { entriesText, reviewLabels } from "./wordFilterModel";

/** What the composer does with a text the gate looked at. */
export type GateResult =
  /** The send goes on; `held` says the text waits for review, in the words for the person. */
  | { proceed: true; held: { title: string; description: string } | null }
  /** The send stops; `blocked` is what the composer shows, when there is something to say. */
  | { proceed: false; blocked: string | null };

/**
 * Decides on `verdict` for the text `submitted`: `latest()` is what the composer holds now, which
 * differs when more was typed while the check ran.
 */
export function gateVerdict(
  verdict: OutgoingVerdict | "busy",
  submitted: string,
  latest: () => string,
  text: MessageCatalog["wordFilter"]["composer"],
  reasons: MessageCatalog["wordFilter"]["section"]["reasons"],
): GateResult {
  if (verdict === "busy") return { proceed: false, blocked: null };
  if (latest() !== submitted) return { proceed: false, blocked: null };
  if (verdict.kind === "blocked") {
    return {
      proceed: false,
      blocked: text.blocked(entriesText(reviewLabels(verdict.entries, verdict.reasons, reasons))),
    };
  }
  if (verdict.kind === "held") {
    return {
      proceed: true,
      held: {
        title: text.heldTitle,
        description: text.held(entriesText(reviewLabels(verdict.entries, verdict.reasons, reasons))),
      },
    };
  }
  return { proceed: true, held: null };
}

export interface WordFilterGate {
  /**
   * Whether the send of `trimmed` (the text `submitted` trimmed), carrying `references`, may go
   * on.
   */
  passes(
    trimmed: string,
    submitted: string,
    references?: readonly SpaceReference[],
  ): Promise<boolean>;
  /** The person typed: a note this gate showed under the composer goes. */
  typed(): void;
}

export function useWordFilterGate(
  spaceId: string,
  latest: RefObject<string>,
  setFeedback: (feedback: ComposerFeedback | null) => void,
): WordFilterGate {
  const { messages } = useI18n();
  const text = messages.wordFilter.composer;
  const reasons = messages.wordFilter.section.reasons;
  const screen = useOutgoingScreen(spaceId);
  const noted = useRef(false);

  const passes = useCallback(
    async (trimmed: string, submitted: string, references: readonly SpaceReference[] = []) => {
      if (trimmed.length === 0) return true;
      const result = gateVerdict(
        await screen(trimmed, references),
        submitted,
        () => latest.current,
        text,
        reasons,
      );
      if (!result.proceed) {
        if (result.blocked !== null) {
          noted.current = true;
          setFeedback({ tone: "danger", text: result.blocked });
        }
        return false;
      }
      if (result.held !== null) toast.show({ tone: "info", ...result.held });
      return true;
    },
    [latest, reasons, screen, setFeedback, text],
  );

  const typed = useCallback(() => {
    if (!noted.current) return;
    noted.current = false;
    setFeedback(null);
  }, [setFeedback]);

  return { passes, typed };
}
