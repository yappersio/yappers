// The composer's side of a reply (test round 1, T20): says to the rows of its conversation that it takes
// replies while it is mounted and writable, holds the reply a Reply action began (`replyStore.ts`),
// and shows it as the "Replying to ..." strip above the input with the excerpt, a cancel button and
// Esc. A new reply puts the caret in the input and says who is answered to assistive technology. The
// send carries the reply (`reply`) and clears it (`clear`); the strip gives way to an edit's, and
// comes back with the reply still waiting once the edit ends.

import { useCallback, useEffect, useMemo, useRef, type ReactNode, type RefObject } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { ComposerContext } from "../../shared/ui/composite/HubComposer";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";

import type { ComposerReply } from "./replyModel";
import { composerReplies, useComposerReply } from "./replyStore";

export interface ReplyStrip {
  /** The reply waiting in this conversation, whether or not the strip shows it now. */
  reply: ComposerReply | null;
  /** The strip, or null while there is no reply or an edit has the strip. */
  context: ComposerContext | null;
  /** Drops the reply (cancelled, or sent). */
  clear(): void;
}

export function useReplyStrip({
  conversationKey,
  takesReplies,
  showing,
  inputRef,
}: {
  conversationKey: string;
  /** The composer accepts replies now: mounted, writable. */
  takesReplies: boolean;
  /** The strip may show (no edit holds it). */
  showing: boolean;
  inputRef: RefObject<HTMLTextAreaElement | null>;
}): ReplyStrip {
  const { messages } = useI18n();
  const text = messages.composer;
  const reply = useComposerReply(conversationKey);

  useEffect(
    () => (takesReplies ? composerReplies.attach(conversationKey) : undefined),
    [conversationKey, takesReplies],
  );

  const clear = useCallback(() => composerReplies.clear(conversationKey), [conversationKey]);

  // A new reply: the caret goes to the input, and the reader is told who is answered.
  const wording = useRef(text);
  wording.current = text;
  const shown = useRef(showing);
  shown.current = showing;
  useEffect(() => {
    if (reply === null || !shown.current) return;
    inputRef.current?.focus({ preventScroll: true });
    announceMessage(reply.own ? wording.current.replyStartedToSelf : wording.current.replyStarted(reply.authorName));
  }, [inputRef, reply]);

  const context = useMemo<ComposerContext | null>(() => {
    if (reply === null || !showing) return null;
    const excerpt = reply.excerpt.length > 0 ? reply.excerpt : reply.hasAttachments ? text.replyAttachment : "";
    const hint: ReactNode = (
      <>
        <HubKbd keys={[text.replyKeyEscape]} /> {text.replyHintCancel}
      </>
    );
    return {
      kind: "reply",
      title: reply.own ? text.replyingToSelf : text.replyingTo(reply.authorName),
      excerpt,
      hint,
      cancelLabel: text.cancelReply,
      onCancel: clear,
    };
  }, [clear, reply, showing, text]);

  return { reply, context, clear };
}
