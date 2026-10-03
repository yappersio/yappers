import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAttachmentCard } from "../../shared/ui/composite/HubAttachmentCard";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import type { DmAttachmentSnapshot } from "../../bridge/dmAttachmentsBridge";
import { scopedFileKind } from "../scopedSpaces/ScopedMessageAttachmentView";

/**
 * The files of a send the conversation does not hold yet, in the pending row: one card each, in the
 * anatomy of a received file's (`DmAttachmentView`), with a spinner in place of the action while the
 * message waits or goes out, and no action at all once the send failed (the row's own line says why,
 * with Retry or Discard). They are the sender's own copies, so there is nothing to download or open.
 */
export function DmPendingFiles({
  files,
  failed,
}: {
  files: readonly DmAttachmentSnapshot[];
  failed: boolean;
}) {
  const { localeTag, messages } = useI18n();
  return (
    <div
      role="group"
      aria-label={messages.dmFiles.pendingFilesLabel}
      data-scope="dm-pending-files"
      data-part="root"
      className="hub-has-scope hub-scope-dm-pending-files hub-has-part hub-part-root"
    >
      {files.map((file) => {
        const kind = scopedFileKind(file.fileName, file.mediaType);
        return (
          <div
            key={file.contentId}
            data-scope="space-attachment"
            data-part="root"
            data-attachment-state={failed ? "failed" : "pending"}
            data-kind={kind.toLowerCase()}
            className="hub-has-scope hub-scope-space-attachment hub-has-part hub-part-root"
          >
            <HubAttachmentCard
              name={file.fileName}
              mediaType={file.mediaType}
              size={[kind, formatBytes(file.plaintextBytes, localeTag, messages.common.units)]
                .filter((part) => part.length > 0)
                .join(" \u{b7} ")}
              state={failed ? "unavailable" : "transferring"}
              action={failed ? null : <HubSpinner size={16} label={messages.messages.sending} />}
            />
          </div>
        );
      })}
    </div>
  );
}
