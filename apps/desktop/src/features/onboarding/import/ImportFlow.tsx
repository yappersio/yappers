import { ArrowLeft, Eye, EyeOff, KeyRound, Trash2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  commandErrorCode,
  importAccount,
  type AppSnapshot,
} from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import {
  analyzeSeedInput,
  eraseSeedRef,
  MAX_SEED_INPUT_BYTES,
} from "./seedInput";

export function ImportFlow({
  onImported,
  onBack,
}: {
  onImported(snapshot: AppSnapshot): void;
  onBack(): void;
}) {
  const { messages } = useI18n();
  const [seed, setSeed] = useState("");
  const [seedVisible, setSeedVisible] = useState(false);
  const [pending, setPending] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const seedRef = useRef("");
  const requestToken = useRef(0);
  const mounted = useRef(true);
  const analysis = useMemo(() => analyzeSeedInput(seed), [seed]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      requestToken.current += 1;
      eraseSeedRef(seedRef);
    };
  }, []);

  function updateSeed(value: string) {
    seedRef.current = value;
    setSeed(value);
    setErrorCode(null);
  }

  function clearSeed() {
    eraseSeedRef(seedRef);
    if (mounted.current) {
      setSeed("");
      setSeedVisible(false);
    }
  }

  function abandon() {
    requestToken.current += 1;
    clearSeed();
    setErrorCode(null);
    onBack();
  }

  async function submit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!analysis.canSubmit) {
      setErrorCode(
        analysis.withinByteLimit
          ? "invalid_seed_phrase"
          : "seed_input_too_long",
      );
      return;
    }

    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending(true);
    setErrorCode(null);
    try {
      const snapshot = await importAccount(analysis.normalized);
      clearSeed();
      if (!mounted.current || token !== requestToken.current) {
        return;
      }
      onImported(snapshot);
    } catch (error) {
      if (mounted.current && token === requestToken.current) {
        setErrorCode(commandErrorCode(error));
      }
    } finally {
      if (mounted.current && token === requestToken.current) {
        setPending(false);
      }
    }
  }

  return (
    <form className="onboarding" onSubmit={submit}>
      <button
        className="back-button"
        type="button"
        onClick={abandon}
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
            onChange={(event) => updateSeed(event.target.value)}
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            data-1p-ignore="true"
            disabled={pending}
            required
            maxLength={MAX_SEED_INPUT_BYTES}
            aria-describedby="seed-import-hint"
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
            title={
              seedVisible
                ? messages.onboarding.hide
                : messages.onboarding.show
            }
          >
            {seedVisible ? (
              <EyeOff aria-hidden="true" size={18} />
            ) : (
              <Eye aria-hidden="true" size={18} />
            )}
          </button>
        </span>
      </label>
      <p id="seed-import-hint" className="field-hint">
        {messages.onboarding.seedWordCount(analysis.wordCount)}
      </p>
      {!analysis.supportedWordCount && seed.length > 0 && (
        <p className="form-error">
          {messages.onboarding.seedWordCountRequirement}
        </p>
      )}
      {errorCode !== null && (
        <p className="form-error">{messages.onboarding.error(errorCode)}</p>
      )}
      <div className="onboarding-actions">
        <button
          className="secondary-button"
          type="button"
          onClick={clearSeed}
          disabled={pending || seed.length === 0}
        >
          <Trash2 aria-hidden="true" size={18} />
          {messages.onboarding.clearSeedWords}
        </button>
        <button
          className="primary-button"
          type="submit"
          disabled={pending || !analysis.canSubmit}
        >
          {pending ? messages.onboarding.importing : messages.onboarding.import}
        </button>
      </div>
    </form>
  );
}
