import { Download, Save } from "lucide-react";
import { useState } from "react";

import type { ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { downloadScopedAttachment, saveScopedAttachment } from "./scopedAttachmentReceiveActions";

/**
 * One received attachment (ADR 0055 plan slice S7b2d, brief item 3):
 * file name, locale-formatted size, and a state-appropriate action --
 * `available` downloads to a user-picked folder (`scopedExportAttachment`),
 * `not_downloaded` fetches its ciphertext (`scopedFetchAttachment`, then
 * this relies on the invalidation-driven message refetch already wired at
 * the route level to flip `attachment.state` to `available` -- this
 * component never marks it available itself), `pending`/`invalid` show a
 * state label with no action. `busy` is this row's own in-flight state,
 * shown independently of `attachment.state` so a slow fetch/export never
 * reads as done before the backend confirms it.
 *
 * `fileName` is another member's claimed data, not vetted by this device
 * (see `state/scoped_attachments.rs`'s own module doc, "An attachment's
 * file name is a peer's data, not this device's"): it is rendered as plain
 * text only (JSX text interpolation, never `dangerouslySetInnerHTML`) and
 * wrapped with `dir="auto"`/`unicode-bidi: isolate` (`.scoped-attachment-name`
 * in `scoped-spaces.css`) so an embedded bidi override control character
 * cannot visually disguise its real extension.
 */
export function ScopedMessageAttachmentView({
  spaceId,
  channelId,
  createOperationId,
  attachment,
}: {
  spaceId: string;
  channelId: string;
  createOperationId: string;
  attachment: ScopedMessageAttachment;
}) {
  const { localeTag, messages } = useI18n();
  const [busy, setBusy] = useState<"idle" | "downloading" | "exporting">("idle");
  const [error, setError] = useState<string | null>(null);
  const [savedDestination, setSavedDestination] = useState<string | null>(null);

  async function download() {
    if (busy !== "idle") return;
    setBusy("downloading");
    setError(null);
    const result = await downloadScopedAttachment(
      spaceId,
      channelId,
      createOperationId,
      attachment.originOperationId,
    );
    setBusy("idle");
    if (!result.ok) setError(messages.scopedSpaces.errorMessage(result.errorCode));
  }

  async function save() {
    if (busy !== "idle") return;
    setBusy("exporting");
    setError(null);
    setSavedDestination(null);
    const result = await saveScopedAttachment(
      spaceId,
      channelId,
      createOperationId,
      attachment.originOperationId,
    );
    setBusy("idle");
    if (!result.ok) {
      setError(messages.scopedSpaces.errorMessage(result.errorCode));
      return;
    }
    if (result.destination !== null) setSavedDestination(result.destination);
  }

  return (
    <li className="scoped-message-attachment" data-attachment-state={attachment.state}>
      <span className="scoped-attachment-name" dir="auto">
        {attachment.fileName}
      </span>
      <span className="scoped-attachment-size">
        {formatBytes(attachment.plaintextBytes, localeTag, messages.common.units)}
      </span>
      {attachment.state === "available" && (
        <HubButton
          type="button"
          variant="quiet"
          size="compact"
          busy={busy === "exporting"}
          disabled={busy !== "idle"}
          onClick={() => void save()}
        >
          <Save aria-hidden="true" size={13} />
          {busy === "exporting" ? messages.scopedSpaces.attachmentSaving : messages.scopedSpaces.attachmentSave}
        </HubButton>
      )}
      {attachment.state === "not_downloaded" && (
        <HubButton
          type="button"
          variant="quiet"
          size="compact"
          busy={busy === "downloading"}
          disabled={busy !== "idle"}
          onClick={() => void download()}
        >
          <Download aria-hidden="true" size={13} />
          {busy === "downloading" ? messages.scopedSpaces.attachmentDownloading : messages.scopedSpaces.attachmentDownload}
        </HubButton>
      )}
      {attachment.state === "pending" && (
        <span className="scoped-attachment-state">{messages.scopedSpaces.attachmentPending}</span>
      )}
      {attachment.state === "invalid" && (
        <span className="scoped-attachment-state">{messages.scopedSpaces.attachmentUnavailable}</span>
      )}
      {savedDestination !== null && (
        <p className="scoped-attachment-saved" role="status">
          {messages.scopedSpaces.attachmentSaved(savedDestination)}
        </p>
      )}
      {error !== null && (
        <p className="scoped-attachment-error" role="alert">
          {error}
        </p>
      )}
    </li>
  );
}
