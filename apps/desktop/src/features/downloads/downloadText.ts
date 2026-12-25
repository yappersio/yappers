// The words a download shows: its place ("DM · Aiko", "Tokyo Crew · #general") and its state (the
// share done and the speed while it runs, whom a direct message's file waits for while no bytes
// come, the size once done).

import { formatBytes, formatNumber, type ByteUnits } from "../../i18n/format";
import type { MessageCatalog } from "../../i18n/types";
import { downloadFraction, downloadStandsStill, type DownloadEntry, type DownloadSource } from "./downloadsStore";

type Copy = MessageCatalog["downloads"];

export function downloadSourceLine(source: DownloadSource, text: Copy): string {
  return source.kind === "dm" ? text.fromDm(source.peerName) : text.fromSpace(source.spaceName, source.channelName);
}

/** "45% · 4.2 MB/s" while it runs (each part once known), the size once done. */
export function downloadStatusLine(entry: DownloadEntry, localeTag: string, units: ByteUnits, text: Copy): string {
  switch (entry.state) {
    case "done":
      return formatBytes(entry.plaintextBytes, localeTag, units);
    case "failed":
      return text.failed;
    case "cancelled":
      return text.cancelled;
    case "running":
      return downloadRunningLine(entry, localeTag, units, text);
  }
}

/** Whose device a direct message's file waits for: the friend's, or another one of the reader's own. */
export function dmWaitingLine(peerName: string, received: boolean, text: Copy): string {
  return received ? text.waitingFor(peerName) : text.waitingForOwnDevice;
}

/** A running download's share done and speed, as far as they are known; "" before the first report. */
export function downloadRunningLine(entry: DownloadEntry, localeTag: string, units: ByteUnits, text: Copy): string {
  const fraction = downloadFraction(entry);
  if (entry.source.kind === "dm" && downloadStandsStill(entry)) {
    return [
      fraction === null || fraction === 0 ? "" : text.percent(formatNumber(Math.floor(fraction * 100), localeTag, 0)),
      dmWaitingLine(entry.source.peerName, entry.received, text),
    ].filter((part) => part.length > 0).join(" \u{b7} ");
  }
  return [
    fraction === null ? "" : text.percent(formatNumber(Math.floor(fraction * 100), localeTag, 0)),
    entry.bytesPerSecond === null ? "" : text.speed(formatBytes(entry.bytesPerSecond, localeTag, units)),
  ].filter((part) => part.length > 0).join(" \u{b7} ");
}
