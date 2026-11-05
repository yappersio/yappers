// Reads the running downloads' progress from the backend once a second, only while a tracked
// download runs (`trackDownload` holds it); a failed read is skipped and the next one tries again.

import { attachmentDownloadProgress } from "../../bridge/downloadsBridge";
import { anyDownloadRunning, applyDownloadProgress, downloadsStore } from "./downloadsStore";

const POLL_MS = 1_000;

let users = 0;
let timer: ReturnType<typeof setInterval> | null = null;
let reading = false;
let unsubscribe: (() => void) | null = null;

async function read(): Promise<void> {
  if (reading) return;
  reading = true;
  try {
    applyDownloadProgress(await attachmentDownloadProgress());
  } catch {
    // The next tick tries again; a card keeps its last known progress meanwhile.
  } finally {
    reading = false;
  }
}

function sync(): void {
  const running = users > 0 && anyDownloadRunning(downloadsStore.getState());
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
