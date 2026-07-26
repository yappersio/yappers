import { Link2 } from "lucide-react";
import { BusyIcon } from "../../shared/ui/icons/HubIcons";
import { useRef, useState, type FormEvent } from "react";

import {
  approvePairing,
  commandErrorCode,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { useModalKeyboard } from "../../shared/hooks/useModalKeyboard";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import {
  GovernanceModalFrame,
  GovernanceResult,
  ModalError,
} from "./GovernanceModalFrame";

export function PairDeviceModal({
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
  const [payload, setPayload] = useState("");
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [approved, setApproved] = useState<{
    deviceId: string;
    deviceGeneration: number;
  } | null>(null);
  const dialog = useRef<HTMLElement>(null);
  useModalKeyboard(dialog, onClose, busy);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const pairingCode = payload.trim();
    if (pairingCode === "" || busy) return;
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    setPayload("");
    setBusy(true);
    setErrorCode(null);
    try {
      const response = await approvePairing(pairingCode);
      if (
        response.snapshot.account.state !== "ready" ||
        response.snapshot.account.accountId !== accountId
      ) {
        setErrorCode("pairing_response_target_mismatch");
        operation.invalidate();
        return;
      }
      onSnapshot(response.snapshot);
      setApproved({
        deviceId: response.pairedDeviceId,
        deviceGeneration: response.pairedDeviceGeneration,
      });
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
      titleId="pair-device-title"
      title={messages.devices.pairNewDevice}
      subtitle={messages.devices.pairNewDeviceSubtitle}
      busy={busy}
      onClose={() => {
        setPayload("");
        onClose();
      }}
    >
      {approved === null ? (
        <form className="device-governance-form" onSubmit={submit}>
          <p>{messages.devices.pairingAuthorityExplanation}</p>
          <label className="field">
            <span>{messages.devices.pairingCode}</span>
            <textarea
              data-hub-initial-focus
              value={payload}
              onChange={(event) => setPayload(event.target.value)}
              maxLength={2_048}
              autoComplete="off"
              spellCheck={false}
              aria-describedby={
                errorCode === null ? undefined : "pair-device-error"
              }
            />
          </label>
          {errorCode !== null && (
            <ModalError id="pair-device-error" code={errorCode} />
          )}
          <HubButton
            variant="primary"
            type="submit"
            busy={busy}
            disabled={payload.trim() === ""}
          >
            {busy ? (
              <BusyIcon
                className="button-spinner"
                aria-hidden="true"
                size={17}
              />
            ) : (
              <Link2 aria-hidden="true" size={17} />
            )}
            {messages.devices.pair}
          </HubButton>
        </form>
      ) : (
        <GovernanceResult
          title={messages.devices.pairingApproved}
          detail={messages.devices.pairingApprovedDetail(
            shortId(approved.deviceId),
            approved.deviceGeneration,
          )}
          onClose={onClose}
        />
      )}
    </GovernanceModalFrame>
  );
}
