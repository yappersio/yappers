// Pairing, the joiner side (design-system 10.13.5), one card per state of
// the pairing session. Waiting: the code in the QR frame (224 px), the
// countdown ("Expires in 4:32", paused while the window is hidden, with
// announcements at one minute, 30 and 10 seconds), the code to copy and
// Cancel; an expired code says so until the backend reports the new state.
// Catching up and installing: the experience's pairing motif (drawn by
// styles/skins/onboarding.css; its static frame under reduced motion) with
// its caption and Cancel; cancelling pauses the motif and keeps Cancel busy.
// Recovery offers Resume and Cancel, a required discard only Discard, and a
// failure Retry and Cancel, each with its diagnostic code.

import { RefreshCw } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import type { JoinerPairingSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubQrFrame } from "../../shared/ui/primitive/HubQrFrame";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { OnboardingCard } from "./OnboardingCard";
import { toast } from "../../shared/ui/overlay/toast";
import {
  formatPairingCountdown,
  pairingExpiryAnnouncement,
  pairingSecondsLeft,
} from "./pairing/model";

const QR_SIZE = 224;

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
  const copy = messages.onboarding;
  const noticed = useRef<string | null>(null);
  useEffect(() => {
    if (pairing.state === "waiting" && pairing.replaced_previous_session && noticed.current !== pairing.session_id) {
      noticed.current = pairing.session_id;
      toast.show({ tone: "positive", title: copy.pairingRefreshed, description: copy.pairingOldCodeEnded });
    }
  }, [pairing, copy.pairingRefreshed, copy.pairingOldCodeEnded]);
  const cancel = (busy: boolean) => (
    <HubButton
      icon={<CloseIcon aria-hidden="true" size={18} />}
      busy={busy}
      disabled={pending}
      onClick={onCancel}
    >
      {messages.common.cancel}
    </HubButton>
  );
  switch (pairing.state) {
    case "waiting":
      return (
        <WaitingPairing
          code={pairing.pairing_code}
          expiresAtMs={pairing.expires_at_ms}
          error={error}
          cancel={cancel(pending)}
          refresh={<HubButton disabled={pending} busy={pending} onClick={onRetry}>{copy.refreshPairing}</HubButton>}
        />
      );
    case "catching_up":
      return (
        <PairingProgress
          title={copy.accountSyncing}
          detail={copy.accountSyncingDetail}
          motif="running"
          error={error}
          cancel={cancel(pending)}
        />
      );
    case "installing":
      return (
        <PairingProgress
          title={copy.devicePreparing}
          detail={copy.devicePreparingDetail}
          motif="running"
          error={error}
          cancel={cancel(pending)}
        />
      );
    case "cancelling":
      return (
        <PairingProgress
          title={copy.pairingCancelling}
          detail={copy.pairingCancellingDetail}
          motif="paused"
          error={error}
          cancel={cancel(true)}
        />
      );
    case "recovery":
      return (
        <PairingResult
          title={pairing.bootstrap_pending ? copy.pairingInterrupted : copy.resumeSync}
          detail={
            pairing.bootstrap_pending
              ? copy.pairingApprovalUnconfirmed
              : pairing.history_unavailable
                ? copy.historyUnavailable
                : pairing.reason === "interrupted"
                  ? copy.syncCanResume
                  : copy.failureDetail(pairing.reason)
          }
          error={error}
          actions={
            <>
              {pairing.bootstrap_pending ? (
                <HubButton disabled={pending} busy={pending} onClick={onCancel}>
                  {copy.pairingReturnToSetup}
                </HubButton>
              ) : cancel(false)}
              <HubButton
                variant="primary"
                size="lg"
                icon={<RefreshCw aria-hidden="true" size={18} />}
                busy={pending}
                onClick={onResume}
              >
                {copy.resume}
              </HubButton>
            </>
          }
        />
      );
    case "discard_required":
      return (
        <PairingResult
          title={copy.pairingInterrupted}
          detail={copy.pairingDiscardDetail}
          error={error}
          actions={
            <HubButton variant="danger" size="lg" busy={pending} onClick={onCancel}>
              {pairing.discard_started ? copy.retryPairingDiscard : copy.discardPairing}
            </HubButton>
          }
        />
      );
    case "failed":
      return (
        <PairingResult
          title={copy.failureTitle(pairing.reason)}
          detail={copy.failureDetail(pairing.reason)}
          error={error}
          actions={
            <>
              {cancel(false)}
              <HubButton
                variant="primary"
                size="lg"
                icon={<RefreshCw aria-hidden="true" size={18} />}
                busy={pending}
                onClick={onRetry}
              >
                {copy.retry}
              </HubButton>
            </>
          }
        />
      );
  }
}

/** The line under a card's content that carries a command error. */
function ErrorLine({ error }: { error: string | null }) {
  if (error === null) return null;
  return (
    <p data-scope="onboarding" data-part="error" data-type="caption" role="alert"
      className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-error"
    >
      {error}
    </p>
  );
}

