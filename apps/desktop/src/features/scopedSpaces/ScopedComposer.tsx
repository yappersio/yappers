import { Send } from "lucide-react";
import { useState, type FormEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { sendScopedMessageAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Sends text messages for the selected channel (ADR 0055 plan slice S7b2b, brief item 5). Never renders a draft into the timeline itself -- `sendScopedMessageAction` only clears the input once the backend has confirmed the send and the store has refetched the page that now contains it. */
export function ScopedComposer({
  spaceId,
  channelId,
  channelName,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
}) {
  const { messages } = useI18n();
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = text.trim();
    if (trimmed.length === 0 || sending) return;
    setSending(true);
    setError(null);
    const result = await sendScopedMessageAction(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      trimmed,
    );
    setSending(false);
    if (!result.ok) {
      setError(messages.scopedSpaces.errorMessage(result.errorCode));
      return;
    }
    setText("");
  }

  return (
    <form className="scoped-composer" onSubmit={(event) => void handleSubmit(event)}>
      {error !== null && (
        <p className="scoped-composer-error" role="alert">
          {error}
        </p>
      )}
      <label className="scoped-composer-field">
        <span className="hub-visually-hidden">
          {messages.scopedSpaces.composerPlaceholder(channelName)}
        </span>
        <input
          type="text"
          value={text}
          disabled={sending}
          maxLength={4000}
          placeholder={messages.scopedSpaces.composerPlaceholder(channelName)}
          onChange={(event) => setText(event.target.value)}
        />
      </label>
      <HubButton
        type="submit"
        variant="primary"
        busy={sending}
        disabled={text.trim().length === 0}
      >
        <Send aria-hidden="true" size={15} />
        {sending ? messages.scopedSpaces.sending : messages.scopedSpaces.send}
      </HubButton>
    </form>
  );
}
