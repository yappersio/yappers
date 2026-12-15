// A text message leaving a composer (finding #63, 2026-12-14; G0, 2026-12-15). Both chat composers
// (`ScopedComposer`, `MessageComposer`) send text through `textSends.send`:
//
// - The sent draft -- its text and the references picked in it -- leaves the field and the kept draft
//   at Enter, before the message is kept on this device (FE-02). Enter never finds it again: a slow
//   keep, a key landing meanwhile or a channel switch and back cannot send it twice. Words typed onto
//   it before the clear stay, without it, their references shifted with them.
// - The keep is the durable write (`SendQueue.submit`). When it is refused, nothing was queued, and
//   the draft comes back whole, references included: into the composer that shows the chat now
//   (whichever mounted meanwhile), ahead of anything typed since, and into the kept draft. FE-02
//   holds: a message is never lost, and never goes out with fewer references than it was written
//   with -- a private channel's name keeps the span its redaction needs.
// - Every chat's draft has a revision. A send starts a new one, and so does giving the draft back;
//   a draft write or restore made under an older revision (a render, an async callback or a kept
//   draft from before the send) is ignored, so the sent text cannot come back from a stale draft.
//   The kept draft is read *before* its revision advances, so what was typed into it since the
//   send survives (G0 finding 3).
// - A composer showing a chat registers its field (`attach`) while it is on screen; one that comes
//   back (a remount, an Activity re-show) after its chat's revision moved adopts the kept draft.
// - One text send per conversation at a time: another answers "busy" and leaves its text in place.
//
// An IME composing while the text is sent is handled by `compositionCut.ts`.

import { EMPTY_DRAFT, afterSent, restoreUnsent, type ComposerDraft } from "./composerDraft";

/** The composer on screen for a chat. */
export interface DraftField {
  /**
   * Changes the field from its current draft under `revision`. False when it could not (the
   * composer is gone or shows another chat): the kept draft is then all there is.
   */
  update(change: (current: ComposerDraft) => ComposerDraft, revision: number): boolean;
}

/** A chat's kept draft, as its composers read and write it (`scopedDrafts.ts`, `dmDrafts.ts`). */
export interface KeptDraft {
  /** The kept draft at the chat's current revision (empty when it predates it). */
  read(): ComposerDraft;
  /** Writes `draft` under `revision`; a revision older than the chat's is ignored. */
  write(draft: ComposerDraft, revision: number): void;
}

export interface TextSendFlow {
  /** The conversation (its draft revision, its field, one send at a time). */
  key: string;
  /** The field's draft at Enter, untrimmed, with its references. */
  submitted: ComposerDraft;
  kept: KeptDraft;
  /** Keeps the message on this device and queues it (FE-02); rejects when it could not be kept. */
  keep(): Promise<unknown>;
}

/** A kept draft and the revision it was written under. */
export interface RevisedDraft {
  value: string;
  references?: ComposerDraft["references"];
  revision: number;
}

export interface TextSends {
  /** Sends `flow.submitted`; rejects with the keep's error once the draft is given back. */
  send(flow: TextSendFlow): Promise<"sent" | "busy">;
  /** Registers the field showing `key`; the returned function lets it go. The latest one wins. */
  attach(key: string, field: DraftField): () => void;
  /** The chat's draft revision now: what a composer mounting or writing afresh works under. */
  current(key: string): number;
  /** Whether a write or restore made under `revision` is still current for `key`. */
  accepts(key: string, revision: number): boolean;
  /** A kept draft as a composer mounting reads it: empty when it predates the chat's revision. */
  restore(key: string, kept: RevisedDraft | undefined): ComposerDraft;
  sending(key: string): boolean;
}

export function createTextSends(): TextSends {
  const flying = new Set<string>();
  const revisions = new Map<string, number>();
  const fields = new Map<string, DraftField[]>();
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

  /** Applies `change` to the kept draft (read first) and the field showing `key`, under a new revision. */
  function revise(flow: TextSendFlow, change: (draft: ComposerDraft) => ComposerDraft): void {
    const kept = flow.kept.read();
    const revision = next(flow.key);
    flow.kept.write(change(kept), revision);
    // The field's own value is the newer one; its composer writes it to the kept draft in turn.
    const shown = fields.get(flow.key);
    shown?.[shown.length - 1]?.update(change, revision);
  }

  return {
    async send(flow) {
      if (flying.has(flow.key)) return "busy";
      flying.add(flow.key);
      try {
        revise(flow, (draft) => afterSent(flow.submitted, draft));
        try {
          await flow.keep();
        } catch (error) {
          revise(flow, (draft) => restoreUnsent(flow.submitted, draft));
          throw error;
        }
      } finally {
        flying.delete(flow.key);
      }
      return "sent";
    },
    attach(key, field) {
      const list = fields.get(key) ?? [];
      fields.set(key, [...list, field]);
      return () => {
        const left = (fields.get(key) ?? []).filter((held) => held !== field);
        if (left.length === 0) fields.delete(key);
        else fields.set(key, left);
      };
    },
    current,
    accepts,
    restore: (key, kept) =>
      kept !== undefined && accepts(key, kept.revision) && kept.value.length > 0
        ? { text: kept.value, references: kept.references ?? [] }
        : EMPTY_DRAFT,
    sending: (key) => flying.has(key),
  };
}

/** The app's sends, shared by every composer so a remount finds the same revisions and fields. */
export const textSends = createTextSends();
