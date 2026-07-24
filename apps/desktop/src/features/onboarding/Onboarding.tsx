import { useEffect, useState } from "react";
import { ArrowLeft, Eye, EyeOff, KeyRound, Link2, Plus } from "lucide-react";

import {
  cancelDevicePairing,
  commandErrorCode,
  createAccount,
  importAccount,
  resumeDevicePairing,
  startDevicePairing,
  type AppSnapshot,
  type AccountBackupResponse,
  type JoinerPairingSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { PairingFlow } from "./PairingFlow";

interface OnboardingProps {
  pairing: JoinerPairingSnapshot | null;
  onCreated(response: AccountBackupResponse): void;
  onImported(snapshot: AppSnapshot): void;
}

export function Onboarding({ pairing, onCreated, onImported }: OnboardingProps) {
  const { messages } = useI18n();
  const [importing, setImporting] = useState(false);
  const [seed, setSeed] = useState("");
  const [seedVisible, setSeedVisible] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [failedDismissed, setFailedDismissed] = useState(false);

  useEffect(() => {
    setError(null);
    if (pairing?.state !== "failed") {
      setFailedDismissed(false);
    }
  }, [pairing?.state]);

  useEffect(() => {
    if (pairing !== null) {
      setSeed("");
      setSeedVisible(false);
      setImporting(false);
    }
  }, [pairing]);

  async function create() {
    setPending(true);
    setError(null);
    try {
      onCreated(await createAccount());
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

  if (pairing !== null && !(pairing.state === "failed" && failedDismissed)) {
    return (
      <PairingFlow
        pairing={pairing}
        pending={pending}
        error={error}
        onCancel={() => void cancelPairing()}
        onRetry={() => void startPairing()}
        onResume={() => void resumePairing()}
        onBack={() => {
          setError(null);
          setFailedDismissed(true);
        }}
      />
    );
  }

  if (importing) {
    return (
      <form className="onboarding" onSubmit={(event) => void submitImport(event)}>
        <button
          className="back-button"
          type="button"
          onClick={() => {
            setSeed("");
            setError(null);
            setImporting(false);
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
          onClick={() => setImporting(true)}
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
