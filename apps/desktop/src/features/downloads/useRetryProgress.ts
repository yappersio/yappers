// How far the retry of a waiting file got. The app fetches such a file by itself, so no entry of the
// Downloads menu follows it: its card reads the backend's reports while the retry runs.

import { useEffect, useState } from "react";

import { attachmentDownloadProgress } from "../../bridge/downloadsBridge";
import type { DownloadProgressReport } from "./downloadsStore";

const POLL_MS = 1_000;

/** The last report of the file `id` while `retrying`; null before the first one and once it ended. */
export function useRetryProgress(kind: DownloadProgressReport["kind"], id: string, retrying: boolean): DownloadProgressReport | null {
  const [report, setReport] = useState<DownloadProgressReport | null>(null);
  useEffect(() => {
    if (!retrying) {
      setReport(null);
      return undefined;
    }
    let live = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const read = async () => {
      try {
        const reports = await attachmentDownloadProgress();
        if (!live) return;
        const mine = reports.find((row) => row.kind === kind && row.id === id);
        if (mine !== undefined) setReport(mine);
      } catch {
        // The next read tries again; the card keeps what it last knew.
      }
      if (live) timer = setTimeout(() => void read(), POLL_MS);
    };
    void read();
    return () => {
      live = false;
      if (timer !== null) clearTimeout(timer);
    };
  }, [kind, id, retrying]);
  return report;
}
