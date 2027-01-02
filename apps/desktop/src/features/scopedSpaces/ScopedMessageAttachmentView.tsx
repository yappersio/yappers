import { Download, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { scopedExportAttachment, previewScopedAttachment } from "../../bridge/scopedAttachmentsBridge";
import { mobileAttachmentRuntime, viewMobileExport } from "../../shared/platform/mobileAttachmentActions";
import { loadStoredAttachmentImage } from "../../shared/ui/viewer/attachmentImageLoader";
import { attachmentSafetyKey, cachedAttachmentSafety, invalidateAttachmentSafety } from "../../bridge/attachmentSafetyBridge";
import type { ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { detectFileKind, displayFileName } from "../../shared/files/fileKind";
import { LocalVideoAction } from "../../shared/ui/viewer/LocalVideoAction";
import { attachmentMetadataSnapshot, newcomerRiskyFile, NEWCOMER_HOLD_MS, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../shared/files/attachmentSafety";
import { useDecor } from "../../shared/theme/decorSlots";
import { getThemePack } from "../../shared/theme/packRegistry";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubAttachmentCard } from "../../shared/ui/composite/HubAttachmentCard";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { useAttachmentWaitCause } from "./attachmentWaitCause";
import type { ViewerTransfer } from "../../shared/ui/viewer/OtherView";
import { useAttachmentGridTile, useRegisterGridOpen } from "../../shared/ui/viewer/AttachmentGrid";
import { attachmentSaveError, saveAttachmentSafely, type AttachmentActionTarget } from "../../shared/ui/viewer/attachmentActions";
import { useAttachmentActionTarget, useAttachmentSafety } from "../../shared/ui/viewer/useAttachmentSafety";
import { AttachmentSafetyNotice } from "../../shared/ui/viewer/AttachmentSafetyNotice";
import { AttachmentViewer, type ViewerSaveResult } from "../../shared/ui/viewer/AttachmentViewer";
import { useAttachmentMenu } from "../../shared/ui/viewer/attachmentMenuEntries";
import type { ViewerSource } from "../../shared/ui/viewer/previewContent";
import { InlineAttachmentMedia } from "../../shared/ui/viewer/InlineAttachmentMedia";
import { useAttachmentFileMenu } from "../../shared/ui/viewer/useAttachmentFileMenu";
import { startForward } from "../forward/forwardStart";

import { downloadFraction, downloadKey, markDownloadSaved, type DownloadFile } from "../downloads/downloadsStore";
import { downloadRunningLine } from "../downloads/downloadText";
import { trackDownload, useDownloadEntry } from "../downloads/trackDownload";
import { useRetryProgress } from "../downloads/useRetryProgress";
import { cancelScopedAttachmentFetch, cancelScopedAttachmentWait, downloadScopedAttachment, retryScopedAttachmentWait, saveScopedAttachment } from "./scopedAttachmentReceiveActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedAttachmentCardState } from "./scopedTimelineAdapter";

/** The Space's name as the Space list holds it, for where a download came from; "" until read. */
function spaceName(accountId: string, spaceId: string): string {
  const state = scopedSpaceQueryStore.getState();
  const list = state.accountId === accountId ? state.entries[SCOPED_SPACE_LIST_KEY] : undefined;
  return list?.kind === "spaceList" ? (list.spaces.find((space) => space.spaceId === spaceId)?.name ?? "") : "";
}

/** A file's type as the concepts write it: its extension ("PDF"), else the media subtype. */
export function scopedFileKind(fileName: string, mediaType: string): string {
  const dot = fileName.lastIndexOf(".");
  const extension = dot > 0 ? fileName.slice(dot + 1) : "";
  if (/^[a-z0-9]{1,8}$/i.test(extension)) return extension.toUpperCase();
  const subtype = mediaType.split("/")[1]?.split(/[;+.-]/)[0] ?? "";
  return /^[a-z0-9]{1,8}$/i.test(subtype) ? subtype.toUpperCase() : "";
}

/** What the viewer reads of a downloaded attachment: its facts, and its bytes by the preview command. */
export function scopedAttachmentViewerSource(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  attachment: ScopedMessageAttachment,
  context?: { accountId: string; senderName: string; actionTarget: AttachmentActionTarget },
): ViewerSource {
  const target = { kind: "spaceChannel" as const, spaceId, channelId, createOperationId, originOperationId: attachment.originOperationId };
  const expected = attachmentMetadataSnapshot(attachment);
  return {
    fileName: expected.fileName,
    mediaType: expected.mediaType,
    sizeBytes: expected.plaintextBytes,
    ...(context === undefined ? {} : { senderName: context.senderName, actionTarget: context.actionTarget }),
    inspectSafety: () => context === undefined ? Promise.reject(new Error("attachment_context_unavailable")) : cachedAttachmentSafety(context.accountId, target, expected),
    invalidateSafety: () => { if (context !== undefined) invalidateAttachmentSafety(context.accountId, target); },
    load: () =>
      previewScopedAttachment(spaceId, channelId, createOperationId, target.originOperationId),
  };
}

/**
 * One received attachment as its compact card (test 0.0.1 #105): a picture or a
 * video is the attachment itself with the card as a band over it, audio a player
 * pill, a small text file a row with its preview toggle, anything else one row
 * (`InlineAttachmentMedia`). The card's meta line gives the file's size and, for a
 * file already on this device, "On device"; the action is an icon button
 * -- `available` saves to a folder the user picks, `not_downloaded` fetches
 * its ciphertext (the channel's invalidation then refetches the page and
 * flips the state; the card never marks it available itself) -- and
 * `pending` and `invalid` show a label in the same fixed action box. A file
 * `waiting` for a holder -- its fetch found none online, and the backend
 * fetches it on its own -- says so in the message line, never as a failure,
 * and its action cancels the wait. Error notes open the card's message line,
 * and a saved file says so in a toast. A file that is on this
 * device also opens the attachment viewer when the card is pressed (a layer
 * over the card, under its Save button and before it in the tab order); the
 * viewer mounts on the first opening and stays, so its window can play its
 * exit.
 *
 * A download is an entry of the Downloads menu (`features/downloads`), not
 * the card's own state: it goes on when the card unmounts (the reader left
 * the channel), and a card that mounts again shows it running with its
 * progress.
 *
 * The file name is another member's claimed data: the card renders it as
 * plain text, drops bidi controls and keeps the extension visible. Only a
 * newer action drops an older one's result: a card hidden with its Space
 * still finishes what it started.
 *
 * Relay's mockup also wears a seeded barcode before the download rail of a
 * plain file row (batch-A gate P3-V-5); the barcode is the pack's own Texture
 * slot (`useDecor("Texture")`, `kind: "barcode"`), seeded from the attachment's
 * origin operation id so it never changes while the attachment does not. Other
 * looks draw none.
 */
export function ScopedMessageAttachmentView({
  accountId,
  spaceId,
  channelId,
  createOperationId,
  attachment,
  channelName,
  senderName,
  senderAccountId,
  received = true,
  automatic = true,
  newcomerSentAtMs,
  posterAttachment,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
  createOperationId: string;
  attachment: ScopedMessageAttachment;
  /** The channel's name, for where a download came from. */
  channelName: string;
  senderName?: string;
  /** The message's author, who uploaded the file: whether they are online says why a wait waits. */
  senderAccountId?: string;
  /** An author account different from the reader identifies a received file. */
  received?: boolean;
  /** Whether the file may load on its own; a newcomer's on probation loads only when asked (6e E3). */
  automatic?: boolean;
  /** When a newcomer on probation sent the message: its risky files are held back for a while. */
  newcomerSentAtMs?: number;
  /** The picture the sender made for this video, another file of the message: drawn before Play. */
  posterAttachment?: ScopedMessageAttachment;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  const { effective } = useAppearance();
  const Texture = useDecor("Texture");
  const [exporting, setExporting] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [retrying, setRetrying] = useState(false);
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
  const actionTarget = useAttachmentActionTarget(accountId, attachmentSafetyKey(accountId, { kind: "spaceChannel", spaceId, channelId, createOperationId, originOperationId: attachment.originOperationId }, attachmentMetadataSnapshot(attachment)));
  const viewerSource = useMemo(
    () => scopedAttachmentViewerSource(spaceId, channelId, createOperationId, attachment, { accountId, senderName: senderName ?? messages.viewer.safety.sender, actionTarget }),
    [accountId, spaceId, channelId, createOperationId, attachment, senderName, messages.viewer.safety.sender, actionTarget],
  );
  const safety = useAttachmentSafety(viewerSource, attachment.state === "available", root);
  const file: DownloadFile = { kind: "space", spaceId, channelId, createOperationId, originOperationId: attachment.originOperationId };
  const entry = useDownloadEntry(accountId, file);
  const running = attachment.state === "not_downloaded" && entry?.state === "running" ? entry : undefined;
  useLayoutEffect(() => {
    generation.current += 1;
    setExporting(false);
    setCancelling(false);
    setRetrying(false);
    setNote(null);
    return () => { generation.current += 1; };
  }, [actionTarget.key]);

  // #212: a wait being retried reports its live bytes; the card reads them while `wait.retrying`.
  const waitRetrying = attachment.wait?.retrying === true;
  const retryProgress = useRetryProgress("space", attachment.originOperationId, waitRetrying);
  const waitFacts = useAttachmentWaitCause(accountId, spaceId, senderAccountId, attachment.state === "waiting");
  // A Retry the reader pressed that ends with the file still waiting says so: never a silent no-op.
  const askedRetry = useRef(false);
  const wasRetrying = useRef(false);
  useEffect(() => {
    if (wasRetrying.current && !waitRetrying && askedRetry.current) {
      askedRetry.current = false;
      if (attachment.state === "waiting") toast.show({ tone: "info", title: text.attachmentRetryStillWaiting });
    }
    wasRetrying.current = waitRetrying;
  }, [attachment.state, text.attachmentRetryStillWaiting, waitRetrying]);
  async function retryWait(): Promise<void> {
    if (retrying || !actionTarget.isCurrent()) return;
    const mine = generation.current;
    setRetrying(true);
    const result = await retryScopedAttachmentWait(spaceId, channelId, attachment.originOperationId);
    if (mine !== generation.current) return;
    setRetrying(false);
    if (!result.ok) toast.show({ tone: "danger", title: text.errorMessage(result.errorCode) });
    else if (!result.retried) toast.show({ tone: "info", title: text.attachmentRetryNothing });
    else askedRetry.current = true;
  }

  async function download(purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata): Promise<boolean> {
    if (!actionTarget.isCurrent()) return false;
    generation.current += 1;
    const mine = generation.current;
    if (purpose === "manual") setNote(null);
    let failure: string | null = null;
    // A file that waits for a holder leaves the menu: the card says it waits.
    const outcome = await trackDownload({ accountId, file, fileName: expected.fileName, mediaType: expected.mediaType,
      plaintextBytes: expected.plaintextBytes, senderName: senderName ?? "", received,
      source: { kind: "space", spaceName: spaceName(accountId, spaceId), channelName }, listed: purpose === "manual" },
    async () => {
      const result = await downloadScopedAttachment(spaceId, channelId, createOperationId,
        attachment.originOperationId, purpose, expected);
      if (!result.ok && result.cancelled === true) return "cancelled";
      if (!result.ok) failure = result.errorCode;
      return !result.ok ? "failed" : result.waiting ? "dropped" : "done";
    });
    if (mine !== generation.current || !actionTarget.isCurrent()) return false;
    if (failure !== null && purpose === "manual") setNote({ tone: "danger", text: text.errorMessage(failure) });
    return outcome === "done";
  }

  // A running fetch is stopped (its own download then settles as cancelled and the card reads not
  // downloaded again); a file waiting for a holder only ends its wait.
  async function cancelWait(): Promise<void> {
    if (cancelling || !actionTarget.isCurrent()) return;
    const mine = generation.current;
    setCancelling(true);
    const cancel = running === undefined ? cancelScopedAttachmentWait : cancelScopedAttachmentFetch;
    const result = await cancel(spaceId, channelId, attachment.originOperationId);
    if (mine !== generation.current) return;
    setCancelling(false);
    if (!result.ok) toast.show({ tone: "danger", title: text.errorMessage(result.errorCode) });
  }

  async function save(): Promise<boolean> {
    if (exporting) return false;
    generation.current += 1;
    const mine = generation.current;
    setExporting(true);
    setNote(null);
    const result = await saveAttachmentSafely({ source: viewerSource, confirm, text: messages.viewer.safety, save: saveFromViewer });
    if (mine !== generation.current || !actionTarget.isCurrent()) return false;
    setExporting(false);
    if (!result.ok) setNote({ tone: "danger", text: result.message });
    else if (result.destination !== null) {
      const savedLabel = mobileAttachmentRuntime() ? messages.viewer.mobileSaved : text.attachmentSaved(result.destination);
      toast.show({ tone: "positive", title: savedLabel, ...(received ? { description: messages.viewer.safety.trust } : {}) });
    }
    return result.ok;
  }

  async function saveFromViewer(expected: ExpectedAttachmentMetadata): Promise<ViewerSaveResult> {
    const result = await saveScopedAttachment(spaceId, channelId, createOperationId, attachment.originOperationId, expected, actionTarget.isCurrent);
    if (result.ok && result.destination !== null) markDownloadSaved(downloadKey(accountId, file), result.destination);
    return result.ok
      ? { ok: true, destination: result.destination }
      : { ok: false, message: attachmentSaveError(result.errorCode, text.errorMessage(result.errorCode), messages.viewer.safety) };
  }

  // The native fetch, preview and save refuse a held file; the card says so instead of offering it.
  const held = newcomerSentAtMs !== undefined && Date.now() < newcomerSentAtMs + NEWCOMER_HOLD_MS &&
    attachment.state !== "available" && newcomerRiskyFile(attachment.fileName, attachment.mediaType);
  // The file's own menu (in the row's menu and the viewer's): copy, save, open with, forward.
  const resolved = attachment.state === "available" || attachment.state === "not_downloaded" || attachment.state === "waiting";
  const fileMenu = useAttachmentFileMenu({
    source: viewerSource,
    available: attachment.state === "available",
    canSave: !held,
    forwardable: resolved && !held,
    save: () => void save(),
    openSystem: mobileAttachmentRuntime() ? (expected, mime) => viewMobileExport(
      () => scopedExportAttachment(spaceId, channelId, createOperationId, attachment.originOperationId, expected), expected, actionTarget.isCurrent, mime) : undefined,
    forward: () => void startForward({
      accountId,
      origin: { kind: "channel", spaceId, channelId },
      payload: { text: "", sticker: null, files: [{ kind: "space", spaceId, channelId, createOperationId,
        originOperationId: attachment.originOperationId, fileName: attachment.fileName, mediaType: attachment.mediaType,
        plaintextBytes: attachment.plaintextBytes, available: attachment.state === "available" }] },
    }, confirm, messages.forward),
  });
  useAttachmentMenu(root, fileMenu);
  let action: ReactNode;
  switch (held ? "held" : attachment.state) {
    case "held":
      action = (
        <span data-scope="space-attachment" data-part="state" data-type="meta"
          className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-state"
        >
          {text.attachmentHeld}
        </span>
      );
      break;
    case "available":
      action = detectFileKind(attachment.fileName, attachment.mediaType).kind === "video" ? (
        <LocalVideoAction source={viewerSource} onOpen={() => setViewer("open")}
          mismatch={safety?.mismatch === true} savedTo={entry?.savedTo ?? null} />
      ) : (
        <HubIconButton
          label={exporting ? text.attachmentSaving : text.attachmentSave}
          size="md"
          icon={exporting ? <HubSpinner size={16} /> : <Download aria-hidden="true" />}
          aria-busy={exporting || undefined}
          aria-disabled={exporting || undefined}
          onClick={() => void save()}
        />
      );
      break;
    case "not_downloaded":
      action = (
        running === undefined ? (
          <HubIconButton
            label={text.attachmentDownload}
            size="md"
            icon={<Download aria-hidden="true" />}
            onClick={() => void download("manual", attachmentMetadataSnapshot(viewerSource))}
          />
        ) : (
          <HubIconButton
            label={text.attachmentCancelWait}
            size="md"
            icon={cancelling ? <HubSpinner size={16} /> : <X aria-hidden="true" />}
            aria-busy={cancelling || undefined}
            aria-disabled={cancelling || undefined}
            onClick={() => void cancelWait()}
          />
        )
      );
      break;
    case "waiting":
      // Retry is offered only where it can do something: while the sender is offline or this
      // device has no network, the card says why and the download resumes by itself.
      action = !waitFacts.retryHelps && !waitRetrying ? null : (
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          state={Boolean(retrying) ? "busy" : "idle"}
          busyLabel={text.attachmentRetry}
          disabled={retrying || waitRetrying}
          onClick={() => void retryWait()}
        >
          {waitRetrying ? text.attachmentRetryingShort : text.attachmentRetry}
        </HubButton>
      );
      break;
    case "pending":
    case "invalid":
      action = (
        <span data-scope="space-attachment" data-part="state" data-type="meta"
          className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-state"
        >
          {attachment.state === "pending" ? text.attachmentPending : text.attachmentUnavailable}
        </span>
      );
      break;
  }

  // The size, then the status: on this device, or the share done and the speed while it downloads.
  const wait = attachment.wait;
  const receivedBytes = retryProgress?.receivedBytes ?? wait?.receivedBytes ?? 0;
  const waitMessage = wait === null || wait === undefined
    ? text.attachmentWaitingHolder
    : waitRetrying
      ? text.attachmentRetrying(
        formatBytes(receivedBytes, localeTag, messages.common.units),
        formatBytes(attachment.ciphertextBytes, localeTag, messages.common.units),
      )
      : text.attachmentPaused(
        formatBytes(receivedBytes, localeTag, messages.common.units),
        formatBytes(attachment.ciphertextBytes, localeTag, messages.common.units),
      );
  const waitReason = attachment.state !== "waiting" || waitRetrying ? "" : {
    network: text.attachmentWaitNetworkOffline,
    sender: text.attachmentWaitSenderOffline,
    holders: text.attachmentWaitNoHolder,
  }[waitFacts.cause];
  const meta = [
    formatBytes(attachment.plaintextBytes, localeTag, messages.common.units),
    attachment.state === "available" ? text.attachmentSavedOffline : "",
    running === undefined ? "" : downloadRunningLine(running, localeTag, messages.common.units, messages.downloads),
  ]
    .filter((part) => part.length > 0)
    .join(" \u00b7 ");

  const waitingLine = waitReason === "" ? waitMessage : `${waitMessage} · ${waitReason}`;
  // What the viewer says and offers while the file is not here: a picture past the grid's tiles has
  // no card of its own to press.
  function viewerTransfer(): ViewerTransfer | undefined {
    if (held) return { message: text.attachmentNewcomerHeld, tone: "neutral" };
    const cancel = { label: text.attachmentCancelWait, onPress: () => void cancelWait() };
    switch (attachment.state) {
      case "available":
        return undefined;
      case "not_downloaded":
        if (running !== undefined) return { message: messages.dmFiles.downloading, tone: "neutral", cancel };
        return { message: note?.text ?? messages.viewer.failures.notDownloaded, tone: note?.tone ?? "neutral",
          download: { label: note === null ? text.attachmentDownload : text.attachmentRetry,
            onPress: () => void download("manual", attachmentMetadataSnapshot(viewerSource)) } };
      case "waiting":
        return { message: waitingLine, tone: "neutral", cancel,
          download: waitFacts.retryHelps && !waitRetrying && !retrying
            ? { label: text.attachmentRetry, onPress: () => void retryWait() } : undefined };
      case "pending":
        return { message: text.attachmentPending, tone: "neutral" };
      case "invalid":
        return { message: text.attachmentUnavailable, tone: "danger" };
    }
  }

  return (
    <InlineAttachmentMedia identity={`${accountId}:${spaceId}:${channelId}:${createOperationId}:${attachment.originOperationId}`}
      automaticDownloadId={`space:${attachment.originOperationId}`}
      source={viewerSource} available={attachment.state === "available"} downloadable={automatic && attachment.state === "not_downloaded"}
      download={download} onOpen={() => setViewer("open")}
      cancelAutomaticFetch={() => void cancelScopedAttachmentFetch(spaceId, channelId, attachment.originOperationId)}
      posterFile={posterAttachment === undefined ? undefined : {
        identity: `${accountId}:${spaceId}:${channelId}:${createOperationId}:${posterAttachment.originOperationId}`,
        automaticDownloadId: `space:${posterAttachment.originOperationId}`,
        available: posterAttachment.state === "available",
        downloadable: automatic && posterAttachment.state === "not_downloaded",
        expected: attachmentMetadataSnapshot(posterAttachment),
        download: async (purpose, metadata) => {
          const result = await downloadScopedAttachment(spaceId, channelId, createOperationId,
            posterAttachment.originOperationId, purpose, metadata);
          return result.ok && !result.waiting;
        },
        thumbnail: (live, reducedMotion) => loadStoredAttachmentImage(posterAttachment, { kind: "spaceChannel", spaceId, channelId,
          createOperationId, originOperationId: posterAttachment.originOperationId }, live, reducedMotion, 1024),
      }}
      thumbnail={(live, reducedMotion) => loadStoredAttachmentImage(attachment, { kind: "spaceChannel", spaceId, channelId,
        createOperationId, originOperationId: attachment.originOperationId }, live, reducedMotion, 1024)}>
    {(slots) => (
    <div
      ref={root}
      data-scope="space-attachment"
      data-part="root"
      data-attachment-state={attachment.state}
      data-attachment-retrying={waitRetrying ? "" : undefined}
      data-variant={slots.variant}
      data-attachment-menu=""
      className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-root"
    >
      {attachment.state === "available" && (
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
      <HubAttachmentCard
        {...slots}
        tools={slots.tools ?? (getThemePack(effective.experience).attachmentRowTools === true && slots.variant === "row" && slots.lead === undefined
          ? <Texture kind="barcode" seed={attachment.originOperationId} width={44} height={24} /> : undefined)}
        fullName
        name={attachment.fileName}
        mediaType={attachment.mediaType}
        meta={meta}
        state={running === undefined ? scopedAttachmentCardState(attachment.state) : "transferring"}
        action={action}
        progress={running === undefined ? null : downloadFraction(running)}
        message={held ? { tone: "neutral", text: text.attachmentNewcomerHeld }
          : attachment.state === "waiting" ? { tone: "neutral", text: waitingLine } : note}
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
            () => scopedExportAttachment(spaceId, channelId, createOperationId, attachment.originOperationId, expected), expected, actionTarget.isCurrent, mime) : undefined}
          menu={fileMenu}
          gallery={gallery}
          transfer={viewerTransfer()}
          focusFallback={() => openRef.current}
        />
      )}
    </div>
    )}
    </InlineAttachmentMedia>
  );
}
