// The shared-content panel of a Space channel (test round 1, T23): the media, files and links its
// members shared, read from the channel's projection on this device (`scoped_shared_content`,
// behind the channel's access gate). A file opens in the viewer when the device holds it and is
// fetched otherwise, as the channel's own message cards do; the panel keeps what it fetched itself
// (a card in the timeline learns through the channel's invalidation). A link asks before it opens,
// and "Show in chat" hands the message to the channel, which loads older pages until it is there.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useStore } from "zustand";

import { listenForInvalidations } from "../../../bridge/stateEvents";
import type { ScopedMessageAttachment } from "../../../bridge/scopedMessageDto";
import { scopedSharedContent } from "../../../bridge/dmAttachmentsBridge";
import { scopedExportAttachment } from "../../../bridge/scopedAttachmentsBridge";
import { mobileAttachmentRuntime, viewMobileExport } from "../../../shared/platform/mobileAttachmentActions";
import { loadStoredAttachmentImage } from "../../../shared/ui/viewer/attachmentImageLoader";
import { attachmentSafetyKey } from "../../../bridge/attachmentSafetyBridge";
import { formatBytes } from "../../../i18n/format";
import { useI18n } from "../../../i18n/I18nProvider";
import { toast } from "../../../shared/ui/overlay/toast";
import { useConfirm } from "../../../shared/ui/overlay/useConfirm";
import { attachmentSaveError, saveAttachmentSafely, type AttachmentSaveResult } from "../../../shared/ui/viewer/attachmentActions";
import { useAttachmentActionTarget, useAttachmentSafety } from "../../../shared/ui/viewer/useAttachmentSafety";
import type { ViewerSource } from "../../../shared/ui/viewer/previewContent";
import { AttachmentViewer } from "../../../shared/ui/viewer/AttachmentViewer";
import { AttachmentThumbnail } from "../../../shared/ui/viewer/AttachmentThumbnail";
import { detectFileKind } from "../../../shared/files/fileKind";
import { attachmentMetadataKey, attachmentMetadataSnapshot, type ExpectedAttachmentMetadata } from "../../../shared/files/attachmentSafety";
import { FileTypeIcon } from "../../../shared/ui/viewer/FileTypeIcon";
import { useLinkOpener } from "../../messageBody/linkOpen";
import {
  scopedAttachmentViewerSource,
  scopedFileKind,
} from "../../scopedSpaces/ScopedMessageAttachmentView";
import {
  downloadScopedAttachment,
  saveScopedAttachment,
  type ScopedAttachmentDownloadResult,
} from "../../scopedSpaces/scopedAttachmentReceiveActions";
import type { ScopedJumpOutcome } from "../../scopedSpaces/scopedSearchJump";
import {
  scopedAuthor,
  scopedBlockedAuthors,
  type ScopedAuthorNaming,
} from "../../scopedSpaces/scopedTimelineAdapter";

import { SharedContentPanel } from "./SharedContentPanel";
import { createSharedContent } from "./sharedContentController";
import {
  SharedFileItem,
  SharedLinkItem,
  type SharedDetail,
  type SharedFileState,
  type SharedJumpNote,
  type SharedShowAction,
} from "./SharedItems";
import {
  scopedRowHidden,
  scopedSharedRows,
  type ScopedSharedFileRow,
  type ScopedSharedRow,
} from "./sharedRows";
import type { SharedContentKind } from "./sharedContentModel";
import { useShowInChat, type ShowResult } from "./useShowInChat";

/**
 * What a fetch the panel started stands at. One that waits for a device that has the file says so
 * only until the host is read again: from then on the row itself says how the file stands.
 */
type Local = { kind: "downloading" } | { kind: "available" } | { kind: "failed"; code: string }
  | { kind: "waiting"; read: ScopedMessageAttachment };

/** A departed owner drops only its exact request key, including retained Activity state. */
export function completeScopedSharedDownload(
  held: ReadonlyMap<string, Local>,
  key: string,
  result: ScopedAttachmentDownloadResult,
  current: boolean,
  read: ScopedMessageAttachment,
): ReadonlyMap<string, Local> {
  const next = new Map(held);
  if (!current || (!result.ok && result.cancelled === true)) next.delete(key);
  else if (!result.ok) next.set(key, { kind: "failed", code: result.errorCode });
  else next.set(key, result.waiting ? { kind: "waiting", read } : { kind: "available" });
  return next;
}

/** How a file of the panel stands: the channel's word on it, unless the panel's own fetch knows better. */
export function scopedSharedFileState(attachment: ScopedMessageAttachment, held: Local | undefined): SharedFileState {
  if (held?.kind === "available" || attachment.state === "available") return "available";
  if (held?.kind === "downloading" || held?.kind === "failed") return held.kind;
  if (held?.kind === "waiting" && held.read === attachment) return "waiting";
  if (attachment.state === "not_downloaded") return "downloadable";
  return attachment.state === "pending" || attachment.state === "waiting" ? "waiting" : "unavailable";
}

