// A composer's draft as a send sees it: the text and the references the "#" and "@" pickers recorded
// in it (#220). A send takes both, gives both back when it could not be kept, and the kept draft of
// a conversation left meanwhile holds both, so a picked private channel keeps its span for the
// native redaction however often the draft moves between the field and the kept draft. Pure.

import type { SpaceReference } from "../../state/sendIntents";

import { holdsSentDraft } from "./sentDraft";

export interface ComposerDraft {
  text: string;
  /** Spans in UTF-16 code units of `text`, ascending. A DM's draft has none. */
  references: readonly SpaceReference[];
}

export const EMPTY_DRAFT: ComposerDraft = { text: "", references: [] };

/** A draft of plain text, without references (a DM's, or text a reader typed). */
export function plainDraft(text: string): ComposerDraft {
  return text.length === 0 ? EMPTY_DRAFT : { text, references: [] };
}

/** The references that lie inside `text`, ascending (pure). */
export function fittingReferences(text: string, references: readonly SpaceReference[]): SpaceReference[] {
  return references
    .filter((reference) => reference.start >= 0 && reference.end > reference.start && reference.end <= text.length)
    .sort((left, right) => left.start - right.start);
}

/** `draft` without its first `count` units: a reference inside them goes, one after them shifts. */
export function dropDraftPrefix(draft: ComposerDraft, count: number): ComposerDraft {
  if (count <= 0) return draft;
  const text = draft.text.slice(count);
  if (text.length === 0) return EMPTY_DRAFT;
  return {
    text,
    references: draft.references
      .filter((reference) => reference.start >= count)
      .map((reference) => ({ ...reference, start: reference.start - count, end: reference.end - count })),
  };
}

/** `head`, a line break, then `tail`: each keeps its own references, the tail's shifted after the head. */
export function joinDrafts(head: ComposerDraft, tail: ComposerDraft): ComposerDraft {
  const offset = head.text.length + 1;
  return {
    text: `${head.text}\n${tail.text}`,
    references: [
      ...fittingReferences(head.text, head.references),
      ...fittingReferences(tail.text, tail.references).map((reference) => ({
        ...reference,
        start: reference.start + offset,
        end: reference.end + offset,
      })),
    ],
  };
}

/**
 * What stays of `current` once `submitted` went (finding #63): words typed after it, never it. The
 * removed prefix takes its references along and the ones after it shift by exactly its length, so a
 * name picked during a slow send keeps its own span (G0 finding 1: a diff guessed the edit inside a
 * shared leading "#" and dropped it).
 */
export function afterSent(submitted: ComposerDraft, current: ComposerDraft): ComposerDraft {
  if (holdsSentDraft(submitted.text, current.text)) return EMPTY_DRAFT;
  const sent = submitted.text.trim();
  const held = current.text.trimStart();
  if (sent.length === 0 || !held.startsWith(sent)) return current;
  const rest = held.slice(sent.length).trimStart();
  return dropDraftPrefix(current, current.text.length - rest.length);
}

/** The field or kept draft after a send that could not be kept: its draft first, anything typed since after it. */
export function restoreUnsent(submitted: ComposerDraft, current: ComposerDraft): ComposerDraft {
  if (current.text.trim().length === 0) return submitted;
  return joinDrafts(submitted, current);
}
