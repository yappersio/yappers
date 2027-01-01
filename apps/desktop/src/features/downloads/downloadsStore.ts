// The file downloads this session runs (test 0.0.1 #10-#12): one entry per file while it downloads
// and after it ended, for the Downloads menu and for every card of the file. Module-level, so a
// download outlives the card and the page that started it: leaving a conversation or a channel
// never stops one, and a card that mounts again reads where it got.
//
// The backend reports how many ciphertext bytes each running download holds
// (`attachmentDownloadProgress`); `applyDownloadProgress` turns that into the file's own bytes and
// a smoothed speed. Automatic downloads (a photo that loads by itself) are kept for their cards but
// not listed in the menu.

import { chatLockHiddenFor, chatLockStore } from "../chatLock/chatLockStore";
import { createStore } from "zustand/vanilla";

/** Which file, by the ids its own commands take. */
export type DownloadFile =
  | { kind: "dm"; peerAccountId: string; deliveryId: string; contentId: string }
  | { kind: "space"; spaceId: string; channelId: string; createOperationId: string; originOperationId: string };

/** Where the file came from, by the names the reader knows. */
export type DownloadSource =
  | { kind: "dm"; peerName: string }
  | { kind: "space"; spaceName: string; channelName: string };

export type DownloadState = "running" | "done" | "failed" | "cancelled";

export interface DownloadEntry {
  key: string;
  accountId: string;
  file: DownloadFile;
  fileName: string;
  mediaType: string;
  plaintextBytes: number;
  senderName: string;
  /** Another account sent it (not one of the reader's own files). */
  received: boolean;
  source: DownloadSource;
  /** A download the reader asked for; an automatic one is not listed. */
  listed: boolean;
  state: DownloadState;
  /** The file's own bytes received so far; null until the backend first reports it. */
  receivedBytes: number | null;
  /** Smoothed bytes per second; null until two reports measured it. */
  bytesPerSecond: number | null;
  /** The last report: when, and how many bytes it said. */
  sample: { at: number; bytes: number } | null;
  /** When a report last said more bytes than the one before; null until one did. */
  movedAt: number | null;
  startedAt: number;
  endedAt: number | null;
  /** Where the reader saved it, once saved. */
  savedTo: string | null;
}

/** One running download as the backend reports it, in ciphertext bytes. */
export interface DownloadProgressReport {
  kind: "dm" | "space";
  id: string;
  receivedBytes: number;
  totalBytes: number;
}

export interface DownloadsState {
  /** Newest first. */
  entries: readonly DownloadEntry[];
}

/** Ended entries past this many are dropped, oldest first; running ones never are. */
export const REMEMBERED_DOWNLOADS = 50;

/** How much a new speed sample weighs against the running average. */
const SPEED_WEIGHT = 0.4;

export const downloadsStore = createStore<DownloadsState>()(() => ({ entries: [] }));

/** The id the backend reports a file's progress under. */
export function downloadFileId(file: DownloadFile): string {
  return file.kind === "dm" ? file.contentId : file.originOperationId;
}

export function downloadKey(accountId: string, file: DownloadFile): string {
  return `${accountId}:${file.kind}:${downloadFileId(file)}`;
}

function trim(entries: DownloadEntry[]): DownloadEntry[] {
  let ended = 0;
  return entries.filter((entry) => entry.state === "running" || ++ended <= REMEMBERED_DOWNLOADS);
}

function update(key: string, change: (entry: DownloadEntry) => DownloadEntry): void {
  downloadsStore.setState((state) => ({
    entries: state.entries.map((entry) => (entry.key === key ? change(entry) : entry)),
  }));
}

/**
 * Starts an entry for a download; false (and nothing changes) while the same file already runs. A
 * listed start lists an automatic one already running.
 */
export function startDownload(
  start: Omit<DownloadEntry, "key" | "state" | "receivedBytes" | "bytesPerSecond" | "sample" | "movedAt" | "endedAt" | "savedTo" | "startedAt">,
  now = Date.now(),
): boolean {
  const key = downloadKey(start.accountId, start.file);
  const held = downloadsStore.getState().entries.find((entry) => entry.key === key);
  if (held?.state === "running") {
    if (start.listed && !held.listed) update(key, (entry) => ({ ...entry, listed: true }));
    return false;
  }
  const entry: DownloadEntry = { ...start, key, state: "running", receivedBytes: null, bytesPerSecond: null,
    sample: null, movedAt: null, startedAt: now, endedAt: null, savedTo: null };
  downloadsStore.setState((state) => ({
    entries: trim([entry, ...state.entries.filter((other) => other.key !== key)]),
  }));
  return true;
}

