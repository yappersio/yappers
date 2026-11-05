// The preview's running file downloads (test 0.0.1 #10-#12): a DM or Space fetch registers here for
// as long as it runs, and `attachment_download_progress` reports how far each got, as the backend
// reads it from its blob store. A fetch runs at a steady 2 MB/s (at least 1.6 s, at most 30 s), so
// a large file shows its progress for a while.

const BYTES_PER_SECOND = 2 * 1_048_576;
const MIN_MS = 1_600;
const MAX_MS = 30_000;

/** `kind:id` -> `{ kind, id, totalBytes, startedAt, durationMs }`. */
const running = new Map();

/** How long a preview fetch of `bytes` runs. */
export function previewFetchMs(bytes) {
  return Math.min(MAX_MS, Math.max(MIN_MS, (bytes / BYTES_PER_SECOND) * 1_000));
}

/** Registers one running fetch; the returned function ends it. */
export function trackPreviewDownload(kind, id, totalBytes, durationMs) {
  const key = `${kind}:${id}`;
  const entry = { kind, id, totalBytes, startedAt: performance.now(), durationMs };
  running.set(key, entry);
  return () => {
    if (running.get(key) === entry) running.delete(key);
  };
}

/** The `attachment_download_progress` answer. */
export function previewDownloadProgress() {
  const now = performance.now();
  return [...running.values()].map((entry) => ({
    kind: entry.kind,
    id: entry.id,
    receivedBytes: Math.min(entry.totalBytes,
      Math.floor((entry.totalBytes * (now - entry.startedAt)) / entry.durationMs)),
    totalBytes: entry.totalBytes,
  }));
}
