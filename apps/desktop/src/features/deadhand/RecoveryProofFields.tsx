// The recovery check of a turn-on (test round 1, T44): before any trigger can wipe this device, the
// person shows the account outlives the wipe -- by typing three words of the recovery phrase, at
// positions Hub picked (a phrase read off a screen or a photo would be no proof), or, where another
// device of the account is set up, by saying so and letting Hub check. A device that holds no
// recovery words offers only the second way. The words are secrets: they are typed into secret
// fields, never shown in the dialog's words, and cleared with the dialog.

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import type { ProofMode } from "./deadhandForm";

export interface RecoveryProofFieldsProps {
  mode: ProofMode;
  /** This device holds the recovery words, so the words proof is on offer. */
  wordsAvailable: boolean;
  positions: readonly [number, number, number];
  words: readonly [string, string, string];
  disabled: boolean;
  onWordChange(index: number, value: string): void;
  onModeChange(mode: ProofMode): void;
}

export function RecoveryProofFields({
  mode,
  wordsAvailable,
  positions,
  words,
  disabled,
  onWordChange,
  onModeChange,
}: RecoveryProofFieldsProps) {
  const { messages } = useI18n();
  const text = messages.deadhand.dialog;
  const showWords = mode === "words" && wordsAvailable;
  return (
    <fieldset data-scope="deadhand" data-part="proof" disabled={disabled}
      className="hub-has-scope hub-scope-deadhand hub-has-part hub-part-proof"
    >
      <legend data-scope="deadhand" data-part="proof-title" data-type="body"
        className="hub-has-scope hub-scope-deadhand hub-has-part hub-part-proof-title"
      >
        {text.proofTitle}
      </legend>
      {showWords ? (
        <>
          <p data-scope="deadhand" data-part="proof-lead" data-type="caption"
            className="hub-has-scope hub-scope-deadhand hub-has-part hub-part-proof-lead"
          >
            {text.proofWordsLead}
          </p>
          <div data-scope="deadhand" data-part="proof-words"
            className="hub-has-scope hub-scope-deadhand hub-has-part hub-part-proof-words"
          >
            {positions.map((position, index) => (
              <HubField key={position} label={text.proofWord(position + 1)} messageLines={0}>
                <HubSecretField
                  revealLabel={text.showWord}
                  value={words[index] ?? ""}
                  onChange={(event) => onWordChange(index, event.target.value)}
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  disabled={disabled}
                />
              </HubField>
            ))}
          </div>
          <HubButton
            type="button"
            variant="link"
            size="sm"
            disabled={disabled}
            onClick={() => onModeChange("device")}
          >
            {text.proofUseDevice}
          </HubButton>
        </>
      ) : (
        <>
          <p data-scope="deadhand" data-part="proof-lead" data-type="caption"
            className="hub-has-scope hub-scope-deadhand hub-has-part hub-part-proof-lead"
          >
            {wordsAvailable ? text.proofDeviceLead : text.proofNoWordsLead}
          </p>
          {wordsAvailable && (
            <HubButton
              type="button"
              variant="link"
              size="sm"
              disabled={disabled}
              onClick={() => onModeChange("words")}
            >
              {text.proofUseWords}
            </HubButton>
          )}
        </>
      )}
    </fieldset>
  );
}
