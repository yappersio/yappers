// Copy and Save for the recovery words (test round 1, J), the pattern of Element's security key
// with guards: Copy puts the phrase on the clipboard and takes it off again after 60 seconds if it
// still holds it (`recoveryClipboard.ts`), and Save writes a .txt through the native save dialog,
// where the person picks the place -- never a silent write to Downloads (`recoveryWordsSave.ts`).
//
// A screen owns the state (`useRecoveryWordsActions`) and places the two buttons and the status
// where its layout wants them: the onboarding card puts the buttons in its action row and the
// status in its reserved feedback area. The status is where a note warns that a clipboard history
// tool may keep a copy. The words themselves are never put in an attribute, a label or a message;
// a failed copy says so and leaves the words to be selected and copied by hand.

import { Copy, Save } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useSingleFlight } from "../../shared/hooks/singleFlight";
import { HubButton, type HubButtonState } from "../../shared/ui/primitive/HubButton";
import { toast } from "../../shared/ui/overlay/toast";
import { recoveryClipboard } from "./recoveryClipboard";
import { runSaveWords, saveWordsStatus, type WordsStatus } from "./recoveryWordsSave";

/** How long the button shows "Copied" before it is Copy again. */
const DONE_HOLD_MS = 1200;

/** The phrase as Copy and Save take it: single blanks between the words. */
function phraseOf(words: string): string {
  return words.trim().split(/\s+/u).join(" ");
}

export interface RecoveryWordsActions {
  copyState: HubButtonState;
  saveState: HubButtonState;
  /** The last result worth saying, until the next press. */
  status: WordsStatus | null;
  copy(): void;
  save(): void;
}

/** The state of Copy and Save for `words` (a phrase, separated by blanks). */
export function useRecoveryWordsActions(words: string): RecoveryWordsActions {
  const { messages } = useI18n();
  const text = messages.recovery;
  const [copyState, setCopyState] = useState<HubButtonState>("idle");
  const [saveState, setSaveState] = useState<HubButtonState>("idle");
  const [status, setStatus] = useState<WordsStatus | null>(null);
  const holding = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (holding.current !== null) clearTimeout(holding.current);
    },
    [],
  );

  // A second press while one runs (a double click) does nothing.
  const copy = useSingleFlight(
    useCallback(async () => {
      if (holding.current !== null) clearTimeout(holding.current);
      setStatus(null);
      setCopyState("busy");
      const outcome = await recoveryClipboard.copy(phraseOf(words));
      if (outcome === "copied") {
        setCopyState("done");
        // A success is a toast (#23); the toast is announced, so no separate announcement.
        toast.show({ tone: "positive", title: text.wordsCopied, description: text.wordsCopiedNote, dedupeKey: "recovery-words", owner: "recovery" });
      } else {
        setCopyState("failed");
        setStatus({ tone: "error", text: text.wordsCopyFailed });
      }
      holding.current = setTimeout(() => setCopyState("idle"), DONE_HOLD_MS);
    }, [text, words]),
  );

  const save = useSingleFlight(
    useCallback(async () => {
      setStatus(null);
      setSaveState("busy");
      try {
        const next = saveWordsStatus(await runSaveWords(phraseOf(words), text.wordsFileHeader, messages.common.fileFilters.text), text);
        if (next?.tone === "success") toast.show({ tone: "positive", title: next.text, dedupeKey: "recovery-words", owner: "recovery" });
        else setStatus(next);
      } finally {
        setSaveState("idle");
      }
    }, [text, words]),
  );

  return {
    copyState,
    saveState,
    status,
    copy: () => void copy(),
    save: () => void save(),
  };
}

/** Copy and Save, as two sibling buttons for the caller's own row of actions. */
export function RecoveryWordsButtons({ actions }: { actions: RecoveryWordsActions }) {
  const text = useI18n().messages.recovery;
  return (
    <>
      <HubButton
        type="button"
        icon={<Copy aria-hidden="true" size={16} />}
        state={actions.copyState}
        doneLabel={text.wordsCopied}
        aria-label={text.wordsCopyLabel}
        onClick={actions.copy}
      >
        {text.wordsCopy}
      </HubButton>
      <HubButton
        type="button"
        icon={<Save aria-hidden="true" size={16} />}
        state={actions.saveState}
        aria-label={text.wordsSaveLabel}
        onClick={actions.save}
      >
        {text.wordsSave}
      </HubButton>
    </>
  );
}

/**
 * The status line: what Copy or Save came to. A success is a polite status; an error is an alert,
 * added when it appears so it is read once.
 */
export function RecoveryWordsStatus({ actions }: { actions: RecoveryWordsActions }) {
  const { status } = actions;
  return (
    <div data-scope="recovery-words" data-part="status" data-tone={status?.tone}
      className="hub-has-scope hub-scope-recovery-words hub-has-part hub-part-status"
    >
      <p role="status" data-type="caption">
        {status?.tone === "success" ? status.text : null}
      </p>
      {status?.tone === "error" && (
        <p role="alert" data-type="caption">
          {status.text}
        </p>
      )}
    </div>
  );
}
