// The rows of the shared-content panel (test round 1, T23), plain views: the adapters of a DM and of
// a Space channel read their own state and hand these the words and the callbacks. A file is a row
// (Files) or a tile (Media), a link a row. Each has one main button -- open the file, fetch it, open
// the link -- and its own actions beside it, never inside it: Save for a file the device holds, and
// "Show in chat" for all. The name and the address are other people's claimed text: drawn as plain
// text, the name shortened in the middle so the extension stays.

import { ArrowDownToLine, Link2, MessageSquareShare } from "lucide-react";
import { AlertIcon } from "../../../shared/ui/icons/HubIcons";
import type { ReactNode, RefObject } from "react";
import type { AttachmentSafety } from "../../../shared/files/attachmentSafety";
import { AttachmentSafetyNotice } from "../../../shared/ui/viewer/AttachmentSafetyNotice";

import { detectFileKind } from "../../../shared/files/fileKind";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../../shared/ui/primitive/HubSpinner";
import { FileNameText } from "../../../shared/ui/viewer/FileNameText";
import { FileTypeIcon } from "../../../shared/ui/viewer/FileTypeIcon";

import { linkHost, linkRest } from "./sharedContentModel";

/** How a file stands, for its glyph and its line: what a click on it will do follows from it. */
export type SharedFileState = "available" | "downloadable" | "downloading" | "failed" | "waiting" | "unavailable";

/** What a "Show in chat" that did not work found, with an optional way to go on. */
export interface SharedJumpNote {
  text: string;
  action: { label: string; onAction(): void } | null;
}

/** Who shared an item and when: the name gives way to the date when the line is narrow. */
export interface SharedDetail {
  who: string;
  when: string;
}

export interface SharedShowAction {
  label: string;
  /** The message is being found. */
  busy: boolean;
  onShow(): void;
}

interface SharedSaveAction {
  label: string;
  busy: boolean;
  onSave(): void;
}

export interface SharedFileItemProps {
  layout: "row" | "tile";
  fileName: string;
  mediaType: string;
  /** "PDF , 88 KB". */
  meta: string;
  detail: SharedDetail;
  state: SharedFileState;
  /** The state in words: "On this device". */
  stateLabel: string;
  /** A press tries a waiting file at once; without it a waiting file has no action. */
  triesWaiting?: boolean;
  /** Why the last download failed, in words. */
  reason: string | null;
  /** The main button's name: "Open x", "Download x". */
  primaryLabel: string;
  onPrimary(): void;
  save: SharedSaveAction | null;
  show: SharedShowAction;
  jumpNote: SharedJumpNote | null;
  /** A bounded media thumbnail inside the glyph's reserved box. */
  thumbnail?: ReactNode;
  safety?: AttachmentSafety | null;
  rootRef?: RefObject<HTMLDivElement | null>;
}

/** The glyph laid over a file's icon for the states that need one. */
function StateGlyph({ state }: { state: SharedFileState }): ReactNode {
  switch (state) {
    case "downloadable":
      return <ArrowDownToLine aria-hidden="true" focusable={false} />;
    case "downloading":
    case "waiting":
      return <HubSpinner size={12} />;
    case "failed":
    case "unavailable":
      return <AlertIcon aria-hidden="true" focusable={false} />;
    case "available":
      return null;
  }
}

function Detail({ detail }: { detail: SharedDetail }) {
  return (
    <span data-scope="shared-item" data-part="detail" data-type="meta"
      className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-detail"
    >
      <span data-scope="shared-item" data-part="who" dir="auto"
        className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-who"
      >
        {detail.who}
      </span>
      <span data-scope="shared-item" data-part="when"
        className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-when"
      >
        {detail.when}
      </span>
    </span>
  );
}

function ShowInChat({ show }: { show: SharedShowAction }) {
  return (
    <HubIconButton
      label={show.label}
      size="sm"
      icon={show.busy ? <HubSpinner size={12} /> : <MessageSquareShare aria-hidden="true" />}
      aria-busy={show.busy || undefined}
      aria-disabled={show.busy || undefined}
      onClick={show.busy ? undefined : show.onShow}
    />
  );
}

function JumpNote({ note }: { note: SharedJumpNote | null }) {
  if (note === null) return null;
  return (
    <p data-scope="shared-item" data-part="note" data-tone="neutral" data-type="caption" role="status"
      className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-note"
    >
      <span>{note.text}</span>
      {note.action !== null && (
        <HubButton variant="link" size="xs" onClick={note.action.onAction}>
          {note.action.label}
        </HubButton>
      )}
    </p>
  );
}

