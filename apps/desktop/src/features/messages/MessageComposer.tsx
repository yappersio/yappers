import { ArrowUp } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { ChatSecurityNote, type ChatSecurityWording } from "../scopedSpaces/ChatSecurityNote";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubComposer, type ComposerFeedback } from "../../shared/ui/composite/HubComposer";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import { directSendKey, directSendQueue } from "./directSendQueue";
import { encodeMessageDraft, MESSAGE_TEXT_MAX_BYTES } from "./messagesModel";

/** Drafts per conversation for this session, oldest first (bounded). */
const DRAFTS = 100;
const drafts = new Map<string, string>();

function keepDraft(key: string, value: string): void {
  drafts.delete(key);
  if (value.length === 0) return;
  drafts.set(key, value);
  if (drafts.size <= DRAFTS) return;
  const oldest = drafts.keys().next().value;
  if (oldest !== undefined) drafts.delete(oldest);
}

/**
 * The direct-message composer over P1E's `HubComposer` (design-system
 * 6.50, 10.9): the UTF-8 byte counter "n / 16,384" in the reserved footer,
 * the too-large note in the feedback strip. Nothing the reader types is
 * ever lost (MC3 finding F2): a message goes to the conversation's send
 * queue (`directSendQueue.ts`) and the composer clears at once, never
 * read-only and never waiting; the queue sends in order, and the timeline
 * shows each message as a pending row (with Retry and Discard when it
 * failed) until the conversation holds it. The draft is kept per
 * conversation for the session. It sits in the Space composer's wrapper
 * (`space-composer`), so each look places and dresses it exactly as its
 * channel's; a direct message has no attachments. The encryption statement
 * sits where each look writes it (the typing line, the footer hint, or
 * beside Send): the content is end-to-end encrypted to the other person's
 * devices.
 */
export function MessageComposer({
  accountId,
  peerAccountId,
  peerName,
}: {
  accountId: string;
  peerAccountId: string;
  peerName: string;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.messages;
  const { effective } = useAppearance();
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const securityNote = useMemo<ChatSecurityWording>(
    () => ({
      statement: text.e2eeStatement,
      abbreviation: text.e2eeAbbreviation,
      tooltip: text.composerE2eeTooltip,
      bandDetail: text.composerE2eeBandDetail,
      footerDetail: text.composerE2eeFooterDetail,
    }),
    [text],
  );
  const key = directSendKey(accountId, peerAccountId);
  const [draft, setDraft] = useState(() => drafts.get(key) ?? "");
  const [draftKey, setDraftKey] = useState(key);
  // Another conversation brings its own draft back.
  if (draftKey !== key) {
    setDraftKey(key);
    setDraft(drafts.get(key) ?? "");
  }
  useEffect(() => keepDraft(draftKey, draft), [draft, draftKey]);
  const encoded = encodeMessageDraft(draft);
  const tooLarge = encoded.kind === "invalid" && encoded.reason === "too_large";

  function submit() {
    if (encodeMessageDraft(draft).kind === "invalid") return;
    // Queued and cleared at once: the next message can follow while this one sends.
    directSendQueue.enqueue({ accountId, peerAccountId }, draft);
    setDraft("");
    if (TRACE_LATENCY) traceLatency("composer.submit", { length: draft.length, outcome: "queued", direct: true });
  }

  const feedback: ComposerFeedback | null = tooLarge ? { tone: "danger", text: text.draftTooLarge } : null;

  return (
    <div data-scope="space-composer" data-part="root">
      {/* The typing line's room where the look keeps one: no typing is shown (no evidence); its end holds Night's statement. */}
      <div data-scope="space-composer" data-part="typing">
        <ChatSecurityNote wording={securityNote} placement="band" />
      </div>
      <HubComposer
        value={draft}
        onValueChange={setDraft}
        onSubmit={submit}
        sendState="idle"
        readOnly={false}
        feedback={feedback}
        maxLength={MESSAGE_TEXT_MAX_BYTES}
        counter={{ bytes: true }}
        sendIcon={
          effective.experience === "lens" ? <ArrowUp focusable={false} /> : undefined
        }
        placeholder={text.composerPlaceholder(peerName)}
        label={text.composerLabel(peerName)}
        hint={
          <>
            <ChatSecurityNote wording={securityNote} placement="footer" />
            <span data-scope="space-composer" data-part="enter-hint">
              {text.enterToSend}
            </span>
          </>
        }
        labels={{
          send: text.send,
          saveEdit: text.send,
          sending: text.sending,
          sent: text.sent,
          retry: text.retrySend,
          counter: (count, max) =>
            text.byteCount(numbers.format(count), numbers.format(max)),
        }}
      />
      <ChatSecurityNote wording={securityNote} placement="bar" />
    </div>
  );
}
