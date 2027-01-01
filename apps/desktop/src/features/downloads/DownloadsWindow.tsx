// The Downloads window (test 0.0.1 #12), built as the Notifications one is (the same dialog,
// groups and rows), listing this session's downloads live: name, progress and speed, where each
// came from and who sent it. A finished one opens in the viewer and saves or shows its saved copy
// in its folder; a running file, DM or Space, can be cancelled. The desktop title bar's button
// (`app/shell/HeaderDownloads.tsx`) opens it; on the phone the sync status does.

import { Download, Eye, FolderOpen, ListX, X } from "lucide-react";
import { useMemo, useState, type RefObject } from "react";
import { useStore } from "zustand";

import { attachmentSafetyKey } from "../../bridge/attachmentSafetyBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { attachmentMetadataSnapshot, dangerousAttachmentName, visibleAttachmentName, type ExpectedAttachmentMetadata } from "../../shared/files/attachmentSafety";
import { detectFileKind } from "../../shared/files/fileKind";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { revealAttachmentSafely, saveAttachmentSafely, attachmentSaveError } from "../../shared/ui/viewer/attachmentActions";
import { AttachmentViewer, type ViewerSaveResult } from "../../shared/ui/viewer/AttachmentViewer";
import { FileTypeIcon } from "../../shared/ui/viewer/FileTypeIcon";
import type { ViewerSource } from "../../shared/ui/viewer/previewContent";
import { useAttachmentActionTarget } from "../../shared/ui/viewer/useAttachmentSafety";
import { dmAttachmentViewerSource } from "../messages/DmAttachmentView";
import { dmTransfers } from "../messages/dmAttachmentStore";
import { scopedAttachmentViewerSource } from "../scopedSpaces/ScopedMessageAttachmentView";
import { cancelScopedAttachmentFetch, saveScopedAttachment } from "../scopedSpaces/scopedAttachmentReceiveActions";
import { clearEndedDownloads, downloadFraction, markDownloadSaved, type DownloadEntry } from "./downloadsStore";
import { downloadSourceLine, downloadStatusLine } from "./downloadText";
import { closeDownloadsWindow, downloadsWindowStore, useListedDownloads } from "./downloadsWindowStore";
import "../../app/notifications/inboxCentre.css";
import "./downloadsMenu.css";

/**
 * The Downloads window, one presentation in both shells: a dialog on desktop, a page on the
 * phone. `trigger` is the button that opened it, where a shell has one (its morph and focus
 * return); the phone opens it from the sync status alone.
 */
export function DownloadsWindow({ accountId, trigger = null }: {
  accountId: string;
  trigger?: RefObject<HTMLButtonElement | null> | null;
}) {
  const { messages } = useI18n();
  const text = messages.downloads;
  const entries = useListedDownloads(accountId);
  const open = useStore(downloadsWindowStore, (state) => state.open);
  const [viewing, setViewing] = useState<{ entry: DownloadEntry; open: boolean } | null>(null);
  const opener = () => trigger?.current ?? null;
  return (
    <>
      <HubDialog
        open={open}
        onClose={closeDownloadsWindow}
        title={text.title}
        closeLabel={messages.common.close}
        size="md"
        mobilePresentation="page"
        morphFrom={opener()}
        initialFocus="close"
        focusFallback={opener}
        contentProps={{ "data-downloads-centre": "", "data-mobile-page": "" }}
      >
        <DownloadsContents accountId={accountId} entries={entries} onOpen={(entry) => {
          closeDownloadsWindow();
          setViewing({ entry, open: true });
        }} />
      </HubDialog>
      {/* Stays mounted once closed, so its window plays its exit. */}
      {viewing !== null && entries.some(entry => entry.key === viewing.entry.key) && (
        <DownloadViewer key={viewing.entry.key} entry={viewing.entry} open={viewing.open}
          onClose={() => setViewing({ ...viewing, open: false })} focusFallback={opener} />
      )}
    </>
  );
}

