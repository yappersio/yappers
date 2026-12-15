// A channel text message's send flow (`composer/textSend.ts`), as `ScopedComposer` runs it on Enter:
// the word filter's check of the submitted text, and -- once its turn comes -- the complete target
// (channel, thread, reply, picked people, references in the trimmed text's units), which is both
// the intent two submissions are compared by and what the channel queue keeps and sends.

import type { ComposerReply } from "../composer/replyModel";
import { referencesForSend } from "../composer/referenceModel";
import type { TextSendFlow } from "../composer/textSend";
import { pickedMentions } from "../composer/useMentionSuggest";
import type { SpaceReference } from "../../state/sendIntents";
import type { SendQueue } from "../../state/sendQueue";

import { scopedSendQueue, type ScopedSendTarget } from "./scopedSendQueue";

export interface ScopedTextSend {
  key: string;
  spaceId: string;
  channelId: string;
  thread?: string;
  /** The message answered, as Enter found it. */
  replyTo: ComposerReply | null;
  /** The people picked in the draft. */
  people: ReadonlyMap<string, string>;
  /** The word filter's look at the submitted text; absent, nothing is checked. */
  judge?(text: string, references: readonly SpaceReference[]): Promise<boolean>;
  queue?: SendQueue<ScopedSendTarget>;
}

export function scopedTextSendFlow(send: ScopedTextSend): TextSendFlow {
  const queue = send.queue ?? scopedSendQueue;
  const referencesOf = (submission: { text: string; draft: { text: string; references: readonly SpaceReference[] } }) =>
    referencesForSend(submission.draft.text, submission.text, submission.draft.references);
  return {
    key: send.key,
    ...(send.judge === undefined ? {} : {
      check: (submission) => send.judge!(submission.text, referencesOf(submission)),
    }),
    forget: (requestId) => queue.forget(requestId),
    prepare(submission) {
      const references = referencesOf(submission);
      const mentions = pickedMentions(send.people, submission.text);
      const target: ScopedSendTarget = {
        spaceId: send.spaceId,
        channelId: send.channelId,
        ...(send.thread === undefined ? {} : { thread: send.thread }),
        ...(send.replyTo === null ? {} : { replyTo: send.replyTo }),
        ...(mentions.length === 0 ? {} : { mentions }),
        ...(references.length === 0 ? {} : { references }),
      };
      return {
        intent: JSON.stringify([target, submission.text]),
        keep: (requestId) => queue.submit(target, submission.text, requestId),
      };
    },
  };
}