/** How a jump of the channel ended, in the panel's words (pure). */
export function scopedShowResult(outcome: ScopedJumpOutcome): ShowResult {
  switch (outcome) {
    case "loaded":
      return "shown";
    case "notLoaded":
      return "further";
    case "missing":
    case "failed":
    case "stale":
      return outcome;
  }
}

export function ScopedSharedContent({
  spaceId,
  channelId,
  channelName,
  group = false,
  kind,
  naming,
  signal,
  onShow,
  onBack,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
  group?: boolean;
  /** One kind only, inside the group info dialog's tabs (`SharedContentPanel`'s `kind`). */
  kind?: SharedContentKind;
  naming: ScopedAuthorNaming;
  /** Changes when one of the channel's newest messages shares a file or a link (`scopedSharedSignal`). */
  signal: string | null;
  /** Loads the message with this create operation into the channel and highlights it. */
  onShow(createOperationId: string): Promise<ScopedJumpOutcome>;
  /** Back to the column's own view; absent in a Canvas window of its own (`SharedContentPanel`). */
  onBack?(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.sharedContent;
  const files = messages.dmFiles;
  const confirm = useConfirm();
  const panelTarget = useAttachmentActionTarget(naming.localAccountId, `${naming.localAccountId}:${spaceId}:${channelId}`);
  // A blocked author's files and links stay out of the panel, as the timeline collapses their
  // messages. Who is blocked comes from the contacts, current after a Block or an Unblock; the
  // rows stay read, so an unblock brings them back at once.
  const blockedAuthors = useMemo(() => scopedBlockedAuthors(naming.contacts), [naming.contacts]);
  const hidden = useMemo(() => scopedRowHidden(blockedAuthors), [blockedAuthors]);
  const hiddenNow = useRef(hidden);
  hiddenNow.current = hidden;
  const content = useMemo(
    () =>
      createSharedContent<ScopedSharedRow>({
        load: async (kind, cursor, limit) =>
          scopedSharedRows(await scopedSharedContent(spaceId, channelId, kind, cursor, limit)),
        // Read at each page, so a block while the panel is open counts from the next one.
        hidden: (row) => hiddenNow.current(row),
      }),
    [spaceId, channelId],
  );

  // A file or a link that arrived (or was sent) meanwhile reads in again at the top.
  const seen = useRef({ content, signal });
  useEffect(() => {
    const before = seen.current;
    seen.current = { content, signal };
    if (before.content === content && before.signal !== signal) content.refreshNewest();
  }, [content, signal]);

  // A waiting file arrives, or its wait ends, without a new message: the channel's change says so.
  const waiting = useStore(content.store, ({ kinds }) => [...kinds.media.rows, ...kinds.files.rows].some(
    (row) => row.kind === "file" && row.origin.attachment.state === "waiting"));
  useEffect(() => {
    if (!waiting) return undefined;
    let live = true;
    let stop: (() => void) | undefined;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== naming.localAccountId) return;
      if (event.full || event.scopes.some((scope) => scope.kind === "spaceChannel"
        && scope.spaceId === spaceId && scope.channelId === channelId)) content.refreshNewest();
    }).then((unlisten) => {
      if (live) stop = unlisten;
      else unlisten();
    }, () => undefined);
    return () => {
      live = false;
      stop?.();
    };
  }, [waiting, content, spaceId, channelId, naming.localAccountId]);

  const time = useMemo(() => new Intl.DateTimeFormat(localeTag, { dateStyle: "medium" }), [localeTag]);
  const showInChat = useShowInChat();
  const openLink = useLinkOpener(naming.localAccountId);
  const root = useRef<HTMLDivElement>(null);
  const sourceVersions = useRef(new Map<string, string>());
  const [viewing, setViewing] = useState<{ row: ScopedSharedFileRow; open: boolean } | null>(null);
  const viewingTarget = useAttachmentActionTarget(naming.localAccountId, viewing === null ? `${spaceId}:${channelId}:none` : attachmentSafetyKey(naming.localAccountId, { kind: "spaceChannel", spaceId, channelId, createOperationId: viewing.row.origin.createOperationId, originOperationId: viewing.row.origin.attachment.originOperationId }, attachmentMetadataSnapshot(viewing.row.origin.attachment)));
  // Another channel brings no file of the last one's to the viewer, and neither does an author
  // blocked (here or on another device) since it opened.
  useEffect(() => setViewing(null), [content]);
  useEffect(() => {
    if (viewing !== null && hidden(viewing.row)) setViewing(null);
  }, [hidden, viewing]);
  const viewerSource = useMemo(
    () =>
      viewing === null
        ? null
        : scopedAttachmentViewerSource(
            spaceId,
            channelId,
            viewing.row.origin.createOperationId,
            viewing.row.origin.attachment,
            { accountId: naming.localAccountId, senderName: scopedAuthor(viewing.row.origin.authorAccountId, naming).name,
              actionTarget: { key: viewingTarget.key, isCurrent: () => viewingTarget.isCurrent() && sourceVersions.current.get(viewing.row.key) === viewingTarget.key } },
          ),
    [spaceId, channelId, viewing?.row, naming, viewingTarget],
  );

  // What the panel fetched itself, by file; a fetch running is never started twice.
  const [local, setLocal] = useState<ReadonlyMap<string, Local>>(() => new Map());
  const running = useRef(new Set<string>());
  function localKey(row: ScopedSharedFileRow): string {
    return JSON.stringify([naming.localAccountId, spaceId, channelId, row.origin.createOperationId,
      row.origin.attachment.originOperationId, attachmentMetadataKey(row.origin.attachment)]);
  }
  function remember(originOperationId: string, entry: Local): void {
    setLocal((held) => new Map(held).set(originOperationId, entry));
  }
  async function download(row: ScopedSharedFileRow): Promise<boolean> {
    const key = localKey(row);
    const source = sourceFor(row);
    const expected = attachmentMetadataSnapshot(source);
    if (running.current.has(key) || source.actionTarget?.isCurrent() === false) return false;
    running.current.add(key);
    remember(key, { kind: "downloading" });
    const result = await downloadScopedAttachment(spaceId, channelId, row.origin.createOperationId,
      row.origin.attachment.originOperationId, "manual", expected);
    running.current.delete(key);
    const current = source.actionTarget?.isCurrent() !== false;
    setLocal((held) => completeScopedSharedDownload(held, key, result, current, row.origin.attachment));
    if (!current || !result.ok) return false;
    if (result.waiting) content.refreshNewest();
    return !result.waiting;
  }
  async function save(
    row: ScopedSharedFileRow,
    expected: ExpectedAttachmentMetadata,
  ): Promise<AttachmentSaveResult> {
    const source = sourceFor(row);
    const result = await saveScopedAttachment(
      spaceId,
      channelId,
      row.origin.createOperationId,
      row.origin.attachment.originOperationId,
      expected,
      () => source.actionTarget?.isCurrent() !== false,
    );
    return result.ok ? result : { ok: false, message: attachmentSaveError(result.errorCode, messages.scopedSpaces.errorMessage(result.errorCode), messages.viewer.safety) };
  }

  function sourceFor(row: ScopedSharedFileRow): ViewerSource {
    const key = attachmentSafetyKey(naming.localAccountId, { kind: "spaceChannel", spaceId, channelId, createOperationId: row.origin.createOperationId, originOperationId: row.origin.attachment.originOperationId }, attachmentMetadataSnapshot(row.origin.attachment));
    sourceVersions.current.set(row.key, key);
    return scopedAttachmentViewerSource(spaceId, channelId, row.origin.createOperationId, row.origin.attachment,
      { accountId: naming.localAccountId, senderName: scopedAuthor(row.origin.authorAccountId, naming).name,
        actionTarget: { key, isCurrent: () => panelTarget.isCurrent() && !hiddenNow.current(row) && sourceVersions.current.get(row.key) === key } });
  }

  const detail = (row: ScopedSharedRow): SharedDetail => ({
    who: scopedAuthor(row.origin.authorAccountId, naming).name,
    when: time.format(row.createdAtMs),
  });

  const show = (row: ScopedSharedRow, name: string): SharedShowAction => ({
    label: text.showInChatFor(name),
    busy: showInChat.busy(row.key),
    onShow: () =>
      showInChat.run(row.key, async () => scopedShowResult(await onShow(row.origin.createOperationId))),
  });

  return (
    <div ref={root} data-scope="shared-content" data-part="host"
      className="hub-has-scope hub-scope-shared-content hub-has-part hub-part-host"
    >
      <SharedContentPanel
        scope={group ? "group" : "channel"}
        title={group ? text.titleGroup(channelName) : text.titleChannel(channelName)}
        titleName={channelName}
        content={content}
        hidden={hidden}
        kind={kind}
        onBack={onBack}
        renderRow={(row, layout) =>
          row.kind === "file" ? (
            <ScopedSharedFile
              source={sourceFor(row)}
              row={row}
              layout={layout}
              detail={detail(row)}
              held={local.get(localKey(row))}
              show={show(row, row.fileName)}
              jumpNote={showInChat.note(row.key, text)}
              onOpen={() => setViewing({ row, open: true })}
              onDownload={() => void download(row)}
              thumbnail={layout !== "tile" ? undefined : (
                <AttachmentThumbnail identity={`${naming.localAccountId}:${spaceId}:${channelId}:${row.key}`}
                  fileName={row.fileName} mediaType={row.mediaType} sizeBytes={row.sizeBytes}
                  enabled={local.get(localKey(row))?.kind === "available" ||
                    row.origin.attachment.state === "available"}
                  available={local.get(localKey(row))?.kind === "available" ||
                    row.origin.attachment.state === "available"}
                  // The row's source guard: this account and channel, its author not blocked since.
                  load={(live) => {
                    const source = sourceFor(row);
                    return loadStoredAttachmentImage(row.origin.attachment, { kind: "spaceChannel", spaceId, channelId,
                      createOperationId: row.origin.createOperationId,
                      originOperationId: row.origin.attachment.originOperationId },
                      () => live() && source.actionTarget?.isCurrent() !== false, true);
                  }}>
                  <FileTypeIcon icon={detectFileKind(row.fileName, row.mediaType).icon} />
                </AttachmentThumbnail>
              )}
              onSave={async () => {
                const source = sourceFor(row);
                const result = await saveAttachmentSafely({ source, confirm, text: messages.viewer.safety, save: (expected) => save(row, expected) });
                if (source.actionTarget?.isCurrent() === false) return;
                if (!result.ok) {
                  toast.show({ tone: "danger", title: result.message });
                } else if (result.destination !== null) {
                  toast.show({ tone: "positive", title: mobileAttachmentRuntime() ? messages.viewer.mobileSaved : files.saved(result.destination),
                    description: row.origin.authorAccountId !== naming.localAccountId ? messages.viewer.safety.trust : undefined });
                }
              }}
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
          onSystemOpen={mobileAttachmentRuntime() ? (expected, mime) => viewMobileExport(() => scopedExportAttachment(
            spaceId, channelId, viewing.row.origin.createOperationId, viewing.row.origin.attachment.originOperationId, expected),
            expected, () => viewerSource.actionTarget?.isCurrent() !== false, mime) : undefined}
          received={viewing.row.origin.authorAccountId !== naming.localAccountId}
          onSave={async (expected) => {
            const result = await save(viewing.row, expected);
            return result;
          }}
          focusFallback={() =>
            root.current?.querySelector<HTMLElement>('[data-scope="shared-item"][data-part="primary"]') ?? null
          }
        />
      )}
    </div>
  );
}