function DownloadsContents({ accountId, entries, onOpen }: {
  accountId: string;
  entries: readonly DownloadEntry[];
  onOpen(entry: DownloadEntry): void;
}) {
  const { messages } = useI18n();
  const text = messages.downloads;
  const groups = [
    { id: "running", heading: text.running, rows: entries.filter((entry) => entry.state === "running") },
    { id: "ended", heading: text.ended, rows: entries.filter((entry) => entry.state !== "running") },
  ].filter((group) => group.rows.length > 0);
  const total = entries.length;
  let position = 0;
  return (
    <div className="inbox-centre-layout">
      {groups.some((group) => group.id === "ended") && (
        <div className="inbox-toolbar downloads-toolbar">
          <HubIconButton size="sm" label={text.clear} icon={<ListX size={18} />}
            onClick={() => clearEndedDownloads(accountId)} />
        </div>
      )}
      <div className="inbox-scroll" role="feed" aria-label={text.title}>
        {total === 0 ? <p className="inbox-empty">{text.empty}</p> : groups.map((group) => (
          <section key={group.id} aria-label={group.heading}>
            <h3 className="inbox-group">{group.heading}</h3>
            {group.rows.map((entry) => {
              position += 1;
              return <DownloadRow key={entry.key} entry={entry} position={position} total={total}
                onOpen={() => onOpen(entry)} />;
            })}
          </section>
        ))}
      </div>
    </div>
  );
}

/** What the viewer, Save and Show in folder read of a finished download. */
export function useDownloadSource(entry: DownloadEntry): ViewerSource {
  const { messages } = useI18n();
  const metadata = attachmentMetadataSnapshot(entry);
  const file = entry.file;
  const target = file.kind === "dm"
    ? { kind: "directMessage" as const, peerAccountId: file.peerAccountId, deliveryId: file.deliveryId, contentId: file.contentId }
    : { kind: "spaceChannel" as const, spaceId: file.spaceId, channelId: file.channelId,
      createOperationId: file.createOperationId, originOperationId: file.originOperationId };
  const actionTarget = useAttachmentActionTarget(entry.accountId, attachmentSafetyKey(entry.accountId, target, metadata));
  const senderName = entry.senderName.length > 0 ? entry.senderName : messages.viewer.safety.sender;
  return useMemo(() => {
    const context = { accountId: entry.accountId, senderName, actionTarget };
    return file.kind === "dm"
      ? dmAttachmentViewerSource(file.peerAccountId, file.deliveryId, { ...metadata, contentId: file.contentId }, context)
      : scopedAttachmentViewerSource(file.spaceId, file.channelId, file.createOperationId,
        { ...metadata, originOperationId: file.originOperationId, ciphertextBytes: 0, state: "available" }, context);
  }, [entry.key, senderName, actionTarget]);
}

/** Saves a finished download where the reader picks, by its own command; the entry keeps where. */
function useSaveDownload(entry: DownloadEntry, source: ViewerSource) {
  const { messages } = useI18n();
  return async (expected: ExpectedAttachmentMetadata): Promise<ViewerSaveResult> => {
    const isCurrent = () => source.actionTarget?.isCurrent() !== false;
    const file = entry.file;
    let destination: string | null;
    if (file.kind === "dm") {
      const outcome = await dmTransfers.save({ accountId: entry.accountId, peerAccountId: file.peerAccountId,
        deliveryId: file.deliveryId, contentId: file.contentId }, expected, isCurrent);
      if (outcome.kind === "failed") {
        return { ok: false, message: attachmentSaveError(outcome.code, messages.dmFiles.errorMessage(outcome.code), messages.viewer.safety) };
      }
      destination = outcome.kind === "saved" ? outcome.destination : null;
    } else {
      const result = await saveScopedAttachment(file.spaceId, file.channelId, file.createOperationId,
        file.originOperationId, expected, isCurrent);
      if (!result.ok) {
        return { ok: false, message: attachmentSaveError(result.errorCode, messages.scopedSpaces.errorMessage(result.errorCode), messages.viewer.safety) };
      }
      destination = result.destination;
    }
    if (destination !== null) markDownloadSaved(entry.key, destination);
    return { ok: true, destination };
  };
}

