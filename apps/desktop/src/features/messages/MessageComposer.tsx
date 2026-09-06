import { Send } from "lucide-react";
import { BusyIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState } from "react";

import {
  commandErrorCode,
  sendPacket,
  type PacketDeliveryResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import {
  encodeMessageDraft,
  MESSAGE_TEXT_CONTENT_TYPE,
  MESSAGE_TEXT_MAX_BYTES,
} from "./messagesModel";
import { ownsMessageSendResponse } from "./messageComposerSession";

export function MessageComposer({
  accountId,
  peerAccountId,
  onSent,
}: {
  accountId: string;
  peerAccountId: string;
  onSent(response: PacketDeliveryResponse): void;
}) {
  const { messages } = useI18n();
  const [draft, setDraft] = useState("");
  const [pending, setPending] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const generation = useRef(0);
  const encoded = encodeMessageDraft(draft);

  useEffect(() => {
    generation.current += 1;
    setDraft("");
    setPending(false);
    setErrorCode(null);
    return () => {
      generation.current += 1;
    };
  }, [accountId, peerAccountId]);

  async function submit() {
    const payload = encodeMessageDraft(draft);
    if (pending || payload.kind === "invalid") return;
    generation.current += 1;
    const requestGeneration = generation.current;
    const targetAccount = accountId;
    const targetPeer = peerAccountId;
    setPending(true);
    setErrorCode(null);
    try {
      const response = await sendPacket(
        targetPeer,
        MESSAGE_TEXT_CONTENT_TYPE,
        payload.payload,
      );
      if (!ownsMessageSendResponse(
        { accountId: targetAccount, peerAccountId: targetPeer, generation: requestGeneration },
        { accountId, peerAccountId, generation: generation.current },
        response,
      )) {
        return;
      }
      setDraft("");
      onSent(response);
    } catch (error) {
      if (
        generation.current === requestGeneration &&
        targetAccount === accountId &&
        targetPeer === peerAccountId
      ) {
        setErrorCode(commandErrorCode(error));
      }
    } finally {
      if (
        generation.current === requestGeneration &&
        targetAccount === accountId &&
        targetPeer === peerAccountId
      ) {
        setPending(false);
      }
    }
  }

  return (
    <form
      className="message-composer"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <label>
        <span className="hub-visually-hidden">
          {messages.messages.messageDraft}
        </span>
        <textarea
          value={draft}
          onChange={(event) => {
            setDraft(event.target.value);
            setErrorCode(null);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              void submit();
            }
          }}
          placeholder={messages.messages.composerPlaceholder}
          disabled={pending}
          rows={2}
        />
      </label>
      <div className="message-composer-controls">
        <span
          className={
            encoded.kind === "invalid" && encoded.reason === "too_large"
              ? "message-byte-count invalid"
              : "message-byte-count"
          }
        >
          {messages.messages.byteCount(
            encoded.byteLength,
            MESSAGE_TEXT_MAX_BYTES,
          )}
        </span>
        <button
          type="submit"
          disabled={pending || encoded.kind === "invalid"}
        >
          {pending ? (
            <BusyIcon
              className="button-spinner"
              aria-hidden="true"
              size={16}
            />
          ) : (
            <Send aria-hidden="true" size={16} />
          )}
          {pending ? messages.messages.sending : messages.messages.send}
        </button>
      </div>
      {encoded.kind === "invalid" && encoded.reason === "too_large" && (
        <p className="message-composer-error" role="alert">
          {messages.messages.draftTooLarge}
        </p>
      )}
      {errorCode !== null && (
        <p className="message-composer-error" role="alert">
          {messages.messages.sendFailed(errorCode)}
        </p>
      )}
    </form>
  );
}
