import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { KeyRound, Link2, Plus } from "lucide-react";

import {
  cancelDevicePairing,
  commandErrorCode,
  resumeDevicePairing,
  startDevicePairing,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { ImportFlow } from "./import/ImportFlow";
import type { UninitializedOnboardingStage } from "./model/deriveStage";
import { PairingFlow } from "./PairingFlow";

interface OnboardingProps {
  stage: UninitializedOnboardingStage;
  onCreate(): Promise<string | null>;
  onImported(snapshot: AppSnapshot): void;
  onSelectImport(): void;
  onReturnToEntry(): void;
}

export function Onboarding({
  stage,
  onCreate,
  onImported,
  onSelectImport,
  onReturnToEntry,
}: OnboardingProps) {
  const { messages } = useI18n();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(true);
  const requestToken = useRef(0);
  const sessionId = isPairingStage(stage) ? stage.pairing.session_id : null;
  const currentSession = useRef(sessionId);
  useLayoutEffect(() => {
    currentSession.current = sessionId;
    requestToken.current += 1;
    setPending(false);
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

  async function create() {
    setPending(true);
    setError(null);
    try {
      const code = await onCreate();
      if (code !== null) {
        setError(messages.onboarding.error(code));
      }
      onReturnToEntry();
    } catch (cause) {
      setError(messages.onboarding.error(commandErrorCode(cause)));
    } finally {
      setPending(false);
    }
  }

  async function startPairing() {
    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending(true);
    setError(null);
    try {
      const snapshot = await startDevicePairing();
      if (mounted.current && token === requestToken.current) {
        onImported(snapshot);
        onReturnToEntry();
      }
    } catch (cause) {
      if (mounted.current && token === requestToken.current) {
        setError(messages.onboarding.error(commandErrorCode(cause)));
      }
    } finally {
      if (mounted.current && token === requestToken.current) {
        setPending(false);
      }
    }
  }

  async function resumePairing() {
    if (sessionId === null) return;
    const targetSession = sessionId;
    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending(true);
    setError(null);
    try {
      const snapshot = await resumeDevicePairing(targetSession);
      if (mounted.current && token === requestToken.current && currentSession.current === targetSession) {
        onImported(snapshot);
      }
    } catch (cause) {
      if (mounted.current && token === requestToken.current && currentSession.current === targetSession) {
        setError(messages.onboarding.error(commandErrorCode(cause)));
      }
    } finally {
      if (mounted.current && token === requestToken.current && currentSession.current === targetSession) {
        setPending(false);
      }
    }
  }

  async function cancelPairing() {
    if (sessionId === null) return;
    const targetSession = sessionId;
    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending(true);
    setError(null);
    try {
      const snapshot = await cancelDevicePairing(targetSession);
      if (mounted.current && token === requestToken.current && currentSession.current === targetSession) {
        onImported(snapshot);
        onReturnToEntry();
      }
    } catch (cause) {
      if (mounted.current && token === requestToken.current && currentSession.current === targetSession) {
        setError(messages.onboarding.error(commandErrorCode(cause)));
      }
    } finally {
      if (mounted.current && token === requestToken.current && currentSession.current === targetSession) {
        setPending(false);
      }
    }
  }

  if (isPairingStage(stage)) {
    return (
      <PairingFlow
        pairing={stage.pairing}
        pending={pending}
        error={error}
        onCancel={() => void cancelPairing()}
        onRetry={() => void startPairing()}
        onResume={() => void resumePairing()}
      />
    );
  }

  if (stage.kind === "import") {
    return (
      <ImportFlow
        onImported={onImported}
        onBack={onReturnToEntry}
      />
    );
  }

  return (
    <div className="onboarding">
      <header className="onboarding-gate-heading">
        <KeyRound aria-hidden="true" size={28} />
        <h1>{messages.onboarding.account}</h1>
      </header>
      <div className="onboarding-choice-surface">
        <section className="onboarding-choice-card onboarding-choice-create">
          <div className="onboarding-choice-copy">
            <Plus aria-hidden="true" size={24} />
            <strong>{messages.onboarding.startFresh}</strong>
          </div>
          <button
            className="primary-button"
            type="button"
            onClick={() => void create()}
            disabled={pending}
          >
            {pending
              ? messages.onboarding.preparing
              : messages.onboarding.createAccount}
          </button>
        </section>
        <span className="onboarding-choice-divider" aria-hidden="true" />
        <section className="onboarding-choice-card onboarding-choice-existing">
          <div className="onboarding-choice-copy">
            <KeyRound aria-hidden="true" size={24} />
            <strong>{messages.onboarding.useExistingAccount}</strong>
          </div>
          <div className="onboarding-choice-secondary-actions">
            <button
              className="secondary-button"
              type="button"
              onClick={onSelectImport}
              disabled={pending}
            >
              <KeyRound aria-hidden="true" size={18} />
              {messages.onboarding.importWithSeed}
            </button>
            <button
              className="secondary-button"
              type="button"
              onClick={() => void startPairing()}
              disabled={pending}
            >
              <Link2 aria-hidden="true" size={18} />
              {pending
                ? messages.onboarding.preparing
                : messages.onboarding.pairThisDevice}
            </button>
          </div>
        </section>
      </div>
      {error && <p className="form-error">{error}</p>}
    </div>
  );
}

function isPairingStage(
  stage: UninitializedOnboardingStage,
): stage is Exclude<UninitializedOnboardingStage, { kind: "entry" | "import" }> {
  return stage.kind !== "entry" && stage.kind !== "import";
}
