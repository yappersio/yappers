// The shared-content panel of a direct conversation (test round 1, T23): the media, files and links
// its two people exchanged, read from what this device holds (`dm_shared_content`), so it works
// offline. A file shows the state the rest of the app shows (`effectiveDmAttachment`): a click
// opens a file the device holds in the viewer and fetches one it does not (from the sender's
// device, through the same transfer store the message cards use); a link asks before it opens;
// "Show in chat" scrolls the conversation to the message.

import { useEffect, useMemo, useRef, useState } from "react";

import { dmSharedContent } from "../../../bridge/dmAttachmentsBridge";
import { storedAttachmentThumbnail } from "../../../bridge/attachmentThumbnailsBridge";
import { formatBytes } from "../../../i18n/format";
import { useI18n } from "../../../i18n/I18nProvider";
import { AttachmentViewer } from "../../../shared/ui/viewer/AttachmentViewer";
import { AttachmentThumbnail } from "../../../shared/ui/viewer/AttachmentThumbnail";
import { detectFileKind } from "../../../shared/files/fileKind";
import { FileTypeIcon } from "../../../shared/ui/viewer/FileTypeIcon";
import { toast } from "../../../shared/ui/overlay/toast";
import { useLinkOpener } from "../../messageBody/linkOpen";
import { scopedFileKind } from "../../scopedSpaces/ScopedMessageAttachmentView";
import { dmFetchRetryable } from "../dmAttachmentModel";
import { dmTransfers, effectiveDmAttachment, useDmTransfer, type DmFileTarget } from "../dmAttachmentStore";
import { dmAttachmentViewerSource } from "../DmAttachmentView";
import { conversationKey, useConversationEntry } from "../conversationStore";
import { showDmMessage } from "../dmJump";

import { SharedContentPanel } from "./SharedContentPanel";
import { createSharedContent } from "./sharedContentController";
import {
  SharedFileItem,
  SharedLinkItem,
  type SharedDetail,
  type SharedFileState,
  type SharedShowAction,
} from "./SharedItems";
import { dmSharedRows, dmSharedSignal, type DmSharedFileRow, type DmSharedRow } from "./sharedRows";
import { useShowInChat, type ShowInChat } from "./useShowInChat";

