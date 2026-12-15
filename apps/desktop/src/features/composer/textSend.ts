// A text message leaving a composer (finding #63; G0). Both chat composers (`ScopedComposer`,
// `MessageComposer`) send text through `textSends.send`, which owns the submission from Enter until
// this device keeps the message, under the send queue's invariants (`state/sendQueue.ts`):
//
// - Enter locks the draft's free text as a submission (`conversationDrafts.ts`): it stays in the
//   draft, visibly waiting, until the device keeps it, and Enter cannot take it twice. Typing goes
//   on after it; a later Enter submits only what was typed since.
// - Submissions of one conversation reach storage in Enter order. Each one's courtesy check (the
//   Space's word filter) starts at once, but its keep waits for every earlier submission to be kept
//   or refused. A refused or blocked one releases itself and every later one, so none overtakes it.
// - A submission is kept under a send request id. One that was refused may still have committed
//   natively, so its id stays this conversation's until settled: a later submission with the same
//   complete intent goes under it again (native storage keeps a request once, and sends it once);
//   one with any other intent first has the old request discarded natively, and waits -- refused,
//   its text kept -- while that discard fails. A blocked check settles nothing.
// - Kept: the text leaves the draft. Refused: it is draft text again, ahead of what was typed since.
//
// An IME composing at Enter is the composer's to cut (`compositionCut.ts`); nothing here touches the
// field, so a composition begun later is never cut.

import { newSendRequestId } from "../../bridge/pendingSendsBridge";

import { conversationDrafts, type ConversationDrafts, type Submission } from "./conversationDrafts";

export interface PreparedSend {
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
  prepare(submission: Submission): PreparedSend;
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
}

export function createTextSends(
  drafts: ConversationDrafts = conversationDrafts,
  newRequestId: () => string = newSendRequestId,
): TextSends {
  const order = new Map<string, Promise<void>>();
  const open = new Map<string, Unsettled[]>();

  /** The request this intent goes under; earlier requests of other intents are discarded first. */
  async function settle(flow: TextSendFlow, intent: string): Promise<string> {
    let reuse: string | null = null;
    for (const held of [...(open.get(flow.key) ?? [])]) {
      if (held.intent === intent && reuse === null) {
        reuse = held.requestId;
        continue;
      }
      await flow.forget(held.requestId);
      open.set(flow.key, (open.get(flow.key) ?? []).filter((kept) => kept !== held));
    }
    return reuse ?? newRequestId();
  }

  function remember(key: string, requestId: string, intent: string) {
    const list = (open.get(key) ?? []).filter((held) => held.requestId !== requestId);
    open.set(key, [...list, { requestId, intent }]);
  }

  function settled(key: string, requestId: string) {
    const list = (open.get(key) ?? []).filter((held) => held.requestId !== requestId);
    if (list.length === 0) open.delete(key);
    else open.set(key, list);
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
      const checked = flow.check === undefined ? Promise.resolve(true) : flow.check(submission);
      // Awaited below, after the earlier submissions; a failure before then is not unhandled.
      void checked.catch(() => undefined);
      try {
        await before;
        let passed: boolean;
        try {
          passed = await checked;
        } catch (error) {
          if (drafts.isPending(flow.key, submission.id)) drafts.release(flow.key, submission.id);
          throw error;
        }
        // An earlier submission was refused: this one, which may not overtake it, is draft text again.
        if (!drafts.isPending(flow.key, submission.id)) return "cancelled";
        if (!passed) {
          drafts.release(flow.key, submission.id);
          return "blocked";
        }
        const prepared = flow.prepare(submission);
        let requestId: string;
        try {
          requestId = await settle(flow, prepared.intent);
        } catch (error) {
          drafts.release(flow.key, submission.id);
          throw error;
        }
        try {
          await prepared.keep(requestId);
        } catch (error) {
          remember(flow.key, requestId, prepared.intent);
          drafts.release(flow.key, submission.id);
          throw error;
        }
        settled(flow.key, requestId);
        drafts.accept(flow.key, submission.id);
        return "sent";
      } finally {
        finish();
        if (order.get(flow.key) === turn) order.delete(flow.key);
      }
    },
    unsettled: (key) => (open.get(key) ?? []).map((held) => held.requestId),
  };
}

/** The app's sends over the app's drafts. */
export const textSends = createTextSends();
