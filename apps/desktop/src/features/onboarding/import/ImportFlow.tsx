// Import with recovery words (design-system 10.13.4): the seed composer,
// the word count hint, up to three error lines in a reserved area that never
// grows, Show words (every field at once, hidden by default), Clear (asks
// first once words are typed) and Import. The note says what import does and
// how the Spaces come back: from the account's other devices as they sync,
// or, when none is reachable, through any member's invite link (ADR 0055
// decisions 63 and 68). Import goes on to the optional password step (test
// round 1, T30) with the words kept, and imports from there. The typed words
// are erased when the flow is left, so Back asks first once there are words,
// as Clear does.

import { Eye, Trash2 } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";

import { commandErrorCode, importAccount, type AppSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import { useConfirm } from "../../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { PasswordStep } from "../create/PasswordStep";
import { cancelBackMotion, OnboardingCard } from "../OnboardingCard";
import { leaveImportRequest } from "./importRequests";
import {
  analyzeSeedInput,
  composeSeedWords,
  eraseSeedRef,
  MAX_SEED_INPUT_BYTES,
  resizeSeedWords,
  splitSeedWords,
} from "./seedInput";
import { emptySeedComposer, SeedComposer, seedComposerWordCount } from "./SeedComposer";

export function ImportFlow({
  onImported,
  onBack,
}: {
  onImported(snapshot: AppSnapshot): void;
  onBack(): void;
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const confirm = useConfirm();
  const hintId = useId();
  const feedbackId = useId();
  const [seedWords, setSeedWords] = useState(() => emptySeedComposer());
  const [overflowWordCount, setOverflowWordCount] = useState(0);
  const [pasteWithinByteLimit, setPasteWithinByteLimit] = useState(true);
  const [seedVisible, setSeedVisible] = useState(false);
  /** The words are valid and the password step is up; the account is imported when it is answered. */
  const [choosingPassword, setChoosingPassword] = useState(false);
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
  const canSubmit = overflowWordCount === 0 && pasteWithinByteLimit && analysis.canSubmit;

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
        new TextEncoder().encode(boundedValue).byteLength <= MAX_SEED_INPUT_BYTES,
    );
    updateSeedWords([
      ...displayed,
      ...Array.from({ length: Math.max(0, targetCount - displayed.length) }, () => ""),
    ]);
  }

  function resizeSeed(count: number) {
    const next = resizeSeedWords(seedWords, count);
    if (next !== null) updateSeedWords(next);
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

  async function askToClear() {
    const answer = await confirm({
      title: copy.clearSeedConfirmTitle,
      description: copy.clearSeedConfirmBody,
      confirmLabel: copy.clearSeedConfirmAction,
    });
    if (answer.status === "confirmed") clearSeed();
  }

  async function abandon() {
    if (seed.length > 0) {
      const answer = await confirm(leaveImportRequest(copy));
      if (answer.status !== "confirmed") {
        cancelBackMotion();
        return;
      }
      if (!mounted.current) return;
    }
    requestToken.current += 1;
    clearSeed();
    setErrorCode(null);
    onBack();
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canSubmit) {
      const withinLimit = analysis.withinByteLimit && pasteWithinByteLimit;
      setErrorCode(withinLimit ? "invalid_seed_phrase" : "seed_input_too_long");
      return;
    }
    setErrorCode(null);
    setChoosingPassword(true);
  }

  /**
   * Imports the words, their device keys sealed with `password` (`null`: the OS keystore alone).
   * Resolves the failure's code, else `null`; an answer for a flow that was left changes nothing.
   */
  async function importWith(password: string | null): Promise<string | null> {
    const token = requestToken.current + 1;
    requestToken.current = token;
    try {
      const snapshot = await importAccount(analysis.normalized, password ?? undefined);
      clearSeed();
      if (mounted.current && token === requestToken.current) onImported(snapshot);
      return null;
    } catch (error) {
      return mounted.current && token === requestToken.current ? commandErrorCode(error) : null;
    }
  }

  // At most three lines, in a fixed order, in the reserved area (8.1).
  const errors: string[] = [];
  if (seed.length > 0 && (!analysis.supportedWordCount || overflowWordCount > 0)) {
    errors.push(copy.seedWordCountRequirement);
  }
  if (seed.length > 0 && !analysis.structurallyValid) {
    errors.push(copy.seedWordStructureRequirement);
  }
  if (errorCode !== null) {
    errors.push(copy.error(errorCode));
  }

  if (choosingPassword) {
    return (
      <PasswordStep
        path="import"
        onSubmit={importWith}
        onBack={() => setChoosingPassword(false)}
      />
    );
  }

  return (
    <OnboardingCard
      step="import"
      path="import"
      title={copy.importTitle}
      onSubmit={submit}
      back={{ label: messages.common.back, onBack: () => void abandon() }}
      lead={
        <>
          <p data-type="caption">{copy.importSecurityNote}</p>
          <p data-type="caption">{copy.importSpacesNote}</p>
        </>
      }
      feedback={
        errors.length > 0 ? (
          <ul id={feedbackId} data-scope="onboarding" data-part="errors" role="alert"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-errors"
          >
            {errors.map((line) => (
              <li key={line} data-type="caption">
                {line}
              </li>
            ))}
          </ul>
        ) : undefined
      }
      feedbackLines={3}
      actions={
        <>
          <HubButton
            icon={<Eye aria-hidden="true" size={18} />}
            pressed={seedVisible}
            disabled={seed.length === 0}
            onClick={() => setSeedVisible((visible) => !visible)}
          >
            {copy.showSeedWords}
          </HubButton>
          <HubButton
            icon={<Trash2 aria-hidden="true" size={18} />}
            disabled={seed.length === 0}
            onClick={() => void askToClear()}
          >
            {copy.clearSeedWords}
          </HubButton>
          <HubButton type="submit" variant="primary" size="lg" disabled={!canSubmit}>
            {copy.continue}
          </HubButton>
        </>
      }
    >
      <SeedComposer
        words={seedWords}
        visible={seedVisible}
        invalidWordIndexes={invalidComposerIndexes}
        describedBy={errors.length > 0 ? `${hintId} ${feedbackId}` : hintId}
        onWordsChange={updateSeedWords}
        onPhrasePaste={pasteSeedPhrase}
        onLengthChange={resizeSeed}
      />
      <p id={hintId} data-scope="onboarding" data-part="count" data-type="caption"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-count"
      >
        {copy.seedWordCount(visibleWordCount)}
      </p>
    </OnboardingCard>
  );
}
