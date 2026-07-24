import { useEffect, useState } from "react";
import { ArrowLeft, Eye, EyeOff, KeyRound, Link2, Plus } from "lucide-react";

import {
  cancelDevicePairing,
  commandErrorCode,
  importAccount,
  resumeDevicePairing,
  startDevicePairing,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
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
  const [seed, setSeed] = useState("");
  const [seedVisible, setSeedVisible] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setError(null);
  }, [stage.kind]);

  useEffect(() => {
    if (isPairingStage(stage)) {
      setSeed("");
      setSeedVisible(false);
    }
  }, [stage.kind]);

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
    setPending(true);
    setError(null);
    try {
      onImported(await startDevicePairing());
      onReturnToEntry();
    } catch (cause) {
      setError(messages.onboarding.error(commandErrorCode(cause)));
    } finally {
      setPending(false);
    }
  }

  async function resumePairing() {
    setPending(true);
    setError(null);
    try {
      onImported(await resumeDevicePairing());
    } catch (cause) {
      setError(messages.onboarding.error(commandErrorCode(cause)));
    } finally {
      setPending(false);
    }
  }

  async function cancelPairing() {
    setPending(true);
    setError(null);
    try {
      onImported(await cancelDevicePairing());
      onReturnToEntry();
    } catch (cause) {
      setError(messages.onboarding.error(commandErrorCode(cause)));
    } finally {
      setPending(false);
    }
  }

  async function submitImport(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setPending(true);
    setError(null);
    try {
      const snapshot = await importAccount(seed.trim());
      setSeed("");
      onImported(snapshot);
    } catch (cause) {
      setError(messages.onboarding.error(commandErrorCode(cause)));
    } finally {
      setPending(false);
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
        onBack={() => void cancelPairing()}
      />
    );
  }

  if (stage.kind === "import") {
    return (
      <form className="onboarding" onSubmit={(event) => void submitImport(event)}>
        <button
          className="back-button"
          type="button"
          onClick={() => {
            setSeed("");
            setError(null);
            onReturnToEntry();
          }}
          aria-label={messages.common.back}
          title={messages.common.back}
        >
          <ArrowLeft aria-hidden="true" size={18} />
        </button>
        <KeyRound aria-hidden="true" size={28} />
        <h1>{messages.onboarding.importAccount}</h1>
        <p className="security-note">
          {messages.onboarding.importSecurityNote}
        </p>
        <label className="field">
          <span>{messages.onboarding.seedWords}</span>
          <span className="secret-field">
            <input
              type={seedVisible ? "text" : "password"}
              value={seed}
              onChange={(event) => setSeed(event.target.value)}
              autoComplete="off"
              autoCapitalize="none"
              spellCheck={false}
              data-1p-ignore="true"
              disabled={pending}
              required
              maxLength={512}
              autoFocus
            />
            <button
              className="field-icon-button"
              type="button"
              onClick={() => setSeedVisible((visible) => !visible)}
              aria-label={
                seedVisible
                  ? messages.onboarding.hideSeedWords
                  : messages.onboarding.showSeedWords
              }
              title={seedVisible ? messages.onboarding.hide : messages.onboarding.show}
            >
              {seedVisible ? (
                <EyeOff aria-hidden="true" size={18} />
              ) : (
                <Eye aria-hidden="true" size={18} />
              )}
            </button>
          </span>
        </label>
        {error && <p className="form-error">{error}</p>}
        <button
          className="primary-button"
          type="submit"
          disabled={pending || seed.trim().length === 0}
        >
          {pending ? messages.onboarding.importing : messages.onboarding.import}
        </button>
      </form>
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
