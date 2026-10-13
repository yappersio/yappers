// Create's backup (design-system 10.13.3). The reveal shows the recovery
// words as plain text in a numbered grid -- never inputs, nothing is typed
// here -- that can be selected (test round 1, J: the numbers stay out of a
// selection), a Hide toggle that swaps each word for a fixed row of dots in
// the same box, Copy and Save beside it (`RecoveryWordsActions`, their result
// in the card's reserved feedback area), and the warning callout. The check asks
// for three positions in secret fields (`type="password"` until each is
// shown), under which one reserved line holds the help or, after a failed
// Continue, the error: every field is described by that line, and the error
// is announced once when it appears. Continue is busy while it runs.

import { Eye, EyeOff } from "lucide-react";
import { useId, useMemo, useState, type FormEvent } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { isIosRuntime } from "../../../shared/platform/iosOnboardingScroll";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../../shared/ui/primitive/HubCallout";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../../shared/ui/primitive/HubSecretField";
import { recoveryClipboard } from "../../recovery/recoveryClipboard";
import {
  RecoveryWordsButtons,
  RecoveryWordsStatus,
  useRecoveryWordsActions,
} from "../../recovery/RecoveryWordsActions";
import { OnboardingCard } from "../OnboardingCard";

/** What a hidden word shows: the same dots whatever its length, so nothing leaks. */
const HIDDEN_WORD = "\u2022".repeat(6);

type Answers = [string, string, string];

export function BackupFlow({
  words,
  verificationPositions,
  onComplete,
}: {
  words: string;
  verificationPositions: readonly [number, number, number];
  onComplete(verificationWords: Answers): Promise<string | null>;
}) {
  const phrase = useMemo(() => words.trim().split(/\s+/), [words]);
  const [verifying, setVerifying] = useState(false);
  return verifying ? (
    <BackupVerify
      phrase={phrase}
      positions={verificationPositions}
      onComplete={onComplete}
      onBack={() => setVerifying(false)}
    />
  ) : (
    <BackupReveal phrase={phrase} onWrittenDown={() => setVerifying(true)} />
  );
}

export function BackupReveal({
  phrase,
  onWrittenDown,
}: {
  phrase: readonly string[];
  onWrittenDown(): void;
}) {
  const { messages } = useI18n();
  const ios = isIosRuntime();
  const copy = messages.onboarding;
  const [hidden, setHidden] = useState(false);
  const recovery = useRecoveryWordsActions(useMemo(() => phrase.join(" "), [phrase]));
  return (
    <OnboardingCard
      step="backup"
      path="create"
      title={copy.backupTitle}
      feedback={<RecoveryWordsStatus actions={recovery} />}
      feedbackLines={2}
      actions={
        <>
          <HubButton
            icon={hidden ? <Eye aria-hidden="true" size={18} /> : <EyeOff aria-hidden="true" size={18} />}
            aria-label={ios ? (hidden ? copy.showSeedWords : copy.hideWords) : undefined}
            // Keep both label widths reserved so the other backup actions stay in place.
            doneLabel={hidden ? (ios ? copy.hideWordsShort : copy.hideWords) : ios ? copy.showWordsShort : copy.showSeedWords}
            pressed={hidden}
            onClick={() => setHidden((current) => !current)}
          >
            {hidden ? (ios ? copy.showWordsShort : copy.showSeedWords) : ios ? copy.hideWordsShort : copy.hideWords}
          </HubButton>
          <RecoveryWordsButtons actions={recovery} />
          <HubButton variant="primary" size="lg" onClick={onWrittenDown}>
            {copy.backedUp}
          </HubButton>
        </>
      }
    >
      <ol
        data-scope="onboarding"
        data-part="word-grid"
        data-hidden={hidden ? "" : undefined}
        aria-label={copy.seedWords}
        // Words copied by hand from a selection leave the clipboard after a minute too.
        onCopy={() => recoveryClipboard.watch(window.getSelection()?.toString() ?? "")}
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-word-grid"
      >
        {phrase.map((word, index) => (
          <li key={index} data-scope="onboarding" data-part="word-cell"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-word-cell"
          >
            <span data-scope="onboarding" data-part="word-index" data-type="micro" aria-hidden="true"
              className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-word-index"
            >
              {index + 1}
            </span>
            {hidden ? (
              <span data-scope="onboarding" data-part="word" data-type="author" aria-hidden="true"
                className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-word"
              >
                {HIDDEN_WORD}
              </span>
            ) : (
              <span data-scope="onboarding" data-part="word" data-type="author" lang="en"
                className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-word"
              >
                {word}
              </span>
            )}
          </li>
        ))}
      </ol>
      <HubCallout tone="warning" title={copy.backupWarningTitle}>
        {copy.backupWarningBody}
      </HubCallout>
    </OnboardingCard>
  );
}