/** Seconds left on the code, ticking once a second while the window is visible. */
function useSecondsLeft(expiresAtMs: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    let timer: number | null = null;
    const stop = () => {
      if (timer !== null) window.clearInterval(timer);
      timer = null;
    };
    const start = () => {
      stop();
      setNow(Date.now());
      if (!document.hidden) {
        timer = window.setInterval(() => setNow(Date.now()), 1000);
      }
    };
    const onVisibility = () => {
      if (document.hidden) stop();
      else start();
    };
    start();
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      stop();
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [expiresAtMs]);
  return pairingSecondsLeft(expiresAtMs, now);
}

function WaitingPairing({
  code,
  expiresAtMs,
  error,
  cancel,
  refresh,
}: {
  code: string;
  expiresAtMs: number;
  error: string | null;
  cancel: ReactNode;
  refresh: ReactNode;
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const secondsLeft = useSecondsLeft(expiresAtMs);
  const expired = secondsLeft === 0;
  const announcement = pairingExpiryAnnouncement(secondsLeft);

  return (
    <OnboardingCard
      step="pair"
      path="pair"
      title={copy.pairDeviceHeading}
      lead={<p>{copy.pairDeviceDetail}</p>}
      feedback={<ErrorLine error={error} />}
      feedbackLines={error ? 1 : 0}
      actions={<>{refresh}{cancel}</>}
    >
      <div data-scope="pairing" data-part="code" data-state={expired ? "expired" : "live"}
        className="hub-has-scope hub-scope-pairing hub-has-part hub-part-code"
      >
        {expired ? (
          <div data-scope="pairing" data-part="expired" role="status"
            className="hub-has-scope hub-scope-pairing hub-has-part hub-part-expired"
          >
            <span data-type="panel-title">{copy.codeExpired}</span>
            <span data-type="caption">{copy.waitingForNewState}</span>
          </div>
        ) : (
          <HubQrFrame value={code} label={copy.pairingQrCode} size={QR_SIZE} />
        )}
      </div>
      <div data-scope="pairing" data-part="meta"
        className="hub-has-scope hub-scope-pairing hub-has-part hub-part-meta"
      >
        {expired ? null : (
          <>
            <p data-scope="pairing" data-part="countdown" data-type="meta" data-numeric=""
              className="hub-has-scope hub-scope-pairing hub-has-part hub-part-countdown"
            >
              {copy.expiresIn(formatPairingCountdown(secondsLeft))}
            </p>
            <HubCopyField
              value={code}
              label={copy.pairingCode}
              copyLabel={copy.copyPairingCode}
              copiedLabel={copy.pairingCodeCopied}
              failedLabel={copy.pairingCodeCopyFailed}
            />
          </>
        )}
      </div>
      <p
        data-scope="pairing"
        data-part="announce"
        className="hub-visually-hidden hub-has-scope hub-scope-pairing hub-has-part hub-part-announce"
        aria-live="polite"
      >
        {announcement === null ? "" : copy.pairingExpiryAnnouncement(announcement)}
      </p>
    </OnboardingCard>
  );
}

function PairingProgress({
  title,
  detail,
  motif,
  error,
  cancel,
}: {
  title: string;
  detail: string;
  motif: "running" | "paused";
  error: string | null;
  cancel: ReactNode;
}) {
  return (
    <OnboardingCard
      step="pair"
      path="pair"
      title={title}
      lead={<p>{detail}</p>}
      status
      feedback={<ErrorLine error={error} />}
      actions={cancel}
    >
      <PairingMotif state={motif} />
    </OnboardingCard>
  );
}

/**
 * This device and the other one, the link between them and what travels
 * along it: neutral parts every experience draws in its own language (Sky's
 * windows and paper plane, Night's stations and train light, Aperture's
 * focusing lenses, Horizon's beacons on an arc, Pixel's sprites and block,
 * Relay's doors and packet). Transform and opacity only; decorative.
 */
function PairingMotif({ state }: { state: "running" | "paused" }) {
  return (
    <div data-scope="pairing-motif" data-part="root" data-state={state} aria-hidden="true"
      className="hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-root"
    >
      <span data-scope="pairing-motif" data-part="track"
        className="hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-track"
      />
      <span data-scope="pairing-motif" data-part="end" data-end="this"
        className="hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-end"
      >
        <i data-scope="pairing-motif" data-part="focus"
          className="hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-focus"
        />
      </span>
      <span data-scope="pairing-motif" data-part="end" data-end="other"
        className="hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-end"
      >
        <i data-scope="pairing-motif" data-part="focus"
          className="hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-focus"
        />
      </span>
      <span data-scope="pairing-motif" data-part="traveller"
        className="hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-traveller"
      />
      <span data-scope="pairing-motif" data-part="base"
        className="hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-base"
      />
    </div>
  );
}

function PairingResult({
  title,
  detail,
  error,
  actions,
}: {
  title: string;
  detail: string;
  error: string | null;
  actions: ReactNode;
}) {
  return (
    <OnboardingCard
      step="pair"
      path="pair"
      title={title}
      lead={<p>{detail}</p>}
      feedback={<ErrorLine error={error} />}
      feedbackLines={2}
      actions={actions}
    />
  );
}