/** Ends a running entry; an automatic one that did not finish leaves nothing behind. */
export function settleDownload(key: string, state: Exclude<DownloadState, "running">, now = Date.now()): void {
  const held = downloadsStore.getState().entries.find((entry) => entry.key === key);
  if (held === undefined || held.state !== "running") return;
  if (!held.listed && state !== "done") {
    forgetDownload(key);
    return;
  }
  downloadsStore.setState((current) => ({
    entries: trim(current.entries.map((entry) => entry.key !== key ? entry : { ...entry, state, endedAt: now,
      bytesPerSecond: null, receivedBytes: state === "done" ? entry.plaintextBytes : entry.receivedBytes })),
  }));
}

export function markDownloadSaved(key: string, destination: string): void {
  update(key, (entry) => ({ ...entry, savedTo: destination }));
}

export function forgetDownload(key: string): void {
  downloadsStore.setState((state) => ({ entries: state.entries.filter((entry) => entry.key !== key) }));
}

/** Drops every ended entry of the account. */
export function clearEndedDownloads(accountId: string): void {
  downloadsStore.setState((state) => ({
    entries: state.entries.filter((entry) => entry.accountId !== accountId || entry.state === "running" ||
      chatLockHiddenFor(chatLockStore.getState(), entry.file.kind === "dm" ? `dm:${entry.file.peerAccountId}` : `group:${entry.file.spaceId}`)),
  }));
}

/** One running entry after a report of its ciphertext: its own bytes and a smoothed speed. */
export function progressedEntry(entry: DownloadEntry, report: DownloadProgressReport, now: number): DownloadEntry {
  if (report.totalBytes <= 0) return entry;
  const ratio = Math.min(1, Math.max(0, report.receivedBytes / report.totalBytes));
  const bytes = Math.round(ratio * entry.plaintextBytes);
  const moved = entry.sample !== null && bytes > entry.sample.bytes;
  let speed = entry.bytesPerSecond;
  if (entry.sample !== null && now > entry.sample.at) {
    const measured = (Math.max(0, bytes - entry.sample.bytes) * 1000) / (now - entry.sample.at);
    speed = speed === null ? measured : speed + SPEED_WEIGHT * (measured - speed);
  }
  return { ...entry, receivedBytes: bytes, bytesPerSecond: speed, sample: { at: now, bytes },
    movedAt: moved ? now : entry.movedAt };
}

/** How long a running download brings no bytes before it reads as waiting: longer than a short gap. */
const STILL_MS = 2_000;

/** Whether a running download has brought no bytes for a while, by its last report. */
export function downloadStandsStill(entry: DownloadEntry): boolean {
  return entry.sample !== null && entry.sample.at - (entry.movedAt ?? entry.startedAt) >= STILL_MS;
}

/** Applies one backend report to every running entry it names. */
export function applyDownloadProgress(reports: readonly DownloadProgressReport[], now = Date.now()): void {
  const byId = new Map(reports.map((report) => [`${report.kind}:${report.id}`, report]));
  downloadsStore.setState((state) => ({
    entries: state.entries.map((entry) => {
      const report = entry.state === "running" ? byId.get(`${entry.file.kind}:${downloadFileId(entry.file)}`) : undefined;
      return report === undefined ? entry : progressedEntry(entry, report, now);
    }),
  }));
}

/** Whether any download of the store runs: the progress reads run only then. */
export function anyDownloadRunning(state: DownloadsState): boolean {
  return state.entries.some((entry) => entry.state === "running");
}

/** A running entry's share done, 0 to 1; null before the first report. */
export function downloadFraction(entry: DownloadEntry): number | null {
  if (entry.receivedBytes === null || entry.plaintextBytes <= 0) return null;
  return Math.min(1, entry.receivedBytes / entry.plaintextBytes);
}
