// The onboarding stages before an account exists (design-system 10.13.2,
// 10.13.4, 10.13.5): Entry (create, or bring an existing account by its
// recovery words or by pairing), Import, and every state of the joiner's
// pairing session. Creating goes on to the optional password step before the
// account exists (test round 1, T30). The pairing commands are guarded by a
// request token and the session id, so an answer for a session that is gone
// changes nothing.

import { KeyRound, Link2, Plus } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";

import {
  answerPairingWords,
  cancelDevicePairing,
  commandErrorCode,
  resumeDevicePairing,
  startDevicePairing,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { ImportFlow } from "./import/ImportFlow";
import type { UninitializedOnboardingStage } from "./model/deriveStage";
import { OnboardingCard, setOnboardingPath } from "./OnboardingCard";
import { PairingFlow } from "./PairingFlow";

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
  const [pending, setPending] = useState<Pending>(null);
  const [error, setError] = useState<string | null>(null);
  const createTitleId = useId();
  const existingTitleId = useId();
  const mounted = useRef(true);
  const requestToken = useRef(0);
  const sessionId = isPairingStage(stage) ? stage.pairing.session_id : null;
  const currentSession = useRef(sessionId);
  useLayoutEffect(() => {
    currentSession.current = sessionId;
    requestToken.current += 1;
    setPending(null);
    setError(null);
  }, [sessionId]);

  useEffect(() => {
    setError(null);
  }, [stage.kind]);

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

  async function startPairing() {
    setOnboardingPath("pair");
    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending("pair");
    setError(null);
    try {
      const snapshot = await startDevicePairing();
      if (mounted.current && token === requestToken.current) {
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

  /** Runs a command on the current pairing session; its answer counts only for that session. */
  async function onSession(
    command: (session: string) => Promise<AppSnapshot>,
    after?: () => void,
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

  if (isPairingStage(stage)) {
    return (
      <PairingFlow
        pairing={stage.pairing}
        pending={pending !== null}
        error={error}
        onCancel={() => void onSession(cancelDevicePairing, onReturnToEntry)}
        onRetry={() => void startPairing()}
        onResume={() => void onSession(resumeDevicePairing)}
        onAnswerWords={(pairingSession, matches) => {
          void answerPairingWords(pairingSession, matches)
            .then(onImported)
            .catch((cause: unknown) => setError(copy.error(commandErrorCode(cause))));
        }}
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
              busy={pending === "pair"}
              disabled={busy}
              onClick={() => void startPairing()}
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
