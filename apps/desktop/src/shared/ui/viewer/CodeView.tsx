// The code view: monospace lines with a number gutter, coloured by role
// (`styles/features/attachment-viewer.css` takes the colours from the look's
// palette tokens). The source shows at once as plain lines; the grammar loads
// on the side and, when it is ready, swaps the coloured runs in place a
// couple of chunks per turn of the event loop (same text, same boxes, so
// nothing moves, and a large file never commits tens of thousands of spans at
// once). Lines are laid out in chunks that the browser skips while they are
// off screen (`content-visibility`), and a line is never an element of its
// own: a chunk is one `pre` of text with a coloured span per run, next to a
// gutter `pre` of its numbers, so the whole text stays selectable and
// copyable.

import { Fragment, memo, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";

import type { CodeLanguage } from "../../files/fileKind";
import { chunkRuns, highlightRuns, type ChunkedCode, type CodeChunk } from "./codeHighlight";
import { CODE_HIGHLIGHT_MAX_BYTES } from "./previewContent";
import { useFocusWhenIdle } from "./useFocusWhenIdle";

export interface CodeViewProps {
  text: string;
  /** The grammar to colour by; null shows plain lines. */
  language: CodeLanguage | null;
  label: string;
}

/** Chunks that turn coloured per step of the swap. */
const CHUNKS_PER_STEP = 2;

/** Whether the code view colours `text`: a grammar exists and the text is not too long. */
export function canColour(text: string, language: CodeLanguage | null): boolean {
  return language !== null && text.length <= CODE_HIGHLIGHT_MAX_BYTES;
}

function gutterText(chunk: CodeChunk): string {
  let numbers = "";
  for (let line = 0; line < chunk.lineCount; line += 1) numbers += `${chunk.firstLine + line}\n`;
  return numbers;
}

const Chunk = memo(function Chunk({ chunk }: { chunk: CodeChunk }) {
  return (
    <div
      data-scope="viewer-code"
      data-part="chunk"
      style={{ "--viewer-chunk-lines": chunk.lineCount } as CSSProperties}
      className="hub-has-scope hub-scope-viewer-code hub-has-part hub-part-chunk"
    >
      <pre data-scope="viewer-code" data-part="gutter" aria-hidden="true"
        className="hub-has-scope hub-scope-viewer-code hub-has-part hub-part-gutter"
      >
        {gutterText(chunk)}
      </pre>
      <pre data-scope="viewer-code" data-part="code" dir="ltr" data-selectable=""
        className="hub-has-scope hub-scope-viewer-code hub-has-part hub-part-code"
      >
        {chunk.runs.map((run, index) =>
          run.role === null ? (
            <Fragment key={index}>{run.text}</Fragment>
          ) : (
            <span key={index} data-role={run.role}>
              {run.text}
            </span>
          ),
        )}
      </pre>
    </div>
  );
});

export function CodeView({ text, language, label }: CodeViewProps) {
  const plain = useMemo(() => chunkRuns([{ role: null, text }]), [text]);
  const [coloured, setColoured] = useState<{ text: string; code: ChunkedCode } | null>(null);
  const [swapped, setSwapped] = useState(0);
  const root = useRef<HTMLDivElement | null>(null);
  useFocusWhenIdle(root);

  useEffect(() => {
    if (language === null || !canColour(text, language)) return undefined;
    let current = true;
    highlightRuns(text, language).then(
      (runs) => {
        if (!current) return;
        setSwapped(0);
        setColoured({ text, code: chunkRuns(runs) });
      },
      // A grammar that cannot load leaves the plain lines.
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [language, text]);

  // Colours computed for another text (the view was given a new file) are not used.
  const shown = coloured !== null && coloured.text === text ? coloured.code : null;

  useEffect(() => {
    if (shown === null) return undefined;
    let count = 0;
    let timer = 0;
    const step = () => {
      count = Math.min(shown.chunks.length, count + CHUNKS_PER_STEP);
      setSwapped(count);
      if (count < shown.chunks.length) timer = window.setTimeout(step, 0);
    };
    step();
    return () => window.clearTimeout(timer);
  }, [shown]);

  return (
    <div
      ref={root}
      data-scope="viewer-code"
      data-part="root"
      data-coloured={shown === null ? undefined : ""}
      role="region"
      aria-label={label}
      tabIndex={0}
      style={
        {
          "--viewer-code-columns": plain.columns,
          "--viewer-code-digits": String(plain.lineCount).length,
        } as CSSProperties
      }
      className="hub-has-scope hub-scope-viewer-code hub-has-part hub-part-root"
    >
      <div data-scope="viewer-code" data-part="lines"
        className="hub-has-scope hub-scope-viewer-code hub-has-part hub-part-lines"
      >
        {plain.chunks.map((chunk, index) => (
          <Chunk
            key={chunk.firstLine}
            chunk={(index < swapped ? shown?.chunks[index] : undefined) ?? chunk}
          />
        ))}
      </div>
    </div>
  );
}
