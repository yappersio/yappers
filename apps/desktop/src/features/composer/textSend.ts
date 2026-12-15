// A text message leaving a composer (finding #63, 2026-12-14). Both chat composers (`ScopedComposer`,
// `MessageComposer`) send text through `textSends.send`:
//
// - A draft with reference spans stays in place until the message is kept on this device. Its
//   picks survive a rejected write. Other text leaves the field and kept draft at Enter (FE-02).
//   Clearing only once it was kept, and only if the field still held exactly it,
//   left it in place whenever a key landed during a slow keep: the next Enter sent it again with the
//   new words after it. Words typed onto the sent text before the clear stay, without it.
// - Every chat's draft has a revision. A send starts a new one, and so does giving the text back
//   after a keep that failed; a draft write or a restore made under an older revision (a render, an
//   async callback or a kept draft from before the send) is ignored, so the sent text cannot come
//   back from a stale draft. Nothing here reads the text to decide that.
// - A keep that fails gives the text back: into the field, ahead of anything typed since, or into
//   the kept draft of a conversation left meanwhile. FE-02 holds: a message is never lost.
// - One text send per conversation at a time: another waits (answers "busy"), it never doubles.
//
// An IME composing while the text is sent is handled by `compositionCut.ts`.

import { holdsSentDraft } from "./sentDraft";

/** The field or the kept draft: changed from its current value, under `revision`. */
export interface DraftSlot {
  update(change: (current: string) => string, revision: number): void;
}

export interface TextSendFlow {
  /** The conversation (its draft revision, one send at a time). */
  key: string;
  submitted: string;
  field: DraftSlot;
  kept: DraftSlot;
  /** The composer that sent is still the one on screen for `key`. */
  isCurrent(): boolean;
  /** Keeps the message on this device and queues it (FE-02); rejects when it could not be kept. */
  keep(): Promise<unknown>;
  /** Leave the field and its picks intact until storage accepts a reference-bearing draft. */
  clearAfterKeep?: boolean;
}

/** A kept draft and the revision it was written under. */
export interface RevisedDraft {
  value: string;
  revision: number;
}

/** What stays in the field once `submitted` went: words typed after it, never it (pure). */
export function afterSent(submitted: string, current: string): string {
  if (holdsSentDraft(submitted, current)) return "";
  const sent = submitted.trim();
  const held = current.trimStart();
  if (sent.length > 0 && held.startsWith(sent)) return held.slice(sent.length).trimStart();
  return current;
}

/** The field or draft after a send that failed: the text first, anything typed since after it (pure). */
export function restoreUnsent(submitted: string, current: string): string {
  if (current.trim().length === 0) return submitted;
  return `${submitted}\n${current}`;
}

export interface TextSends {
  /** Sends `flow.submitted`; rejects with the keep's error once the text is given back. */
  send(flow: TextSendFlow): Promise<"sent" | "busy">;
  /** The chat's draft revision now: what a composer mounting or writing afresh works under. */
  current(key: string): number;
  /** Whether a write or restore made under `revision` is still current for `key`. */
  accepts(key: string, revision: number): boolean;
  /** A kept draft as a composer mounting reads it: empty when it predates the chat's revision. */
  restore(key: string, kept: RevisedDraft | undefined): string;
  sending(key: string): boolean;
}

export function createTextSends(): TextSends {
  const flying = new Set<string>();
  const revisions = new Map<string, number>();
  let counter = 0;

  const current = (key: string) => revisions.get(key) ?? 0;
  function next(key: string): number {
    counter += 1;
    revisions.delete(key);
    revisions.set(key, counter);
    // Bounded: a chat not sent in for long falls back to revision 0, which only its own fresh writes use.
    if (revisions.size > 500) revisions.delete(revisions.keys().next().value!);
    return counter;
  }
  const accepts = (key: string, revision: number) => revision >= current(key);

  return {
    async send(flow) {
      if (flying.has(flow.key)) return "busy";
      flying.add(flow.key);
      try {
        if (flow.clearAfterKeep) await flow.keep();
        const sent = next(flow.key);
        flow.field.update((field) => afterSent(flow.submitted, field), sent);
        flow.kept.update((kept) => afterSent(flow.submitted, kept), sent);
        if (!flow.clearAfterKeep) {
          try {
            await flow.keep();
          } catch (error) {
            const back = next(flow.key);
            (flow.isCurrent() ? flow.field : flow.kept).update((field) => restoreUnsent(flow.submitted, field), back);
            throw error;
          }
        }
      } finally {
        flying.delete(flow.key);
      }
      return "sent";
    },
    current,
    accepts,
    restore: (key, kept) => (kept !== undefined && accepts(key, kept.revision) ? kept.value : ""),
    sending: (key) => flying.has(key),
  };
}

/** The app's sends, shared by every composer so a remount finds the same revisions. */
export const textSends = createTextSends();
