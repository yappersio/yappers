import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { commandErrorCode, editDirectMessage } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isCancelKey, isSubmitKey, type ComposerKey } from "../../shared/ui/composite/sendMorphModel";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";

/** What a key does in the editor; neither cancels nor saves while an IME processes it. */
export function dmEditorAction(event: ComposerKey, mobile: boolean): "cancel" | "save" | null {
  if (isCancelKey(event)) return "cancel";
  if (!mobile && isSubmitKey(event)) return "save";
  return null;
}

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
  const keys = messages.scopedSpaces;
  const [draft, setDraft] = useState(initial);
  const [busy, setBusy] = useState(false);
  const saving = useRef(false);
  const generation = useRef(0);
  useEffect(() => () => { generation.current += 1; }, [peerAccountId, deliveryId]);

  async function save() {
    if (saving.current) return;
    if (draft === initial) {
      onDone();
      return;
    }
    saving.current = true;
    const mine = generation.current;
    setBusy(true);
    try {
      await editDirectMessage(peerAccountId, deliveryId, draft);
      if (mine !== generation.current) return;
      onSaved();
      onDone();
    } catch (error) {
      if (mine !== generation.current) return;
      saving.current = false;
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
    const action = dmEditorAction(event.nativeEvent, isMobileRuntime());
    if (action === "cancel") {
      if (saving.current) return;
      event.preventDefault();
      event.stopPropagation();
      onDone();
    } else if (action === "save") {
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
        chrome="plain"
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
        {/* A desktop names the keys before each action ("Esc Cancel . Enter Save"); a phone has
            no keys, only the two buttons. */}
        {!isMobileRuntime() && <HubKbd keys={[keys.keyEscape]} />}
        <HubButton variant={isMobileRuntime() ? "secondary" : "link"} size={isMobileRuntime() ? "md" : "xs"} disabled={busy} onClick={onDone}>
          {text.cancelEdit}
        </HubButton>
        {!isMobileRuntime() && <span aria-hidden="true">{"\u00b7"}</span>}
        {!isMobileRuntime() && <HubKbd keys={[keys.keyEnter]} />}
        <HubButton variant={isMobileRuntime() ? "primary" : "link"} size={isMobileRuntime() ? "md" : "xs"} state={Boolean(busy) ? "busy" : "idle"} onClick={() => void save()}>
          {text.saveEdit}
        </HubButton>
      </span>
    </div>
  );
}
