// Attachment card (test 0.0.1 #105): one compact strip per file, at the height of a single
// control: the type glyph, the name, one meta line (size and status) and the action. As a `row`
// it stands alone in the message column; as a `band` it lies along the edge of the file's own
// picture or video, so a picture is the attachment and no second card sits under it.
// The file name is another member's claimed data: plain text only, without bidi control
// characters and with each half in its own isolate, so nothing can disguise the extension;
// truncated in the middle so the extension always shows.
// The action slot has a fixed box; a state change swaps its content in place, and bounded
// feedback keeps the complete note on hover and for screen readers. The glyph is the one the
// composer tray and the viewer give the file (`shared/files/fileKind.ts`): its media type first,
// then its extension, so a file sent as `application/octet-stream` still shows what it is.

import type { ReactNode } from "react";

import { detectFileKind } from "../../files/fileKind";
import { visibleAttachmentName } from "../../files/attachmentSafety";
import { FileTypeIcon } from "../viewer/FileTypeIcon";
import { HubTooltip } from "../primitive/HubTooltip";

/**
 * What the card shows about the file: on this device and ready to save, known but not fetched
 * yet, still arriving, or unusable. Owners map their own wire states onto it (the Spaces DTO in
 * the channel timeline adapter, direct messages in theirs).
 */
export type AttachmentCardState = "available" | "downloadable" | "transferring" | "unavailable";

/** Where the strip sits: alone in the column, or along a picture's or a video's edge. */
export type AttachmentCardVariant = "row" | "band";

export interface HubAttachmentCardProps {
  /** The file name as the sender wrote it. */
  name: string;
  mediaType: string;
  /** Received files disclose invisible controls in their full hover/accessibility name. */
  fullName?: boolean;
  /** The one meta line after the name: the formatted size, then the status ("4.2 MB · On device"). */
  meta: string;
  state: AttachmentCardState;
  /** Save, Download, or a short state word, supplied by the owner. */
  action: ReactNode;
  /** Download progress from 0 to 1 while the state reports it; null or absent otherwise. */
  progress?: number | null;
  /** A note under the strip: an error, or why the file waits. */
  message?: { tone: "neutral" | "danger"; text: string } | null;
  /** Safety notes share the feedback row with the complete status/error. */
  messageContent?: ReactNode;
  variant?: AttachmentCardVariant;
  /** In the glyph's place: an audio file's play button. */
  lead?: ReactNode;
  /** Under the name line: an audio file's seek bar. */
  detail?: ReactNode;
  /** Before the action: a text file's preview toggle, an audio file's time. */
  tools?: ReactNode;
  /** Under the strip, full width: a text file's preview. */
  below?: ReactNode;
}

export function HubAttachmentCard({
  name,
  mediaType,
  fullName = false,
  meta,
  state,
  action,
  progress,
  message,
  messageContent,
  variant = "row",
  lead,
  detail,
  tools,
  below,
}: HubAttachmentCardProps) {
  const { icon } = detectFileKind(name, mediaType);
  const fullDisplayName = fullName ? visibleAttachmentName(name) : null;
  const { start, end } = splitFileName(fullDisplayName ?? name);
  const determinate = progress !== undefined && progress !== null;
  return (
    <div data-scope="attachment-card" data-part="root" data-state={state} data-variant={variant}
      data-full={fullName ? "" : undefined} data-detail={detail === undefined ? undefined : ""}
      aria-label={fullName ? visibleAttachmentName(name) : start + end} role="group"
      className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-root"
    >
      <div data-scope="attachment-card" data-part="layout" className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-layout">
        <span data-scope="attachment-card" data-part="lead" aria-hidden={lead === undefined ? "true" : undefined}
          className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-lead"
        >
          {lead ?? <FileTypeIcon icon={icon} />}
        </span>
        <span data-scope="attachment-card" data-part="text"
          className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-text"
        >
          <span data-scope="attachment-card" data-part="line"
            className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-line"
          >
            <HubTooltip kind="truncation" content={fullDisplayName ?? start + end}>
              <span data-scope="attachment-card" data-part="name" data-type="body" dir={fullName ? "ltr" : "auto"} data-selectable="" data-full={fullName ? "" : undefined}
                className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-name"
              >
                <span data-scope="attachment-card" data-part="name-start" data-truncate=""
                  className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-name-start"
                >
                  {start}
                </span>
                {end.length > 0 && (
                  <span data-scope="attachment-card" data-part="name-end"
                    className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-name-end"
                  >
                    {end}
                  </span>
                )}
              </span>
            </HubTooltip>
            <span data-scope="attachment-card" data-part="meta" data-type="meta" data-numeric=""
              className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-meta"
            >
              {meta}
            </span>
          </span>
          {detail}
        </span>
        {tools !== undefined && (
          <span data-scope="attachment-card" data-part="tools"
            className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-tools"
          >
            {tools}
          </span>
        )}
        <span data-scope="attachment-card" data-part="action"
          className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-action"
        >
          {action}
        </span>
        {determinate && <AttachmentProgress value={progress} />}
      </div>
      <span
        data-scope="attachment-card"
        data-part="message"
        data-type="caption"
        data-tone={message?.tone}
        role="status"
        className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-message"
      >
        {messageContent}{message?.text !== undefined && <HubTooltip kind="truncation" content={message.text}><span data-scope="attachment-card" data-part="message-text" className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-message-text">{message.text}</span></HubTooltip>}
      </span>
      {below}
    </div>
  );
}

/** A hairline along the strip's lower edge, filled to the share downloaded. */
function AttachmentProgress({ value }: { value: number }) {
  const clamped = Math.min(1, Math.max(0, value));
  return (
    <span data-scope="attachment-card" data-part="progress" aria-hidden="true"
      className="hub-has-scope hub-scope-attachment-card hub-has-part hub-part-progress"
    >
      <span data-part="progress-range" style={{ inlineSize: "100%", transform: `scaleX(${clamped})`, transformOrigin: "left center" }}
        className="hub-has-part hub-part-progress-range"
      />
    </span>
  );
}

const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });

function graphemes(text: string): string[] {
  return Array.from(segmenter.segment(text), (part) => part.segment);
}

/** Characters kept with the extension in the name's unbroken end. */
const NAME_END_STEM = 6;
/** Longer "extensions" are part of the name, not a type. */
const MAX_EXTENSION = 8;

/** Bidi embedding, override, isolate and mark characters: shown names drop them. */
const BIDI_CONTROLS = /[؜‎‏‪-‮⁦-⁩]/gu;

/**
 * Splits a file name for middle truncation: the start may shrink with an
 * ellipsis, the end (the extension and a few user-perceived characters
 * before it) never does. A name without an extension ends with its last few characters.
 * Bidi control characters are dropped first, so no override can make the
 * shown extension differ from the real one.
 */
export function splitFileName(fileName: string): { start: string; end: string } {
  const name = fileName.replace(BIDI_CONTROLS, "");
  // Grapheme clusters, so a combining mark or an emoji sequence never straddles the cut.
  const chars = graphemes(name);
  const dot = name.lastIndexOf(".");
  const extensionLength = dot > 0 ? graphemes(name.slice(dot)).length : 0;
  const keep =
    extensionLength > 1 && extensionLength <= MAX_EXTENSION + 1
      ? extensionLength + NAME_END_STEM
      : NAME_END_STEM;
  if (chars.length <= keep + 1) return { start: name, end: "" };
  return { start: chars.slice(0, chars.length - keep).join(""), end: chars.slice(chars.length - keep).join("") };
}