/** One shared file of the channel: its state on the channel's message, unless the panel fetched it. */
function ScopedSharedFile({
  source,
  row,
  layout,
  detail,
  held,
  show,
  jumpNote,
  onOpen,
  onDownload,
  onSave,
  thumbnail,
}: {
  source: ViewerSource;
  row: ScopedSharedFileRow;
  layout: "tile" | "row";
  detail: SharedDetail;
  held: Local | undefined;
  show: SharedShowAction;
  jumpNote: SharedJumpNote | null;
  onOpen(): void;
  onDownload(): void;
  onSave(): Promise<void>;
  thumbnail?: ReactNode;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.sharedContent;
  const [saving, setSaving] = useState(false);
  const attachment = row.origin.attachment;
  const state = scopedSharedFileState(attachment, held);
  const stateLabels: Record<SharedFileState, string> = {
    available: text.onDevice,
    downloadable: text.notOnDevice,
    downloading: messages.dmFiles.downloading,
    failed: text.notOnDevice,
    waiting: text.waiting,
    unavailable: messages.scopedSpaces.attachmentUnavailable,
  };
  const safetyRoot = useRef<HTMLDivElement | null>(null);
  const safety = useAttachmentSafety(source, state === "available", safetyRoot);
  useLayoutEffect(() => setSaving(false), [source.actionTarget?.key]);
  return (
    <SharedFileItem
      safety={safety}
      rootRef={safetyRoot}
      layout={layout}
      thumbnail={thumbnail}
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
      reason={held?.kind === "failed" ? messages.scopedSpaces.errorMessage(held.code) : null}
      primaryLabel={state === "available" ? text.openFile(row.fileName) : text.downloadFile(row.fileName)}
      onPrimary={state === "available" ? onOpen : onDownload}
      save={
        state === "available"
          ? {
              label: text.saveFile(row.fileName),
              busy: saving,
              onSave: () => {
                setSaving(true);
                void onSave().finally(() => {
                  if (source.actionTarget?.isCurrent() !== false) setSaving(false);
                });
              },
            }
          : null
      }
      show={show}
      jumpNote={jumpNote}
    />
  );
}
