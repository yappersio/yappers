import { ArrowUp } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  commandErrorCode,
  sendPacket,
  type PacketDeliveryResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { ChatSecurityNote, type ChatSecurityWording } from "../scopedSpaces/ChatSecurityNote";
import { useAppearance } from "../../shared/theme/useAppearance";
import {
  HubComposer,
  type ComposerFeedback,
  type ComposerSendState,
} from "../../shared/ui/composite/HubComposer";
import {
  encodeMessageDraft,
  MESSAGE_TEXT_CONTENT_TYPE,
  MESSAGE_TEXT_MAX_BYTES,
} from "./messagesModel";
import { ownsMessageSendResponse } from "./messageComposerSession";

/**
 * The direct-message composer over P1E's `HubComposer` (design-system
 * 6.50, 10.9): the UTF-8 byte counter "n / 16,384" in the reserved footer,
 * the too-large and send-failed notes in the feedback strip, the send morph
 * of 8.2 B. A send carries its conversation and generation: a late answer
 * for another conversation never clears this draft. It sits in the Space
 * composer's wrapper (`space-composer`), so each look places and dresses it
 * exactly as its channel's; a direct message has no attachments. The
 * encryption statement sits where each look writes it (the typing line, the
 * footer hint, or beside Send): the content is end-to-end encrypted to the
 * other person's devices.
 */
export function MessageComposer({
  accountId,
  peerAccountId,
  peerName,
  onSent,
}: {
  accountId: string;
  peerAccountId: string;
  peerName: string;
  onSent(response: PacketDeliveryResponse): void;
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
  const [draft, setDraft] = useState("");
  const [sendState, setSendState] = useState<ComposerSendState>("idle");
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const generation = useRef(0);
  const encoded = encodeMessageDraft(draft);
  const tooLarge = encoded.kind === "invalid" && encoded.reason === "too_large";

  useEffect(() => {
    generation.current += 1;
    setDraft("");
    setSendState("idle");
    setErrorCode(null);
    return () => {
      generation.current += 1;
    };
  }, [accountId, peerAccountId]);

  async function submit() {
    const payload = encodeMessageDraft(draft);
    if (sendState === "sending" || payload.kind === "invalid") return;
    generation.current += 1;
    const requestGeneration = generation.current;
    const targetAccount = accountId;
    const targetPeer = peerAccountId;
    const owns = () =>
      generation.current === requestGeneration &&
      targetAccount === accountId &&
      targetPeer === peerAccountId;
    setSendState("sending");
    setErrorCode(null);
    try {
      const response = await sendPacket(
        targetPeer,
        MESSAGE_TEXT_CONTENT_TYPE,
        payload.payload,
      );
      if (
        !ownsMessageSendResponse(
          {
            accountId: targetAccount,
            peerAccountId: targetPeer,
            generation: requestGeneration,
          },
          { accountId, peerAccountId, generation: generation.current },
          response,
        )
      ) {
        return;
      }
      setDraft("");
      setSendState("confirmed");
      onSent(response);
    } catch (error) {
      if (!owns()) return;
      setErrorCode(commandErrorCode(error));
      setSendState("failed");
    }
  }

  const feedback: ComposerFeedback | null = tooLarge
    ? { tone: "danger", text: text.draftTooLarge }
    : errorCode !== null
      ? { tone: "danger", text: text.sendFailed(errorCode) }
      : null;

  return (
    <div data-scope="space-composer" data-part="root">
      {/* The typing line's room where the look keeps one: no typing is shown (no evidence); its end holds Night's statement. */}
      <div data-scope="space-composer" data-part="typing">
        <ChatSecurityNote wording={securityNote} placement="band" />
      </div>
      <HubComposer
        value={draft}
        onValueChange={(next) => {
          setDraft(next);
          setErrorCode(null);
          if (sendState === "failed" || sendState === "confirmed") {
            setSendState("idle");
          }
        }}
        onSubmit={() => void submit()}
        sendState={sendState}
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
