// The shared-content panel of a Space channel (test round 1, T23): the media, files and links its
// members shared, read from the channel's projection on this device (`scoped_shared_content`,
// behind the channel's access gate). A file opens in the viewer when the device holds it and is
// fetched otherwise, as the channel's own message cards do; the panel keeps what it fetched itself
// (a card in the timeline learns through the channel's invalidation). A link asks before it opens,
// and "Show in chat" hands the message to the channel, which loads older pages until it is there.

import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { scopedSharedContent } from "../../../bridge/dmAttachmentsBridge";
import { storedAttachmentThumbnail } from "../../../bridge/attachmentThumbnailsBridge";
import { formatBytes } from "../../../i18n/format";
import { useI18n } from "../../../i18n/I18nProvider";
import { toast } from "../../../shared/ui/overlay/toast";
import { AttachmentViewer } from "../../../shared/ui/viewer/AttachmentViewer";
import { AttachmentThumbnail } from "../../../shared/ui/viewer/AttachmentThumbnail";
import { detectFileKind } from "../../../shared/files/fileKind";
import { FileTypeIcon } from "../../../shared/ui/viewer/FileTypeIcon";
import { useLinkOpener } from "../../messageBody/linkOpen";
import {
  scopedAttachmentViewerSource,
  scopedFileKind,
} from "../../scopedSpaces/ScopedMessageAttachmentView";
import {
  downloadScopedAttachment,
  saveScopedAttachment,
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
import { useShowInChat, type ShowResult } from "./useShowInChat";

/** What a fetch the panel started stands at. */
type Local = { kind: "downloading" } | { kind: "available" } | { kind: "failed"; code: string };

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
  naming,
  signal,
  onShow,
  onClose,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
  naming: ScopedAuthorNaming;
  /** Changes when one of the channel's newest messages shares a file or a link (`scopedSharedSignal`). */
  signal: string | null;
  /** Loads the message with this create operation into the channel and highlights it. */
  onShow(createOperationId: string): Promise<ScopedJumpOutcome>;
  onClose(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.sharedContent;
  const files = messages.dmFiles;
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

  const time = useMemo(() => new Intl.DateTimeFormat(localeTag, { dateStyle: "medium" }), [localeTag]);
  const showInChat = useShowInChat();
  const openLink = useLinkOpener(naming.localAccountId);
  const root = useRef<HTMLDivElement>(null);
  const [viewing, setViewing] = useState<{ row: ScopedSharedFileRow; open: boolean } | null>(null);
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
          ),
    [spaceId, channelId, viewing?.row],
  );

  // What the panel fetched itself, by file; a fetch running is never started twice.
  const [local, setLocal] = useState<ReadonlyMap<string, Local>>(() => new Map());
  const running = useRef(new Set<string>());
  function remember(originOperationId: string, entry: Local): void {
    setLocal((held) => new Map(held).set(originOperationId, entry));
  }
  async function download(row: ScopedSharedFileRow): Promise<boolean> {
    const id = row.origin.attachment.originOperationId;
    if (running.current.has(id)) return false;
    running.current.add(id);
    remember(id, { kind: "downloading" });
    const result = await downloadScopedAttachment(spaceId, channelId, row.origin.createOperationId, id);
    running.current.delete(id);
    remember(id, result.ok ? { kind: "available" } : { kind: "failed", code: result.errorCode });
    return result.ok;
  }
  async function save(
    row: ScopedSharedFileRow,
  ): Promise<{ ok: true; destination: string | null } | { ok: false; code: string }> {
    const result = await saveScopedAttachment(
      spaceId,
      channelId,
      row.origin.createOperationId,
      row.origin.attachment.originOperationId,
    );
    return result.ok ? result : { ok: false, code: result.errorCode };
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
    <div ref={root} data-scope="shared-content" data-part="host">
      <SharedContentPanel
        scope="channel"
        title={text.titleChannel(channelName)}
        content={content}
        hidden={hidden}
        onClose={onClose}
        renderRow={(row, layout) =>
          row.kind === "file" ? (
            <ScopedSharedFile
              row={row}
              layout={layout}
              detail={detail(row)}
              held={local.get(row.origin.attachment.originOperationId)}
              show={show(row, row.fileName)}
              jumpNote={showInChat.note(row.key, text)}
              onOpen={() => setViewing({ row, open: true })}
              onDownload={() => void download(row)}
              thumbnail={layout !== "tile" ? undefined : (
                <AttachmentThumbnail identity={`${naming.localAccountId}:${spaceId}:${channelId}:${row.key}`}
                  fileName={row.fileName} mediaType={row.mediaType} sizeBytes={row.sizeBytes}
                  enabled={local.get(row.origin.attachment.originOperationId)?.kind === "available" ||
                    row.origin.attachment.state === "available" ||
                    (!local.has(row.origin.attachment.originOperationId) && row.origin.attachment.state === "not_downloaded")}
                  available={local.get(row.origin.attachment.originOperationId)?.kind === "available" ||
                    row.origin.attachment.state === "available"}
                  load={async (live) => {
                    if (row.origin.attachment.state !== "available" &&
                      local.get(row.origin.attachment.originOperationId)?.kind !== "available" && !(await download(row))) {
                      throw new Error("attachment_thumbnail_download_failed");
                    }
                    if (!live()) return null;
                    return (await storedAttachmentThumbnail({ kind: "spaceChannel", spaceId, channelId,
                      createOperationId: row.origin.createOperationId,
                      originOperationId: row.origin.attachment.originOperationId }))?.url ?? null;
                  }}>
                  <FileTypeIcon icon={detectFileKind(row.fileName, row.mediaType).icon} />
                </AttachmentThumbnail>
              )}
              onSave={async () => {
                const result = await save(row);
                if (!result.ok) {
                  toast.show({ tone: "danger", title: messages.scopedSpaces.errorMessage(result.code) });
                } else if (result.destination !== null) {
                  toast.show({ tone: "positive", title: files.saved(result.destination) });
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
          onSave={async () => {
            const result = await save(viewing.row);
            return result.ok
              ? { ok: true, destination: result.destination }
              : { ok: false, message: messages.scopedSpaces.errorMessage(result.code) };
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
  const state: SharedFileState =
    held?.kind === "downloading"
      ? "downloading"
      : held?.kind === "available" || attachment.state === "available"
        ? "available"
        : held?.kind === "failed"
          ? "failed"
          : attachment.state === "not_downloaded"
            ? "downloadable"
            : attachment.state === "pending"
              ? "waiting"
              : "unavailable";
  const stateLabels: Record<SharedFileState, string> = {
    available: text.onDevice,
    downloadable: text.notOnDevice,
    downloading: messages.dmFiles.downloading,
    failed: text.notOnDevice,
    waiting: text.waiting,
    unavailable: messages.scopedSpaces.attachmentUnavailable,
  };
  return (
    <SharedFileItem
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
                void onSave().finally(() => setSaving(false));
              },
            }
          : null
      }
      show={show}
      jumpNote={jumpNote}
    />
  );
}
