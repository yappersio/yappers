// Pairing, the joiner side (design-system 10.13.5), one card per state of
// the pairing session. Waiting: the code in the QR frame (224 px), the
// countdown ("Expires in 4:32", paused while the window is hidden, with
// announcements at one minute, 30 and 10 seconds), the code to copy and
// Cancel; an expired code says so until the backend reports the new state.
// Pausing catch-up keeps the installed device for Resume. Recovery and
// failure use the same card and status stage.
// Only unconfirmed recovery offers a return to setup. Every stage can export diagnostics.

import { Pause, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import type { JoinerPairingSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubStatusStage } from "../../shared/ui/overlay/HubStatusDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { PairingCodeDisplay } from "../../shared/ui/pairing/PairingCodeDisplay";
import { classifyScannedQr } from "../../mobile/qrScanModel";
import { MobileQrScanButton } from "../../mobile/MobileQrScanButton";
import { IOSQrScanButton } from "../../shared/platform/IOSQrScanButton";
import { ComparisonWords } from "../../shared/ui/pairing/ComparisonWords";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { SaveLogsButton } from "../settings/SaveLogsButton";
import { OnboardingCard } from "./OnboardingCard";
import { PairingDeviceNameField } from "./PairingDeviceNameField";
import { toast } from "../../shared/ui/overlay/toast";


export function PairingFlow({
  pairing,
  pending,
  error,
  deviceName,
  onDeviceNameChange,
  onCancel,
  onRetry,
  onResume,
  onAnswerWords,
  onStartFromCode,
}: {
  pairing: JoinerPairingSnapshot;
  pending: boolean;
  error: string | null;
  deviceName: string;
  onDeviceNameChange(value: string): void;
  onCancel(): void;
  onRetry(): void;
  onResume(): void;
  onAnswerWords(sessionId: string, matches: boolean): void;
  onStartFromCode(code: string): void;
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const [whyOpen, setWhyOpen] = useState(false);
  const noticed = useRef<string | null>(null);
  const nameField = (
    <PairingDeviceNameField value={deviceName} onChange={onDeviceNameChange} />
  );
  useEffect(() => {
    if (pairing.state === "waiting" && pairing.replaced_previous_session && noticed.current !== pairing.session_id) {
      noticed.current = pairing.session_id;
      toast.show({ tone: "positive", title: copy.pairingRefreshed, description: copy.pairingOldCodeEnded });
    }
  }, [pairing, copy.pairingRefreshed, copy.pairingOldCodeEnded]);
  const back = { label: messages.common.back, onBack: onCancel, disabled: pending };
  const pausing = pairing.state === "catching_up" || pairing.state === "installing";
  const ActionIcon = pausing ? Pause : CloseIcon;
  const cancel = (busy: boolean) => (
    <HubButton
      icon={<ActionIcon aria-hidden="true" size={18} />}
      state={Boolean(busy) ? "busy" : "idle"}
      disabled={pending}
      onClick={onCancel}
    >
      {pausing ? copy.pauseSync : messages.common.cancel}
    </HubButton>
  );
  switch (pairing.state) {
    case "waiting":
      return (
        <WaitingPairing
          key={pairing.session_id}
          back={back}
          sessionId={pairing.session_id}
          code={pairing.pairing_code}
          shortCode={pairing.short_code}
          expiresAtMs={pairing.expires_at_ms}
          error={error}
          cancel={cancel(pending)}
          nameField={nameField}
          onStartFromCode={onStartFromCode}
          onNewCode={onRetry}
          refresh={<HubButton disabled={pending} state={Boolean(pending) ? "busy" : "idle"} onClick={onRetry}>{copy.refreshPairing}</HubButton>}
        />
      );
    case "comparing":
      return (
        <OnboardingCard
          step="pair"
          path="pair"
          back={pairing.confirmed ? undefined : back}
          title={copy.comparisonTitle}
          feedback={<ErrorLine error={error} />}
          feedbackLines={error ? 1 : 0}
          actions={<><SaveLogsButton />{cancel(false)}</>}
        >
          {nameField}
          <ComparisonWords
            words={pairing.words}
            accountLabel={copy.comparisonJoinerAccount}
            accountId={pairing.approver_account_id}
            displayName={pairing.approver_display_name}
            noName={copy.comparisonNoName}
            step={pairing.confirmed ? copy.comparisonJoinerConfirmed : copy.comparisonJoinerStep}
            confirmed={pairing.confirmed}
            primary={copy.comparisonMatch}
            secondary={copy.comparisonMismatch}
            tip={
              <HubDisclosure
                open={whyOpen}
                onOpenChange={setWhyOpen}
                trigger={copy.comparisonWhy}
              >
                <p>{copy.comparisonWhyBody}</p>
              </HubDisclosure>
            }
            onAnswer={(matches) => onAnswerWords(pairing.session_id, matches)}
          />
        </OnboardingCard>
      );
    case "connecting":
      return (
        <PairingProgress
          back={back}
          title={copy.reachingOtherDevice}
          detail={copy.codeConnectingStep}
          error={error}
          nameField={nameField}
          cancel={cancel(pending)}
        />
      );
    case "catching_up":
      return (
        <PairingProgress
          title={copy.accountSyncing}
          detail={copy.accountSyncingDetail}
          error={error}
          nameField={nameField}
          cancel={cancel(pending)}
        />
      );
    case "installing":
      return (
        <PairingProgress
          title={copy.devicePreparing}
          detail={copy.devicePreparingDetail}
          error={error}
          nameField={nameField}
          cancel={cancel(pending)}
        />
      );
    case "cancelling":
      return (
        <PairingProgress
          title={copy.pairingCancelling}
          detail={copy.pairingCancellingDetail}
          error={error}
          cancel={cancel(true)}
        />
      );
    case "recovery": {
      const withdrawn = pairing.reason === "withdrawn";
      return (
        <PairingResult
          title={withdrawn ? copy.failureTitle(pairing.reason) : pairing.bootstrap_pending ? copy.pairingInterrupted : copy.resumeSync}
          detail={
            withdrawn ? copy.failureDetail(pairing.reason) : pairing.bootstrap_pending
              ? copy.pairingApprovalUnconfirmed
              : pairing.history_unavailable
                ? copy.historyUnavailable
                : pairing.reason === "source_unavailable"
                  ? copy.pairingApprovalReceived
                  : pairing.reason === "interrupted"
                    ? copy.syncCanResume
                    : copy.failureDetail(pairing.reason)
          }
          error={error}
          actions={
            <>
              <HubButton disabled={pending} state={pending ? "busy" : "idle"} onClick={onCancel}>
                {copy.pairingReturnToSetup}
              </HubButton>
              <HubButton
                variant="primary"
                size="lg"
                icon={<RefreshCw aria-hidden="true" size={18} />}
                state={Boolean(pending) ? "busy" : "idle"}
                onClick={onResume}
              >
                {copy.resume}
              </HubButton>
            </>
          }
        />
      );
    }
    case "discard_required":
      return (
        <PairingResult
          title={copy.pairingInterrupted}
          detail={copy.pairingDiscardDetail}
          error={error}
          actions={
            <HubButton variant="danger" size="lg" state={Boolean(pending) ? "busy" : "idle"} onClick={onCancel}>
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
                state={Boolean(pending) ? "busy" : "idle"}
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

function WaitingPairing({
  back,
  sessionId,
  code,
  shortCode,
  expiresAtMs,
  error,
  cancel,
  refresh,
  nameField,
  onStartFromCode,
  onNewCode,
}: {
  back: { label: string; onBack(): void; disabled: boolean };
  sessionId: string;
  code: string;
  shortCode: string | null;
  expiresAtMs: number;
  error: string | null;
  cancel: ReactNode;
  refresh: ReactNode;
  nameField: ReactNode;
  onStartFromCode(code: string): void;
  onNewCode(): void;
}) {
  const [otherCode, setOtherCode] = useState("");
  const [otherCodeOpen, setOtherCodeOpen] = useState(false);
  const { messages } = useI18n();
  const copy = messages.onboarding;

  return (
    <OnboardingCard
      step="pair"
      path="pair"
      back={back}
      title={copy.pairDeviceHeading}
      lead={<p>{copy.pairDeviceDetail}</p>}
      feedback={<ErrorLine error={error} />}
      feedbackLines={error ? 1 : 0}
      actions={<><SaveLogsButton />{cancel}{refresh}</>}
    >
      {nameField}
      <PairingCodeDisplay
        code={code}
        shortCode={shortCode}
        expiresAtMs={expiresAtMs}
        newCode={copy.refreshPairing}
        onNewCode={onNewCode}
      />
      {/* UX-1: a new phone scans the other device's QR instead of typing its code. */}
      <MobileQrScanButton kind="join" disabled={back.disabled} targetKey={`join:${sessionId}`}
        onValue={(value) => onStartFromCode(value)} />
      <IOSQrScanButton kind="join" disabled={back.disabled} targetKey={`join:${sessionId}`}
        onValue={(value) => onStartFromCode(value)} />
      <HubDisclosure
        open={otherCodeOpen}
        onOpenChange={setOtherCodeOpen}
        trigger={copy.enterOtherCode}
      >
        <HubField label={copy.enterOtherCode} description={copy.enterOtherCodeHint}>
          <HubTextArea
            readOnly={back.disabled}
            value={otherCode}
            rowsMin={2}
            rowsMax={4}
            autoCapitalize="none"
            onChange={(event) => {
              const next = event.target.value;
              setOtherCode(next);
              if (classifyScannedQr(next, "join") !== null) {
                onStartFromCode(next.trim());
              }
            }}
          />
        </HubField>
      </HubDisclosure>
    </OnboardingCard>
  );
}

function PairingProgress({
  back,
  title,
  detail,
  error,
  nameField,
  cancel,
}: {
  title: string;
  detail: string;
  error: string | null;
  back?: { label: string; onBack(): void; disabled: boolean };
  nameField?: ReactNode;
  cancel: ReactNode;
}) {
  return (
    <OnboardingCard
      step="pair"
      path="pair"
      title={title}
      back={back}
      status
      feedback={<ErrorLine error={error} />}
      actions={<><SaveLogsButton />{cancel}</>}
    >
      {nameField}
      <HubStatusStage step={detail} />
    </OnboardingCard>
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
      feedback={<ErrorLine error={error} />}
      feedbackLines={2}
      actions={<><SaveLogsButton />{actions}</>}
    >
      <HubStatusStage step="" result={detail} />
    </OnboardingCard>
  );
}
