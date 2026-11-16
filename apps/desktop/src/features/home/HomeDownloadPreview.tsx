import { useState, type ReactElement, type Ref } from "react";

import type { StoredAttachmentThumbnailTarget } from "../../bridge/attachmentThumbnailsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { detectFileKind } from "../../shared/files/fileKind";
import { HubHoverCard } from "../../shared/ui/overlay/HubHoverCard";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { AttachmentThumbnail } from "../../shared/ui/viewer/AttachmentThumbnail";
import { FileTypeIcon } from "../../shared/ui/viewer/FileTypeIcon";
import { loadStoredAttachmentImage } from "../../shared/ui/viewer/attachmentImageLoader";
import { DownloadViewer } from "../downloads/DownloadsWindow";
import { downloadSourceLine, downloadStatusLine } from "../downloads/downloadText";
import type { DownloadEntry } from "../downloads/downloadsStore";
import { visibleAttachmentName } from "../../shared/files/attachmentSafety";

function storedTarget(entry: DownloadEntry): StoredAttachmentThumbnailTarget {
  const file = entry.file;
  return file.kind === "space"
    ? {
        kind: "spaceChannel", spaceId: file.spaceId, channelId: file.channelId,
        createOperationId: file.createOperationId, originOperationId: file.originOperationId,
      }
    : {
        kind: "directMessage", peerAccountId: file.peerAccountId,
        deliveryId: file.deliveryId, contentId: file.contentId,
      };
}

/** #222: the file's own small picture in a Home download row, or its type's glyph. */
export function HomeDownloadIcon({
  entry,
  fileName,
  mediaType,
}: {
  entry?: DownloadEntry;
  fileName: string;
  mediaType: string;
}) {
  const info = detectFileKind(fileName, mediaType);
  if (entry === undefined || info.kind !== "image") return <FileTypeIcon icon={info.icon} />;
  return (
    <AttachmentThumbnail
      identity={`home-download:${entry.key}`}
      fileName={entry.fileName}
      mediaType={entry.mediaType}
      sizeBytes={entry.plaintextBytes}
      available={entry.state === "done"}
      load={(live) => loadStoredAttachmentImage(entry, storedTarget(entry), live, false)}
    >
      <FileTypeIcon icon={info.icon} />
    </AttachmentThumbnail>
  );
}

/**
 * #222: a finished download in Home's recent activity opens a card on hover or focus: the file's
 * name, size, type, sender and where it was shared, a larger local picture when it is an image, and
 * Open (the attachment viewer) and Show in chat. No preview here asks the network for bytes.
 */
export function HomeDownloadPreview({
  entry,
  onShowInChat,
  children,
}: {
  entry: DownloadEntry;
  onShowInChat(): void;
  children: ReactElement<{ ref?: Ref<HTMLElement> }>;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.downloads;
  const [viewerOpen, setViewerOpen] = useState(false);
  const info = detectFileKind(entry.fileName, entry.mediaType);
  const status = downloadStatusLine(entry, localeTag, messages.common.units, text);
  const sender = entry.senderName.trim();
  return (
    <>
      <HubHoverCard
        label={entry.fileName}
        content={
          <div data-scope="home-download" data-part="preview"
            className="hub-has-scope hub-scope-home-download hub-has-part hub-part-preview"
          >
            <div data-scope="home-download" data-part="picture" aria-hidden="true"
              className="hub-has-scope hub-scope-home-download hub-has-part hub-part-picture"
            >
              {info.kind === "image" ? (
                <AttachmentThumbnail
                  identity={`home-download-preview:${entry.key}`}
                  fileName={entry.fileName}
                  mediaType={entry.mediaType}
                  sizeBytes={entry.plaintextBytes}
                  available={entry.state === "done"}
                  load={(live) => loadStoredAttachmentImage(entry, storedTarget(entry), live, false, 512)}
                >
                  <FileTypeIcon icon={info.icon} />
                </AttachmentThumbnail>
              ) : <FileTypeIcon icon={info.icon} />}
            </div>
            <strong data-user-text="" dir="auto">{visibleAttachmentName(entry.fileName)}</strong>
            <span data-type="caption">{status} · {entry.mediaType || info.kind}</span>
            {sender.length > 0 && <span data-type="caption">{sender}</span>}
            <span data-type="caption">{downloadSourceLine(entry.source, text)}</span>
            <div data-scope="home-download" data-part="actions"
              className="hub-has-scope hub-scope-home-download hub-has-part hub-part-actions"
            >
              <HubButton size="sm" variant="primary" onClick={() => setViewerOpen(true)}>
                {text.open}
              </HubButton>
              <HubButton size="sm" variant="secondary" onClick={onShowInChat}>
                {messages.home.recentShowInChat}
              </HubButton>
            </div>
          </div>
        }
      >
        {children}
      </HubHoverCard>
      {viewerOpen && (
        <DownloadViewer entry={entry} open onClose={() => setViewerOpen(false)}
          focusFallback={() => null} />
      )}
    </>
  );
}
