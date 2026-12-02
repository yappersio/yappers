// Forward, as a message's or a file's menu starts it: when some file of the message is not on
// this device yet, it asks to download it first (a forward sends the forwarder's own copy) and
// downloads it while the question stays open; then the picker opens.

import type { MessageCatalog } from "../../i18n/types";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import { dmTransfers } from "../messages/dmAttachmentStore";
import { downloadScopedAttachment } from "../scopedSpaces/scopedAttachmentReceiveActions";
import { missingFiles, type ForwardFile } from "./forwardModel";
import { openForward, type ForwardRequest } from "./forwardStore";

/** Downloads one file for a forward; `null` when it is now on this device, else why not. */
async function download(accountId: string, file: ForwardFile): Promise<string | null> {
  const expected = { fileName: file.fileName, mediaType: file.mediaType, plaintextBytes: file.plaintextBytes };
  if (file.kind === "space") {
    const result = await downloadScopedAttachment(file.spaceId, file.channelId, file.createOperationId, file.originOperationId, "manual", expected);
    if (!result.ok) return result.errorCode;
    return result.waiting ? "scoped_attachment_waiting" : null;
  }
  const outcome = await dmTransfers.download({ accountId, peerAccountId: file.peerAccountId, deliveryId: file.deliveryId, contentId: file.contentId }, "manual", expected);
  return outcome.kind === "done" ? null : outcome.kind === "failed" ? outcome.code : outcome.kind;
}

/**
 * Opens the forward picker for `request`, downloading the message's missing files first when
 * the reader agrees. Nothing opens when they decline or a download fails (the question says so).
 */
export async function startForward(request: ForwardRequest, confirm: Confirm, copy: MessageCatalog["forward"]): Promise<void> {
  const missing = missingFiles(request.payload);
  if (missing.length === 0) {
    openForward(request);
    return;
  }
  const answer = await confirm({
    title: copy.downloadFirstTitle,
    description: copy.downloadFirstDetail(missing.length),
    confirmLabel: copy.downloadFirstConfirm,
    action: async () => {
      try {
        for (const file of missing) {
          if ((await download(request.accountId, file)) !== null) return { ok: false, message: copy.downloadFailed };
        }
        return { ok: true };
      } catch {
        return { ok: false, message: copy.downloadFailed };
      }
    },
  });
  if (answer.status !== "confirmed") return;
  openForward({
    ...request,
    payload: { ...request.payload, files: request.payload.files.map((file) => ({ ...file, available: true })) },
  });
}
