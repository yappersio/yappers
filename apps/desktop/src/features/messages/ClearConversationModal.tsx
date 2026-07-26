import { Eraser } from "lucide-react";
import { BusyIcon } from "../../shared/ui/icons/HubIcons";
import { useRef, useState } from "react";

import {
  clearConversationHistory,
  commandErrorCode,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useModalKeyboard } from "../../shared/hooks/useModalKeyboard";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { shortId } from "../../shared/format/shortId";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { GovernanceModalFrame } from "../devices/GovernanceModalFrame";
import {
  conversationKey,
  conversationStore,
} from "./conversationStore";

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
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const dialog = useRef<HTMLElement>(null);
  const key = conversationKey(accountId, peerAccountId);
  useModalKeyboard(dialog, onClose, busy);

  async function confirm() {
    if (busy) return;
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
    <GovernanceModalFrame
      dialogRef={dialog}
      titleId="clear-conversation-title"
      title={messages.messages.clearThisDeviceTitle}
      subtitle={displayName ?? shortId(peerAccountId)}
      busy={busy}
      initialFocusClose
      onClose={onClose}
    >
      <div className="conversation-clear-confirmation">
        <Eraser aria-hidden="true" size={25} />
        <p>{messages.messages.clearThisDeviceDetail}</p>
        <p>{messages.messages.clearThisDeviceBoundary}</p>
        {errorCode !== null && (
          <p className="form-error" role="alert">
            {messages.messages.controlFailed(errorCode)}
          </p>
        )}
        <HubButton
          type="button"
          variant="danger"
          busy={busy}
          onClick={() => void confirm()}
        >
          {busy ? (
            <BusyIcon
              className="button-spinner"
              aria-hidden="true"
              size={17}
            />
          ) : (
            <Eraser aria-hidden="true" size={17} />
          )}
          {messages.messages.confirmClearThisDevice}
        </HubButton>
      </div>
    </GovernanceModalFrame>
  );
}
