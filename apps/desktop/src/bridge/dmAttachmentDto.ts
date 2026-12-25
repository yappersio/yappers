import type { DmAttachmentSnapshot, DmAttachmentState } from "./backend";
import { BridgeValidationError } from "./commandErrors";
import { assertBoolean, assertClosedValue, assertNonEmptyString, assertSafeCount, assertScopedId,
  assertShortId, exactKeys, record } from "./scopedValidation";

const DM_ATTACHMENT_STATES: readonly DmAttachmentState[] = [
  "available",
  "downloading",
  "waiting",
  "not_downloaded",
  "failed",
];

/** One DM file as a conversation page or a shared content page carries it. */
export function parseDmAttachment(value: unknown): DmAttachmentSnapshot {
  const attachment = record(value, "DM attachment");
  exactKeys(
    attachment,
    ["contentId", "fileName", "mediaType", "plaintextBytes", "state", "failure", "fetchCancelId", "wait"],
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
  if ((attachment.state === "waiting") !== (attachment.wait !== null)) {
    throw new BridgeValidationError("DM attachment wait is invalid");
  }
  return {
    contentId: attachment.contentId,
    fileName: attachment.fileName,
    mediaType: attachment.mediaType,
    plaintextBytes: attachment.plaintextBytes,
    state: attachment.state,
    failure,
    fetchCancelId: attachment.fetchCancelId,
    wait: attachment.wait === null ? null : parseWait(attachment.wait),
  };
}

function parseWait(value: unknown): { receivedBytes: number; retrying: boolean } {
  const wait = record(value, "DM attachment wait");
  exactKeys(wait, ["receivedBytes", "retrying"], "DM attachment wait");
  assertSafeCount(wait.receivedBytes, "DM attachment wait receivedBytes");
  assertBoolean(wait.retrying, "DM attachment wait retrying");
  return { receivedBytes: wait.receivedBytes, retrying: wait.retrying };
}
