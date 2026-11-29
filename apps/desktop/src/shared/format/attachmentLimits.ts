// The content bounds an attachment shares with the backend.

/**
 * The most bytes one attached file may hold: about 4 TiB less the room a file's
 * identity takes inside the content container (the backend's
 * `SCOPED_ATTACHMENT_MAX_FILE_BYTES`, 1 MiB x (2^22 - 64) chunks - 366).
 */
export const ATTACHMENT_MAX_FILE_BYTES = 4_397_979_401_874;