function DownloadRow({ entry, position, total, onOpen }: {
  entry: DownloadEntry;
  position: number;
  total: number;
  onOpen(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.downloads;
  const confirm = useConfirm();
  const source = useDownloadSource(entry);
  const save = useSaveDownload(entry, source);
  const [busy, setBusy] = useState(false);
  const done = entry.state === "done";
  const name = visibleAttachmentName(entry.fileName);
  // A friend's own DM file names them once, as the place.
  const sender = entry.source.kind === "dm" && entry.received ? "" : entry.senderName;
  const context = [sender, downloadSourceLine(entry.source, text)]
    .filter((part) => part.length > 0).join(" \u{b7} ");
  const status = downloadStatusLine(entry, localeTag, messages.common.units, text);
  const fraction = downloadFraction(entry);
  const metaId = `download-meta-${position}`;

  async function act(action: () => Promise<unknown>) {
    if (busy) return;
    setBusy(true);
    try { await action(); } finally { setBusy(false); }
  }
  const cancel = () => act(async () => {
    const file = entry.file;
    if (file.kind !== "dm") {
      const result = await cancelScopedAttachmentFetch(file.spaceId, file.channelId, file.originOperationId);
      if (!result.ok) toast.show({ tone: "danger", title: messages.scopedSpaces.errorMessage(result.errorCode) });
      return;
    }
    const outcome = await dmTransfers.cancel({ accountId: entry.accountId, peerAccountId: file.peerAccountId,
      deliveryId: file.deliveryId, contentId: file.contentId }, attachmentMetadataSnapshot(entry));
    if (outcome.kind === "failed") toast.show({ tone: "danger", title: messages.dmFiles.errorMessage(outcome.code) });
  });
  const saveCopy = () => act(async () => {
    const result = await saveAttachmentSafely({ source, confirm, text: messages.viewer.safety, save });
    if (!result.ok) toast.show({ tone: "danger", title: result.message });
    else if (result.destination !== null) toast.show({ tone: "positive", title: messages.dmFiles.saved(result.destination) });
  });
  const reveal = (destination: string) => act(() => revealAttachmentSafely({ source, destination, confirm,
    text: messages.viewer.safety, dangerous: dangerousAttachmentName(entry.fileName),
    onFailure: (message) => toast.show({ tone: "danger", title: message }) }));

  return (
    <article
      tabIndex={0}
      className="inbox-row downloads-row"
      data-download-state={entry.state}
      aria-posinset={position}
      aria-setsize={total}
      aria-label={name}
      aria-describedby={metaId}
      onClick={(event) => {
        if (!done || (event.target as Element).closest("button")) return;
        onOpen();
      }}
      onKeyDown={(event) => {
        if (done && event.key === "Enter" && event.target === event.currentTarget) {
          event.preventDefault();
          onOpen();
        }
      }}
    >
      <span className="inbox-row-avatar" aria-hidden="true">
        <FileTypeIcon icon={detectFileKind(entry.fileName, entry.mediaType).icon} />
      </span>
      <div className="inbox-row-copy">
        <HubTooltip kind="truncation" content={name}>
          <bdi className="inbox-title downloads-name" data-truncate="" data-user-text="" dir="auto">{name}</bdi>
        </HubTooltip>
        <div id={metaId} className="inbox-meta">
          <HubTooltip kind="truncation" content={context}>
            <span className="inbox-context" data-truncate="" data-user-text="" dir="auto">{context}</span>
          </HubTooltip>
          {status.length > 0 && <>
            <span className="inbox-meta-divider" aria-hidden="true">{"\u{b7}"}</span>
            <span className="downloads-status" data-numeric="">{status}</span>
          </>}
        </div>
        {entry.state === "running" && (
          <HubProgress className="downloads-progress" value={fraction ?? undefined} label={name} />
        )}
      </div>
      <div className="inbox-row-actions">
        {entry.state === "running" && (
          <HubIconButton size="sm" label={`${text.cancel}: ${name}`} icon={<X size={16} aria-hidden="true" />}
            disabled={busy} onClick={() => void cancel()} />
        )}
        {done && (
          <HubIconButton size="sm" label={`${text.open}: ${name}`} icon={<Eye size={16} aria-hidden="true" />}
            onClick={onOpen} />
        )}
        {done && (entry.savedTo === null ? (
          <HubIconButton size="sm" label={`${text.save}: ${name}`} icon={<Download size={16} aria-hidden="true" />}
            disabled={busy} onClick={() => void saveCopy()} />
        ) : (
          <HubIconButton size="sm" label={`${text.showInFolder}: ${name}`}
            icon={<FolderOpen size={16} aria-hidden="true" />} disabled={busy}
            onClick={() => void reveal(entry.savedTo!)} />
        ))}
      </div>
    </article>
  );
}

/** The viewer over a finished download, opened from its row. */
export function DownloadViewer({ entry, open, onClose, focusFallback }: {
  entry: DownloadEntry;
  open: boolean;
  onClose(): void;
  focusFallback(): HTMLElement | null;
}) {
  const source = useDownloadSource(entry);
  const save = useSaveDownload(entry, source);
  return (
    <AttachmentViewer open={open} onClose={onClose} source={source} received={entry.received}
      onSave={save} focusFallback={focusFallback} />
  );
}
