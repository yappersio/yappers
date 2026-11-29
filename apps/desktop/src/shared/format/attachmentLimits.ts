// The content bounds an attachment shares with the backend.

/**
 * The most bytes one attached file may hold: 64 GiB less the room a file's
 * identity takes inside the content container (the backend's
 * `SCOPED_ATTACHMENT_MAX_FILE_BYTES`, 1 MiB x 65,536 chunks - 366).
 */
export const ATTACHMENT_MAX_FILE_BYTES = 68_719_476_370;
