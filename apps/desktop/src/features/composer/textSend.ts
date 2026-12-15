// A text message leaving a composer (finding #63, 2026-12-14; G0, 2026-12-15). Both chat composers
// (`ScopedComposer`, `MessageComposer`) send text through `textSends.send`, which owns the
// submission from Enter until the message is kept on this device:
//
// - The sent draft -- its text and the references picked in it -- leaves the field and the kept draft
//   at Enter, before anything is awaited. Enter never finds it again: a slow check or keep, a key
//   landing meanwhile, or a channel switch and back cannot send it twice, and a later Enter sends
//   whatever was typed since as a message of its own. Words typed onto it before the clear stay,
//   without it, their references shifted with them.
// - Then the courtesy check (the Space's word filter) looks at what was submitted, and the keep (the
//   durable write, `SendQueue.submit`) runs. When the check stops it or the keep is refused, nothing
//   was queued and the draft comes back whole, references included: into the composer that shows the
//   chat now (whichever mounted meanwhile), ahead of anything typed since, and into the kept draft.
// - Each submission has a send request id. A draft given back keeps its id: sent again as it is, it
//   goes under the same id, so a keep that committed natively while reporting a failure is the same
//   request, never a second message. Once the draft is sent changed, or another is given back, the
//   old id is let go (`forget`), so a request kept unseen cannot go out after a restart beside it.
// - Every chat's draft has a revision. A send starts a new one, and so does giving the draft back;
//   a draft write or restore made under an older revision (a render, an async callback or a kept
//   draft from before the send) is ignored. The kept draft is read *before* its revision advances,
//   so what was typed into it since the send survives (G0 finding 3).
// - A composer showing a chat registers its field (`attach`) while it is on screen; one that comes
//   back (a remount, an Activity re-show) after its chat's revision moved adopts the kept draft.
// - Only the clear at Enter cuts an IME composition (it is composing the sent text); a draft given
//   back leaves the composition the person began since alone (`compositionCut.ts`).

import { newSendRequestId } from "../../bridge/pendingSendsBridge";

import { EMPTY_DRAFT, afterSent, restoreUnsent, type ComposerDraft } from "./composerDraft";

/** Why a send changes the field: it was sent (cleared at Enter), or it came back. */
export type DraftCause = "sent" | "returned";

/** The composer on screen for a chat. */
export interface DraftField {
  /**
   * Changes the field from its current draft under `revision`. False when it could not (the
   * composer is gone or shows another chat): the kept draft is then all there is.
   */
  update(change: (current: ComposerDraft) => ComposerDraft, revision: number, cause: DraftCause): boolean;
}

/** A chat's kept draft, as its composers read and write it (`scopedDrafts.ts`, `dmDrafts.ts`). */
export interface KeptDraft {
  /** The kept draft at the chat's current revision (empty when it predates it). */
  read(): ComposerDraft;
  /** Writes `draft` under `revision`; a revision older than the chat's is ignored. */
  write(draft: ComposerDraft, revision: number): void;
}

export interface TextSendFlow {
  /** The conversation (its draft revision, its field, its given-back request). */
  key: string;
  /** The field's draft at Enter, untrimmed, with its references. */
  submitted: ComposerDraft;
  kept: KeptDraft;
  /** The courtesy check of what was submitted; false stops the send and gives the draft back. */
  check?(): Promise<boolean>;
  /** Keeps the message on this device under `requestId` and queues it (FE-02); rejects when it could not be kept. */
  keep(requestId: string): Promise<unknown>;
  /** A request id given back earlier that will not be sent as it was: let it go, best effort. */
  forget?(requestId: string): void;
}

/** A kept draft and the revision it was written under. */
export interface RevisedDraft {
  value: string;
  references?: ComposerDraft["references"];
  revision: number;
}

