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

import { scopedChannelSource, scopedSendQueue, type ScopedSendTarget } from "./scopedSendQueue";
import { ChannelsUnknown, redactReferences } from "./sendRedaction";

export interface ScopedTextSend {
  key: string;
  spaceId: string;
  channelId: string;
  thread?: string;
  /** The message answered, as Enter found it. */
  replyTo: ComposerReply | null;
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
    async prepare(submission) {
      const picks = referencesOf(submission);
      // Complete the target before comparing, saving or dispatching it. When
      // offline, keep the draft durable and require the lookup at dispatch.
      let channelsChecked = submission.text.includes("#");
      const references = await redactReferences(send.spaceId, submission.text, picks, scopedChannelSource)
        .catch(error => {
          if (!(error instanceof ChannelsUnknown)) throw error;
          channelsChecked = false;
          return error.references;
        });
      const mentions = pickedMentions(references);
      const target: ScopedSendTarget = {
        spaceId: send.spaceId,
        channelId: send.channelId,
        ...(send.thread === undefined ? {} : { thread: send.thread }),
        ...(send.replyTo === null ? {} : { replyTo: send.replyTo }),
        ...(mentions.length === 0 ? {} : { mentions }),
        ...(references.length === 0 ? {} : { references }),
        ...(channelsChecked && { channelsChecked }),
      };
      return {
        references,
        intent: JSON.stringify([target, submission.text]),
        keep: (requestId) => queue.submit(target, submission.text, requestId),
      };
    },
  };
}
