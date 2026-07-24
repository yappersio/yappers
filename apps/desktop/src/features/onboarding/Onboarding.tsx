import { useEffect, useRef, useState } from "react";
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
    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending(true);
    setError(null);
    try {
      const snapshot = await resumeDevicePairing();
      if (mounted.current && token === requestToken.current) {
        onImported(snapshot);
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

  async function cancelPairing() {
    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending(true);
    setError(null);
    try {
      const snapshot = await cancelDevicePairing();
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
      <KeyRound aria-hidden="true" size={30} />
      <h1>{messages.onboarding.account}</h1>
      <div className="onboarding-actions">
        <button
          className="primary-button"
          type="button"
          onClick={() => void create()}
          disabled={pending}
        >
          <Plus aria-hidden="true" size={18} />
          {pending ? messages.onboarding.preparing : messages.onboarding.createAccount}
        </button>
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
          {pending ? messages.onboarding.preparing : messages.onboarding.pairThisDevice}
        </button>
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
