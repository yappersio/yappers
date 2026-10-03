import { useRef, useState } from "react";

import {
  clearConversationHistory,
  commandErrorCode,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { shortId } from "../../shared/format/shortId";
import { typedTextMatches } from "../../shared/ui/overlay/confirmQueue";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import {
  conversationKey,
  conversationStore,
} from "./conversationStore";

/**
 * "Clear history on this device?" (design-system 10.9): an alert dialog in
 * the confirmation service's shape -- Cancel first, the consequence as the
 * description, the scope as details -- that waits for the confirm word to
 * be typed, since the copy on this device cannot be brought back. The other
 * person's copy and other devices are untouched, and the copy says so. A
 * word that does not match says why once the reader has typed as many
 * letters; the field stays focused (read-only) while the clear runs.
 */
export function ClearConversationModal({
  sessionId,
  accountId,
  peerAccountId,
  displayName,
  onClose,
}: {
  sessionId: number;
  accountId: string;
  peerAccountId: string;
  displayName: string | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const fieldRef = useRef<HTMLInputElement | null>(null);
  const key = conversationKey(accountId, peerAccountId);
  const name = displayName ?? shortId(peerAccountId);
  const typedOk = typedTextMatches(typed, text.clearConfirmWord);
  const mismatch =
    !typedOk && typed.length >= text.clearConfirmWord.length ? text.clearConfirmMismatch : null;

  async function confirm() {
    if (busy || !typedOk) return;
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    const generation = conversationStore.getState().beginClear(key);
    setBusy(true);
    setErrorCode(null);
    try {
      const response = await clearConversationHistory(peerAccountId);
      if (
        !conversationStore
          .getState()
          .applyClear(key, generation, response.revision)
      ) {
        operation.invalidate();
        return;
      }
      operation.complete();
    } catch (error) {
      conversationStore.getState().failClear(key, generation);
      setErrorCode(commandErrorCode(error));
    } finally {
      operation.release();
      setBusy(false);
    }
  }

  return (
    <HubDialog
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      role="alertdialog"
      size="sm"
      titleId="clear-conversation-title"
      title={text.clearThisDeviceTitle}
      description={text.clearThisDeviceDetail(name)}
      closeLabel={messages.common.close}
      dismissLocked={busy}
      busy={busy}
      initialFocus={fieldRef}
      contentProps={{ "data-tone": "danger" }}
      feedback={
        errorCode === null ? null : (
          <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            {text.controlFailed(errorCode)}
          </p>
        )
      }
      footer={
        <>
          <div data-scope="dialog" data-part="footer-secondary"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
          >
            <HubButton
              type="button"
              variant="secondary"
              disabled={busy}
              data-least-destructive=""
              onClick={onClose}
            >
              {messages.common.cancel}
            </HubButton>
          </div>
          <HubButton
            type="button"
            variant="danger"
            busy={busy}
            disabled={!typedOk}
            onClick={() => void confirm()}
          >
            {text.confirmClearThisDevice}
          </HubButton>
        </>
      }
    >
      <div data-scope="confirm" data-part="details"
        className="hub-has-scope hub-scope-confirm hub-has-part hub-part-details"
      >
        <p data-type="caption">{text.clearThisDeviceBoundary}</p>
      </div>
      <HubField
        label={text.clearConfirmPrompt(text.clearConfirmWord)}
        error={mismatch}
        messageLines={2}
      >
        <HubTextField
          ref={fieldRef}
          value={typed}
          readOnly={busy}
          onChange={(event) => setTyped(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && typedOk) {
              event.preventDefault();
              void confirm();
            }
          }}
        />
      </HubField>
    </HubDialog>
  );
}

/**
 * Marks the element that opened the clear dialog for this person, so the
 * dialog returns focus to it (the Utility Layer looks for the exact target
 * `conversation:<peer>` first): the header's More or the profile's Clear.
 */
export function markConversationClearOpener(opener: HTMLElement | null, peerAccountId: string) {
  const target = `conversation:${peerAccountId}`;
  for (const element of document.querySelectorAll<HTMLElement>("[data-focus-target]")) {
    if (element.dataset.focusTarget === target) delete element.dataset.focusTarget;
  }
  if (opener !== null) opener.dataset.focusTarget = target;
}
