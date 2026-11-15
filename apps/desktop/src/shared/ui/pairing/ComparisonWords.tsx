import type { ReactNode } from "react";

import { AccountIdentity } from "../identity/AccountIdentity";
import { HubButton } from "../primitive/HubButton";
import "./comparisonWords.css";

/**
 * T49: the four comparison words both screens show. The words are never translated, typed,
 * copied or parsed; a person compares them and presses one of the two answers. The chips stay
 * after the local answer and only the step line changes.
 */
export function ComparisonWords({
  words,
  accountLabel,
  accountId,
  displayName,
  noName,
  step,
  confirmed,
  primary,
  secondary,
  tip,
  onAnswer,
}: {
  words: [string, string, string, string];
  accountLabel: string;
  accountId: string;
  displayName: string | null;
  noName: string;
  step: string;
  confirmed: boolean;
  primary: string;
  secondary: string;
  tip?: ReactNode;
  onAnswer(matches: boolean): void;
}) {
  return (
    <div
      data-scope="pairing"
      data-part="comparison"
      data-state={confirmed ? "confirmed" : "waiting"}
      className="hub-has-scope hub-scope-pairing hub-has-part hub-part-comparison"
    >
      <ol
        data-scope="pairing"
        data-part="comparison-words"
        lang="en"
        aria-label={step}
        className="hub-has-scope hub-scope-pairing hub-has-part hub-part-comparison-words"
      >
        {words.map((word, index) => (
          <li
            key={`${index}-${word}`}
            data-scope="pairing"
            data-part="comparison-word"
            className="hub-has-scope hub-scope-pairing hub-has-part hub-part-comparison-word"
          >
            <span data-type="caption" aria-hidden="true">{index + 1}</span>
            <span data-type="panel-title">{word}</span>
          </li>
        ))}
      </ol>
      <p
        data-scope="pairing"
        data-part="comparison-step"
        data-type="caption"
        className="hub-has-scope hub-scope-pairing hub-has-part hub-part-comparison-step"
      >
        {step}
      </p>
      <div
        data-scope="pairing"
        data-part="comparison-account"
        className="hub-has-scope hub-scope-pairing hub-has-part hub-part-comparison-account"
      >
        <span data-type="caption">{accountLabel}</span>
        {displayName !== null && <span data-type="body">{displayName}</span>}
        {displayName === null && <span data-type="caption">{noName}</span>}
        <AccountIdentity accountId={accountId} claimedName={displayName} />
      </div>
      {tip}
      <div
        data-scope="pairing"
        data-part="comparison-actions"
        className="hub-has-scope hub-scope-pairing hub-has-part hub-part-comparison-actions"
      >
        <HubButton
          type="button"
          variant="secondary"
          size="compact"
          disabled={confirmed}
          onClick={() => onAnswer(false)}
        >
          {secondary}
        </HubButton>
        <HubButton
          type="button"
          variant="primary"
          size="compact"
          disabled={confirmed}
          onClick={() => onAnswer(true)}
        >
          {primary}
        </HubButton>
      </div>
    </div>
  );
}
