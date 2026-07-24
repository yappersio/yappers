import { useEffect, useState } from "react";
import { ArrowLeft, Check, CircleAlert, Copy, RefreshCw, X } from "lucide-react";
import { QRCodeCanvas } from "qrcode.react";

import type { JoinerPairingSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";

export function PairingFlow({
  pairing,
  pending,
  error,
  onCancel,
  onRetry,
  onResume,
  onBack,
}: {
  pairing: JoinerPairingSnapshot;
  pending: boolean;
  error: string | null;
  onCancel(): void;
  onRetry(): void;
  onResume(): void;
  onBack(): void;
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
        />
      );
    case "installing":
      return (
        <PairingProgress
          title={messages.onboarding.devicePreparing}
          detail={messages.onboarding.devicePreparingDetail}
        />
      );
    case "cancelling":
      return (
        <PairingProgress
          title={messages.onboarding.pairingCancelling}
          detail={messages.onboarding.pairingCancellingDetail}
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
          onBack={onBack}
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
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const secondsLeft = Math.max(0, Math.ceil((expiresAtMs - now) / 1000));
  const expired = secondsLeft === 0;

  useEffect(() => {
    setNow(Date.now());
    setCopyState("idle");
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [code, expiresAtMs]);

  async function copyCode() {
    try {
      await navigator.clipboard.writeText(code);
      setCopyState("copied");
    } catch {
      setCopyState("failed");
    }
  }

  return (
    <div className="onboarding pairing-flow">
      <h1>{messages.onboarding.pairDeviceHeading}</h1>
      <p className="pairing-detail">{messages.onboarding.pairDeviceDetail}</p>
      {!expired ? (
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
      ) : (
        <div className="pairing-qr-expired" role="status">
          {messages.onboarding.codeExpired}
        </div>
      )}
      <p className="pairing-expiry" aria-live="off">
        {expired
          ? messages.onboarding.waitingForNewState
          : messages.onboarding.timeRemaining(formatCountdown(secondsLeft))}
      </p>
      <div className="pairing-actions">
        <button
          className="secondary-button"
          type="button"
          onClick={() => void copyCode()}
          disabled={pending || expired}
        >
          {copyState === "copied" ? (
            <Check aria-hidden="true" size={18} />
          ) : (
            <Copy aria-hidden="true" size={18} />
          )}
          {copyState === "copied"
            ? messages.onboarding.copied
            : messages.onboarding.copyCode}
        </button>
        <button
          className="secondary-button"
          type="button"
          onClick={onCancel}
          disabled={pending}
        >
          <X aria-hidden="true" size={18} />
          {pending ? messages.onboarding.cancelling : messages.common.cancel}
        </button>
      </div>
      {copyState === "failed" && (
        <p className="form-error">{messages.onboarding.copyFailed}</p>
      )}
      {error && <p className="form-error">{error}</p>}
    </div>
  );
}

function PairingProgress({ title, detail }: { title: string; detail: string }) {
  return (
    <div className="onboarding pairing-flow" role="status">
      <span className="spinner" aria-hidden="true" />
      <h1>{title}</h1>
      <p className="pairing-detail">{detail}</p>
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
  onBack,
}: {
  title: string;
  detail: string;
  error: string | null;
  actionLabel: string;
  onAction(): void;
  pending: boolean;
  onBack?: () => void;
}) {
  const { messages } = useI18n();
  return (
    <div className="onboarding pairing-flow">
      <CircleAlert aria-hidden="true" size={30} />
      <h1>{title}</h1>
      <p className="pairing-detail">{detail}</p>
      {error && <p className="form-error">{error}</p>}
      <div className="pairing-actions">
        <button className="primary-button" type="button" onClick={onAction} disabled={pending}>
          <RefreshCw
            aria-hidden="true"
            size={18}
            className={pending ? "button-spinner" : undefined}
          />
          {actionLabel}
        </button>
        {onBack && (
          <button className="secondary-button" type="button" onClick={onBack} disabled={pending}>
            <ArrowLeft aria-hidden="true" size={18} />
            {messages.common.back}
          </button>
        )}
      </div>
    </div>
  );
}

function formatCountdown(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  return `${minutes}:${String(seconds % 60).padStart(2, "0")}`;
}
