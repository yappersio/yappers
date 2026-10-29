import type { DmAttachmentSnapshot, DmAttachmentState } from "./backend";
import { BridgeValidationError } from "./commandErrors";
import { assertClosedValue, assertNonEmptyString, assertSafeCount, assertScopedId,
  assertShortId, exactKeys, record } from "./scopedValidation";

export const DM_ATTACHMENT_STATES: readonly DmAttachmentState[] = [
  "available",
  "downloading",
  "not_downloaded",
  "failed",
];

/** One DM file as a conversation page or a shared content page carries it. */
export function parseDmAttachment(value: unknown): DmAttachmentSnapshot {
  const attachment = record(value, "DM attachment");
  exactKeys(
    attachment,
    ["contentId", "fileName", "mediaType", "plaintextBytes", "state", "failure", "fetchCancelId"],
    "DM attachment",
  );
  assertScopedId(attachment.contentId, "DM attachment contentId");
  assertNonEmptyString(attachment.fileName, "DM attachment fileName");
  assertNonEmptyString(attachment.mediaType, "DM attachment mediaType");
  assertSafeCount(attachment.plaintextBytes, "DM attachment plaintextBytes");
  assertClosedValue(attachment.state, DM_ATTACHMENT_STATES, "DM attachment state");
  const failure = attachment.failure;
  if (attachment.state === "failed") {
    assertNonEmptyString(failure, "DM attachment failure");
  } else if (failure !== null) {
    throw new BridgeValidationError("DM attachment failure is invalid");
  }
  if (attachment.fetchCancelId !== null) {
    assertShortId(attachment.fetchCancelId, "DM attachment fetchCancelId");
  }
  return {
    contentId: attachment.contentId,
    fileName: attachment.fileName,
    mediaType: attachment.mediaType,
    plaintextBytes: attachment.plaintextBytes,
    state: attachment.state,
    failure,
    fetchCancelId: attachment.fetchCancelId,
  };
}
