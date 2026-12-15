// A composer's draft as a send sees it: the text and the references the "#" and "@" pickers recorded
// in it (#220). A send takes both, gives both back when it could not be kept, and the kept draft of
// a conversation left meanwhile holds both, so a picked private channel keeps its span for the
// native redaction however often the draft moves between the field and the kept draft. Pure.

import type { SpaceReference } from "../../state/sendIntents";

import { adjustReferences } from "./referenceModel";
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

/**
 * The references the "#" and "@" pickers recorded in a composer's draft, and the people picked
 * (`useMentionSuggest` holds one). It starts from the draft the composer opens with, so whatever
 * reads it first on a mount -- the edit that sets the draft aside, the effect that keeps it --
 * finds that draft's picks (G0 finding 3).
 */
export interface PickTracker {
  /** The draft the field's `text` makes: the picks adjusted to it. */
  draftOf(text: string): ComposerDraft;
  /** The field holds `draft` now, picks as given rather than guessed from a diff. */
  adopt(draft: ComposerDraft): void;
  /** A pick in the draft `from` wrote `text` with `reference`, replacing any pick it overlaps. */
  pick(from: string, text: string, reference: SpaceReference, person?: { accountId: string; name: string }): void;
  /** A new context (another chat) starts over from `draft`; the same context keeps its picks. */
  enter(context: string, draft: ComposerDraft): void;
  /** The people picked, with the names their "@" wrote. */
  people(): ReadonlyMap<string, string>;
}

export function createPickTracker(opening: ComposerDraft = EMPTY_DRAFT): PickTracker {
  let held: ComposerDraft = { text: opening.text, references: fittingReferences(opening.text, opening.references) };
  let context: string | null = null;
  const picked = new Map<string, string>();
  const notePeople = (draft: ComposerDraft) => {
    for (const reference of draft.references) {
      if (reference.kind === "member") picked.set(reference.id, draft.text.slice(reference.start + 1, reference.end));
    }
  };
  notePeople(held);
  const draftOf = (text: string): ComposerDraft => {
    if (held.text !== text) held = { text, references: fittingReferences(text, adjustReferences(held.text, text, held.references)) };
    return held;
  };
  return {
    draftOf,
    adopt(draft) {
      held = { text: draft.text, references: fittingReferences(draft.text, draft.references) };
      notePeople(held);
    },
    pick(from, text, reference, person) {
      const before = draftOf(from).references.filter((kept) => kept.end <= reference.start || kept.start >= reference.end);
      held = { text, references: fittingReferences(text, [...before, reference]) };
      if (person !== undefined) picked.set(person.accountId, person.name);
    },
    enter(next, draft) {
      if (context === next) return;
      const first = context === null;
      context = next;
      if (first) return;
      picked.clear();
      held = { text: draft.text, references: fittingReferences(draft.text, draft.references) };
      notePeople(held);
    },
    people: () => picked,
  };
}
