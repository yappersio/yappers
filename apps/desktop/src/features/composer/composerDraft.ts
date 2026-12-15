// A composer's draft as a send sees it: the text and the references the "#" and "@" pickers recorded
// in it (#220). The conversation's own draft (`conversationDrafts.ts`) holds both and moves them
// together, so a picked private channel keeps its span for the native redaction. Pure.

import type { SpaceReference } from "../../state/sendIntents";

export interface ComposerDraft {
  text: string;
  /** Spans in UTF-16 code units of `text`, ascending. A DM's draft has none. */
  references: readonly SpaceReference[];
}

export const EMPTY_DRAFT: ComposerDraft = { text: "", references: [] };

/** The references that lie inside `text`, ascending (pure). */
export function fittingReferences(text: string, references: readonly SpaceReference[]): SpaceReference[] {
  return references
    .filter((reference) => reference.start >= 0 && reference.end > reference.start && reference.end <= text.length)
    .sort((left, right) => left.start - right.start);
}
