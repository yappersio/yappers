// The shared-content panel's rows and what a search matches (test round 1, T23). A DM
// conversation and a Space channel answer alike -- a file or a link, newest first, each naming the
// message that shares it -- and the panel draws both the same way; only the `origin` a row carries
// is theirs (the adapters read it to open, fetch and show the message).

import { SHARED_CONTENT_KINDS, type SharedContentKind } from "../../../bridge/dmAttachmentsBridge";
import { foldSearchText } from "../../../shared/ui/iconPicker/iconPickerModel";

export { SHARED_CONTENT_KINDS, type SharedContentKind };

/**
 * One shared file or link, with the message that shares it and whatever else its owner keeps of it
 * (`origin`: a file's own, a link's own).
 */
export type SharedRow<FileOrigin, LinkOrigin = FileOrigin> =
  | {
      kind: "file";
      /** Stable across pages: the message and the file in it. */
      key: string;
      createdAtMs: number;
      fileName: string;
      mediaType: string;
      sizeBytes: number;
      origin: FileOrigin;
    }
  | {
      kind: "link";
      key: string;
      createdAtMs: number;
      url: string;
      origin: LinkOrigin;
    };

/** What a search reads of a row: a file's name, a link's address. */
export function sharedRowText(row: SharedRow<unknown, unknown>): string {
  return row.kind === "file" ? row.fileName : row.url;
}

/**
 * Whether a row belongs to a search: its name or address holds the query, case and accents aside
 * (the Turkish dotless i included). A blank query matches every row.
 */
export function sharedRowMatches(row: SharedRow<unknown, unknown>, query: string): boolean {
  const needle = foldSearchText(query.trim());
  return needle.length === 0 || foldSearchText(sharedRowText(row)).includes(needle);
}

/**
 * Whether a panel shows a row: not one its owner hides (`hidden`: a Space channel hides a blocked
 * author's, as the timeline collapses their messages), and one the search matches.
 */
export function sharedRowShown<Row extends SharedRow<unknown, unknown>>(
  row: Row,
  query: string,
  hidden?: (row: Row) => boolean,
): boolean {
  return hidden?.(row) !== true && sharedRowMatches(row, query);
}

/** The rows a search shows, in their order. */
export function visibleSharedRows<Row extends SharedRow<unknown, unknown>>(
  rows: readonly Row[],
  query: string,
): Row[] {
  return query.trim().length === 0 ? [...rows] : rows.filter((row) => sharedRowMatches(row, query));
}

/** A link's host for the Links tab's first line: the address without its scheme, path or query. */
export function linkHost(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

/** The address after its host (path, query and fragment), or "" for a bare host. */
export function linkRest(url: string): string {
  try {
    const parsed = new URL(url);
    const rest = `${parsed.pathname}${parsed.search}${parsed.hash}`;
    return rest === "/" ? "" : rest;
  } catch {
    return "";
  }
}
