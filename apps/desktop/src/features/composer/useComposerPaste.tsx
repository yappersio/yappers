// A paste into the composer's input (test round 1, X4 and the long text as a file). A picture or a file
// on the clipboard goes to the tray (`addFiles`); a text that takes the draft over 2,000 characters
// asks first, in the shared confirmation: "Send as message.txt" stages the whole draft as that file
// (and clears the field once the tray has it), "Keep as text" pastes the text as the field would have,
// and where the text is over the limit the file is the only way ("Don't paste" leaves the draft as it
// was). Every other paste is the field's own. Nothing typed is lost: the draft is cleared only after
// the tray took the file, and the pasted text is written into the draft, never dropped, when the
// reader keeps it.

import { useCallback, useEffect, useMemo, useRef, type ClipboardEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { characterLength } from "../../shared/format/textLimits";
import { counterView, type ComposerCounter } from "../../shared/ui/composite/sendMorphModel";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import { browserFileSource, textFileSource, type AddOutcome, type PastedSource } from "./composerFiles";
import { LONG_TEXT_FILE_NAME, insertText, routePaste } from "./pasteModel";

/** How much of a long text the prompt shows. */
const PREVIEW_CHARS = 400;

/** The first `PREVIEW_CHARS` characters of `text`, never half of a surrogate pair, with an ellipsis where cut. */
export function longTextPreview(text: string): string {
  if (text.length <= PREVIEW_CHARS) return text;
  let cut = text.slice(0, PREVIEW_CHARS);
  const last = cut.charCodeAt(cut.length - 1);
  if (last >= 0xd800 && last <= 0xdbff) cut = cut.slice(0, -1);
  return `${cut}\u2026`;
}

export interface ComposerPasteOptions {
  contextKey?: string;
  /** The draft now. */
  value: string;
  setValue(next: string): void;
  /** Writes a text into the draft with the caret after it (`useDraftEditor`). */
  edit(next: string, caret: number): void;
  /** The draft's limit and how it counts (`HubComposer`'s own), to tell whether a text may stay text. */
  maxLength: number | undefined;
  counter: ComposerCounter | undefined;
  /** The limit as a phrase ("4,000 characters"), for the prompt that says a text is over it. */
  limitLabel: string;
  /** Whether a long text may go as a file (not while an edit is open). */
  longText: boolean;
  /** Plain files have no reference spans. A Space must redact private names itself. */
  fileText?(next: string, includeDraft: boolean): Promise<string | null>;
  /** Puts files into the tray; says itself how that went to the reader. */
  addFiles(files: PastedSource[]): Promise<AddOutcome>;
}

export function useComposerPaste(
  options: ComposerPasteOptions,
): (event: ClipboardEvent<HTMLTextAreaElement>) => void {
  const { localeTag, messages } = useI18n();
  const text = messages.composer;
  const confirm = useConfirm();
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const latest = useRef(options);
  latest.current = options;
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const offerFile = useCallback(
    async (pasted: string, next: string, start: number, end: number) => {
      const { maxLength, counter, limitLabel, value, fileText, contextKey } = latest.current;
      const isCurrent = () => mounted.current && contextKey === latest.current.contextKey;
      const fits = !counterView(next, maxLength, counter).over;
      const characters = numbers.format(characterLength(next));
      const answer = await confirm({
        title: text.longTextTitle,
        description: fits
          ? text.longTextDescription(characters)
          : text.longTextDescriptionOverLimit(characters, limitLabel),
        details: (
          <figure data-scope="composer" data-part="long-text-preview"
            className="hub-has-scope hub-scope-composer hub-has-part hub-part-long-text-preview"
          >
            <figcaption data-type="meta">{text.longTextPreviewLabel}</figcaption>
            <pre dir="auto" data-selectable="">
              {longTextPreview(pasted)}
            </pre>
          </figure>
        ),
        confirmLabel: text.sendAsFile,
        cancelLabel: fits ? text.keepAsText : text.dontPaste,
        // The composer went away (a channel switch) while the prompt was open: nothing to do.
        target: { key: "composer-long-text", isCurrent },
      });
      if (!isCurrent()) return;
      const now = latest.current.value;
      if (answer.status === "confirmed") {
        // A refused submission can return ahead of the original field and
        // typing can follow it. If we cannot identify it, stage only the paste.
        const originalAt = (field: string) => {
          const at = field.indexOf(value);
          return at === 0 || field[at - 1] === "\n" ? at : -1;
        };
        const hasOriginal = (field: string) => {
          const at = originalAt(field);
          return value !== "" && at >= 0 && at === field.lastIndexOf(value);
        };
        let includeDraft = hasOriginal(now);
        let whole: string | null = includeDraft ? next : pasted;
        if (fileText) {
          whole = await fileText(whole, includeDraft);
          if (whole !== null && isCurrent() && includeDraft && !hasOriginal(latest.current.value)) {
            includeDraft = false;
            whole = await fileText(pasted, false);
          }
        }
        if (whole === null || !isCurrent()) return;
        const outcome = await latest.current.addFiles([textFileSource(whole, LONG_TEXT_FILE_NAME)]);
        if (outcome.kind === "added" && isCurrent() && includeDraft) {
          const current = latest.current.value;
          const at = current.endsWith(`\n${value}`) ? current.length - value.length : originalAt(current);
          if (at >= 0) latest.current.setValue(current.slice(0, at) + current.slice(at + value.length));
        }
      } else if (answer.status === "cancelled" && fits) {
        const offset = value.length && now.endsWith(value) ? now.length - value.length : 0;
        const kept = insertText(now, pasted, start + offset, end + offset);
        latest.current.edit(kept.value, kept.caret);
      }
    },
    [confirm, numbers, text],
  );

  return useCallback(
    (event: ClipboardEvent<HTMLTextAreaElement>) => {
      const data = event.clipboardData;
      const input = event.currentTarget;
      const { value, longText, addFiles } = latest.current;
      const route = routePaste(
        {
          files: Array.from(data.files),
          text: data.getData("text/plain"),
          value,
          selectionStart: input.selectionStart ?? value.length,
          selectionEnd: input.selectionEnd ?? value.length,
        },
        longText,
      );
      if (route.kind === "text") return;
      event.preventDefault();
      if (route.kind === "files") {
        void addFiles(route.files.map(browserFileSource));
        return;
      }
      const start = input.selectionStart ?? value.length;
      void offerFile(route.text, route.next, start, input.selectionEnd ?? value.length);
    },
    [offerFile],
  );
}
