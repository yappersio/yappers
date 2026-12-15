// A text message leaving a composer (finding #63; G0). Both chat composers (`ScopedComposer`,
// `MessageComposer`) send text through `textSends.send`, which owns the submission from Enter until
// this device keeps the message, under the send queue's invariants (`state/sendQueue.ts`):
//
// - Enter locks the draft's free text as a submission (`conversationDrafts.ts`): it stays in the
//   draft until the device keeps it, and Enter cannot take it twice. Typing goes
//   on after it; a later Enter submits only what was typed since.
// - Submissions of one conversation reach storage in Enter order. Each one's courtesy check (the
//   Space's word filter) starts at once, but its keep waits for every earlier submission to be kept
//   or refused. A refused or blocked one releases itself and every later one, so none overtakes it.
// - A submission is kept under a send request id. One that was refused may still have committed
//   natively, so its id stays this conversation's until settled: a later submission with the same
//   complete intent goes under it again (native storage keeps a request once, and sends it once);
//   erasing the returned text or submitting any other intent discards the old request natively.
//   Until that succeeds, the new text stays in the draft. A blocked check settles nothing.
// - Kept: the text leaves the draft. Refused: it is draft text again, ahead of what was typed since.
//
// An IME composing at Enter is the composer's to cut (`compositionCut.ts`); nothing here touches the
// field, so a composition begun later is never cut.

import { newSendRequestId } from "../../bridge/pendingSendsBridge";
import type { SpaceReference } from "../../state/sendIntents";

import { conversationDrafts, type ConversationDrafts, type Submission } from "./conversationDrafts";

export interface PreparedSend {
  /** Also return newly resolved spans to the draft if saving fails. */
  references?: readonly SpaceReference[];
  /** The complete send intent (target and text): what makes two submissions the same message. */
  intent: string;
  /** Keeps the message on this device under `requestId` and queues it (FE-02); rejects when it could not be kept. */
  keep(requestId: string): Promise<unknown>;
}

export interface TextSendFlow {
  /** The conversation: its draft, its order, its unsettled requests. */
  key: string;
  /** The courtesy check of the submission; false stops it and gives its text back. */
  check?(submission: Submission): Promise<boolean>;
  /** The send of the submission, prepared once its turn comes. */
  prepare(submission: Submission): PreparedSend | Promise<PreparedSend>;
  /** Discards a request natively; resolves once that is acknowledged (also when nothing was kept). */
  forget(requestId: string): Promise<unknown>;
}

export type TextSendOutcome = "sent" | "blocked" | "empty" | "cancelled";

export interface TextSends {
  /**
   * Submits the conversation's free draft text: "sent" once kept, "blocked" when the check stopped
   * it, "empty" when there was nothing to send, "cancelled" when an earlier submission was refused
   * first (its text is draft text again). Rejects with the keep's error once the text is back.
   */
  send(flow: TextSendFlow): Promise<TextSendOutcome>;
  /** The request ids a conversation's refused submissions left unsettled (tests, diagnostics). */
  unsettled(key: string): readonly string[];
}

interface Unsettled {
  requestId: string;
  intent: string;
  unsubscribe?: () => void;
  cancelling?: boolean;
  deletion?: Promise<void>;
}

export function createTextSends(
  drafts: ConversationDrafts = conversationDrafts,
  newRequestId: () => string = newSendRequestId,
): TextSends {
  const order = new Map<string, Promise<void>>();
  // Only one keep per conversation can be unsettled. A replacement must
  // finish cancelling it before it can acquire a request of its own.
  const open = new Map<string, Unsettled>();

  // An edit can race the next Enter. Share one deletion, and keep the
  // cancellation binding even if the reader types the old text again.
  function cancel(flow: TextSendFlow, request: Unsettled) {
    request.unsubscribe?.();
    delete request.unsubscribe;
    request.cancelling = true;
    return request.deletion ??= flow.forget(request.requestId).then(() => {
      open.delete(flow.key);
    }, error => {
      delete request.deletion;
      throw error;
    });
  }

  return {
    async send(flow) {
      const submission = drafts.submit(flow.key);
      if (submission === null) return "empty";
      const before = order.get(flow.key) ?? Promise.resolve();
      let finish!: () => void;
      const mine = new Promise<void>((resolve) => { finish = resolve; });
      const turn = before.then(() => mine);
      order.set(flow.key, turn);
      let prepared: PreparedSend | undefined;
      try {
        const checked = flow.check?.(submission);
        // A fast rejection may precede this submission's turn.
        void checked?.catch(() => undefined);
        await before;
        const passed = checked === undefined || await checked;
        // An earlier submission was refused: this one, which may not overtake it, is draft text again.
        if (!drafts.isPending(flow.key, submission.id)) return "cancelled";
        if (!passed) {
          drafts.release(flow.key, submission.id);
          return "blocked";
        }
        prepared = await flow.prepare(submission);
        if (!drafts.isPending(flow.key, submission.id)) return "cancelled";
        const previous = open.get(flow.key);
        if (previous && (previous.cancelling || previous.intent !== prepared.intent)) {
          await cancel(flow, previous);
          if (!drafts.isPending(flow.key, submission.id)) return "cancelled";
        } else {
          previous?.unsubscribe?.();
        }
        const requestId = open.get(flow.key)?.requestId ?? newRequestId();
        const request: Unsettled = { requestId, intent: prepared.intent };
        open.set(flow.key, request);
        try {
          await prepared.keep(requestId);
        } catch (error) {
          // Watch only the returned submission. A retry locks it again,
          // and later typing may already be present after its line break.
          request.unsubscribe = drafts.subscribe(flow.key, () => {
            const draft = drafts.read(flow.key);
            if (!draft.pending.length && !draft.text.startsWith(submission.draft.text)) {
              void cancel(flow, request).catch(() => undefined);
            }
          });
          throw error;
        }
        open.delete(flow.key);
        drafts.accept(flow.key, submission.id);
        return "sent";
      } catch (error) {
        drafts.release(flow.key, submission.id, prepared?.references);
        throw error;
      } finally {
        finish();
        if (order.get(flow.key) === turn) order.delete(flow.key);
      }
    },
    unsettled: (key) => open.has(key) ? [open.get(key)!.requestId] : [],
  };
}

/** The app's sends over the app's drafts. */
export const textSends = createTextSends();
