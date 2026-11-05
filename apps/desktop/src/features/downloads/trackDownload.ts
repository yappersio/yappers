import { useStore } from "zustand";

import { holdDownloadProgress } from "./downloadProgressPoll";
import {
  downloadKey, downloadsStore, forgetDownload, settleDownload, startDownload,
  type DownloadEntry, type DownloadFile, type DownloadState,
} from "./downloadsStore";

/** How a tracked download ended: settled, already running elsewhere, or nothing to keep. */
export type TrackedOutcome = Exclude<DownloadState, "running"> | "running" | "dropped";

/**
 * Runs one download under its downloads entry: the entry runs while `run` does, with its progress
 * read meanwhile, and settles with its outcome. A file already running starts nothing and `run` is
 * not called.
 */
export async function trackDownload(
  start: Parameters<typeof startDownload>[0],
  run: () => Promise<TrackedOutcome>,
): Promise<TrackedOutcome> {
  if (!startDownload(start)) return "running";
  const key = downloadKey(start.accountId, start.file);
  let outcome: TrackedOutcome = "failed";
  const release = holdDownloadProgress();
  try {
    outcome = await run();
  } finally {
    release();
    if (outcome === "dropped" || outcome === "running") forgetDownload(key);
    else settleDownload(key, outcome);
  }
  return outcome;
}

/** This session's entry for one file, or undefined. */
export function useDownloadEntry(accountId: string, file: DownloadFile): DownloadEntry | undefined {
  const key = downloadKey(accountId, file);
  return useStore(downloadsStore, (state) => state.entries.find((entry) => entry.key === key));
}
