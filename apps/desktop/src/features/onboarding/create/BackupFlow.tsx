import { useMemo, useState } from "react";
import { ArrowLeft, ShieldCheck } from "lucide-react";

import { useI18n } from "../../../i18n/I18nProvider";

interface BackupFlowProps {
  words: string;
  verificationPositions: readonly [number, number, number];
  onComplete(verificationWords: [string, string, string]): Promise<string | null>;
}

export function BackupFlow({
  words,
  verificationPositions,
  onComplete,
}: BackupFlowProps) {
  const { messages } = useI18n();
  const phrase = useMemo(() => words.trim().split(/\s+/), [words]);
  const positions = verificationPositions;
  const [verifying, setVerifying] = useState(false);
  const [answers, setAnswers] = useState<[string, string, string]>([
    "",
    "",
    "",
  ]);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  async function verify(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const normalized: [string, string, string] = [
      answers[0].trim().toLowerCase(),
      answers[1].trim().toLowerCase(),
      answers[2].trim().toLowerCase(),
    ];
    if (normalized.some((answer) => answer.length === 0)) {
      setErrorCode("backup_input_invalid");
      return;
    }
    if (
      !positions.every(
        (position, index) =>
          normalized[index] === phrase[position]?.toLowerCase(),
      )
    ) {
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

  if (verifying) {
    return (
      <form className="backup-flow" onSubmit={verify}>
        <button
          className="back-button"
          type="button"
          onClick={() => {
            setAnswers(["", "", ""]);
            setErrorCode(null);
            setVerifying(false);
          }}
          aria-label={messages.onboarding.returnToWords}
          title={messages.onboarding.returnToWords}
        >
          <ArrowLeft aria-hidden="true" size={18} />
        </button>
        <ShieldCheck aria-hidden="true" size={30} />
        <h1>{messages.onboarding.verifyBackup}</h1>
        <div className="verify-grid">
          {positions.map((position, index) => (
            <label className="field" key={position}>
              <span>{messages.onboarding.wordPosition(position + 1)}</span>
              <input
                value={answers[index]}
                onChange={(event) => {
                  setAnswers((current) => {
                    const next: [string, string, string] = [
                      current[0],
                      current[1],
                      current[2],
                    ];
                    next[index] = event.target.value;
                    return next;
                  });
                  setErrorCode(null);
                }}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                required
              />
            </label>
          ))}
        </div>
        {errorCode !== null && (
          <p className="form-error">{messages.onboarding.error(errorCode)}</p>
        )}
        <button
          className="primary-button"
          type="submit"
          disabled={
            submitting || answers.some((answer) => answer.trim().length === 0)
          }
        >
          {submitting
            ? messages.onboarding.verifying
            : messages.onboarding.verifyAndContinue}
        </button>
      </form>
    );
  }

  return (
    <div className="backup-flow">
      <ShieldCheck aria-hidden="true" size={30} />
      <h1>{messages.onboarding.backupSeedWords}</h1>
      <p className="security-note">{messages.onboarding.backupSecurityNote}</p>
      <ol className="seed-grid" aria-label={messages.onboarding.seedWords}>
        {phrase.map((word, index) => (
          <li key={index}>
            <span>{index + 1}</span>
            <strong>{word}</strong>
          </li>
        ))}
      </ol>
      <button className="primary-button" type="button" onClick={() => setVerifying(true)}>
        {messages.onboarding.backedUp}
      </button>
    </div>
  );
}
