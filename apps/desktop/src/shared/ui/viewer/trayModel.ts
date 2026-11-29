// What the composer tray can tell about a picked file from its size alone.

import { ATTACHMENT_MAX_FILE_BYTES } from "../../format/attachmentLimits";

export { ATTACHMENT_MAX_FILE_BYTES };

/** Why a picked file cannot be sent; the send refuses the whole message until it is removed. */
export type TrayProblem = "empty" | "too_large";

export function trayProblem(sizeBytes: number): TrayProblem | null {
  if (sizeBytes <= 0) return "empty";
  return sizeBytes > ATTACHMENT_MAX_FILE_BYTES ? "too_large" : null;
}
