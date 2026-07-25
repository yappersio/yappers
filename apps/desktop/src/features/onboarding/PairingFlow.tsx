import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { AlertIcon, CloseIcon } from "../../shared/ui/icons/HubIcons";
import { QRCodeCanvas } from "qrcode.react";

import type { JoinerPairingSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import {
  formatPairingCountdown,
  pairingFailureCode,
  pairingSecondsLeft,
} from "./pairing/model";

export function PairingFlow({
  pairing,
  pending,
  error,
  onCancel,
  onRetry,
  onResume,
}: {
  pairing: JoinerPairingSnapshot;
  pending: boolean;
  error: string | null;
  onCancel(): void;
  onRetry(): void;
  onResume(): void;
}) {
  const { messages } = useI18n();
  switch (pairing.state) {
    case "waiting":
      return (
        <WaitingPairing
          code={pairing.pairing_code}
          expiresAtMs={pairing.expires_at_ms}
          pending={pending}
          error={error}
          onCancel={onCancel}
        />
      );
    case "catching_up":
      return (
        <PairingProgress
          title={messages.onboarding.accountSyncing}
          detail={messages.onboarding.accountSyncingDetail}
          visual="catching-up"
          pending={pending}
          onCancel={onCancel}
        />
      );
    case "installing":
      return (
        <PairingProgress
          title={messages.onboarding.devicePreparing}
          detail={messages.onboarding.devicePreparingDetail}
          visual="installing"
          pending={pending}
          onCancel={onCancel}
        />
      );
    case "cancelling":
      return (
        <PairingProgress
          title={messages.onboarding.pairingCancelling}
          detail={messages.onboarding.pairingCancellingDetail}
          visual="static"
        />
      );
    case "recovery":
      return (
        <PairingResult
          title={messages.onboarding.resumeSync}
          detail={
            pairing.history_unavailable
              ? messages.onboarding.historyUnavailable
              : messages.onboarding.syncCanResume
          }
          error={error}
          actionLabel={
            pending
              ? messages.onboarding.resumingSync
              : messages.onboarding.retrySync
          }
          onAction={onResume}
          pending={pending}
          diagnosticCode={pairingFailureCode(pairing.reason)}
        />
      );
    case "failed":
      return (
        <PairingResult
          title={messages.onboarding.failureTitle(pairing.reason)}
          detail={messages.onboarding.failureDetail(pairing.reason)}
          error={error}
          actionLabel={
            pending ? messages.onboarding.preparing : messages.common.retry
          }
          onAction={onRetry}
          pending={pending}
          diagnosticCode={pairingFailureCode(pairing.reason)}
        />
      );
  }
}

function WaitingPairing({
  code,
  expiresAtMs,
  pending,
  error,
  onCancel,
}: {
  code: string;
  expiresAtMs: number;
  pending: boolean;
  error: string | null;
  onCancel(): void;
}) {
  const { messages } = useI18n();
  const [now, setNow] = useState(Date.now());
  const secondsLeft = pairingSecondsLeft(expiresAtMs, now);
  const expired = secondsLeft === 0;

  useEffect(() => {
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [code, expiresAtMs]);

  return (
    <div className="onboarding pairing-flow">
      <h1>{messages.onboarding.pairDeviceHeading}</h1>
      <p className="pairing-detail">{messages.onboarding.pairDeviceDetail}</p>
      {!expired ? (
        <div className="pairing-qr-shell" data-pairing-effect="beam">
          <span className="pairing-beam" aria-hidden="true" />
          <div
            className="pairing-qr"
            role="img"
            aria-label={messages.onboarding.pairingQrCode}
          >
            <QRCodeCanvas
              value={code}
              size={224}
              level="Q"
              marginSize={4}
              bgColor="#ffffff"
              fgColor="#111312"
            />
          </div>
        </div>
      ) : (
        <div className="pairing-qr-expired" role="status">
          {messages.onboarding.codeExpired}
        </div>
      )}
      <p className="pairing-expiry" aria-live="off">
        {expired
          ? messages.onboarding.waitingForNewState
          : messages.onboarding.timeRemaining(
              formatPairingCountdown(secondsLeft),
            )}
      </p>
      <div className="pairing-actions">
        <button
          className="secondary-button"
          type="button"
          onClick={onCancel}
          disabled={pending}
        >
          <CloseIcon aria-hidden="true" size={18} />
          {pending ? messages.onboarding.cancelling : messages.common.cancel}
        </button>
      </div>
      {error && <p className="form-error">{error}</p>}
    </div>
  );
}

function PairingProgress({
  title,
  detail,
  pending = false,
  onCancel,
  visual,
}: {
  title: string;
  detail: string;
  pending?: boolean;
  onCancel?: () => void;
  visual: "catching-up" | "installing" | "static";
}) {
  const { messages } = useI18n();
  return (
    <div className="onboarding pairing-flow" role="status">
      {visual === "static" ? (
        <span className="spinner" aria-hidden="true" />
      ) : (
        <span
          className="pairing-orbs"
          data-pairing-effect={visual}
          aria-hidden="true"
        >
          <i />
          <i />
          <i />
        </span>
      )}
      <h1>{title}</h1>
      <p className="pairing-detail">{detail}</p>
      {onCancel && (
        <button
          className="secondary-button"
          type="button"
          onClick={onCancel}
          disabled={pending}
        >
          <CloseIcon aria-hidden="true" size={18} />
          {pending ? messages.onboarding.cancelling : messages.common.cancel}
        </button>
      )}
    </div>
  );
}

function PairingResult({
  title,
  detail,
  error,
  actionLabel,
  onAction,
  pending,
  diagnosticCode,
}: {
  title: string;
  detail: string;
  error: string | null;
  actionLabel: string;
  onAction(): void;
  pending: boolean;
  diagnosticCode: string;
}) {
  const { messages } = useI18n();
  return (
    <div className="onboarding pairing-flow">
      <AlertIcon aria-hidden="true" size={30} />
      <h1>{title}</h1>
      <p className="pairing-detail">{detail}</p>
      <p className="diagnostic-code">
        {messages.onboarding.diagnosticCode(diagnosticCode)}
      </p>
      {error && <p className="form-error">{error}</p>}
      <div className="pairing-actions">
        <button
          className="primary-button"
          type="button"
          onClick={onAction}
          disabled={pending}
        >
          <RefreshCw
            aria-hidden="true"
            size={18}
            className={pending ? "button-spinner" : undefined}
          />
          {actionLabel}
        </button>
      </div>
    </div>
  );
}
