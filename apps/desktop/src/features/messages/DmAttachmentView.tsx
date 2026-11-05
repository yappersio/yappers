import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { Download, RotateCcw } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { dmExportAttachment, previewDmAttachment, type DmAttachmentSnapshot } from "../../bridge/dmAttachmentsBridge";
import { mobileAttachmentRuntime, viewMobileExport } from "../../shared/platform/mobileAttachmentActions";
import { loadStoredAttachmentImage } from "../../shared/ui/viewer/attachmentImageLoader";
import { attachmentSafetyKey, cachedAttachmentSafety, invalidateAttachmentSafety } from "../../bridge/attachmentSafetyBridge";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { displayFileName } from "../../shared/files/fileKind";
import { attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../shared/files/attachmentSafety";
import { useDecor } from "../../shared/theme/decorSlots";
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
import { scopedFileKind } from "../scopedSpaces/ScopedMessageAttachmentView";
import { downloadFraction, downloadKey, markDownloadSaved, type DownloadFile } from "../downloads/downloadsStore";
import { downloadRunningLine } from "../downloads/downloadText";
import { trackDownload, useDownloadEntry } from "../downloads/trackDownload";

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
 * The line under a file's card for a state the session knows: a running download, or how the last
 * one failed. Null when there is nothing to say.
 */
export function dmAttachmentNote(
  attachment: DmAttachmentSnapshot,
  text: { downloading: string; errorMessage(code: string): string },
): { tone: "neutral" | "danger"; text: string } | null {
  if (attachment.state === "downloading") return { tone: "neutral", text: text.downloading };
  if (attachment.state === "failed" && attachment.failure !== null) {
    return { tone: "danger", text: text.errorMessage(attachment.failure) };
  }
  return null;
}

/**
 * One file of a direct message as P1E's width-bounded card (design-system 6.49), the DM twin of a
 * channel message's (`ScopedMessageAttachmentView`, whose card and bounded inline-media anatomy it shares, so every look
 * draws both alike). The action is an icon button: `available` saves to a folder the user picks,
 * `not_downloaded` downloads from the sender's device, `downloading` shows a spinner in the same
 * box, and `failed` offers another try with the known reason in the card's line.
 * A downloaded file also opens the attachment viewer when the card is
 * pressed.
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
  const [saving, setSaving] = useState(false);
  const [note, setNote] = useState<{ tone: "positive" | "danger"; text: string } | null>(null);
  const [viewer, setViewer] = useState<"never" | "open" | "closed">("never");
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
      setNote({ tone: "positive", text: savedLabel });
      if (received) toast.show({ tone: "positive", title: savedLabel, description: messages.viewer.safety.trust });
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
      return result.kind === "done" ? "done" : result.kind;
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

  let action: ReactNode;
  switch (shown.state) {
    case "available":
      action = (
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

  const kind = scopedFileKind(attachment.fileName, attachment.mediaType);
  // While it downloads, the share done and the speed take the type's place on the one line; Relay
  // names the type once, on its corner tag.
  const meta = [
    running === undefined && effective.experience !== "relay" ? kind : "",
    formatBytes(attachment.plaintextBytes, localeTag, messages.common.units),
    shown.state === "available" ? text.savedOffline : "",
    running === undefined ? "" : downloadRunningLine(running, localeTag, messages.common.units, messages.downloads),
  ]
    .filter((part) => part.length > 0)
    .join(" \u{b7} ");

  return (
    <InlineAttachmentMedia identity={`${accountId}:${peerAccountId}:${deliveryId}:${attachment.contentId}`}
      automaticDownloadId={`dm:${attachment.contentId}`} trustedSender={friend}
      source={viewerSource} available={shown.state === "available"} downloadable={shown.state === "not_downloaded"}
      download={fetchFile} onOpen={() => setViewer("open")}
      thumbnail={(live, reducedMotion) => loadStoredAttachmentImage(attachment, { kind: "directMessage", peerAccountId,
        deliveryId, contentId: attachment.contentId }, live, reducedMotion, 1024)}>
    <div
      ref={root}
      data-scope="space-attachment"
      data-part="root"
      data-attachment-state={shown.state}
      data-kind={kind.toLowerCase()}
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
      <HubAttachmentCard
        fullName
        name={attachment.fileName}
        mediaType={attachment.mediaType}
        size={meta}
        state={dmAttachmentCardState(shown.state, retryable)}
        action={action}
        progress={running === undefined ? null : downloadFraction(running)}
        message={note ?? dmAttachmentNote(shown, text)}
        messageContent={<AttachmentSafetyNotice fileName={attachment.fileName} safety={safety} compact />}
      />
      {/* Relay's kind tag on the icon's corner and its seeded barcode before the download rail. */}
      {effective.experience === "relay" && kind.length > 0 && (
        <span data-scope="space-attachment" data-part="kind-tag" aria-hidden="true"
          className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-kind-tag"
        >
          {kind}
        </span>
      )}
      {effective.experience === "relay" && (
        <Texture kind="barcode" seed={attachment.contentId} width={44} height={24} />
      )}
      {viewer !== "never" && (
        <AttachmentViewer
          open={viewer === "open"}
          onClose={() => setViewer("closed")}
          source={viewerSource}
          received={received}
          onSave={saveFromViewer}
          onSystemOpen={mobileAttachmentRuntime() ? (expected, mime) => viewMobileExport(
            () => dmExportAttachment(peerAccountId, deliveryId, attachment.contentId, expected), expected, actionTarget.isCurrent, mime) : undefined}
          focusFallback={() => openRef.current}
        />
      )}
    </div>
    </InlineAttachmentMedia>
  );
}
