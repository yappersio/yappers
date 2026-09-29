// What the composer tray can tell about a picked file from its size alone.

/**
 * The most bytes one attached file may hold: 64 GiB less the room a file's
 * identity takes inside the content container (the backend's
 * `SCOPED_ATTACHMENT_MAX_FILE_BYTES`, 1 MiB x 65,536 chunks - 366).
 */
export const ATTACHMENT_MAX_FILE_BYTES = 68_719_476_370;

/** Why a picked file cannot be sent; the send refuses the whole message until it is removed. */
export type TrayProblem = "empty" | "too_large";

export function trayProblem(sizeBytes: number): TrayProblem | null {
  if (sizeBytes <= 0) return "empty";
  return sizeBytes > ATTACHMENT_MAX_FILE_BYTES ? "too_large" : null;
}
