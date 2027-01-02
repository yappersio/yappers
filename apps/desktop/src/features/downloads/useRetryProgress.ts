// How far the retry of a waiting file got. The app fetches such a file by itself, so no entry of the
// Downloads menu follows it: its card follows the shared progress reads while the retry runs.

import { useEffect, useState } from "react";

import { watchDownloadProgress } from "./downloadProgressPoll";
import type { DownloadProgressReport } from "./downloadsStore";

/** The last report of the file `id` while `retrying`; null before the first one and once it ended. */
export function useRetryProgress(kind: DownloadProgressReport["kind"], id: string, retrying: boolean): DownloadProgressReport | null {
  const [report, setReport] = useState<DownloadProgressReport | null>(null);
  useEffect(() => {
    if (!retrying) {
      setReport(null);
      return undefined;
    }
    return watchDownloadProgress(kind, id, (mine) => {
      if (mine !== null) setReport(mine);
    });
  }, [kind, id, retrying]);
  return report;
}
