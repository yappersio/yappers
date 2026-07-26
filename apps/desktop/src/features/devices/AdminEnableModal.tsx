import { KeyRound } from "lucide-react";
import { BusyIcon } from "../../shared/ui/icons/HubIcons";
import { useRef, useState, type FormEvent } from "react";

import {
  commandErrorCode,
  enableDeviceAdmin,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useModalKeyboard } from "../../shared/hooks/useModalKeyboard";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import {
  GovernanceModalFrame,
  ModalError,
} from "./GovernanceModalFrame";

export function AdminEnableModal({
  sessionId,
  accountId,
  onSnapshot,
  onClose,
}: {
  sessionId: number;
  accountId: string;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const [words, setWords] = useState("");
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const dialog = useRef<HTMLElement>(null);
  useModalKeyboard(dialog, onClose, busy);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const seedWords = words.trim();
    if (seedWords === "" || busy) return;
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    setWords("");
    setBusy(true);
    setErrorCode(null);
    try {
      const snapshot = await enableDeviceAdmin(seedWords);
      if (
        snapshot.account.state !== "ready" ||
        snapshot.account.accountId !== accountId
      ) {
        setErrorCode("device_admin_response_target_mismatch");
        operation.invalidate();
        return;
      }
      onSnapshot(snapshot);
      operation.complete();
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      operation.release();
      setBusy(false);
    }
  }

  return (
    <GovernanceModalFrame
      dialogRef={dialog}
      titleId="admin-enable-title"
      title={messages.devices.enableAdmin}
      subtitle={messages.devices.enableAdminSubtitle}
      busy={busy}
      onClose={() => {
        setWords("");
        onClose();
      }}
    >
      <form className="device-governance-form" onSubmit={submit}>
        <p>{messages.devices.adminSeedExplanation}</p>
        <label className="field">
          <span>{messages.devices.seedWords}</span>
          <textarea
            data-hub-initial-focus
            value={words}
            onChange={(event) => setWords(event.target.value)}
            maxLength={512}
            autoComplete="off"
            spellCheck={false}
            aria-describedby={
              errorCode === null ? undefined : "admin-enable-error"
            }
          />
        </label>
        {errorCode !== null && (
          <ModalError id="admin-enable-error" code={errorCode} />
        )}
        <HubButton
          variant="primary"
          type="submit"
          busy={busy}
          disabled={words.trim() === ""}
        >
          {busy ? (
            <BusyIcon
              className="button-spinner"
              aria-hidden="true"
              size={17}
            />
          ) : (
            <KeyRound aria-hidden="true" size={17} />
          )}
          {messages.devices.enableAdmin}
        </HubButton>
      </form>
    </GovernanceModalFrame>
  );
}
