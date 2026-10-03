// A fenced code block in a message: monospace, never wrapped (a long line scrolls), coloured by
// the attachment viewer's grammar when the fence names a language it knows, with a Copy button.
// The code shows at once as plain text; the grammar loads on the side and swaps the coloured runs
// in place (same text, same boxes, so nothing moves). Runs are kept for a while, so a row that
// scrolls out of the list and back is coloured from its first paint.

import { Check, Copy } from "lucide-react";
import { Fragment, useEffect, useMemo, useState } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../../../i18n/I18nProvider";
import { toast } from "../../overlay/toast";
import { HubIconButton } from "../../primitive/HubButton";
import { announceMessage } from "../../primitive/liveAnnouncer";
import { highlightRuns, type CodeRun } from "../../viewer/codeHighlight";

import { codeLanguageOf } from "./codeLanguage";
import { createCodeCopier } from "./codeCopy";

/** Coloured blocks kept, least recently used out first. */
const KEPT_BLOCKS = 64;

const kept = new Map<string, readonly CodeRun[]>();

function keptRuns(key: string): readonly CodeRun[] | null {
  const held = kept.get(key);
  if (held === undefined) return null;
  kept.delete(key);
  kept.set(key, held);
  return held;
}

function keepRuns(key: string, runs: readonly CodeRun[]): void {
  kept.set(key, runs);
  if (kept.size > KEPT_BLOCKS) kept.delete(kept.keys().next().value!);
}

export function MarkupCodeBlock({ code, language }: { code: string; language: string | null }) {
  const { messages } = useI18n();
  const text = messages.messageBody.markup;
  const grammar = useMemo(() => codeLanguageOf(language), [language]);
  const key = `${grammar ?? ""}\u0000${code}`;
  const [coloured, setColoured] = useState<{ key: string; runs: readonly CodeRun[] } | null>(null);
  const copier = useMemo(
    () =>
      createCodeCopier({
        // A missing clipboard throws here, which the copier reads as a refusal.
        write: (written) => navigator.clipboard.writeText(written),
        copied: () => announceMessage(text.codeCopied),
        failed: () => toast.show({ tone: "danger", title: text.codeCopyFailed }),
        wait: (callback, ms) => {
          const timer = window.setTimeout(callback, ms);
          return () => window.clearTimeout(timer);
        },
      }),
    [text],
  );
  useEffect(() => copier.attach(), [copier]);
  const copied = useStore(copier.store, (state) => state.copied);

  useEffect(() => {
    if (grammar === null || keptRuns(key) !== null) return undefined;
    let current = true;
    highlightRuns(code, grammar).then(
      (runs) => {
        if (!current) return;
        keepRuns(key, runs);
        setColoured({ key, runs });
      },
      // A grammar that cannot load leaves the plain code.
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [code, grammar, key]);

  const runs = grammar === null ? null : coloured?.key === key ? coloured.runs : keptRuns(key);

  return (
    <div
      data-scope="message-markup"
      data-part="code-block"
      data-coloured={runs === null ? undefined : ""}
      className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-code-block"
    >
      <div data-scope="message-markup" data-part="code-bar"
        className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-code-bar"
      >
        {language !== null && (
          <span data-scope="message-markup" data-part="code-language" data-type="micro" dir="ltr"
            className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-code-language"
          >
            {language.toLowerCase()}
          </span>
        )}
        <HubIconButton
          label={copied ? text.codeCopied : text.copyCode}
          size="sm"
          icon={copied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
          onClick={() => copier.copy(code)}
        />
      </div>
      <pre
        role="region"
        tabIndex={0}
        aria-label={text.codeLabel(language)}
        dir="ltr"
        data-selectable=""
        data-scope="message-markup"
        data-part="code-body"
        className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-code-body"
      >
        <code>
          {runs === null
            ? code
            : runs.map((run, index) =>
                run.role === null ? (
                  <Fragment key={index}>{run.text}</Fragment>
                ) : (
                  <span key={index} data-role={run.role}>
                    {run.text}
                  </span>
                ),
              )}
        </code>
      </pre>
    </div>
  );
}