/** The panel of the conversation with `peerAccountId`. */
export function DmSharedContent({
  accountId,
  peerAccountId,
  peerName,
  onClose,
}: {
  accountId: string;
  peerAccountId: string;
  peerName: string;
  onClose(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.sharedContent;
  const conversation = conversationKey(accountId, peerAccountId);
  const entry = useConversationEntry(conversation);
  // Clearing this device's copy of the conversation empties what the panel lists: it starts over.
  const [cleared, setCleared] = useState(0);
  const clearing = useRef(entry.clear.status);
  useEffect(() => {
    if (clearing.current === "pending" && entry.clear.status === "idle") setCleared((count) => count + 1);
    clearing.current = entry.clear.status;
  }, [entry.clear.status]);
  const content = useMemo(
    () =>
      createSharedContent<DmSharedRow>({
        load: async (kind, cursor, limit) =>
          dmSharedRows(await dmSharedContent(peerAccountId, kind, cursor, limit)),
      }),
    // A panel is one conversation's: another conversation, or an emptied one, starts over.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [conversation, cleared],
  );

  // A file or a link that arrived (or was sent) meanwhile reads in again at the top.
  const signal = useMemo(() => dmSharedSignal(entry.messages), [entry.messages]);
  const seen = useRef({ content, signal });
  useEffect(() => {
    const before = seen.current;
    seen.current = { content, signal };
    if (before.content === content && before.signal !== signal) content.refreshNewest();
  }, [content, signal]);

  const time = useMemo(() => new Intl.DateTimeFormat(localeTag, { dateStyle: "medium" }), [localeTag]);
  const showInChat = useShowInChat();
  const openLink = useLinkOpener(accountId);
  const root = useRef<HTMLDivElement>(null);
  const [viewing, setViewing] = useState<{ row: DmSharedFileRow; open: boolean } | null>(null);
  // Another conversation, or an emptied one, brings no file of the last one's to the viewer.
  useEffect(() => setViewing(null), [content]);
  const viewerSource = useMemo(
    () =>
      viewing === null
        ? null
        : dmAttachmentViewerSource(peerAccountId, viewing.row.origin.deliveryId, viewing.row.origin.attachment),
    [peerAccountId, viewing?.row],
  );

  const detail = (row: DmSharedRow): SharedDetail => ({
    who: row.origin.direction === "outgoing" ? text.fromYou : peerName,
    when: time.format(row.createdAtMs),
  });

  const show = (row: DmSharedRow, name: string): SharedShowAction => ({
    label: text.showInChatFor(name),
    busy: showInChat.busy(row.key),
    onShow: () =>
      showInChat.run(row.key, () => showDmMessage(accountId, peerAccountId, row.origin.deliveryId)),
  });

  return (
    <div ref={root} data-scope="shared-content" data-part="host">
      <SharedContentPanel
        scope="dm"
        title={text.titleDm(peerName)}
        content={content}
        onClose={onClose}
        renderRow={(row, layout) =>
          row.kind === "file" ? (
            <DmSharedFile
              row={row}
              layout={layout}
              accountId={accountId}
              peerAccountId={peerAccountId}
              detail={detail(row)}
              show={show(row, row.fileName)}
              showInChat={showInChat}
              onOpen={() => setViewing({ row, open: true })}
            />
          ) : (
            <SharedLinkItem
              url={row.url}
              detail={detail(row)}
              primaryLabel={text.openLink(row.url)}
              onPrimary={() => void openLink(row.url)}
              show={show(row, row.url)}
              jumpNote={showInChat.note(row.key, text)}
            />
          )
        }
      />
      {viewing !== null && viewerSource !== null && (
        <AttachmentViewer
          open={viewing.open}
          onClose={() => setViewing({ ...viewing, open: false })}
          source={viewerSource}
          onSave={async () => {
            const outcome = await dmTransfers.save({
              accountId,
              peerAccountId,
              deliveryId: viewing.row.origin.deliveryId,
              contentId: viewing.row.origin.attachment.contentId,
            });
            if (outcome.kind === "failed") {
              return { ok: false, message: messages.dmFiles.errorMessage(outcome.code) };
            }
            return { ok: true, destination: outcome.kind === "saved" ? outcome.destination : null };
          }}
          focusFallback={() =>
            root.current?.querySelector<HTMLElement>('[data-scope="shared-item"][data-part="primary"]') ?? null
          }
        />
      )}
    </div>
  );
}

/** One shared file of the conversation, in the state the session knows it in. */
function DmSharedFile({
  row,
  layout,
  accountId,
  peerAccountId,
  detail,
  show,
  showInChat,
  onOpen,
}: {
  row: DmSharedFileRow;
  layout: "tile" | "row";
  accountId: string;
  peerAccountId: string;
  detail: SharedDetail;
  show: SharedShowAction;
  showInChat: ShowInChat;
  onOpen(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.sharedContent;
  const files = messages.dmFiles;
  const attachment = row.origin.attachment;
  const [saving, setSaving] = useState(false);
  const shown = effectiveDmAttachment(attachment, useDmTransfer(attachment.contentId));
  const retryable = shown.failure === null || dmFetchRetryable(shown.failure);
  const state: SharedFileState =
    shown.state === "available"
      ? "available"
      : shown.state === "downloading"
        ? "downloading"
        : shown.state === "failed"
          ? retryable
            ? "failed"
            : "unavailable"
          : "downloadable";
  const target: DmFileTarget = {
    accountId,
    peerAccountId,
    deliveryId: row.origin.deliveryId,
    contentId: shown.contentId,
  };

  async function save() {
    setSaving(true);
    const outcome = await dmTransfers.save(target);
    setSaving(false);
    if (outcome.kind === "saved") toast.show({ tone: "positive", title: files.saved(outcome.destination) });
    else if (outcome.kind === "failed") toast.show({ tone: "danger", title: files.errorMessage(outcome.code) });
  }

  const stateLabels: Record<SharedFileState, string> = {
    available: text.onDevice,
    downloadable: text.notOnDevice,
    downloading: files.downloading,
    failed: text.notOnDevice,
    waiting: text.waiting,
    unavailable: messages.scopedSpaces.attachmentUnavailable,
  };
  return (
    <SharedFileItem
      layout={layout}
      thumbnail={layout !== "tile" ? undefined : (
        <AttachmentThumbnail identity={`${accountId}:${peerAccountId}:${row.key}`} fileName={row.fileName}
          mediaType={row.mediaType} sizeBytes={row.sizeBytes} enabled={state === "available" || state === "downloadable"}
          available={state === "available"}
          load={async (live) => {
            if (state !== "available" && (await dmTransfers.download(target)).kind !== "done") {
              throw new Error("attachment_thumbnail_download_failed");
            }
            if (!live()) return null;
            return (await storedAttachmentThumbnail({ kind: "directMessage", peerAccountId,
              deliveryId: row.origin.deliveryId, contentId: attachment.contentId }))?.url ?? null;
          }}>
          <FileTypeIcon icon={detectFileKind(row.fileName, row.mediaType).icon} />
        </AttachmentThumbnail>
      )}
      fileName={row.fileName}
      mediaType={row.mediaType}
      meta={[
        scopedFileKind(row.fileName, row.mediaType),
        formatBytes(row.sizeBytes, localeTag, messages.common.units),
      ]
        .filter((part) => part.length > 0)
        .join(" \u{b7} ")}
      detail={detail}
      state={state}
      stateLabel={stateLabels[state]}
      reason={shown.state === "failed" && shown.failure !== null ? files.errorMessage(shown.failure) : null}
      primaryLabel={state === "available" ? text.openFile(row.fileName) : text.downloadFile(row.fileName)}
      onPrimary={state === "available" ? onOpen : () => void dmTransfers.download(target)}
      save={
        state === "available"
          ? { label: text.saveFile(row.fileName), busy: saving, onSave: () => void save() }
          : null
      }
      show={show}
      jumpNote={showInChat.note(row.key, text)}
    />
  );
}
