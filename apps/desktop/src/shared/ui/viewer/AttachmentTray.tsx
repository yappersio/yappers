// The composer's attachment tray: one card per picked file in a row that
// scrolls sideways, in the composer's attachments slot above the input (the
// composer grows upward; a card is a fixed box, so removing a file, its
// spinner or an error note never moves its neighbours). Each card shows the
// file's type glyph (from its name: the picker hands the UI only names and
// sizes), the name shortened in the middle, the size, a small trash badge on its corner and,
// for a file that cannot be sent, the reason in place of the size. A bounded
// native image thumbnail replaces the glyph inside the same box.

import { ListX, Trash2 } from "lucide-react";
import { useEffect, useRef, type RefObject } from "react";

import { formatBytes } from "../../../i18n/format";
import { useI18n } from "../../../i18n/I18nProvider";
import { detectFileKind, displayFileName, fileExtension } from "../../files/fileKind";
import { HubIconButton } from "../primitive/HubButton";
import { HubSpinner } from "../primitive/HubSpinner";
import { FileNameText } from "./FileNameText";
import { FileTypeIcon } from "./FileTypeIcon";
import { ATTACHMENT_MAX_FILE_BYTES, trayProblem } from "./trayModel";
import { AttachmentThumbnail } from "./AttachmentThumbnail";

export interface TrayFile {
  fileName: string;
  sizeBytes: number;
}

export interface AttachmentTrayProps {
  files: readonly TrayFile[];
  /** Work is running (a send, a pick or another removal): removing waits. */
  disabled: boolean;
  /** The card whose removal is running, or null. */
  removingIndex: number | null;
  /** Clearing every file is running. */
  clearing: boolean;
  onRemove(index: number): void;
  onClear(): void;
  thumbnail?: { identity: string; load(index: number, live: () => boolean): Promise<string | null> };
}

/** A vertical wheel over an overflowing row scrolls it sideways. */
function useSidewaysWheel(list: RefObject<HTMLUListElement | null>): void {
  useEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    const onWheel = (event: WheelEvent) => {
      if (event.deltaX !== 0 || event.deltaY === 0) return;
      if (element.scrollWidth <= element.clientWidth) return;
      const atEnd = element.scrollLeft + element.clientWidth >= element.scrollWidth - 1;
      if (event.deltaY < 0 ? element.scrollLeft <= 0 : atEnd) return;
      event.preventDefault();
      element.scrollLeft += event.deltaY;
    };
    element.addEventListener("wheel", onWheel, { passive: false });
    return () => element.removeEventListener("wheel", onWheel);
  }, [list]);
}

export function AttachmentTray({
  files,
  disabled,
  removingIndex,
  clearing,
  onRemove,
  onClear,
  thumbnail,
}: AttachmentTrayProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.viewer;
  const list = useRef<HTMLUListElement | null>(null);
  useSidewaysWheel(list);

  const size = (bytes: number) => formatBytes(bytes, localeTag, messages.common.units);

  return (
    <div data-scope="attachment-tray" data-part="root"
      className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-root"
    >
      <ul ref={list} data-scope="attachment-tray" data-part="list" aria-label={text.tray.label}
        className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-list"
      >
        {files.map((file, index) => {
          const problem = trayProblem(file.sizeBytes);
          const info = detectFileKind(file.fileName, "");
          const extension = fileExtension(file.fileName).toUpperCase();
          const removing = removingIndex === index;
          const note =
            problem === "empty"
              ? text.tray.empty
              : problem === "too_large"
                ? text.tray.tooLarge(size(ATTACHMENT_MAX_FILE_BYTES))
                : [extension, size(file.sizeBytes)].filter((part) => part.length > 0).join(" \u{b7} ");
          return (
            <li
              key={`${file.fileName}\u0000${file.sizeBytes}\u0000${index}`}
              data-scope="attachment-tray"
              data-part="card"
              data-kind={info.kind}
              data-icon={info.icon}
              data-state={problem === null ? "ok" : problem === "empty" ? "error" : "too-large"}
              data-removing={removing ? "" : undefined}
              className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-card"
            >
              <span data-scope="attachment-tray" data-part="icon" aria-hidden="true"
                className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-icon"
              >
                {thumbnail === undefined ? <FileTypeIcon icon={info.icon} /> : (
                  <AttachmentThumbnail identity={`${thumbnail.identity}:${index}`} fileName={file.fileName}
                    mediaType="" sizeBytes={file.sizeBytes} load={(live) => thumbnail.load(index, live)}>
                    <FileTypeIcon icon={info.icon} />
                  </AttachmentThumbnail>
                )}
              </span>
              <span data-scope="attachment-tray" data-part="text"
                className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-text"
              >
                <span data-scope="attachment-tray" data-part="name" data-type="body"
                  className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-name"
                >
                  <FileNameText name={file.fileName} />
                </span>
                <span data-scope="attachment-tray" data-part="note" data-type="meta" data-numeric=""
                  className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-note"
                >
                  {note}
                </span>
              </span>
              <span data-scope="attachment-tray" data-part="remove"
                className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-remove"
              >
                <HubIconButton
                  label={text.tray.remove(displayFileName(file.fileName))}
                  size="xs"
                  disabled={disabled}
                  icon={
                    removing ? <HubSpinner size={12} label={text.tray.removing} /> : <Trash2 aria-hidden="true" />
                  }
                  onClick={() => onRemove(index)}
                />
              </span>
            </li>
          );
        })}
      </ul>
      {files.length > 1 && (
        <span data-scope="attachment-tray" data-part="clear"
          className="hub-has-scope hub-scope-attachment-tray hub-has-part hub-part-clear"
        >
          {/* #17: no "Remove all" text button; a small icon at the tray's end. */}
          <HubIconButton
            label={clearing ? text.tray.clearing : text.tray.clearAll}
            size="sm"
            aria-busy={clearing || undefined}
            disabled={disabled}
            icon={clearing ? <HubSpinner size={12} label={text.tray.clearing} /> : <ListX aria-hidden="true" />}
            onClick={onClear}
          />
        </span>
      )}
    </div>
  );
}
