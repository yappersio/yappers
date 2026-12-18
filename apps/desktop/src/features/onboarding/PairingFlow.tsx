// Pairing, the joiner side (design-system 10.13.5), one card per state of
// the pairing session. Waiting: the code in the QR frame (224 px), the
// countdown ("Expires in 4:32", paused while the window is hidden, with
// announcements at one minute, 30 and 10 seconds), the code to copy and
// Cancel; an expired code says so until the backend reports the new state.
// Catching up and installing: the shared status stage's large look animation, one step line
// and Cancel; cancelling keeps Cancel busy. Recovery and failure show their result in the same
// fixed stage. The pre-product card supplies the title and actions, so the flow keeps its frame
// (a modal would replace it and add a close the flow must not have).
// Recovery offers Resume and Cancel, a required discard only Discard, and a
// failure Retry and Cancel, each with its diagnostic code.

import { RefreshCw } from "lucide-react";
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
  const cancel = (busy: boolean) => (
    <HubButton
      icon={<CloseIcon aria-hidden="true" size={18} />}
      state={Boolean(busy) ? "busy" : "idle"}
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
          title={copy.comparisonTitle}
          feedback={<ErrorLine error={error} />}
          feedbackLines={error ? 1 : 0}
          actions={<>{cancel(false)}</>}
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
                <HubButton disabled={pending} state={Boolean(pending) ? "busy" : "idle"} onClick={onCancel}>
                  {copy.pairingReturnToSetup}
                </HubButton>
              ) : cancel(false)}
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
      title={copy.pairDeviceHeading}
      lead={<p>{copy.pairDeviceDetail}</p>}
      feedback={<ErrorLine error={error} />}
      feedbackLines={error ? 1 : 0}
      actions={<>{refresh}{cancel}</>}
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
      <MobileQrScanButton kind="join" targetKey={`join:${sessionId}`}
        onValue={(value) => onStartFromCode(value)} />
      <IOSQrScanButton kind="join" targetKey={`join:${sessionId}`}
        onValue={(value) => onStartFromCode(value)} />
      <HubDisclosure
        open={otherCodeOpen}
        onOpenChange={setOtherCodeOpen}
        trigger={copy.enterOtherCode}
      >
        <HubField label={copy.enterOtherCode} description={copy.enterOtherCodeHint}>
          <HubTextArea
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
  title,
  detail,
  error,
  nameField,
  cancel,
}: {
  title: string;
  detail: string;
  error: string | null;
  nameField?: ReactNode;
  cancel: ReactNode;
}) {
  return (
    <OnboardingCard
      step="pair"
      path="pair"
      title={title}
      status
      feedback={<ErrorLine error={error} />}
      actions={cancel}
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
      actions={actions}
    >
      <HubStatusStage step="" result={detail} />
    </OnboardingCard>
  );
}
