// Polls: a resolved poll card stands in for its message's fallback line
// ("Poll: <question> (update to vote)"), which only an older client shows.
// Both rows (a Space's and a conversation's) take their content from here.

import type { ReactNode } from "react";

import type { MessageBodyParts } from "./useMessageBody";

/** `body` with `card` in place of the fallback text and its embeds. */
export function withPollCard(body: MessageBodyParts, card: ReactNode): MessageBodyParts {
  return { ...body, text: null, body: undefined, embeds: card, mentionsReader: false };
}
