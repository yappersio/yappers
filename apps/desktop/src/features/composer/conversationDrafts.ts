// The one owner of a conversation's draft this session (G0): its text, the references the "#" and
// "@" pickers recorded in it (#220), the people picked, and the submissions still waiting for this
// device to keep them (FE-02). Composers render it and change it only through it; a composer that
// remounts, hides or switches away and back finds the same draft, so nothing is copied between a
// field and a kept draft and no late effect or callback can write a stale one.
//
// A submission locks the text it took: Enter appends a line break after it and the draft's text up
// to there is the locked prefix, in Enter order. Typing goes on after it; a change that would touch
// it is refused. Once the message is kept natively (`accept`) its part leaves the draft; when it is
// refused (`release`) it -- and every later submission, which may not overtake it -- becomes plain
// draft text again, ahead of what was typed since. The draft never loses a submission before the
// device holds it.
//
// Every edit moves the references exactly: by its own range when the caller knows it (`replace`), or
// by the single edit the two texts allow that keeps the most of them (`adjustReferences`).

import type { SpaceReference } from "../../state/sendIntents";

import { EMPTY_DRAFT, fittingReferences, type ComposerDraft } from "./composerDraft";
import { adjustReferences } from "./referenceModel";

/** A submission waiting for the device to keep it: the draft's text before `end` is locked. */
export interface PendingLock {
  id: string;
  end: number;
}

export interface ConversationDraft extends ComposerDraft {
  /** Oldest first; ends ascend. */
  pending: readonly PendingLock[];
  /** The people picked with "@", by the name their mention wrote. */
  people: ReadonlyMap<string, string>;
}

/** What Enter took from the draft: the text after the locked prefix. */
export interface Submission {
  id: string;
  /** Trimmed, as it is sent. */
  text: string;
  /** Untrimmed, with its references in its own units. */
  draft: ComposerDraft;
}

export interface PickedPerson {
  accountId: string;
  name: string;
}

export interface ConversationDrafts {
  read(key: string): ConversationDraft;
  subscribe(key: string, listener: () => void): () => void;
  /** The field shows `next` (typing, a paste, an IME commit). False, and nothing changes, when it would change the locked prefix. */
  type(key: string, next: string): boolean;
  /** Replaces `[start, end)` with `insert`, adding a picked reference and person. False when it reaches the locked prefix. */
  replace(key: string, start: number, end: number, insert: string, add?: { reference: SpaceReference; person?: PickedPerson }): boolean;
  /** Sets the free text (after the locked prefix): a clear, a command picked from a list. */
  setFree(key: string, text: string): void;
  /** Locks the free text as a submission; null when it holds nothing to send. */
  submit(key: string): Submission | null;
  isPending(key: string, id: string): boolean;
  /** The device keeps the submission: its text leaves the draft. */
  accept(key: string, id: string): void;
  /** The submission was refused: it and every later one become draft text again. */
  release(key: string, id: string): void;
  /** Drops the conversation's draft (a locked chat purged), whatever it holds. */
  forget(key: string): void;
}

const NO_PEOPLE: ReadonlyMap<string, string> = new Map();
const EMPTY: ConversationDraft = { ...EMPTY_DRAFT, pending: [], people: NO_PEOPLE };

/** The length of the locked prefix. */
export function lockedLength(draft: Pick<ConversationDraft, "pending">): number {
  return draft.pending[draft.pending.length - 1]?.end ?? 0;
}

/** The draft after its locked prefix, references in its own units. */
export function freeDraft(draft: ConversationDraft): ComposerDraft {
  const locked = lockedLength(draft);
  if (locked === 0) return { text: draft.text, references: draft.references };
  return {
    text: draft.text.slice(locked),
    references: draft.references
      .filter((reference) => reference.start >= locked)
      .map((reference) => ({ ...reference, start: reference.start - locked, end: reference.end - locked })),
  };
}

function shiftFrom(references: readonly SpaceReference[], at: number, by: number): SpaceReference[] {
  return references.map((reference) =>
    reference.start >= at ? { ...reference, start: reference.start + by, end: reference.end + by } : reference);
}

/** `references` after `[start, end)` became `inserted` units long (pure): inside goes, after shifts. */
function rangeEdit(references: readonly SpaceReference[], start: number, end: number, inserted: number): SpaceReference[] {
  const kept: SpaceReference[] = [];
  for (const reference of references) {
    if (reference.end <= start) kept.push(reference);
    else if (reference.start >= end) {
      kept.push({ ...reference, start: reference.start + inserted - (end - start), end: reference.end + inserted - (end - start) });
    }
  }
  return kept;
}

