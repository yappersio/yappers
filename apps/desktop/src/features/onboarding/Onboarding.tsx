// The onboarding stages before an account exists (design-system 10.13.2,
// 10.13.4, 10.13.5): Entry (create, or bring an existing account by its
// recovery words or by pairing), Import, and every state of the joiner's
// pairing session. Creating goes on to the optional password step before the
// account exists (test round 1, T30). The pairing commands are guarded by a
// request token and the session id, so an answer for a session that is gone
// changes nothing.

import { KeyRound, Link2, Plus } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";

import {
  answerPairingWords,
  cancelDevicePairing,
  commandErrorCode,
  resumeDevicePairing,
  startDevicePairing,
  startDevicePairingFromCode,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { MobileQrScanButton } from "../../mobile/MobileQrScanButton";
import { IOSQrScanButton } from "../../shared/platform/IOSQrScanButton";
import { canScanQr } from "../../shared/platform/canScanQr";
import { classifyScannedQr } from "../../mobile/qrScanModel";
import { SaveLogsButton } from "../settings/SaveLogsButton";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { runOnce } from "../../shared/hooks/singleFlight";
import { ImportFlow } from "./import/ImportFlow";
import type { UninitializedOnboardingStage } from "./model/deriveStage";
import { OnboardingCard, setOnboardingPath } from "./OnboardingCard";
import { PairingDeviceNameField } from "./PairingDeviceNameField";
import { PairingFlow } from "./PairingFlow";
import {
  loadDefaultPairingDeviceName,
  pairingDeviceNameValue,
  setPairingDeviceNameDraft,
  subscribePairingDeviceName,
} from "./pairingDeviceName";

interface OnboardingProps {
  stage: UninitializedOnboardingStage;
  /** Create was chosen: the password step comes next. */
  onCreate(): void;
  onImported(snapshot: AppSnapshot): void;
  onSelectImport(): void;
  onReturnToEntry(): void;
  onReturnToExperience(): void;
}

type Pending = "pair" | "session" | null;

export function Onboarding({
  stage,
  onCreate,
  onImported,
  onSelectImport,
  onReturnToEntry,
  onReturnToExperience,
}: OnboardingProps) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const confirm = useConfirm();
  const [pending, setPending] = useState<Pending>(null);
  const [error, setError] = useState<string | null>(null);
  const [reverse, setReverse] = useState<"scan" | "manual" | null>(null);
  const [otherCode, setOtherCode] = useState("");
  const deviceName = useSyncExternalStore(subscribePairingDeviceName, pairingDeviceNameValue, pairingDeviceNameValue);
  const createTitleId = useId();
  const existingTitleId = useId();
  const mounted = useRef(true);
  const requestToken = useRef(0);
  const pairingCommand = useRef(false);
  const sessionId = isPairingStage(stage) ? stage.pairing.session_id : null;
  const currentSession = useRef(sessionId);
  useLayoutEffect(() => {
    currentSession.current = sessionId;
    if (sessionId !== null) {
      setReverse(null);
      setOtherCode("");
    }
    requestToken.current += 1;
    setPending(null);
    setError(null);
  }, [sessionId]);

  useEffect(() => {
    setError(null);
  }, [stage.kind]);

  useEffect(() => {
    void loadDefaultPairingDeviceName().catch(() => undefined);
  }, []);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      requestToken.current += 1;
    };
  }, []);

  function create() {
    setOnboardingPath("create");
    setError(null);
    onCreate();
  }

  function startPairing() {
    return runOnce(pairingCommand, () => beginPairing());
  }

  async function beginPairing(code?: string) {
    setOnboardingPath("pair");
    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending("pair");
    setError(null);
    try {
      const snapshot = await (code === undefined ? startDevicePairing() : startDevicePairingFromCode(code));
      if (mounted.current && token === requestToken.current) {
        setReverse(null);
        setOtherCode("");
        onImported(snapshot);
        onReturnToEntry();
      }
    } catch (cause) {
      if (mounted.current && token === requestToken.current) {
        setError(copy.error(commandErrorCode(cause)));
      }
    } finally {
      if (mounted.current && token === requestToken.current) {
        setPending(null);
      }
    }
  }

  function choosePairing() {
    if (canScanQr()) {
      setOnboardingPath("pair");
      setError(null);
      setReverse("scan");
      return;
    }
    void startPairing();
  }

  function startPairingFromCode(code: string) {
    return runOnce(pairingCommand, () => beginPairing(code));
  }

  /** Runs a command on the current pairing session; its answer counts only for that session. */
  async function onSession(
    command: (session: string) => Promise<AppSnapshot>,
    after?: () => void,
    confirmReturn = false,
  ) {
    if (sessionId === null) return;
    const targetSession = sessionId;
    const token = requestToken.current + 1;
    requestToken.current = token;
    const current = () =>
      mounted.current && token === requestToken.current && currentSession.current === targetSession;
    setPending("session");
    setError(null);
    try {
      if (confirmReturn) {
        const answer = await confirm({
          title: copy.pairingReturnTitle,
          description: copy.pairingReturnDetail,
          confirmLabel: copy.pairingReturnToSetup,
          tone: "danger",
          target: { key: targetSession, isCurrent: current },
        });
        if (answer.status !== "confirmed" || !current()) return;
      }
      const snapshot = await command(targetSession);
      if (current()) {
        onImported(snapshot);
        after?.();
      }
    } catch (cause) {
      if (current()) setError(copy.error(commandErrorCode(cause)));
    } finally {
      if (current()) setPending(null);
    }
  }

  if (reverse !== null && sessionId === null) {
    const busy = pending !== null;
    return (
      <OnboardingCard
        step="account"
        path="pair"
        title={copy.pairDeviceHeading}
        actions={<SaveLogsButton />}
        lead={<p>{copy.scanCodeStep}</p>}
        back={{
          label: copy.backToExperience,
          onBack: () => {
            setReverse(null);
            setOtherCode("");
          },
          disabled: busy,
        }}
        feedback={
          error !== null ? (
            <HubCallout tone="danger" title={copy.entryFailed} role="alert">
              {error}
            </HubCallout>
          ) : undefined
        }
        feedbackLines={3}
      >
        <PairingDeviceNameField value={deviceName} onChange={setPairingDeviceNameDraft} />
        <MobileQrScanButton
          autoStart
          primary
          kind="join"
          targetKey="onboarding-join"
          disabled={busy}
          onValue={(value) => void startPairingFromCode(value)}
        />
        <IOSQrScanButton
          autoStart
          primary
          kind="join"
          targetKey="onboarding-join"
          disabled={busy}
          onValue={(value) => void startPairingFromCode(value)}
        />
        {reverse === "manual" || !canScanQr() ? (
          <HubField label={copy.enterOtherCode}>
            <HubTextArea
              value={otherCode}
              readOnly={busy}
              rowsMin={2}
              rowsMax={4}
              autoCapitalize="none"
              onChange={(event) => {
                const next = event.target.value;
                setOtherCode(next);
                if (classifyScannedQr(next, "join") !== null) {
                  void startPairingFromCode(next.trim());
                }
              }}
            />
          </HubField>
        ) : (
          <HubButton type="button" disabled={busy} onClick={() => setReverse("manual")}>
            {copy.enterOtherCode}
          </HubButton>
        )}
        <HubButton type="button" disabled={busy} onClick={() => { setReverse(null); void startPairing(); }}>
          {copy.showCodeInstead}
        </HubButton>
      </OnboardingCard>
    );
  }

  if (isPairingStage(stage)) {
    return (
      <PairingFlow
        pairing={stage.pairing}
        pending={pending !== null}
        error={error}
        deviceName={deviceName}
        onDeviceNameChange={setPairingDeviceNameDraft}
        onCancel={() => void runOnce(pairingCommand, () => {
          const recovery = stage.pairing.state === "recovery" ? stage.pairing : null;
          return onSession(
            (id) => cancelDevicePairing(id, recovery !== null && !recovery.bootstrap_pending),
            onReturnToEntry,
            recovery !== null,
          );
        })}
        onRetry={() => void startPairing()}
        onResume={() => void runOnce(pairingCommand, () => onSession(resumeDevicePairing))}
        onAnswerWords={(pairingSession, matches) => {
          void answerPairingWords(pairingSession, matches)
            .then(onImported)
            .catch((cause: unknown) => setError(copy.error(commandErrorCode(cause))));
        }}
        onStartFromCode={(code) => void startPairingFromCode(code)}
      />
    );
  }

  if (stage.kind === "import") {
    return <ImportFlow onImported={onImported} onBack={onReturnToEntry} />;
  }

  const busy = pending !== null;
  return (
    <OnboardingCard
      step="account"
      path="create"
      title={copy.welcomeTitle}
      titleRole="display"
      lead={<p>{copy.welcomeLead}</p>}
      back={{ label: copy.backToExperience, onBack: onReturnToExperience, disabled: busy }}
      feedback={
        error !== null ? (
          <HubCallout tone="danger" title={copy.entryFailed} role="alert">
            {error}
          </HubCallout>
        ) : undefined
      }
      feedbackLines={3}
    >
      <div data-scope="onboarding" data-part="choices"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choices"
      >
        <section
          data-scope="onboarding"
          data-part="choice"
          data-kind="create"
          aria-labelledby={createTitleId}
          className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice"
        >
          <span data-scope="onboarding" data-part="choice-icon" aria-hidden="true"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-icon"
          >
            <Plus size={22} />
          </span>
          <h2
            id={createTitleId}
            data-scope="onboarding"
            data-part="choice-title"
            data-type="panel-title"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-title"
          >
            {copy.createTitle}
          </h2>
          <p data-scope="onboarding" data-part="choice-copy" data-type="body"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-copy"
          >
            {copy.createDescription}
          </p>
          <div data-scope="onboarding" data-part="choice-actions"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-actions"
          >
            <HubButton variant="primary" size="lg" disabled={busy} onClick={create}>
              {copy.createAccount}
            </HubButton>
          </div>
        </section>
        <section
          data-scope="onboarding"
          data-part="choice"
          data-kind="existing"
          aria-labelledby={existingTitleId}
          className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice"
        >
          <span data-scope="onboarding" data-part="choice-icon" aria-hidden="true"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-icon"
          >
            <KeyRound size={22} />
          </span>
          <h2
            id={existingTitleId}
            data-scope="onboarding"
            data-part="choice-title"
            data-type="panel-title"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-title"
          >
            {copy.existingTitle}
          </h2>
          <p data-scope="onboarding" data-part="choice-copy" data-type="body"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-copy"
          >
            {copy.existingDescription}
          </p>
          <div data-scope="onboarding" data-part="choice-actions"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-actions"
          >
            <HubButton
              size="lg"
              icon={<KeyRound aria-hidden="true" size={18} />}
              disabled={busy}
              onClick={() => {
                setOnboardingPath("import");
                onSelectImport();
              }}
            >
              {copy.importWithSeed}
            </HubButton>
            <HubButton
              size="lg"
              icon={<Link2 aria-hidden="true" size={18} />}
              state={Boolean(pending === "pair") ? "busy" : "idle"}
              disabled={busy}
              onClick={choosePairing}
            >
              {copy.pairThisDevice}
            </HubButton>
          </div>
        </section>
      </div>
    </OnboardingCard>
  );
}

function isPairingStage(
  stage: UninitializedOnboardingStage,
): stage is Exclude<UninitializedOnboardingStage, { kind: "entry" | "import" }> {
  return stage.kind !== "entry" && stage.kind !== "import";
}