export interface TextSends {
  /**
   * Sends `flow.submitted`: "sent" once it is kept, "blocked" when the check stopped it (the draft is
   * back). Rejects with the keep's error once the draft is given back.
   */
  send(flow: TextSendFlow): Promise<"sent" | "blocked">;
  /** Registers the field showing `key`; the returned function lets it go. The latest one wins. */
  attach(key: string, field: DraftField): () => void;
  /** The chat's draft revision now: what a composer mounting or writing afresh works under. */
  current(key: string): number;
  /** Whether a write or restore made under `revision` is still current for `key`. */
  accepts(key: string, revision: number): boolean;
  /** A kept draft as a composer mounting reads it: empty when it predates the chat's revision. */
  restore(key: string, kept: RevisedDraft | undefined): ComposerDraft;
}

interface GivenBack {
  draft: ComposerDraft;
  requestId: string;
  forget?: (requestId: string) => void;
}

function sameDraft(left: ComposerDraft, right: ComposerDraft): boolean {
  return left.text === right.text && JSON.stringify(left.references) === JSON.stringify(right.references);
}

/** Bounded: a chat not sent in for long falls back to revision 0 and lets its given-back id go. */
const CHATS = 500;

export function createTextSends(newRequestId: () => string = newSendRequestId): TextSends {
  const revisions = new Map<string, number>();
  const fields = new Map<string, DraftField[]>();
  const givenBack = new Map<string, GivenBack>();
  let counter = 0;

  const current = (key: string) => revisions.get(key) ?? 0;
  function next(key: string): number {
    counter += 1;
    revisions.delete(key);
    revisions.set(key, counter);
    if (revisions.size > CHATS) revisions.delete(revisions.keys().next().value!);
    return counter;
  }
  const accepts = (key: string, revision: number) => revision >= current(key);

  /** Applies `change` to the kept draft (read first) and the field showing `key`, under a new revision. */
  function revise(flow: TextSendFlow, change: (draft: ComposerDraft) => ComposerDraft, cause: DraftCause): void {
    const kept = flow.kept.read();
    const revision = next(flow.key);
    flow.kept.write(change(kept), revision);
    // The field's own value is the newer one; its composer writes it to the kept draft in turn.
    const shown = fields.get(flow.key);
    shown?.[shown.length - 1]?.update(change, revision, cause);
  }

  /** The request id `flow` goes under: a given-back draft's own when it is sent unchanged. */
  function requestFor(flow: TextSendFlow): string {
    const back = givenBack.get(flow.key);
    givenBack.delete(flow.key);
    if (back !== undefined && sameDraft(back.draft, flow.submitted)) return back.requestId;
    back?.forget?.(back.requestId);
    return newRequestId();
  }

  function giveBack(flow: TextSendFlow, requestId: string | null): void {
    revise(flow, (draft) => restoreUnsent(flow.submitted, draft), "returned");
    if (requestId === null) return;
    const earlier = givenBack.get(flow.key);
    if (earlier !== undefined && earlier.requestId !== requestId) earlier.forget?.(earlier.requestId);
    givenBack.delete(flow.key);
    givenBack.set(flow.key, { draft: flow.submitted, requestId, ...(flow.forget === undefined ? {} : { forget: flow.forget }) });
    if (givenBack.size > CHATS) givenBack.delete(givenBack.keys().next().value!);
  }

  return {
    async send(flow) {
      const requestId = requestFor(flow);
      revise(flow, (draft) => afterSent(flow.submitted, draft), "sent");
      let passed: boolean;
      try {
        passed = flow.check === undefined || (await flow.check());
      } catch (error) {
        // Nothing was kept under the request yet: a new one is as good.
        giveBack(flow, null);
        throw error;
      }
      if (!passed) {
        giveBack(flow, null);
        return "blocked";
      }
      try {
        await flow.keep(requestId);
      } catch (error) {
        giveBack(flow, requestId);
        throw error;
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
  };
}

/** The app's sends, shared by every composer so a remount finds the same revisions and fields. */
export const textSends = createTextSends();
