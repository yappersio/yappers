import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { Download, RotateCcw } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { dmExportAttachment, previewDmAttachment, type DmAttachmentSnapshot } from "../../bridge/dmAttachmentsBridge";
import { mobileAttachmentRuntime, viewMobileExport } from "../../shared/platform/mobileAttachmentActions";
import { loadStoredAttachmentImage } from "../../shared/ui/viewer/attachmentImageLoader";
import { attachmentSafetyKey, cachedAttachmentSafety, invalidateAttachmentSafety } from "../../bridge/attachmentSafetyBridge";
import { formatBytes, formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { detectFileKind, displayFileName } from "../../shared/files/fileKind";
import { LocalVideoAction } from "../../shared/ui/viewer/LocalVideoAction";
import { attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../shared/files/attachmentSafety";
import { useDecor } from "../../shared/theme/decorSlots";
import { getThemePack } from "../../shared/theme/packRegistry";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubAttachmentCard } from "../../shared/ui/composite/HubAttachmentCard";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { attachmentSaveError, saveAttachmentSafely, type AttachmentActionTarget } from "../../shared/ui/viewer/attachmentActions";
import { useAttachmentActionTarget, useAttachmentSafety } from "../../shared/ui/viewer/useAttachmentSafety";
import { AttachmentSafetyNotice } from "../../shared/ui/viewer/AttachmentSafetyNotice";
import { AttachmentViewer, type ViewerSaveResult } from "../../shared/ui/viewer/AttachmentViewer";
import type { ViewerSource } from "../../shared/ui/viewer/previewContent";
import { InlineAttachmentMedia } from "../../shared/ui/viewer/InlineAttachmentMedia";
import type { ViewerTransfer } from "../../shared/ui/viewer/OtherView";
import { useAttachmentGridTile, useRegisterGridOpen } from "../../shared/ui/viewer/AttachmentGrid";
import { useAttachmentMenu } from "../../shared/ui/viewer/attachmentMenuEntries";
import { useAttachmentFileMenu } from "../../shared/ui/viewer/useAttachmentFileMenu";
import { startForward } from "../forward/forwardStart";
import { downloadFraction, downloadKey, markDownloadSaved, type DownloadFile } from "../downloads/downloadsStore";
import { dmWaitingLine, downloadRunningLine } from "../downloads/downloadText";
import { trackDownload, useDownloadEntry } from "../downloads/trackDownload";
import { useRetryProgress } from "../downloads/useRetryProgress";

import { dmAttachmentCardState, dmFetchRetryable } from "./dmAttachmentModel";
import { dmTransfers, effectiveDmAttachment, useDmTransfer, type DmFileTarget } from "./dmAttachmentStore";

/** What the viewer reads of a downloaded DM file: its facts, and its bytes by the preview command. */
export function dmAttachmentViewerSource(
  peerAccountId: string,
  deliveryId: string,
  attachment: Pick<DmAttachmentSnapshot, "contentId" | "fileName" | "mediaType" | "plaintextBytes">,
  context?: { accountId: string; senderName: string; actionTarget: AttachmentActionTarget },
): ViewerSource {
  const target = { kind: "directMessage" as const, peerAccountId, deliveryId, contentId: attachment.contentId };
  const expected = attachmentMetadataSnapshot(attachment);
  return {
    fileName: expected.fileName,
    mediaType: expected.mediaType,
    sizeBytes: expected.plaintextBytes,
    ...(context === undefined ? {} : { senderName: context.senderName, actionTarget: context.actionTarget }),
    inspectSafety: () => context === undefined ? Promise.reject(new Error("attachment_context_unavailable")) : cachedAttachmentSafety(context.accountId, target, expected),
    invalidateSafety: () => { if (context !== undefined) invalidateAttachmentSafety(context.accountId, target); },
    load: () => previewDmAttachment(peerAccountId, deliveryId, target.contentId),
  };
}

/**
 * The line under a file's card: how the last download failed. Null when there is nothing to say;
 * a running download says so on the card's meta line.
 */
export function dmAttachmentNote(
  attachment: DmAttachmentSnapshot,
  text: { errorMessage(code: string): string },
): { tone: "danger"; text: string } | null {
  if (attachment.state === "failed" && attachment.failure !== null) {
    return { tone: "danger", text: text.errorMessage(attachment.failure) };
  }
  return null;
}

/**
 * One file of a direct message as its compact card (test 0.0.1 #105), the DM twin of a channel
 * message's (`ScopedMessageAttachmentView`, whose card and inline-media anatomy it shares, so every
 * look draws both alike): a picture or a video with the card as a band over it, audio as a player
 * pill, a small text file with its preview toggle, anything else one row. The action is an icon
 * button: `available` saves to a folder the user picks, `not_downloaded` downloads from the
 * sender's device, `downloading` cancels in the same box, and `failed` offers another try with the
 * known reason under the card. A file no device could serve just now is `waiting`: the app fetches
 * it by itself as soon as one can, and the card then fills in where it stands. Until then it looks
 * like a file on its way, says whose device it waits for where a running one says its speed, is
 * tried at once when pressed, and stops waiting from the same box. A downloaded file also opens the
 * attachment viewer when the card is pressed; a saved one says so in a toast.
 *
 * The state is the page's, unless this session knows better (`effectiveDmAttachment`): a download
 * runs in the transfer store, so it survives the card and the conversation, and every card of the
 * same file shows it. A second download of a file already running starts nothing. Each download
 * is also an entry of the Downloads menu (`features/downloads`), whose progress the card shows
 * while it runs. The file name is
 * another member's claimed data and is drawn as the card always does.
 */
export function DmAttachmentView({
  accountId,
  peerAccountId,
  deliveryId,
  attachment,
  peerName,
  senderName,
  received = true,
  friend = true,
  posterAttachment,
}: {
  accountId: string;
  peerAccountId: string;
  deliveryId: string;
  attachment: DmAttachmentSnapshot;
  /** The friend's name, for where a download came from. */
  peerName: string;
  senderName?: string;
  /** Message direction distinguishes another account's file from our own upload. */
  received?: boolean;
  /** Whether the peer is a friend: a stranger's photos wait for a tap unless the reader allows everyone. */
  friend?: boolean;
  /** The picture the sender made for this video, another file of the message: drawn before Play. */
  posterAttachment?: DmAttachmentSnapshot;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.dmFiles;
  const confirm = useConfirm();
  const { effective } = useAppearance();
  const Texture = useDecor("Texture");
  const target: DmFileTarget = { accountId, peerAccountId, deliveryId, contentId: attachment.contentId };
  const expected = attachmentMetadataSnapshot(attachment);
  const shown = effectiveDmAttachment(attachment, useDmTransfer(target, expected));
  const file: DownloadFile = { kind: "dm", peerAccountId, deliveryId, contentId: attachment.contentId };
  const entry = useDownloadEntry(accountId, file);
  const running = shown.state === "downloading" && entry?.state === "running" ? entry : undefined;
  // The app's own retry of a waiting file: how much of it came since it began to wait.
  const waited = shown.state === "waiting" ? shown.wait ?? null : null;
  const retry = useRetryProgress("dm", attachment.contentId, waited?.retrying === true);
  const retried = retry !== null && waited !== null && retry.totalBytes > 0 && retry.receivedBytes > waited.receivedBytes
    ? Math.min(1, retry.receivedBytes / retry.totalBytes) : null;
  const [saving, setSaving] = useState(false);
  const [note, setNote] = useState<{ tone: "danger"; text: string } | null>(null);
  const [viewer, setViewer] = useState<"never" | "open" | "closed">("never");
  // One of a message's picture grid: its viewer steps to the neighbours, which open themselves.
  const gridTile = useAttachmentGridTile();
  useRegisterGridOpen(gridTile, () => setViewer("open"));
  const gallery = gridTile === null ? undefined : {
    onPrevious: gridTile.index > 0 ? () => { setViewer("closed"); gridTile.openSibling(-1); } : undefined,
    onNext: gridTile.index < gridTile.count - 1 ? () => { setViewer("closed"); gridTile.openSibling(1); } : undefined,
  };
  const openRef = useRef<HTMLButtonElement | null>(null);
  const generation = useRef(0);
  const root = useRef<HTMLDivElement | null>(null);
  const actionTarget = useAttachmentActionTarget(accountId, attachmentSafetyKey(accountId, { kind: "directMessage", peerAccountId, deliveryId, contentId: attachment.contentId }, attachmentMetadataSnapshot(attachment)));
  const viewerSource = useMemo(
    () => dmAttachmentViewerSource(peerAccountId, deliveryId, attachment, { accountId, senderName: senderName ?? messages.viewer.safety.sender, actionTarget }),
    [accountId, peerAccountId, deliveryId, attachment, senderName, messages.viewer.safety.sender, actionTarget],
  );
  const safety = useAttachmentSafety(viewerSource, shown.state === "available", root);
  const retryable = shown.failure === null || dmFetchRetryable(shown.failure);
  useLayoutEffect(() => {
    generation.current += 1;
    setSaving(false);
    setNote(null);
    return () => { generation.current += 1; };
  }, [actionTarget.key]);

  async function save() {
    if (saving) return;
    generation.current += 1;
    const mine = generation.current;
    setSaving(true);
    setNote(null);
    const outcome = await saveAttachmentSafely({ source: viewerSource, confirm, text: messages.viewer.safety, save: saveFromViewer });
    if (mine !== generation.current || !actionTarget.isCurrent()) return;
    setSaving(false);
    if (!outcome.ok) setNote({ tone: "danger", text: outcome.message });
    else if (outcome.destination !== null) {
      const savedLabel = mobileAttachmentRuntime() ? messages.viewer.mobileSaved : text.saved(outcome.destination);
      toast.show({ tone: "positive", title: savedLabel, ...(received ? { description: messages.viewer.safety.trust } : {}) });
    }
  }

  async function saveFromViewer(expected: ExpectedAttachmentMetadata): Promise<ViewerSaveResult> {
    const outcome = await dmTransfers.save(target, expected, actionTarget.isCurrent);
    if (outcome.kind === "failed") return { ok: false, message: attachmentSaveError(outcome.code, text.errorMessage(outcome.code), messages.viewer.safety) };
    if (outcome.kind === "saved") markDownloadSaved(downloadKey(accountId, file), outcome.destination);
    return { ok: true, destination: outcome.kind === "saved" ? outcome.destination : null };
  }

  /** Runs a download as an entry of the Downloads menu; true once the file is on this device. */
  async function fetchFile(purpose: AttachmentFetchPurpose, metadata: ExpectedAttachmentMetadata): Promise<boolean> {
    const outcome = await trackDownload({ accountId, file, fileName: metadata.fileName, mediaType: metadata.mediaType,
      plaintextBytes: metadata.plaintextBytes, senderName: senderName ?? peerName, received, source: { kind: "dm", peerName },
      listed: purpose === "manual" }, async () => {
      const result = await dmTransfers.download(target, purpose, metadata);
      // One that waits leaves the menu: the card says so.
      return result.kind === "waiting" ? "dropped" : result.kind;
    });
    return outcome === "done";
  }

  function download() {
    setNote(null);
    void fetchFile("manual", attachmentMetadataSnapshot(viewerSource));
  }

  // The stopped download settles through its own fetch; only a cancel that failed says so here.
  async function cancelDownload() {
    const outcome = await dmTransfers.cancel(target, attachmentMetadataSnapshot(viewerSource));
    if (outcome.kind === "failed" && actionTarget.isCurrent()) {
      setNote({ tone: "danger", text: text.errorMessage(outcome.code) });
    }
  }

  // A cancel that failed is no longer true once the download has ended or begun again.
  useEffect(() => {
    if (shown.state !== "downloading") setNote(null);
  }, [shown.state]);

  // The file's own menu (in the row's menu and the viewer's): copy, save, open with, forward.
  const fileMenu = useAttachmentFileMenu({
    source: viewerSource,
    available: shown.state === "available",
    canSave: true,
    forwardable: true,
    save: () => void save(),
    openSystem: mobileAttachmentRuntime() ? (metadata, mime) => viewMobileExport(
      () => dmExportAttachment(peerAccountId, deliveryId, attachment.contentId, metadata), metadata, actionTarget.isCurrent, mime) : undefined,
    forward: () => void startForward({
      accountId,
      origin: { kind: "dm", peerAccountId },
      payload: { text: "", sticker: null, files: [{ kind: "dm", peerAccountId, deliveryId, contentId: attachment.contentId,
        fileName: attachment.fileName, mediaType: attachment.mediaType, plaintextBytes: attachment.plaintextBytes,
        available: shown.state === "available" }] },
    }, confirm, messages.forward),
  });
  useAttachmentMenu(root, fileMenu);

  let action: ReactNode;
  switch (shown.state) {
    case "available":
      action = detectFileKind(attachment.fileName, attachment.mediaType).kind === "video" ? (
        <LocalVideoAction source={viewerSource} onOpen={() => setViewer("open")}
          mismatch={safety?.mismatch === true} savedTo={entry?.savedTo ?? null} />
      ) : (
        <HubIconButton
          label={saving ? text.saving : text.save}
          size="md"
          icon={saving ? <HubSpinner size={16} /> : <Download aria-hidden="true" />}
          aria-busy={saving || undefined}
          aria-disabled={saving || undefined}
          onClick={() => void save()}
        />
      );
      break;
    case "not_downloaded":
      action = (
        <HubIconButton
          label={text.download}
          size="md"
          icon={<Download aria-hidden="true" />}
          onClick={download}
        />
      );
      break;
    case "downloading":
    case "waiting":
      action = (
        <HubIconButton
          label={text.cancelDownload}
          size="md"
          icon={<CloseIcon aria-hidden="true" />}
          onClick={() => void cancelDownload()}
        />
      );
      break;
    case "failed":
      action = retryable ? (
        <HubIconButton
          label={text.retryDownload}
          size="md"
          icon={<RotateCcw aria-hidden="true" />}
          onClick={download}
        />
      ) : (
        <span data-scope="space-attachment" data-part="state" data-type="meta"
          className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-state"
        >
          {messages.scopedSpaces.attachmentUnavailable}
        </span>
      );
      break;
  }

  const waitingLine = dmWaitingLine(peerName, received, messages.downloads);
  // The size, then the status: on this device, or the share done and the speed while it downloads
  // ("Downloading" until the Downloads menu reports them), or whom it waits for.
  const meta = [
    formatBytes(attachment.plaintextBytes, localeTag, messages.common.units),
    shown.state === "available" ? text.savedOffline : "",
    running !== undefined ? downloadRunningLine(running, localeTag, messages.common.units, messages.downloads)
      : shown.state === "downloading" ? text.downloading : "",
    shown.state !== "waiting" ? ""
      : retried === null ? waitingLine
        : messages.downloads.percent(formatNumber(Math.floor(retried * 100), localeTag, 0)),
  ]
    .filter((part) => part.length > 0)
    .join(" \u{b7} ");

  // What the viewer says and offers while the file is not here: a picture past the grid's tiles has
  // no card of its own to press.
  const line = note ?? dmAttachmentNote(shown, text);
  const transfer: ViewerTransfer | undefined = shown.state === "available" ? undefined : {
    message: line?.text ?? (shown.state === "downloading" ? text.downloading
      : shown.state === "waiting" ? waitingLine : messages.viewer.failures.notDownloaded),
    tone: line?.tone ?? "neutral",
    download: shown.state === "downloading" || (shown.state === "failed" && !retryable) ? undefined
      : { label: shown.state === "not_downloaded" ? text.download : text.retryDownload, onPress: download },
    cancel: shown.state === "downloading" || shown.state === "waiting"
      ? { label: text.cancelDownload, onPress: () => void cancelDownload() } : undefined,
  };

  return (
    <InlineAttachmentMedia identity={`${accountId}:${peerAccountId}:${deliveryId}:${attachment.contentId}`}
      automaticDownloadId={`dm:${attachment.contentId}`} trustedSender={friend}
      source={viewerSource} available={shown.state === "available"} downloadable={shown.state === "not_downloaded"}
      download={fetchFile} onOpen={() => setViewer("open")}
      posterFile={posterAttachment === undefined ? undefined : {
        identity: `${accountId}:${peerAccountId}:${deliveryId}:${posterAttachment.contentId}`,
        automaticDownloadId: `dm:${posterAttachment.contentId}`,
        available: posterAttachment.state === "available",
        downloadable: posterAttachment.state === "not_downloaded",
        expected: attachmentMetadataSnapshot(posterAttachment),
        download: async (purpose, metadata) => (await dmTransfers.download(
          { accountId, peerAccountId, deliveryId, contentId: posterAttachment.contentId }, purpose, metadata)).kind === "done",
        thumbnail: (live, reducedMotion) => loadStoredAttachmentImage(posterAttachment, { kind: "directMessage", peerAccountId,
          deliveryId, contentId: posterAttachment.contentId }, live, reducedMotion, 1024),
      }}
      thumbnail={(live, reducedMotion) => loadStoredAttachmentImage(attachment, { kind: "directMessage", peerAccountId,
        deliveryId, contentId: attachment.contentId }, live, reducedMotion, 1024)}>
    {(slots) => (
    <div
      ref={root}
      data-scope="space-attachment"
      data-part="root"
      data-attachment-state={shown.state}
      data-variant={slots.variant}
      data-attachment-menu=""
      className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-root"
    >
      {shown.state === "available" && (
        <button
          ref={openRef}
          type="button"
          data-scope="space-attachment"
          data-part="open"
          aria-label={messages.viewer.open(displayFileName(attachment.fileName))}
          onClick={() => setViewer("open")}
          className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-open"
        />
      )}
      {shown.state === "waiting" && (
        <button
          type="button"
          data-scope="space-attachment"
          data-part="open"
          aria-label={text.retryDownload}
          onClick={download}
          className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-open"
        />
      )}
      <HubAttachmentCard
        {...slots}
        tools={slots.tools ?? (getThemePack(effective.experience).attachmentRowTools === true && slots.variant === "row" && slots.lead === undefined
          ? <Texture kind="barcode" seed={attachment.contentId} width={44} height={24} /> : undefined)}
        fullName
        name={attachment.fileName}
        mediaType={attachment.mediaType}
        meta={meta}
        state={dmAttachmentCardState(shown.state, retryable)}
        action={action}
        progress={running === undefined ? retried : downloadFraction(running)}
        message={line}
        messageContent={<AttachmentSafetyNotice fileName={attachment.fileName} safety={safety} compact />}
      />
      {viewer !== "never" && (
        <AttachmentViewer
          open={viewer === "open"}
          onClose={() => setViewer("closed")}
          source={viewerSource}
          received={received}
          onSave={saveFromViewer}
          onSystemOpen={mobileAttachmentRuntime() ? (expected, mime) => viewMobileExport(
            () => dmExportAttachment(peerAccountId, deliveryId, attachment.contentId, expected), expected, actionTarget.isCurrent, mime) : undefined}
          menu={fileMenu}
          gallery={gallery}
          transfer={transfer}
          focusFallback={() => openRef.current}
        />
      )}
    </div>
    )}
    </InlineAttachmentMedia>
  );
}
