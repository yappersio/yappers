import type { DownloadRow } from "../../bridge/downloadsBridge";

/** Appends a read page to the rows held, skipping rows already there; the same array when nothing is new. */
export function mergeDownloadRows(held: DownloadRow[], page: DownloadRow[]): DownloadRow[] {
  const known = new Set(held.map((row) => row.key));
  const fresh = page.filter((row) => !known.has(row.key) && known.add(row.key));
  return fresh.length === 0 ? held : [...held, ...fresh];
}

/** The rows without the removed one, in place; the same array when it is not held. */
export function dropDownloadRow(held: DownloadRow[], key: string): DownloadRow[] {
  return held.some((row) => row.key === key) ? held.filter((row) => row.key !== key) : held;
}
