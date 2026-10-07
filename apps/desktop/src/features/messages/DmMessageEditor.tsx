import { useState, type KeyboardEvent } from "react";

import { commandErrorCode, editDirectMessage } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";

/**
 * Edits one of the reader's own DMs in place (P-MULTI-DEVICE-DM, D4): its text, or for a DM with
 * files its caption. Enter saves, Shift+Enter starts a new line, Escape leaves it as it was. A
 * text left unchanged closes without sending; a refused edit keeps the editor open with a toast.
 */
export function DmMessageEditor({
  peerAccountId,
  deliveryId,
  initial,
  onSaved,
  onDone,
}: {
  peerAccountId: string;
  deliveryId: string;
  initial: string;
  /** The edit went out: the conversation reads it back. */
  onSaved(): void;
  onDone(): void;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const [draft, setDraft] = useState(initial);
  const [busy, setBusy] = useState(false);

  async function save() {
    if (busy) return;
    if (draft === initial) {
      onDone();
      return;
    }
    setBusy(true);
    try {
      await editDirectMessage(peerAccountId, deliveryId, draft);
      onSaved();
      onDone();
    } catch (error) {
      setBusy(false);
      toast.show({
        tone: "danger",
        title: text.editFailed,
        description: text.changeError(commandErrorCode(error)),
        dedupeKey: `dm-edit:${deliveryId}`,
      });
    }
  }

  function onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onDone();
    } else if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      void save();
    }
  }

  return (
    <div
      data-scope="messages-timeline"
      data-part="editor"
      className="hub-has-scope hub-scope-messages-timeline hub-has-part hub-part-editor"
    >
      <HubTextArea
        aria-label={text.editMessage}
        value={draft}
        rowsMin={1}
        rowsMax={10}
        autoFocus
        disabled={busy}
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={onKeyDown}
      />
      <span
        data-scope="messages-timeline"
        data-part="editor-actions"
        className="hub-has-scope hub-scope-messages-timeline hub-has-part hub-part-editor-actions"
      >
        <HubButton variant="link" size="xs" disabled={busy} onClick={onDone}>
          {text.cancelEdit}
        </HubButton>
        <HubButton variant="link" size="xs" busy={busy} onClick={() => void save()}>
          {text.saveEdit}
        </HubButton>
      </span>
    </div>
  );
}
