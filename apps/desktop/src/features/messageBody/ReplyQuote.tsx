// The quoted line above a reply (test round 1, T20), as on Discord: the author's name, the first
// line of what they wrote (with an attachment glyph when the message had files), and a click that
// jumps to the original. A message that is deleted, or one this device does not hold, says so
// instead ("Original message was deleted", "Original message is not available") and cannot be
// jumped to.
//
// The jump loads the page around the message when it is not on screen and highlights it for two
// seconds: in a Space through the scene's jump (`replyJump.ts`), in a conversation through
// `showDmMessage`. A jump that could not land says why in a toast, with a way to go on when
// there is one (the message is further back than one attempt reads; a failure to try again).
// One jump at a time per quote: a press while one runs does nothing, and a jump that finishes
// after the row left the screen says nothing.

import { Paperclip } from "lucide-react";
import { useEffect, useMemo, type CSSProperties } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { ConversationReplySnapshot } from "../../bridge/backend";
import type { ScopedMessageReply } from "../../bridge/scopedMessageDto";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { packPalette } from "../../shared/theme/packRegistry";
import { useAppearance } from "../../shared/theme/useAppearance";
import { fnv1a32 } from "../../shared/ui/art/seed";
import { toast } from "../../shared/ui/overlay/toast";
import { showDmMessage, type DmShowOutcome } from "../messages/dmJump";
import { scopedAuthor, type ScopedAuthorNaming } from "../scopedSpaces/scopedTimelineAdapter";
import type { ScopedJumpOutcome } from "../scopedSpaces/scopedSearchJump";

import {
  useChannelYappQuote,
  useDmYappQuote,
  useOpenQuotedYapp,
  YappQuoteBody,
  type YappQuote,
} from "../webxdc/YappReplyQuote";

import { createJumpRunner, type JumpNotice } from "./jumpRunner";
import { useSpaceReplyJump } from "./replyJump";
import {
  dmReplyFacts,
  spaceReplyFacts,
  type ConversationNames,
  type ReplyQuoteFacts,
} from "./replyQuoteModel";

/** The state of a quote that cannot jump: never busy. */
const IDLE_RUNNER = createStore(() => ({ busy: false }));

type ReplyText = MessageCatalog["messageBody"]["reply"];

/** The notice for a Space jump's outcome, or null when it landed or was overtaken (pure). */
export function spaceJumpNotice(outcome: ScopedJumpOutcome): JumpNotice | null {
  switch (outcome) {
    case "loaded":
    case "stale":
      return null;
    case "notLoaded":
      return { kind: "further" };
    case "missing":
      return { kind: "missing" };
    case "failed":
      return { kind: "failed" };
  }
}

/** The notice for a conversation jump's outcome, or null when it landed or was overtaken (pure). */
export function dmJumpNotice(outcome: DmShowOutcome): JumpNotice | null {
  switch (outcome) {
    case "shown":
    case "stale":
      return null;
    case "missing":
      return { kind: "missing" };
    case "failed":
      return { kind: "failed" };
  }
}

function showNotice(notice: JumpNotice, text: ReplyText, again: () => void): void {
  switch (notice.kind) {
    case "further":
      toast.show({
        tone: "info",
        title: text.jumpFurther,
        dedupeKey: "reply-jump",
        action: { label: text.keepLoading, onAction: again },
      });
      break;
    case "missing":
      toast.show({ tone: "info", title: text.jumpMissing, dedupeKey: "reply-jump" });
      break;
    case "failed":
      toast.show({
        tone: "danger",
        title: text.jumpFailed,
        dedupeKey: "reply-jump",
        action: { label: text.retry, onAction: again },
      });
      break;
  }
}

/** The colour of a name in the look's people palette (as the timelines colour authors). */
function useNameColor(accountId: string | null): string | undefined {
  const { effective } = useAppearance();
  const people = packPalette(effective.look).people;
  return accountId === null ? undefined : people[fnv1a32(accountId) % people.length]?.ink;
}

export interface ReplyQuoteViewProps {
  facts: ReplyQuoteFacts;
  /** The author's colour in the look's people palette, where the look colours names by person. */
  color?: string;
  /** Jumps to the original; null where the quote only reads. */
  onJump: (() => void) | null;
  busy: boolean;
  /** The quoted message is a Yapp instance: the quote is its compact card and Open opens that instance. */
  yapp?: { quote: YappQuote; onOpen: () => void } | null;
}

