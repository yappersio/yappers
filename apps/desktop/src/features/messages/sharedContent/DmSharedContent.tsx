// The shared-content panel of a direct conversation (test round 1, T23): the media, files and links
// its two people exchanged, read from what this device holds (`dm_shared_content`), so it works
// offline. A file shows the state the rest of the app shows (`effectiveDmAttachment`): a click
// opens a file the device holds in the viewer and fetches one it does not (from the sender's
// device, through the same transfer store the message cards use); a link asks before it opens;
// "Show in chat" scrolls the conversation to the message.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { dmExportAttachment, dmSharedContent, type DmAttachmentSnapshot } from "../../../bridge/dmAttachmentsBridge";
import { mobileAttachmentRuntime, viewMobileExport } from "../../../shared/platform/mobileAttachmentActions";
import { loadStoredAttachmentImage } from "../../../shared/ui/viewer/attachmentImageLoader";
import { attachmentSafetyKey } from "../../../bridge/attachmentSafetyBridge";
import { formatBytes } from "../../../i18n/format";
import { useI18n } from "../../../i18n/I18nProvider";
import { AttachmentViewer } from "../../../shared/ui/viewer/AttachmentViewer";
import { AttachmentThumbnail } from "../../../shared/ui/viewer/AttachmentThumbnail";
import { detectFileKind } from "../../../shared/files/fileKind";
import { attachmentMetadataSnapshot } from "../../../shared/files/attachmentSafety";
import { FileTypeIcon } from "../../../shared/ui/viewer/FileTypeIcon";
import { toast } from "../../../shared/ui/overlay/toast";
import { useConfirm } from "../../../shared/ui/overlay/useConfirm";
import { attachmentSaveError, saveAttachmentSafely } from "../../../shared/ui/viewer/attachmentActions";
import { useAttachmentActionTarget, useAttachmentSafety } from "../../../shared/ui/viewer/useAttachmentSafety";
import { dmWaitingLine } from "../../downloads/downloadText";
import { useLinkOpener } from "../../messageBody/linkOpen";
import { scopedFileKind } from "../../scopedSpaces/ScopedMessageAttachmentView";
import { dmFetchRetryable } from "../dmAttachmentModel";
import { dmTransfers, effectiveDmAttachment, useDmTransfer, type DmFileTarget } from "../dmAttachmentStore";
import { dmAttachmentViewerSource } from "../DmAttachmentView";
import { conversationKey, useConversationEntry } from "../conversationStore";
import { showDmMessage, type DmShowOutcome } from "../dmJump";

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
  onBack,
  onShowMessage,
}: {
  accountId: string;
  peerAccountId: string;
  peerName: string;
  /** Back to the column's own view; absent in a Canvas window of its own (`SharedContentPanel`). */
  onBack?(): void;
  /** Embedded tools may open/focus the conversation before reporting the jump as shown. */
  onShowMessage?(deliveryId: string): Promise<DmShowOutcome>;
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

  // How the loaded messages show their files now: a file the app fetched by itself is here before
  // the panel reads its pages again.
  const current = useMemo(() => new Map<string, DmAttachmentSnapshot>(entry.messages.flatMap((message) =>
    message.attachments.map((file) => [`${message.deliveryId}:${file.contentId}`, file] as const))), [entry.messages]);

  const time = useMemo(() => new Intl.DateTimeFormat(localeTag, { dateStyle: "medium" }), [localeTag]);
  const showInChat = useShowInChat();
  const openLink = useLinkOpener(accountId);
  const root = useRef<HTMLDivElement>(null);
  const sourceVersions = useRef(new Map<string, string>());
  const [viewing, setViewing] = useState<{ row: DmSharedFileRow; open: boolean } | null>(null);
  const viewingTarget = useAttachmentActionTarget(accountId, viewing === null ? `${conversation}:none` : attachmentSafetyKey(accountId, { kind: "directMessage", peerAccountId, deliveryId: viewing.row.origin.deliveryId, contentId: viewing.row.origin.attachment.contentId }, attachmentMetadataSnapshot(viewing.row.origin.attachment)));
  // Another conversation, or an emptied one, brings no file of the last one's to the viewer.
  useEffect(() => setViewing(null), [content]);
  const viewerSource = useMemo(
    () =>
      viewing === null
        ? null
        : dmAttachmentViewerSource(peerAccountId, viewing.row.origin.deliveryId, viewing.row.origin.attachment,
            { accountId, senderName: viewing.row.origin.direction === "outgoing" ? text.fromYou : peerName,
              actionTarget: { key: viewingTarget.key, isCurrent: () => viewingTarget.isCurrent() && sourceVersions.current.get(viewing.row.key) === viewingTarget.key } }),
    [accountId, peerAccountId, viewing?.row, text.fromYou, peerName, viewingTarget],
  );

  const detail = (row: DmSharedRow): SharedDetail => ({
    who: row.origin.direction === "outgoing" ? text.fromYou : peerName,
    when: time.format(row.createdAtMs),
  });

  const show = (row: DmSharedRow, name: string): SharedShowAction => ({
    label: text.showInChatFor(name),
    busy: showInChat.busy(row.key),
    onShow: () =>
      showInChat.run(row.key, () => onShowMessage ? onShowMessage(row.origin.deliveryId) : showDmMessage(accountId, peerAccountId, row.origin.deliveryId)),
  });

  return (
    <div ref={root} data-scope="shared-content" data-part="host"
      className="hub-has-scope hub-scope-shared-content hub-has-part hub-part-host"
    >
      <SharedContentPanel
        scope="dm"
        title={text.titleDm(peerName)}
        titleName={peerName}
        content={content}
        onBack={onBack}
        renderRow={(row, layout) =>
          row.kind === "file" ? (
            <DmSharedFile
              row={row}
              layout={layout}
              accountId={accountId}
              peerAccountId={peerAccountId}
              detail={detail(row)}
              versions={sourceVersions.current}
              show={show(row, row.fileName)}
              showInChat={showInChat}
              current={current.get(row.key)}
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
          onSystemOpen={mobileAttachmentRuntime() ? (expected, mime) => viewMobileExport(() => dmExportAttachment(
            peerAccountId, viewing.row.origin.deliveryId, viewing.row.origin.attachment.contentId, expected),
            expected, () => viewerSource.actionTarget?.isCurrent() !== false, mime) : undefined}
          received={viewing.row.origin.direction === "incoming"}
          onSave={async (expected) => {
            const outcome = await dmTransfers.save({
              accountId,
              peerAccountId,
              deliveryId: viewing.row.origin.deliveryId,
              contentId: viewing.row.origin.attachment.contentId,
            }, expected, () => viewerSource.actionTarget?.isCurrent() !== false);
            if (outcome.kind === "failed") {
              return { ok: false, message: attachmentSaveError(outcome.code, messages.dmFiles.errorMessage(outcome.code), messages.viewer.safety) };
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
  versions,
  show,
  showInChat,
  current,
  onOpen,
}: {
  row: DmSharedFileRow;
  layout: "tile" | "row";
  accountId: string;
  peerAccountId: string;
  detail: SharedDetail;
  versions: Map<string, string>;
  show: SharedShowAction;
  showInChat: ShowInChat;
  /** The file as its loaded message shows it; undefined while the message is not loaded. */
  current?: DmAttachmentSnapshot;
  onOpen(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.sharedContent;
  const files = messages.dmFiles;
  const confirm = useConfirm();
  const attachment = row.origin.attachment;
  const [saving, setSaving] = useState(false);
  const target: DmFileTarget = { accountId, peerAccountId, deliveryId: row.origin.deliveryId, contentId: attachment.contentId };
  const expected = attachmentMetadataSnapshot(attachment);
  const shown = effectiveDmAttachment(current ?? attachment, useDmTransfer(target, expected));
  const retryable = shown.failure === null || dmFetchRetryable(shown.failure);
  const state: SharedFileState =
    shown.state === "available"
      ? "available"
      : shown.state === "downloading"
        ? "downloading"
        : shown.state === "waiting"
          ? "waiting"
          : shown.state === "failed"
            ? retryable
              ? "failed"
              : "unavailable"
            : "downloadable";
  const safetyRoot = useRef<HTMLDivElement | null>(null);
  const actionTarget = useAttachmentActionTarget(accountId, attachmentSafetyKey(accountId, { kind: "directMessage", peerAccountId, deliveryId: row.origin.deliveryId, contentId: shown.contentId }, attachmentMetadataSnapshot(attachment)));
  versions.set(row.key, actionTarget.key);
  const source = useMemo(() => dmAttachmentViewerSource(peerAccountId, row.origin.deliveryId, attachment,
    { accountId, senderName: detail.who, actionTarget }), [accountId, peerAccountId, row.origin.deliveryId, attachment, detail.who, actionTarget]);
  const safety = useAttachmentSafety(source, state === "available", safetyRoot);
  useLayoutEffect(() => setSaving(false), [actionTarget.key]);

  async function save() {
    setSaving(true);
    const outcome = await saveAttachmentSafely({ source, confirm, text: messages.viewer.safety, save: async (expected) => {
      const result = await dmTransfers.save(target, expected, () => source.actionTarget?.isCurrent() !== false);
      return result.kind === "failed" ? { ok: false, message: attachmentSaveError(result.code, files.errorMessage(result.code), messages.viewer.safety) }
        : { ok: true, destination: result.kind === "saved" ? result.destination : null };
    } });
    if (source.actionTarget?.isCurrent() === false) return;
    setSaving(false);
    if (outcome.ok && outcome.destination !== null) toast.show({ tone: "positive", title: mobileAttachmentRuntime() ? messages.viewer.mobileSaved : files.saved(outcome.destination),
      description: row.origin.direction === "incoming" ? messages.viewer.safety.trust : undefined });
    else if (!outcome.ok) toast.show({ tone: "danger", title: outcome.message });
  }

  const stateLabels: Record<SharedFileState, string> = {
    available: text.onDevice,
    downloadable: text.notOnDevice,
    downloading: files.downloading,
    failed: text.notOnDevice,
    waiting: dmWaitingLine(detail.who, row.origin.direction === "incoming", messages.downloads),
    unavailable: messages.scopedSpaces.attachmentUnavailable,
  };
  return (
    <SharedFileItem
      safety={safety}
      rootRef={safetyRoot}
      layout={layout}
      thumbnail={layout !== "tile" ? undefined : (
        <AttachmentThumbnail identity={`${accountId}:${peerAccountId}:${row.key}`} fileName={row.fileName}
          mediaType={row.mediaType} sizeBytes={row.sizeBytes} enabled={state === "available"}
          available={state === "available"}
          // The tile shows the file only while its row still names the current source and account.
          load={(live) => loadStoredAttachmentImage(attachment,
            { kind: "directMessage", peerAccountId, deliveryId: row.origin.deliveryId,
              contentId: attachment.contentId },
            () => live() && actionTarget.isCurrent(), true)}>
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
      triesWaiting
      reason={shown.state === "failed" && shown.failure !== null ? files.errorMessage(shown.failure) : null}
      primaryLabel={state === "available" ? text.openFile(row.fileName) : text.downloadFile(row.fileName)}
      onPrimary={state === "available" ? onOpen : () => void dmTransfers.download(target, "manual", attachmentMetadataSnapshot(source))}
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