export function BackupVerify({
  phrase,
  positions,
  onComplete,
  onBack,
}: {
  phrase: readonly string[];
  positions: readonly [number, number, number];
  onComplete(verificationWords: Answers): Promise<string | null>;
  onBack(): void;
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const [answers, setAnswers] = useState<Answers>(["", "", ""]);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const messageId = useId();

  async function verify(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (submitting) return;
    const normalized: Answers = [
      answers[0].trim().toLowerCase(),
      answers[1].trim().toLowerCase(),
      answers[2].trim().toLowerCase(),
    ];
    if (normalized.some((answer) => answer.length === 0)) {
      setErrorCode("backup_input_invalid");
      return;
    }
    const matches = positions.every(
      (position, index) => normalized[index] === phrase[position]?.toLowerCase(),
    );
    if (!matches) {
      setErrorCode("backup_verification_failed");
      return;
    }

    setSubmitting(true);
    try {
      const code = await onComplete(normalized);
      if (code !== null) {
        setErrorCode(code);
        return;
      }
      setAnswers(["", "", ""]);
      setErrorCode(null);
    } finally {
      setSubmitting(false);
    }
  }

  const mismatch =
    errorCode === "backup_verification_failed" || errorCode === "backup_input_invalid";
  return (
    <OnboardingCard
      step="backup"
      path="create"
      title={copy.verifyTitle}
      lead={<p>{copy.verifyDetail}</p>}
      onSubmit={(event) => void verify(event)}
      back={{ label: copy.returnToWords, disabled: submitting, onBack }}
      feedbackLines={0}
      actions={
        <HubButton
          type="submit"
          variant="primary"
          size="lg"
          busy={submitting}
          disabled={answers.some((answer) => answer.trim().length === 0)}
        >
          {copy.continue}
        </HubButton>
      }
    >
      <div data-scope="onboarding" data-part="verify-grid"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-verify-grid"
      >
        {positions.map((position, index) => (
          <HubField key={position} label={copy.wordPosition(position + 1)} messageLines={0}>
            <HubSecretField
              revealLabel={copy.showWord}
              size="lg"
              placeholder={copy.wordCheckPlaceholder}
              value={answers[index]}
              onChange={(event) => {
                const value = event.target.value;
                setAnswers((current) => {
                  const next: Answers = [current[0], current[1], current[2]];
                  next[index] = value;
                  return next;
                });
                setErrorCode(null);
              }}
              disabled={submitting}
              autoComplete="off"
              autoCapitalize="none"
              spellCheck={false}
              autoFocus={index === 0}
              aria-describedby={messageId}
              aria-invalid={mismatch ? true : undefined}
            />
          </HubField>
        ))}
      </div>
      <div
        data-scope="onboarding"
        data-part="check-message"
        data-invalid={errorCode !== null ? "" : undefined}
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-check-message"
      >
        {errorCode !== null ? (
          <p
            id={messageId}
            data-scope="onboarding"
            data-part="error"
            data-type="caption"
            role="alert"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-error"
          >
            {copy.error(errorCode)}
          </p>
        ) : (
          <p id={messageId} data-scope="onboarding" data-part="help" data-type="caption"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-help"
          >
            {copy.wordCheckHelp}
          </p>
        )}
      </div>
    </OnboardingCard>
  );
}
