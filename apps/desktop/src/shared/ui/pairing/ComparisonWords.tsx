import type { ReactNode } from "react";

import { AccountIdentity } from "../identity/AccountIdentity";
import { HubButton } from "../primitive/HubButton";

/**
 * T49: the four comparison words both screens show. The words are never translated, typed,
 * copied or parsed; a person compares them and presses one of the two answers.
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
    <div data-scope="pairing" data-part="comparison" data-state={confirmed ? "confirmed" : "waiting"}>
      <p data-scope="pairing" data-part="comparison-step" data-type="caption">
        {step}
      </p>
      <ol
        data-scope="pairing"
        data-part="comparison-words"
        lang="en"
        aria-label={step}
      >
        {words.map((word, index) => (
          <li key={`${index}-${word}`} data-scope="pairing" data-part="comparison-word">
            <span data-type="caption" aria-hidden="true">{index + 1}</span>
            <span data-type="panel-title">{word}</span>
          </li>
        ))}
      </ol>
      <div data-scope="pairing" data-part="comparison-account">
        <span data-type="caption">{accountLabel}</span>
        {displayName !== null && <span data-type="body">{displayName}</span>}
        {displayName === null && <span data-type="caption">{noName}</span>}
        <AccountIdentity accountId={accountId} claimedName={displayName} />
      </div>
      {tip}
      <div data-scope="pairing" data-part="comparison-actions">
        <HubButton type="button" variant="secondary" disabled={confirmed} onClick={() => onAnswer(false)}>
          {secondary}
        </HubButton>
        <HubButton
          type="button"
          variant="primary"
          disabled={confirmed}
          onClick={() => onAnswer(true)}
        >
          {primary}
        </HubButton>
      </div>
    </div>
  );
}
