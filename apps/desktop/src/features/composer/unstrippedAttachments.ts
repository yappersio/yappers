// File safety: a sent file leaves without its metadata (native strips photos, videos, PDFs,
// Office packages and audio tags). A file whose metadata cannot be removed -- a HEIC/AVIF/TIFF, a
// PDF or Office package or an audio file that cannot be read safely, one too large or too broken --
// may still carry who made it, where and when. Native refuses to send it unless the sender agrees;
// this asks first, through the app's confirm, so the send can carry that agreement.

import { attachmentSelectionUnstrippable } from "../../bridge/attachmentImagePreviewsBridge";
import type { AttachmentThumbnailTarget } from "../../bridge/attachmentThumbnailsBridge";
import { visibleAttachmentName } from "../../shared/files/attachmentSafety";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";

export type UnstrippedAttachmentsAnswer = "send" | "sendAnyway" | "cancel";

export interface UnstrippedAttachmentsCopy {
  title: string;
  description: (names: string) => string;
  confirmLabel: string;
}

/**
 * `"send"` when no file of `selection` keeps its metadata, `"sendAnyway"` when some do and the
 * sender agreed, `"cancel"` when the sender declined. A check that fails answers `"send"`: native
 * still refuses such a file then (`attachment_metadata_unremovable`), so nothing goes silently.
 */
export async function askAboutUnstrippedAttachments(
  confirm: Confirm,
  copy: UnstrippedAttachmentsCopy,
  target: AttachmentThumbnailTarget,
  selection: { selectionToken: string; generation: number; files: readonly { fileName: string }[] },
): Promise<UnstrippedAttachmentsAnswer> {
  let indexes: number[];
  try {
    indexes = await attachmentSelectionUnstrippable(target, selection, selection.files.length);
  } catch {
    return "send";
  }
  if (indexes.length === 0) return "send";
  const names = indexes.map((index) => visibleAttachmentName(selection.files[index]?.fileName ?? "")).join(", ");
  const answer = await confirm({
    title: copy.title,
    description: copy.description(names),
    confirmLabel: copy.confirmLabel,
    tone: "danger",
    initialFocus: "cancel",
  });
  return answer.status === "confirmed" ? "sendAnyway" : "cancel";
}
