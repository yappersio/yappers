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
  composeSeedWords,
  eraseSeedRef,
  MAX_SEED_INPUT_BYTES,
  splitSeedWords,
} from "./seedInput";
import {
  emptySeedComposer,
  SeedComposer,
  seedComposerWordCount,
} from "./SeedComposer";

export function ImportFlow({
  onImported,
  onBack,
}: {
  onImported(snapshot: AppSnapshot): void;
  onBack(): void;
}) {
  const { messages } = useI18n();
  const [seedWords, setSeedWords] = useState(() => emptySeedComposer());
  const [overflowWordCount, setOverflowWordCount] = useState(0);
  const [pasteWithinByteLimit, setPasteWithinByteLimit] = useState(true);
  const [seedVisible, setSeedVisible] = useState(false);
  const [pending, setPending] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const seedRef = useRef("");
  const requestToken = useRef(0);
  const mounted = useRef(true);
  const seed = useMemo(() => composeSeedWords(seedWords), [seedWords]);
  const analysis = useMemo(() => analyzeSeedInput(seed), [seed]);
  const visibleWordCount = analysis.wordCount + overflowWordCount;
  const invalidComposerIndexes = seedWords.flatMap((word, index) =>
    word.length > 0 && !/^[a-z]+$/u.test(word) ? [index] : [],
  );
  const canSubmit =
    overflowWordCount === 0 && pasteWithinByteLimit && analysis.canSubmit;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      requestToken.current += 1;
      eraseSeedRef(seedRef);
    };
  }, []);

  function updateSeedWords(words: string[]) {
    seedRef.current = composeSeedWords(words);
    setSeedWords(words);
    setErrorCode(null);
  }

  function pasteSeedPhrase(value: string) {
    const boundedValue = value.slice(0, MAX_SEED_INPUT_BYTES + 1);
    const parsed = splitSeedWords(boundedValue);
    const targetCount = seedComposerWordCount(parsed.length);
    const displayed = parsed.slice(0, targetCount);
    setOverflowWordCount(Math.max(0, parsed.length - targetCount));
    setPasteWithinByteLimit(
      value.length <= MAX_SEED_INPUT_BYTES &&
        new TextEncoder().encode(boundedValue).byteLength <=
          MAX_SEED_INPUT_BYTES,
    );
    updateSeedWords([
      ...displayed,
      ...Array.from(
        { length: Math.max(0, targetCount - displayed.length) },
        () => "",
      ),
    ]);
  }

  function clearSeed() {
    eraseSeedRef(seedRef);
    if (mounted.current) {
      setSeedWords(emptySeedComposer());
      setOverflowWordCount(0);
      setPasteWithinByteLimit(true);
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
    if (!canSubmit) {
      setErrorCode(
        analysis.withinByteLimit && pasteWithinByteLimit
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
    <form className="onboarding import-flow" onSubmit={submit}>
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
      <SeedComposer
        words={seedWords}
        visible={seedVisible}
        disabled={pending}
        invalidWordIndexes={invalidComposerIndexes}
        onWordsChange={updateSeedWords}
        onPhrasePaste={pasteSeedPhrase}
      />
      <p id="seed-import-hint" className="field-hint">
        {messages.onboarding.seedWordCount(visibleWordCount)}
      </p>
      {(!analysis.supportedWordCount || overflowWordCount > 0) &&
        seed.length > 0 && (
        <p className="form-error">
          {messages.onboarding.seedWordCountRequirement}
        </p>
      )}
      {!analysis.structurallyValid && seed.length > 0 && (
        <p className="form-error">
          {messages.onboarding.seedWordStructureRequirement}
        </p>
      )}
      {errorCode !== null && (
        <p className="form-error">{messages.onboarding.error(errorCode)}</p>
      )}
      <div className="onboarding-actions seed-composer-actions">
        <button
          className="secondary-button"
          type="button"
          onClick={() => setSeedVisible((visible) => !visible)}
          disabled={pending || seed.length === 0}
        >
          {seedVisible ? (
            <EyeOff aria-hidden="true" size={18} />
          ) : (
            <Eye aria-hidden="true" size={18} />
          )}
          {seedVisible
            ? messages.onboarding.hideSeedWords
            : messages.onboarding.showSeedWords}
        </button>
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
          disabled={pending || !canSubmit}
        >
          {pending ? messages.onboarding.importing : messages.onboarding.import}
        </button>
      </div>
    </form>
  );
}