let submissionCounter = 0;

/** Drafts for `limit` conversations at most; the least recent without a waiting submission goes first. */
export function createConversationDrafts(limit = 200): ConversationDrafts {
  const drafts = new Map<string, ConversationDraft>();
  const listeners = new Map<string, Set<() => void>>();

  const read = (key: string) => drafts.get(key) ?? EMPTY;
  function write(key: string, next: ConversationDraft) {
    drafts.delete(key);
    if (next.text.length > 0 || next.pending.length > 0 || next.people.size > 0) drafts.set(key, next);
    while (drafts.size > limit) {
      const idle = [...drafts].find(([, draft]) => draft.pending.length === 0);
      if (idle === undefined) break;
      drafts.delete(idle[0]);
    }
    for (const listener of [...(listeners.get(key) ?? [])]) listener();
  }

  function type(key: string, next: string): boolean {
    const current = read(key);
    if (current.text === next) return true;
    const locked = lockedLength(current);
    if (next.slice(0, locked) !== current.text.slice(0, locked)) return false;
    const lockedReferences = current.references.filter((reference) => reference.end <= locked);
    const free = freeDraft(current);
    const tail = next.slice(locked);
    const moved = fittingReferences(tail, adjustReferences(free.text, tail, free.references));
    write(key, { ...current, text: next, references: [...lockedReferences, ...shiftFrom(moved, 0, locked)] });
    return true;
  }

  return {
    read,
    subscribe(key, listener) {
      const set = listeners.get(key) ?? new Set();
      set.add(listener);
      listeners.set(key, set);
      return () => {
        set.delete(listener);
        if (set.size === 0) listeners.delete(key);
      };
    },
    type,
    replace(key, start, end, insert, add) {
      const current = read(key);
      if (start < lockedLength(current) || start > end || end > current.text.length) return false;
      const text = current.text.slice(0, start) + insert + current.text.slice(end);
      let references = rangeEdit(current.references, start, end, insert.length);
      if (add !== undefined) {
        references = [
          ...references.filter((held) => held.end <= add.reference.start || held.start >= add.reference.end),
          add.reference,
        ];
      }
      const people = add?.person === undefined ? current.people : new Map(current.people).set(add.person.accountId, add.person.name);
      write(key, { ...current, text, references: fittingReferences(text, references), people });
      return true;
    },
    setFree(key, text) {
      const current = read(key);
      const locked = lockedLength(current);
      type(key, current.text.slice(0, locked) + text);
    },
    submit(key) {
      const current = read(key);
      const free = freeDraft(current);
      const text = free.text.trim();
      if (text.length === 0) return null;
      submissionCounter += 1;
      const id = `submission-${submissionCounter}`;
      const locked = `${current.text}\n`;
      write(key, { ...current, text: locked, pending: [...current.pending, { id, end: locked.length }] });
      return { id, text, draft: free };
    },
    isPending: (key, id) => read(key).pending.some((lock) => lock.id === id),
    accept(key, id) {
      const current = read(key);
      const index = current.pending.findIndex((lock) => lock.id === id);
      if (index < 0) return;
      const start = current.pending[index - 1]?.end ?? 0;
      const end = current.pending[index]!.end;
      let text = current.text.slice(0, start) + current.text.slice(end);
      let references = rangeEdit(current.references, start, end, 0);
      const pending = current.pending
        .filter((lock) => lock.id !== id)
        .map((lock) => (lock.end > end ? { ...lock, end: lock.end - (end - start) } : lock));
      // What a keyboard left after Enter (a line break, a space) is no message of its own.
      if (pending.length === 0 && text.trim().length === 0) {
        text = "";
        references = [];
      }
      write(key, { ...current, text, references, pending });
    },
    release(key, id) {
      const current = read(key);
      const index = current.pending.findIndex((lock) => lock.id === id);
      if (index < 0) return;
      const lastEnd = lockedLength(current);
      const pending = current.pending.slice(0, index);
      let { text, references } = current;
      // Nothing typed since: the line break Enter added goes with the lock.
      if (text.slice(lastEnd).trim().length === 0) {
        text = text.slice(0, lastEnd - 1);
        references = fittingReferences(text, references);
      }
      write(key, { ...current, text, references, pending });
    },
    forget(key) {
      if (!drafts.has(key)) return;
      write(key, EMPTY);
    },
  };
}

/** The app's conversation drafts: every composer of a chat reads and writes these. */
export const conversationDrafts = createConversationDrafts();
