// The seed composer (design-system 10.13.4): 12 or 24 numbered secret
// fields in a grid, each number inside its own field. Each field is
// `type="password"` until the composer's
// one Show words toggle reveals them all (the fields' own reveal buttons are
// not used here), copy and cut are refused, a pasted phrase splits across
// the fields, and Arrow, Space, Enter and Backspace move between them. A
// field the owner names (a word that cannot be a BIP39 word, once typed) is
// marked with `aria-invalid`. The 12/24 choice sets the number of fields for
// typing from paper (G8-01); it keeps the typed words, and 12 is off while
// words 13-24 hold any.

import { useRef, type ClipboardEvent, type KeyboardEvent } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubSecretField } from "../../../shared/ui/primitive/HubSecretField";
import { HubSegmented } from "../../../shared/ui/primitive/HubSegmented";
import { foldSeedWord, MAX_SEED_INPUT_BYTES, resizeSeedWords, SEED_WORD_COUNTS, splitSeedWords } from "./seedInput";

const SUPPORTED_SHORT_COUNT = 12;
const SUPPORTED_LONG_COUNT = 24;

export function SeedComposer({
  words,
  visible,
  invalidWordIndexes,
  describedBy,
  onWordsChange,
  onWordLeave,
  onPhrasePaste,
  onLengthChange,
}: {
  words: readonly string[];
  visible: boolean;
  invalidWordIndexes: readonly number[];
  /** The ids of the word count hint and the feedback area. */
  describedBy: string;
  /** The person typed in field `index`. */
  onWordsChange(words: string[], index: number): void;
  /** Field `index` lost focus: its word is complete. */
  onWordLeave(index: number): void;
  onPhrasePaste(value: string): void;
  /** The person picked 12 or 24 fields. */
  onLengthChange(count: number): void;
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const inputs = useRef<Array<HTMLInputElement | null>>([]);
  const invalid = new Set(invalidWordIndexes);

  function updateWord(index: number, rawValue: string) {
    const boundedValue = rawValue.slice(0, MAX_SEED_INPUT_BYTES + 1);
    const pastedWords = splitSeedWords(boundedValue);
    if (pastedWords.length > 1) {
      onPhrasePaste(boundedValue);
      window.requestAnimationFrame(() => inputs.current[0]?.focus());
      return;
    }
    const next = [...words];
    next[index] = foldSeedWord(boundedValue.trim());
    onWordsChange(next, index);
  }

  function paste(event: ClipboardEvent<HTMLInputElement>) {
    const value = event.clipboardData.getData("text");
    if (value.length <= MAX_SEED_INPUT_BYTES && splitSeedWords(value).length <= 1) {
      return;
    }
    event.preventDefault();
    onPhrasePaste(value);
    window.requestAnimationFrame(() => inputs.current[0]?.focus());
  }

  function navigate(event: KeyboardEvent<HTMLInputElement>, index: number) {
    const input = event.currentTarget;
    if (event.key === "ArrowLeft" && input.selectionStart === 0 && index > 0) {
      event.preventDefault();
      inputs.current[index - 1]?.focus();
    } else if (
      event.key === "ArrowRight" &&
      input.selectionStart === input.value.length &&
      index < words.length - 1
    ) {
      event.preventDefault();
      inputs.current[index + 1]?.focus();
    } else if (event.key === "Backspace" && input.value === "" && index > 0) {
      event.preventDefault();
      inputs.current[index - 1]?.focus();
    } else if (
      (event.key === " " || event.key === "Enter") &&
      input.value.trim().length > 0 &&
      index < words.length - 1
    ) {
      event.preventDefault();
      inputs.current[index + 1]?.focus();
    }
  }

  return (
    <fieldset data-scope="seed-composer" data-part="root" aria-describedby={describedBy}
      className="hub-has-scope hub-scope-seed-composer hub-has-part hub-part-root"
    >
      <legend data-scope="seed-composer" data-part="legend" data-type="section-label"
        className="hub-has-scope hub-scope-seed-composer hub-has-part hub-part-legend"
      >
        {copy.seedWords}
      </legend>
      <p data-scope="seed-composer" data-part="hint" data-type="caption"
        className="hub-has-scope hub-scope-seed-composer hub-has-part hub-part-hint"
      >
        {copy.seedPasteHint}
      </p>
      <HubSegmented
        className="hub-has-scope hub-scope-seed-composer hub-has-part hub-part-length"
        label={copy.seedLengthLabel}
        value={String(words.length)}
        onValueChange={(value) => onLengthChange(Number(value))}
        options={SEED_WORD_COUNTS.map((count) => ({
          value: String(count),
          label: copy.seedLengthOption(count),
          disabled: count !== words.length && resizeSeedWords(words, count) === null,
        }))}
      />
      <ol data-scope="seed-composer" data-part="grid" data-count={words.length}
        className="hub-has-scope hub-scope-seed-composer hub-has-part hub-part-grid"
      >
        {words.map((word, index) => (
          <li
            key={index}
            data-scope="seed-composer"
            data-part="cell"
            data-invalid={invalid.has(index) ? "" : undefined}
            className="hub-has-scope hub-scope-seed-composer hub-has-part hub-part-cell"
          >
            <HubSecretField
              ref={(element) => {
                inputs.current[index] = element;
              }}
              leading={
                <span
                  data-scope="seed-composer"
                  data-part="index"
                  data-type="micro"
                  aria-hidden="true"
                  className="hub-has-scope hub-scope-seed-composer hub-has-part hub-part-index"
                >
                  {index + 1}.
                </span>
              }
              revealed={visible}
              revealLabel={copy.showSeedWords}
              size="lg"
              value={word}
              onChange={(event) => updateWord(index, event.target.value)}
              onPaste={paste}
              onKeyDown={(event) => navigate(event, index)}
              onBlur={() => onWordLeave(index)}
              autoComplete="off"
              autoCapitalize="none"
              spellCheck={false}
              data-1p-ignore="true"
              aria-invalid={invalid.has(index) ? true : undefined}
              aria-label={copy.seedWordLabel(index + 1)}
              autoFocus={index === 0}
            />
          </li>
        ))}
      </ol>
    </fieldset>
  );
}

export function emptySeedComposer(wordCount = SUPPORTED_SHORT_COUNT): string[] {
  return Array.from({ length: seedComposerWordCount(wordCount) }, () => "");
}

export function seedComposerWordCount(wordCount: number): number {
  return wordCount > SUPPORTED_SHORT_COUNT ? SUPPORTED_LONG_COUNT : SUPPORTED_SHORT_COUNT;
}
