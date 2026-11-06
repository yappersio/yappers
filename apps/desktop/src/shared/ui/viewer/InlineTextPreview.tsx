import { useEffect, useId, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { displayFileName } from "../../files/fileKind";
import { attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../files/attachmentSafety";
import { HubButton } from "../primitive/HubButton";
import { HubSpinner } from "../primitive/HubSpinner";
import type { AttachmentSlots } from "./InlineAttachmentMedia";
import { loadPreview, type ViewerSource } from "./previewContent";

/** The lines the inline preview shows; the viewer shows the whole file. */
export const INLINE_TEXT_LINES = 40;

type Shown =
  | { state: "loading" }
  | { state: "text"; text: string; more: boolean }
  | { state: "none"; note: string };

/**
 * A small text file's row with Preview/Close (test 0.0.1 #105): the first lines of the file open
 * under the row in a short scrolling well. Nothing is read until the reader opens it; a file not
 * on this device yet is fetched first, as the reader asked for it. The text comes through the
 * viewer's own reader (`loadPreview`), so a file whose contents are not its claimed type shows a
 * note instead.
 */
export function InlineTextPreview({ source, available, downloadable, download, children }: {
  source: ViewerSource;
  available: boolean;
  downloadable: boolean;
  download(purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata): Promise<boolean>;
  children(slots: AttachmentSlots): ReactNode;
}) {
  const { messages } = useI18n();
  const text = messages.viewer;
  const id = useId();
  const [open, setOpen] = useState(false);
  const [shown, setShown] = useState<Shown | null>(null);
  const generation = useRef(0);
  useEffect(() => {
    generation.current += 1;
    setOpen(false);
    setShown(null);
  }, [source]);

  async function expand() {
    setOpen(true);
    if (shown !== null && shown.state !== "none") return;
    generation.current += 1;
    const mine = generation.current;
    const live = () => mine === generation.current;
    setShown({ state: "loading" });
    if (!available && !await download("manual", attachmentMetadataSnapshot(source))) {
      if (live()) setShown({ state: "none", note: text.failures.failed });
      return;
    }
    const result = await loadPreview(source, { live });
    if (!live()) return;
    if (result.ok && (result.content.kind === "text" || result.content.kind === "code")) {
      const lines = result.content.text.split("\n");
      setShown({ state: "text", text: lines.slice(0, INLINE_TEXT_LINES).join("\n"),
        more: lines.length > INLINE_TEXT_LINES || result.content.truncated });
    } else {
      const tooLarge = result.ok ? result.content.kind === "other" && result.content.reason === "too_large" : result.failure === "too_large";
      setShown({ state: "none", note: tooLarge ? text.other.tooLarge : result.ok ? text.other.unsupported : text.failures.failed });
    }
  }

  if (!available && !downloadable) return <>{children({ variant: "row" })}</>;
  const tools = (
    <span data-scope="inline-attachment" data-part="preview-toggle"
      className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-preview-toggle"
    >
      <HubButton variant="quiet" size="sm" aria-expanded={open} aria-controls={open ? id : undefined}
        onClick={() => { if (open) setOpen(false); else void expand(); }}>
        {open ? text.inline.closePreview : text.inline.preview}
      </HubButton>
    </span>
  );
  const below = !open ? undefined : (
    <div id={id} role="region" aria-label={text.inline.previewLabel(displayFileName(source.fileName))}
      tabIndex={shown?.state === "text" ? 0 : undefined} aria-busy={shown?.state === "loading" || undefined}
      data-scope="inline-attachment" data-part="text-preview" data-state={shown?.state}
      className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-text-preview"
    >
      {shown?.state === "text" ? (
        <pre data-scope="inline-attachment" data-part="text" data-selectable=""
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-text"
        >
          {shown.more ? `${shown.text}\n…` : shown.text}
        </pre>
      ) : shown?.state === "none" ? (
        <span data-type="caption">{shown.note}</span>
      ) : (
        <HubSpinner size={16} />
      )}
    </div>
  );
  return <>{children({ variant: "row", tools, below })}</>;
}