/** The quote as it draws one state. */
export function ReplyQuoteView({ facts, color, onJump, busy, yapp = null }: ReplyQuoteViewProps) {
  const { messages } = useI18n();
  const text = messages.messageBody.reply;
  if (facts.state !== "available") {
    return (
      <div data-scope="reply-quote" data-part="root" data-state={facts.state} className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-root">
        <span data-scope="reply-quote" data-part="connector" aria-hidden="true" className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-connector" />
        <span data-scope="reply-quote" data-part="note" data-type="caption" className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-note">
          {facts.state === "deleted" ? text.deleted : text.missing}
        </span>
      </div>
    );
  }
  if (yapp !== null) {
    return (
      <div
        aria-busy={busy || undefined}
        data-scope="reply-quote"
        data-part="root"
        data-state="available"
        data-actionable=""
        data-yapp=""
        style={color === undefined ? undefined : ({ "--person-color": color } as CSSProperties)}
        className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-root"
      >
        <button
          type="button"
          aria-label={onJump ? text.quoteLabel(facts.authorName, yapp.quote.name) : yapp.quote.name}
          onClick={onJump ?? yapp.onOpen}
        >
          <YappQuoteBody yapp={yapp.quote} />
        </button>
        <button
          type="button"
          data-part="excerpt"
          className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-excerpt"
          aria-label={messages.webxdc.replyYappLabel(yapp.quote.name)}
          onClick={yapp.onOpen}
        >
          {messages.webxdc.cardOpen}
        </button>
      </div>
    );
  }
  const excerpt =
    facts.expression === "gif" ? messages.expressions.gif.replyExcerpt
      : facts.expression === "sticker" ? messages.expressions.sticker.replyExcerpt
      : facts.excerpt !== "" ? facts.excerpt
      : facts.hasAttachments ? text.attachment : text.noText;
  const content = (
    <>
      <span data-scope="reply-quote" data-part="connector" aria-hidden="true" className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-connector" />
      <span
        data-scope="reply-quote"
        data-part="name"
        data-truncate=""
        data-user-text="" className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-name"
      >
        {facts.authorName}
      </span>
      <span
        data-scope="reply-quote"
        data-part="excerpt"
        data-truncate=""
        data-empty={facts.excerpt === "" ? "" : undefined}
        dir="auto" className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-excerpt"
      >
        {excerpt}
      </span>
      {facts.hasAttachments && facts.excerpt !== "" && (
        <Paperclip
          aria-hidden="true"
          focusable={false}
          data-scope="reply-quote"
          data-part="attachment" className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-attachment"
        />
      )}
    </>
  );
  const style = color === undefined ? undefined : ({ "--person-color": color } as CSSProperties);
  if (onJump === null) {
    return (
      <div data-scope="reply-quote" data-part="root" data-state="available" style={style} className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-root">
        {content}
      </div>
    );
  }
  return (
    <button
      type="button"
      aria-label={text.quoteLabel(facts.authorName, excerpt)}
      aria-busy={busy || undefined}
      data-scope="reply-quote"
      data-part="root"
      data-state="available"
      data-actionable=""
      style={style}
      onClick={onJump} className="hub-has-scope hub-scope-reply-quote hub-has-part hub-part-root"
    >
      {content}
    </button>
  );
}

/** One jump at a time from this quote (`jumpRunner.ts`), its notices in the reader's words. */
function useQuoteJump(
  jump: (() => Promise<JumpNotice | null>) | null,
  text: ReplyText,
): { onJump: (() => void) | null; busy: boolean } {
  const runner = useMemo(
    () =>
      jump === null
        ? null
        : createJumpRunner({
            run: jump,
            deliver: (notice, again) => showNotice(notice, text, again),
          }),
    [jump, text],
  );
  useEffect(() => runner?.attach(), [runner]);
  const busy = useStore(runner?.store ?? IDLE_RUNNER, (state) => state.busy);
  return { onJump: runner === null ? null : runner.press, busy };
}

/** The quote above a Space reply. */
export function SpaceReplyQuote({
  reply,
  naming,
  spaceId,
  channelId,
}: {
  reply: ScopedMessageReply;
  naming: ScopedAuthorNaming;
  /** Where the reply is written: a quoted Yapp message is asked of the host under this channel. */
  spaceId: string;
  channelId: string;
}) {
  const { messages } = useI18n();
  const text = messages.messageBody.reply;
  const usedLine = messages.botCommands.usedLine;
  const facts = useMemo(() => {
    const quoted = spaceReplyFacts(reply, (accountId) => scopedAuthor(accountId, naming).name);
    // A bot's answer to a slash command reads "<invoker> used /<command>" above it, as on
    // Discord (docs/design/bot-accounts.md), not the command's text.
    return quoted.state === "available" && reply.command !== undefined
      ? { ...quoted, excerpt: usedLine(reply.command), hasAttachments: false, expression: null }
      : quoted;
  }, [naming, reply, usedLine]);
  const spaceJump = useSpaceReplyJump();
  const target = reply.targetOperationId;
  const jump = useMemo(
    () =>
      facts.state !== "available" || spaceJump === null
        ? null
        : async () => spaceJumpNotice(await spaceJump(target)),
    [facts.state, spaceJump, target],
  );
  const { onJump, busy } = useQuoteJump(jump, text);
  const color = useNameColor(facts.state === "available" ? facts.authorAccountId : null);
  const quote = useChannelYappQuote(spaceId, channelId, target, facts.state === "available" && reply.hasAttachments);
  const onOpen = useOpenQuotedYapp(quote, onJump);
  return <ReplyQuoteView facts={facts} color={color} onJump={onJump} busy={busy}
    yapp={quote !== null && onOpen !== null ? { quote, onOpen } : null} />;
}

/** The quote above a direct-message reply. */
export function DmReplyQuote({
  reply,
  names,
  peerAccountId,
}: {
  reply: ConversationReplySnapshot;
  names: ConversationNames;
  peerAccountId: string;
}) {
  const { messages } = useI18n();
  const text = messages.messageBody.reply;
  const { accountId, selfName, peerName } = names;
  const facts = useMemo(
    () => dmReplyFacts(reply, { accountId, selfName, peerName }),
    [accountId, peerName, reply, selfName],
  );
  const deliveryId = reply.deliveryId;
  const jump = useMemo(
    () =>
      facts.state !== "available"
        ? null
        : async () => dmJumpNotice(await showDmMessage(accountId, peerAccountId, deliveryId)),
    [accountId, deliveryId, facts.state, peerAccountId],
  );
  const { onJump, busy } = useQuoteJump(jump, text);
  const color = useNameColor(facts.state === "available" ? facts.authorAccountId : null);
  const quote = useDmYappQuote(peerAccountId, deliveryId, facts.state === "available");
  const onOpen = useOpenQuotedYapp(quote, onJump);
  return <ReplyQuoteView facts={facts} color={color} onJump={onJump} busy={busy}
    yapp={quote !== null && onOpen !== null ? { quote, onOpen } : null} />;
}
