// The words a download shows: its place ("DM · Aiko", "Tokyo Crew · #general") and its state (the
// share done and the speed while it runs, the size once done).

import { formatBytes, formatNumber, type ByteUnits } from "../../i18n/format";
import type { MessageCatalog } from "../../i18n/types";
import { downloadFraction, type DownloadEntry, type DownloadSource } from "./downloadsStore";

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

/** A running download's share done and speed, as far as they are known; "" before the first report. */
export function downloadRunningLine(entry: DownloadEntry, localeTag: string, units: ByteUnits, text: Copy): string {
  const fraction = downloadFraction(entry);
  return [
    fraction === null ? "" : text.percent(formatNumber(Math.floor(fraction * 100), localeTag, 0)),
    entry.bytesPerSecond === null ? "" : text.speed(formatBytes(entry.bytesPerSecond, localeTag, units)),
  ].filter((part) => part.length > 0).join(" \u{b7} ");
}