/** A shared file, as a row (Files) or a tile (Media). */
export function SharedFileItem({
  layout,
  fileName,
  mediaType,
  meta,
  detail,
  state,
  stateLabel,
  triesWaiting = false,
  reason,
  primaryLabel,
  onPrimary,
  save,
  show,
  jumpNote,
  thumbnail,
  safety = null,
  rootRef,
}: SharedFileItemProps) {
  const { icon } = detectFileKind(fileName, mediaType);
  // Nothing to press while a fetch runs, while the file is still coming, or when it cannot come.
  const inert = state === "downloading" || (state === "waiting" && !triesWaiting) || state === "unavailable";
  return (
    <div
      ref={rootRef}
      data-scope="shared-item"
      data-part="root"
      data-layout={layout}
      data-state={state}
      data-kind={icon}
      className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-root"
    >
      <button
        type="button"
        data-scope="shared-item"
        data-part="primary"
        aria-label={primaryLabel}
        aria-busy={state === "downloading" || undefined}
        onClick={inert ? undefined : onPrimary}
        aria-disabled={inert || undefined}
        className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-primary"
      >
        <span data-scope="shared-item" data-part="icon" aria-hidden="true"
          className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-icon"
        >
          {thumbnail ?? <FileTypeIcon icon={icon} />}
          <span data-scope="shared-item" data-part="state-glyph"
            className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-state-glyph"
          >
            <StateGlyph state={state} />
          </span>
        </span>
        <span data-scope="shared-item" data-part="text"
          className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-text"
        >
          <span data-scope="shared-item" data-part="name" data-type="body"
            className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-name"
          >
            <FileNameText name={fileName} full />
          </span>
          <span data-scope="shared-item" data-part="facts" data-type="meta"
            className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-facts"
          >
            <span data-scope="shared-item" data-part="meta" data-numeric=""
              className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-meta"
            >
              {meta}
            </span>
            <span data-scope="shared-item" data-part="state"
              className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-state"
            >
              {stateLabel}
            </span>
          </span>
          <Detail detail={detail} />
          <span data-scope="shared-item" data-part="safety" role="status"
            className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-safety"
          ><AttachmentSafetyNotice fileName={fileName} safety={safety} compact /></span>
        </span>
      </button>
      <span data-scope="shared-item" data-part="actions"
        className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-actions"
      >
        {save !== null && (
          <HubIconButton
            label={save.label}
            size="sm"
            icon={save.busy ? <HubSpinner size={12} /> : <ArrowDownToLine aria-hidden="true" />}
            aria-busy={save.busy || undefined}
            aria-disabled={save.busy || undefined}
            onClick={save.busy ? undefined : save.onSave}
          />
        )}
        <ShowInChat show={show} />
      </span>
      {reason !== null && (
        <p data-scope="shared-item" data-part="note" data-tone="danger" data-type="caption" role="status"
          className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-note"
        >
          {reason}
        </p>
      )}
      <JumpNote note={jumpNote} />
    </div>
  );
}

export interface SharedLinkItemProps {
  url: string;
  detail: SharedDetail;
  primaryLabel: string;
  onPrimary(): void;
  show: SharedShowAction;
  jumpNote: SharedJumpNote | null;
}

/** A shared link: its host first, then the rest of the address. */
export function SharedLinkItem({ url, detail, primaryLabel, onPrimary, show, jumpNote }: SharedLinkItemProps) {
  const rest = linkRest(url);
  return (
    <div data-scope="shared-item" data-part="root" data-layout="link" data-state="available"
      className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-root"
    >
      <button
        type="button"
        data-scope="shared-item"
        data-part="primary"
        aria-label={primaryLabel}
        onClick={onPrimary}
        className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-primary"
      >
        <span data-scope="shared-item" data-part="icon" aria-hidden="true"
          className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-icon"
        >
          <Link2 focusable={false} />
        </span>
        <span data-scope="shared-item" data-part="text"
          className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-text"
        >
          <span data-scope="shared-item" data-part="name" data-type="body" dir="ltr"
            className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-name"
          >
            {linkHost(url)}
          </span>
          {rest.length > 0 && (
            <span data-scope="shared-item" data-part="address" data-type="meta" dir="ltr"
              className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-address"
            >
              {rest}
            </span>
          )}
          <Detail detail={detail} />
        </span>
      </button>
      <span data-scope="shared-item" data-part="actions"
        className="hub-has-scope hub-scope-shared-item hub-has-part hub-part-actions"
      >
        <ShowInChat show={show} />
      </span>
      <JumpNote note={jumpNote} />
    </div>
  );
}
