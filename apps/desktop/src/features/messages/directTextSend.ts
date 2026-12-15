// A direct message's send flow (`composer/textSend.ts`), as `MessageComposer` runs it on Enter: the
// complete target (conversation and reply) is the intent two submissions are compared by and what
// the conversation's queue keeps and sends. A message goes as it was written, outer whitespace too.

import type { ComposerReply } from "../composer/replyModel";
import type { TextSendFlow } from "../composer/textSend";
import type { SendQueue } from "../../state/sendQueue";

import { directSendQueue, type DirectSendTarget } from "./directSendQueue";

export interface DirectTextSend {
  key: string;
  accountId: string;
  peerAccountId: string;
  replyTo: ComposerReply | null;
  queue?: SendQueue<DirectSendTarget>;
}

export function directTextSendFlow(send: DirectTextSend): TextSendFlow {
  const queue = send.queue ?? directSendQueue;
  return {
    key: send.key,
    forget: (requestId) => queue.forget(requestId),
    prepare(submission) {
      const target: DirectSendTarget = {
        accountId: send.accountId,
        peerAccountId: send.peerAccountId,
        ...(send.replyTo === null ? {} : { replyTo: send.replyTo }),
      };
      return {
        intent: JSON.stringify([target, submission.draft.text]),
        keep: (requestId) => queue.submit(target, submission.draft.text, requestId),
      };
    },
  };
}
