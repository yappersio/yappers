import { useI18n } from "../../i18n/I18nProvider";
import { recoveryClipboard } from "./recoveryClipboard";
import { useRecoveryWordsCapture } from "./recoveryWordsCapture";

const HIDDEN_WORD = "\u2022".repeat(6);

/** Shared numbered, selectable words for onboarding and an admin reveal. */
export function RecoveryWordsGrid({ words: phrase, hidden = false }: { words: readonly string[]; hidden?: boolean }) {
  const copy = useI18n().messages.onboarding;
  // The words stay out of screenshots and screen capture while the grid is on screen.
  useRecoveryWordsCapture();
  return (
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
              {index + 1}.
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
  );
}
