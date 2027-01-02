// Reads the running downloads' progress from the backend once a second, for everyone who shows it:
// the tracked downloads (`trackDownload` holds it while one runs), the cards of files the app
// fetches again by itself, and a Yapp waiting for its bundle. It runs only while one of them does;
// a failed read is skipped and the next one tries again.

import { attachmentDownloadProgress } from "../../bridge/downloadsBridge";
import { anyDownloadRunning, applyDownloadProgress, downloadsStore, type DownloadProgressReport } from "./downloadsStore";

const POLL_MS = 1_000;

interface Watcher {
  kind: DownloadProgressReport["kind"];
  id: string;
  report(progress: DownloadProgressReport | null): void;
}

let users = 0;
const watchers = new Set<Watcher>();
let timer: ReturnType<typeof setInterval> | null = null;
let reading = false;
let unsubscribe: (() => void) | null = null;

async function read(): Promise<void> {
  if (reading) return;
  reading = true;
  // Who came after the read began waits for the next one.
  const asked = [...watchers];
  try {
    const reports = await attachmentDownloadProgress();
    applyDownloadProgress(reports);
    const byId = new Map(reports.map((report) => [`${report.kind}:${report.id}`, report]));
    for (const watcher of asked) {
      if (watchers.has(watcher)) watcher.report(byId.get(`${watcher.kind}:${watcher.id}`) ?? null);
    }
  } catch {
    // The next tick tries again; a card keeps its last known progress meanwhile.
  } finally {
    reading = false;
  }
}

function sync(): void {
  const running = watchers.size > 0 || (users > 0 && anyDownloadRunning(downloadsStore.getState()));
  if (running && timer === null) {
    timer = setInterval(() => void read(), POLL_MS);
    void read();
  } else if (!running && timer !== null) {
    clearInterval(timer);
    timer = null;
  }
}

/** Keeps the progress reads going while the returned release has not been called. */
export function holdDownloadProgress(): () => void {
  users += 1;
  unsubscribe ??= downloadsStore.subscribe(sync);
  sync();
  let released = false;
  return () => {
    if (released) return;
    released = true;
    users -= 1;
    sync();
    if (users === 0) {
      unsubscribe?.();
      unsubscribe = null;
    }
  };
}

/**
 * Reports the progress of one file after each shared read, `null` while the backend does not list
 * it, until the returned stop is called.
 */
export function watchDownloadProgress(
  kind: DownloadProgressReport["kind"],
  id: string,
  report: (progress: DownloadProgressReport | null) => void,
): () => void {
  const watcher: Watcher = { kind, id, report };
  watchers.add(watcher);
  sync();
  return () => {
    watchers.delete(watcher);
    sync();
  };
}
