// Import with recovery words (design-system 10.13.4): the seed composer,
// the word count hint, up to three error lines in a reserved area that never
// grows, Show/Hide (every field at once, hidden by default), Clear (asks
// first once words are typed) and Import. Typing is progress, not a mistake
// (review F03): a word is marked once its field is left, and the 12-or-24
// rule shows once Continue is pressed or a whole phrase is pasted. The note
// says what import does and how the Spaces come back: from the account's
// other devices as they sync, or, when none is reachable, through any
// member's invite link (ADR 0055 decisions 63 and 68). Import goes on to the
// optional password step (test round 1, T30) with the words kept, and
// imports from there. The typed words are erased when the flow is left, so
// Back asks first once there are words, as Clear does.

import { Eye, EyeOff, FileUp, Laptop, LogIn, Trash2, UserCheck } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";

import { commandErrorCode, importAccount, startAccountRestoreEmpty, type AppSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import { useConfirm } from "../../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { setRecoverySource, type RecoverySource } from "../../recovery/recoverySource";
import { PasswordStep } from "../create/PasswordStep";
import { cancelBackMotion, OnboardingCard } from "../OnboardingCard";
import { leaveImportRequest } from "./importRequests";
import {
  analyzeSeedInput,
  composeSeedWords,
  eraseSeedRef,
  MAX_SEED_INPUT_BYTES,
  resizeSeedWords,
  seedEntryFeedback,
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
  /** The words are valid: the source step asks where the data comes from. */
  const [step, setStep] = useState<"words" | "source" | "password">("words");
  /** The source chosen after the words; `null` until the source step is answered. */
  const [source, setSource] = useState<RecoverySource | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  /** The field being typed in: its word is still in progress, so it is not marked yet. */
  const [typingIndex, setTypingIndex] = useState<number | null>(null);
  /** Continue was pressed or a phrase pasted: the count rule shows until the next typed word. */
  const [countChecked, setCountChecked] = useState(false);
  const seedRef = useRef("");
  const requestToken = useRef(0);
  const mounted = useRef(true);
  const seed = useMemo(() => composeSeedWords(seedWords), [seedWords]);
  const analysis = useMemo(() => analyzeSeedInput(seed), [seed]);
  const visibleWordCount = analysis.wordCount + overflowWordCount;
  const feedback = seedEntryFeedback({ words: seedWords, typingIndex, countChecked, overflowWordCount });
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

  function typeSeedWord(words: string[], index: number) {
    updateSeedWords(words);
    setTypingIndex(index);
    setCountChecked(false);
  }

  function leaveSeedWord(index: number) {
    setTypingIndex((current) => (current === index ? null : current));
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
    setTypingIndex(null);
    setCountChecked(true);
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
      setTypingIndex(null);
      setCountChecked(false);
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
      // The count and word rules below say what is missing; only a phrase too long needs a line of its own.
      setTypingIndex(null);
      setCountChecked(true);
      setErrorCode(analysis.withinByteLimit && pasteWithinByteLimit ? null : "seed_input_too_long");
      return;
    }
    setErrorCode(null);
    setStep("source");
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
      const accountId = snapshot.account.state === "recovery_required"
        ? snapshot.account.accountId : null;
      if (source !== null && accountId !== null) setRecoverySource(accountId, source);
      // #179 Start empty: the imported restore enters at once, with empty local data; a later
      // device or friend copy syncs in, and the restore owner keeps it off the blocking screen.
      const started = source === "empty" ? await startAccountRestoreEmpty() : snapshot;
      clearSeed();
      if (mounted.current && token === requestToken.current) onImported(started);
      return null;
    } catch (error) {
      return mounted.current && token === requestToken.current ? commandErrorCode(error) : null;
    }
  }

  // At most three lines, in a fixed order, in the reserved area (8.1).
  const errors: string[] = [];
  if (feedback.countRule) {
    errors.push(copy.seedWordCountRequirement);
  }
  if (feedback.wordRule) {
    errors.push(copy.seedWordStructureRequirement);
  }
  if (errorCode !== null) {
    errors.push(copy.error(errorCode));
  }

  if (step === "password") {
    return (
      <PasswordStep
        path="import"
        onSubmit={importWith}
        onBack={() => setStep("source")}
      />
    );
  }

  if (step === "source") {
    const choose = (next: RecoverySource) => {
      setSource(next);
      setStep("password");
    };
    return (
      <OnboardingCard
        step="import"
        path="import"
        title={copy.importSourceTitle}
        lead={<p>{copy.importSourceLead}</p>}
        back={{ label: messages.common.back, onBack: () => setStep("words") }}
      >
        <div data-scope="onboarding" data-part="source-choices"
          className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-source-choices"
        >
          <button type="button" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice hub-part-source-choice"
            onClick={() => choose("device")}>
            <span data-scope="onboarding" data-part="source-choice-icon" aria-hidden="true"
              className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-icon">
              <Laptop size={20} />
            </span>
            <strong data-part="choice-title" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-title">{copy.importSourceDevice}</strong>
            <span data-part="choice-copy" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-copy">{copy.importSourceDeviceHint}</span>
          </button>
          <button type="button" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice hub-part-source-choice"
            onClick={() => choose("friend")}>
            <span data-scope="onboarding" data-part="source-choice-icon" aria-hidden="true"
              className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-icon">
              <UserCheck size={20} />
            </span>
            <strong data-part="choice-title" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-title">{copy.importSourceFriend}</strong>
            <span data-part="choice-copy" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-copy">{copy.importSourceFriendHint}</span>
          </button>
          <button type="button" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice hub-part-source-choice"
            onClick={() => choose("file")}>
            <span data-scope="onboarding" data-part="source-choice-icon" aria-hidden="true"
              className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-icon">
              <FileUp size={20} />
            </span>
            <strong data-part="choice-title" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-title">{copy.importSourceFile}</strong>
            <span data-part="choice-copy" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-copy">{copy.importSourceFileHint}</span>
          </button>
          <button type="button" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice hub-part-source-choice"
            onClick={() => choose("empty")}>
            <span data-scope="onboarding" data-part="source-choice-icon" aria-hidden="true"
              className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-icon">
              <LogIn size={20} />
            </span>
            <strong data-part="choice-title" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-title">{copy.importSourceEmpty}</strong>
            <span data-part="choice-copy" className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-choice-copy">{copy.importSourceEmptyHint}</span>
          </button>
        </div>
      </OnboardingCard>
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
            icon={seedVisible ? <EyeOff aria-hidden="true" size={18} /> : <Eye aria-hidden="true" size={18} />}
            aria-label={seedVisible ? copy.hideWords : copy.showSeedWords}
            // Keep both label widths reserved so the other actions stay in place.
            doneLabel={seedVisible ? copy.showWordsShort : copy.hideWordsShort}
            pressed={seedVisible}
            disabled={seed.length === 0}
            onClick={() => setSeedVisible((visible) => !visible)}
          >
            {seedVisible ? copy.hideWordsShort : copy.showWordsShort}
          </HubButton>
          <HubButton
            icon={<Trash2 aria-hidden="true" size={18} />}
            disabled={seed.length === 0}
            onClick={() => void askToClear()}
          >
            {copy.clearSeedWords}
          </HubButton>
          <HubButton type="submit" variant="primary" size="lg" disabled={seed.length === 0}>
            {copy.continue}
          </HubButton>
        </>
      }
    >
      <SeedComposer
        words={seedWords}
        visible={seedVisible}
        invalidWordIndexes={feedback.invalidWordIndexes}
        describedBy={errors.length > 0 ? `${hintId} ${feedbackId}` : hintId}
        onWordsChange={typeSeedWord}
        onWordLeave={leaveSeedWord}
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
