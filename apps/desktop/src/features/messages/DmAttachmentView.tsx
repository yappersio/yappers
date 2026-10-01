import { Download, RotateCcw } from "lucide-react";
import { useMemo, useRef, useState, type ReactNode } from "react";

import { previewDmAttachment, type DmAttachmentSnapshot } from "../../bridge/dmAttachmentsBridge";
import { storedAttachmentThumbnail } from "../../bridge/attachmentThumbnailsBridge";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { displayFileName } from "../../shared/files/fileKind";
import { useDecor } from "../../shared/theme/decorSlots";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubAttachmentCard } from "../../shared/ui/composite/HubAttachmentCard";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { AttachmentViewer, type ViewerSaveResult } from "../../shared/ui/viewer/AttachmentViewer";
import type { ViewerSource } from "../../shared/ui/viewer/previewContent";
import { InlineAttachmentMedia } from "../../shared/ui/viewer/InlineAttachmentMedia";
import { scopedFileKind } from "../scopedSpaces/ScopedMessageAttachmentView";

import { dmAttachmentCardState, dmFetchRetryable } from "./dmAttachmentModel";
import { dmTransfers, effectiveDmAttachment, useDmTransfer, type DmFileTarget } from "./dmAttachmentStore";

/** What the viewer reads of a downloaded DM file: its facts, and its bytes by the preview command. */
export function dmAttachmentViewerSource(
  peerAccountId: string,
  deliveryId: string,
  attachment: Pick<DmAttachmentSnapshot, "contentId" | "fileName" | "mediaType" | "plaintextBytes">,
): ViewerSource {
  return {
    fileName: attachment.fileName,
    mediaType: attachment.mediaType,
    sizeBytes: attachment.plaintextBytes,
    load: () => previewDmAttachment(peerAccountId, deliveryId, attachment.contentId),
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
 * One file of a direct message as P1E's fixed-size card (design-system 6.49), the DM twin of a
 * channel message's (`ScopedMessageAttachmentView`, whose card and bounded inline-media anatomy it shares, so every look
 * draws both alike). The action is an icon button: `available` saves to a folder the user picks,
 * `not_downloaded` downloads from the sender's device, `downloading` shows a spinner in the same
 * box, and `failed` offers another try with the reason in the card's line ("The sender's device is
 * offline; try again later"). A downloaded file also opens the attachment viewer when the card is
 * pressed.
 *
 * The state is the page's, unless this session knows better (`effectiveDmAttachment`): a download
 * runs in the transfer store, so it survives the card and the conversation, and every card of the
 * same file shows it. A second download of a file already running starts nothing. The file name is
 * another member's claimed data and is drawn as the card always does.
 */
export function DmAttachmentView({
  accountId,
  peerAccountId,
  deliveryId,
  attachment,
}: {
  accountId: string;
  peerAccountId: string;
  deliveryId: string;
  attachment: DmAttachmentSnapshot;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.dmFiles;
  const { effective } = useAppearance();
  const Texture = useDecor("Texture");
  const shown = effectiveDmAttachment(attachment, useDmTransfer(attachment.contentId));
  const [saving, setSaving] = useState(false);
  const [note, setNote] = useState<{ tone: "positive" | "danger"; text: string } | null>(null);
  const [viewer, setViewer] = useState<"never" | "open" | "closed">("never");
  const openRef = useRef<HTMLButtonElement | null>(null);
  const generation = useRef(0);
  const target: DmFileTarget = { accountId, peerAccountId, deliveryId, contentId: attachment.contentId };
  const viewerSource = useMemo(
    () => dmAttachmentViewerSource(peerAccountId, deliveryId, attachment),
    [peerAccountId, deliveryId, attachment],
  );
  const retryable = shown.failure === null || dmFetchRetryable(shown.failure);

  async function save() {
    if (saving) return;
    generation.current += 1;
    const mine = generation.current;
    setSaving(true);
    setNote(null);
    const outcome = await dmTransfers.save(target);
    if (mine !== generation.current) return;
    setSaving(false);
    if (outcome.kind === "failed") setNote({ tone: "danger", text: text.errorMessage(outcome.code) });
    else if (outcome.kind === "saved") setNote({ tone: "positive", text: text.saved(outcome.destination) });
  }

  async function saveFromViewer(): Promise<ViewerSaveResult> {
    const outcome = await dmTransfers.save(target);
    if (outcome.kind === "failed") return { ok: false, message: text.errorMessage(outcome.code) };
    return { ok: true, destination: outcome.kind === "saved" ? outcome.destination : null };
  }

  function download() {
    setNote(null);
    void dmTransfers.download(target);
  }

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
          label={text.downloading}
          size="md"
          icon={<HubSpinner size={16} />}
          aria-busy
          aria-disabled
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
        <span data-scope="space-attachment" data-part="state" data-type="meta">
          {messages.scopedSpaces.attachmentUnavailable}
        </span>
      );
      break;
  }

  const kind = scopedFileKind(attachment.fileName, attachment.mediaType);
  const meta = [
    kind,
    formatBytes(attachment.plaintextBytes, localeTag, messages.common.units),
    shown.state === "available" ? text.savedOffline : "",
  ]
    .filter((part) => part.length > 0)
    .join(" \u{b7} ");

  return (
    <InlineAttachmentMedia identity={`${accountId}:${peerAccountId}:${deliveryId}:${attachment.contentId}`}
      source={viewerSource} available={shown.state === "available"} downloadable={shown.state === "not_downloaded"}
      download={async () => (await dmTransfers.download(target)).kind === "done"} onOpen={() => setViewer("open")}
      thumbnail={async () => (await storedAttachmentThumbnail({ kind: "directMessage", peerAccountId,
        deliveryId, contentId: attachment.contentId }))?.url ?? null}>
    <div
      data-scope="space-attachment"
      data-part="root"
      data-attachment-state={shown.state}
      data-kind={kind.toLowerCase()}
    >
      {shown.state === "available" && (
        <button
          ref={openRef}
          type="button"
          data-scope="space-attachment"
          data-part="open"
          aria-label={messages.viewer.open(displayFileName(attachment.fileName))}
          onClick={() => setViewer("open")}
        />
      )}
      <HubAttachmentCard
        name={attachment.fileName}
        mediaType={attachment.mediaType}
        size={meta}
        state={dmAttachmentCardState(shown.state, retryable)}
        action={action}
        message={note ?? dmAttachmentNote(shown, text)}
      />
      {/* Relay's kind tag on the icon's corner and its seeded barcode before the download rail. */}
      {effective.experience === "relay" && kind.length > 0 && (
        <span data-scope="space-attachment" data-part="kind-tag" aria-hidden="true">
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
          onSave={saveFromViewer}
          focusFallback={() => openRef.current}
        />
      )}
    </div>
    </InlineAttachmentMedia>
  );
}
