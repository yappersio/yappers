import { useRef, type ClipboardEvent, type KeyboardEvent } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { MAX_SEED_INPUT_BYTES, splitSeedWords } from "./seedInput";

const SUPPORTED_SHORT_COUNT = 12;
const SUPPORTED_LONG_COUNT = 24;

export function SeedComposer({
  words,
  visible,
  disabled,
  invalidWordIndexes,
  onWordsChange,
  onPhrasePaste,
}: {
  words: readonly string[];
  visible: boolean;
  disabled: boolean;
  invalidWordIndexes: readonly number[];
  onWordsChange(words: string[]): void;
  onPhrasePaste(value: string): void;
}) {
  const { messages } = useI18n();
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
    next[index] = boundedValue.trim().toLocaleLowerCase("en");
    onWordsChange(next);
  }

  function paste(event: ClipboardEvent<HTMLInputElement>) {
    const value = event.clipboardData.getData("text");
    if (
      value.length <= MAX_SEED_INPUT_BYTES &&
      splitSeedWords(value).length <= 1
    ) {
      return;
    }
    event.preventDefault();
    onPhrasePaste(value);
    window.requestAnimationFrame(() => inputs.current[0]?.focus());
  }

  function navigate(
    event: KeyboardEvent<HTMLInputElement>,
    index: number,
  ) {
    const input = event.currentTarget;
    if (
      event.key === "ArrowLeft" &&
      input.selectionStart === 0 &&
      index > 0
    ) {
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
    <fieldset
      className="seed-composer"
      aria-describedby="seed-import-hint seed-import-paste-hint"
    >
      <legend>{messages.onboarding.seedWords}</legend>
      <p id="seed-import-paste-hint" className="field-hint">
        {messages.onboarding.seedPasteHint}
      </p>
      <ol>
        {words.map((word, index) => (
          <li key={index} data-invalid={invalid.has(index) || undefined}>
            <label>
              <span aria-hidden="true">{index + 1}</span>
              <span className="hub-visually-hidden">
                {messages.onboarding.seedWordLabel(index + 1)}
              </span>
              <input
                ref={(element) => {
                  inputs.current[index] = element;
                }}
                type={visible ? "text" : "password"}
                value={word}
                onChange={(event) => updateWord(index, event.target.value)}
                onPaste={paste}
                onKeyDown={(event) => navigate(event, index)}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                data-1p-ignore="true"
                disabled={disabled}
                aria-invalid={invalid.has(index)}
                aria-label={messages.onboarding.seedWordLabel(index + 1)}
                autoFocus={index === 0}
              />
            </label>
          </li>
        ))}
      </ol>
    </fieldset>
  );
}

export function emptySeedComposer(wordCount = SUPPORTED_SHORT_COUNT): string[] {
  const boundedCount =
    wordCount > SUPPORTED_SHORT_COUNT
      ? SUPPORTED_LONG_COUNT
      : SUPPORTED_SHORT_COUNT;
  return Array.from({ length: boundedCount }, () => "");
}

export function seedComposerWordCount(wordCount: number): number {
  return wordCount > SUPPORTED_SHORT_COUNT
    ? SUPPORTED_LONG_COUNT
    : SUPPORTED_SHORT_COUNT;
}
